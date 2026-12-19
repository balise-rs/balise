//! Fake values, for factories and seeds: valid for their type and their rules, realistic for
//! the name of their field, and drawn from a seed, so that the same seed gives the same
//! values. Dev and test builds only (feature `fake`).
//!
//! Each thread draws from its own generator. A test seeds it from the seed of the run and
//! its name, so that it replays alone as in the whole suite; elsewhere it is seeded from
//! `BALISE_SEED`, or from the clock.

use std::cell::RefCell;
use std::sync::OnceLock;

use crate::document::Json;
use crate::error_codes::DB0050;
use crate::geo::{FAKE_CENTER, FAKE_RADIUS, Point, Polygon};
use crate::input::{Patch, Rule};
use crate::map::Map;
use crate::time::{Date, DateTime, Time};

/// What a fake value knows of its field: its name, its rules, and whether it is unique.
#[derive(Debug, Clone, Copy)]
pub struct Hint {
    /// The struct of the field: `Shop`, which says what kind of `name` it has.
    pub owner: &'static str,
    pub field: &'static str,
    pub rules: &'static [Rule],
    /// The rules of the model an input is linked to, for this field.
    pub inherited: &'static [Rule],
    /// The values `one_of` allows, on an input.
    pub one_of: &'static [&'static str],
    pub unique: bool,
    /// The type of the column, for a text that PostgreSQL converts: `inet`.
    pub sql_type: Option<&'static str>,
}

impl Hint {
    /// A hint for an item of a list, or a value without a field.
    pub const fn plain(owner: &'static str, field: &'static str) -> Hint {
        Hint {
            owner,
            field,
            rules: &[],
            inherited: &[],
            one_of: &[],
            unique: false,
            sql_type: None,
        }
    }

    /// The rules of the field, its model's first.
    fn all(&self) -> impl Iterator<Item = &'static Rule> {
        self.inherited.iter().chain(self.rules)
    }

    fn bounds(&self) -> (Option<f64>, Option<f64>) {
        let (mut min, mut max) = (None::<f64>, None::<f64>);
        for rule in self.all() {
            match rule {
                Rule::Min { value, .. } => min = Some(min.map_or(*value, |m| m.max(*value))),
                Rule::Max { value, .. } => max = Some(max.map_or(*value, |m| m.min(*value))),
                _ => {}
            }
        }
        (min, max)
    }

    fn length(&self) -> (Option<usize>, Option<usize>) {
        let (mut low, mut high) = (None::<usize>, None::<usize>);
        for rule in self.all() {
            if let Rule::Length { min, max } = rule {
                low = low.max(*min);
                high = match (high, max) {
                    (Some(a), Some(b)) => Some(a.min(*b)),
                    (a, b) => a.or(*b),
                };
            }
        }
        (low, high)
    }

    /// Whether a `refuse` rule of the field matches `text`.
    pub fn refuses(&self, text: &str) -> bool {
        self.all().any(|rule| match rule {
            Rule::Refuse { by, values, .. } => by.matches(text, values),
            _ => false,
        })
    }

    fn has(&self, wanted: &Rule) -> bool {
        self.all()
            .any(|rule| std::mem::discriminant(rule) == std::mem::discriminant(wanted))
    }

    /// The words of the field's name: `unit_price_cents` gives `unit`, `price`, `cents`.
    fn words(&self) -> Vec<String> {
        self.field
            .to_ascii_lowercase()
            .split('_')
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    }

    fn named(&self, names: &[&str]) -> bool {
        let words = self.words();
        names
            .iter()
            .any(|name| words.iter().any(|w| w == name) || self.field.eq_ignore_ascii_case(name))
    }
}

/// A value Balise can make up: every type a field of a model or an input holds.
pub trait Fake: Sized {
    fn fake(faker: &mut Faker, hint: &Hint) -> Self;

    /// The value of an `Option` of it: filled, a test sets `None` when it matters.
    fn fake_optional(faker: &mut Faker, hint: &Hint) -> Option<Self> {
        Some(Self::fake(faker, hint))
    }
}

/// The generator of fake values: a seeded sequence, and a counter that makes unique values
/// unique.
#[derive(Debug, Clone)]
pub struct Faker {
    state: u64,
    counter: u64,
    /// Where the places and areas of a row are drawn: a center and a radius in metres.
    around: Option<(Point, f64)>,
}

impl Faker {
    pub fn new(seed: u64) -> Faker {
        Faker {
            state: seed,
            counter: 0,
            around: None,
        }
    }

    /// The next number of the sequence (SplitMix64).
    pub fn draw(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number in `low..=high`.
    pub fn between(&mut self, low: i64, high: i64) -> i64 {
        if high <= low {
            return low;
        }
        let span = (high as i128 - low as i128 + 1) as u128;
        (low as i128 + (self.draw() as u128 % span) as i128) as i64
    }

    pub fn chance(&mut self, percent: u64) -> bool {
        self.draw() % 100 < percent
    }

    pub fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[(self.draw() % items.len() as u64) as usize]
    }

    /// A number never given before by this generator, from 1.
    pub fn unique(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }
}

thread_local! {
    static FAKER: RefCell<Option<Faker>> = const { RefCell::new(None) };
}

/// The seed `BALISE_SEED` gives, if any.
fn given_seed() -> Option<u64> {
    std::env::var("BALISE_SEED")
        .ok()
        .and_then(|s| s.trim().parse().ok())
}

/// The seed of this run: `BALISE_SEED`, or one drawn from the clock, once.
pub fn run_seed() -> u64 {
    static SEED: OnceLock<u64> = OnceLock::new();
    *SEED.get_or_init(|| {
        if let Some(seed) = given_seed() {
            return seed;
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or_default();
        // Short enough to type again.
        Faker::new(nanos ^ u64::from(std::process::id())).draw() % 1_000_000_000
    })
}

/// The seed of a test: the seed of the run mixed with its name, so that each test draws the
/// same values alone as in the whole suite.
pub fn seed_of(name: &str) -> u64 {
    mixed(run_seed(), name)
}

/// The seed of a dataset: its name, mixed with `BALISE_SEED` if given. A dataset loaded
/// again gives the same rows.
pub fn seed_of_dataset(name: &str) -> u64 {
    mixed(given_seed().unwrap_or(0), name)
}

fn mixed(seed: u64, name: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64 ^ seed;
    for byte in name.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Draws from this thread's generator from now on.
pub fn reseed(seed: u64) {
    FAKER.with(|faker| *faker.borrow_mut() = Some(Faker::new(seed)));
}

/// Makes up a value with this thread's generator.
pub fn with<T>(make: impl FnOnce(&mut Faker) -> T) -> T {
    let mut faker = FAKER
        .with(|faker| faker.borrow_mut().take())
        .unwrap_or_else(|| Faker::new(run_seed()));
    let value = make(&mut faker);
    FAKER.with(|slot| *slot.borrow_mut() = Some(faker));
    value
}

/// Makes up a value with this thread's generator, its places and areas drawn within `metres`
/// of `center`: what `.around(center, metres)` on a factory says.
pub fn with_around<T>(center: Point, metres: f64, make: impl FnOnce(&mut Faker) -> T) -> T {
    with(|faker| {
        faker.around = Some((center, metres));
        let value = make(faker);
        faker.around = None;
        value
    })
}

/// What a model gives with `#[field(fake = …)]` must meet the field's `refuse` rules: a value
/// they match stops the factory (`DB0050`), naming the field, before the database refuses it.
#[track_caller]
pub fn unrefused<T: crate::input::InputField>(model: &str, field: &str, rules: &[Rule], value: &T)
where
    T::Inner: crate::input::InputValue,
{
    let Some(inner) = value.inner() else { return };
    for rule in rules.iter().filter(|r| matches!(r, Rule::Refuse { .. })) {
        if let Err(message) = rule.check(inner) {
            let declared = rule.declared();
            panic!(
                "{}: {}",
                DB0050.code(),
                DB0050.format_message(&[
                    ("model", model),
                    ("field", field),
                    ("rule", &declared),
                    ("message", &message.message),
                ])
            );
        }
    }
}

/// Applies `set` to `value`: what `.set(|o| …)` does on a fake input.
pub fn set<T>(mut value: T, set: impl FnOnce(&mut T)) -> T {
    set(&mut value);
    value
}

const FIRST_NAMES: &[&str] = &[
    "Ann", "Ben", "Chloe", "David", "Emma", "Farid", "Grace", "Hugo", "Ines", "James", "Kenji",
    "Lea", "Marc", "Nina", "Omar", "Paula", "Quentin", "Rosa", "Sam", "Tara", "Umar", "Vera",
    "Wei", "Yara", "Zoe",
];
const LAST_NAMES: &[&str] = &[
    "Martin", "Smith", "Garcia", "Muller", "Rossi", "Dubois", "Kim", "Nguyen", "Silva", "Cohen",
    "Okafor", "Novak", "Larsen", "Tanaka", "Moreau", "Brown", "Jensen", "Haddad", "Costa",
    "Walker",
];
const CITIES: &[&str] = &[
    "Lyon", "Berlin", "Lisbon", "Montreal", "Osaka", "Nairobi", "Austin", "Porto", "Ghent",
    "Seville", "Krakow", "Bristol", "Turin", "Bergen", "Dakar", "Perth",
];
const COUNTRIES: &[&str] = &[
    "France",
    "Germany",
    "Portugal",
    "Canada",
    "Japan",
    "Kenya",
    "United States",
    "Spain",
    "Poland",
    "Italy",
    "Norway",
    "Senegal",
    "Australia",
];
const REGIONS: &[&str] = &[
    "Brittany",
    "Bavaria",
    "Ontario",
    "Texas",
    "Catalonia",
    "Tuscany",
    "Quebec",
    "Kyoto",
];
const STREETS: &[&str] = &[
    "Oak Street",
    "Station Road",
    "Mill Lane",
    "Church Street",
    "Park Avenue",
    "River Road",
    "High Street",
    "Rue Neuve",
];
const COMPANIES: &[&str] = &[
    "Northwind",
    "Bluebird",
    "Copperleaf",
    "Fieldstone",
    "Harbor & Co",
    "Lumen",
    "Oakridge",
    "Pinecrest",
    "Redwood",
    "Silverline",
    "Tidewater",
    "Wildflower",
];
const ADJECTIVES: &[&str] = &[
    "blue", "quiet", "golden", "small", "bright", "rustic", "modern", "classic", "fresh", "light",
    "warm", "simple", "bold", "gentle", "smart",
];
const NOUNS: &[&str] = &[
    "lamp", "chair", "garden", "kettle", "notebook", "basket", "bicycle", "candle", "jacket",
    "mug", "table", "blanket", "clock", "backpack", "teapot",
];
const WORDS: &[&str] = &[
    "the", "order", "arrives", "today", "with", "a", "short", "note", "about", "delivery",
    "please", "check", "before", "noon", "and", "call", "us", "if", "anything", "changes", "new",
    "team", "plan", "review", "ready", "soon",
];
const CURRENCIES: &[&str] = &["EUR", "USD", "GBP", "JPY", "CAD"];
const LANGUAGES: &[&str] = &["en", "fr", "de", "es", "it", "ja"];
const DOMAINS: &[&str] = &["example.com", "example.org", "example.net"];

impl Fake for String {
    fn fake(faker: &mut Faker, hint: &Hint) -> String {
        if !hint.one_of.is_empty() {
            return faker.pick(hint.one_of).to_string();
        }
        // A text a `refuse` rule matches is drawn again: the words are chosen at random, so a
        // few draws find one it lets through.
        let mut made = String::new();
        for _ in 0..REFUSED_DRAWS {
            let suffix = hint.unique.then(|| faker.unique());
            let text = text(faker, hint, suffix);
            made = fit(faker, text, hint, suffix);
            if !hint.refuses(&made) {
                break;
            }
        }
        made
    }
}

/// How many texts a field draws before it keeps one a `refuse` rule matches.
const REFUSED_DRAWS: usize = 50;

/// A text for the field, its unique number in it when it has one.
fn text(faker: &mut Faker, hint: &Hint, suffix: Option<u64>) -> String {
    let n = |faker: &mut Faker| suffix.unwrap_or_else(|| faker.between(1, 999) as u64);
    let first = |faker: &mut Faker| faker.pick(FIRST_NAMES);
    let last = |faker: &mut Faker| faker.pick(LAST_NAMES);
    match hint.sql_type.map(|t| t.to_ascii_lowercase()).as_deref() {
        Some("inet") => {
            let n = n(faker);
            return format!("10.{}.{}.{}", faker.between(0, 255), n / 256 % 256, n % 256);
        }
        Some("cidr") => return format!("10.{}.0.0/16", n(faker) % 256),
        Some("macaddr") => {
            let n = n(faker);
            return format!(
                "08:00:2b:{:02x}:{:02x}:{:02x}",
                faker.between(0, 255),
                n / 256 % 256,
                n % 256
            );
        }
        Some("uuid") => {
            let (a, b) = (faker.draw(), faker.draw());
            let hex = format!("{a:016x}{b:016x}");
            return format!(
                "{}-{}-4{}-a{}-{}",
                &hex[..8],
                &hex[8..12],
                &hex[13..16],
                &hex[17..20],
                &hex[20..32]
            );
        }
        _ => {}
    }
    if hint.has(&Rule::Email) || hint.named(&["email", "mail"]) {
        let local = format!("{}.{}", first(faker), last(faker)).to_lowercase();
        let local = match suffix {
            Some(n) => format!("{local}{n}"),
            None => local,
        };
        return format!("{local}@{}", faker.pick(DOMAINS));
    }
    if hint.has(&Rule::Url) || hint.named(&["url", "website", "homepage", "link", "site"]) {
        let path = format!("{}-{}", faker.pick(ADJECTIVES), faker.pick(NOUNS));
        let path = match suffix {
            Some(n) => format!("{path}-{n}"),
            None => path,
        };
        return format!("https://{}/{path}", faker.pick(DOMAINS));
    }
    let numbered = |text: String| match suffix {
        Some(n) => format!("{text} {n}"),
        None => text,
    };
    if hint.named(&["first", "firstname", "given"]) {
        return numbered(first(faker).to_string());
    }
    if hint.named(&["last", "lastname", "surname", "family"]) {
        return numbered(last(faker).to_string());
    }
    if hint.named(&["username", "login", "handle", "nickname"]) {
        return format!("{}{}", first(faker).to_lowercase(), n(faker));
    }
    if hint.named(&[
        "company",
        "organization",
        "organisation",
        "brand",
        "vendor",
        "supplier",
    ]) {
        return numbered(faker.pick(COMPANIES).to_string());
    }
    if hint.named(&["name", "author", "customer", "contact"]) {
        let owner = hint.owner.to_ascii_lowercase();
        let company = [
            "shop",
            "store",
            "company",
            "organization",
            "team",
            "brand",
            "vendor",
            "supplier",
            "business",
        ];
        let person = [
            "user", "customer", "author", "person", "member", "employee", "contact", "client",
            "student", "teacher", "account", "profile", "owner", "guest", "patient",
        ];
        if company.iter().any(|c| owner.contains(c)) {
            return numbered(faker.pick(COMPANIES).to_string());
        }
        if person.iter().any(|p| owner.contains(p)) || hint.field != "name" {
            return numbered(format!("{} {}", first(faker), last(faker)));
        }
        return numbered(capitalized(&format!(
            "{} {}",
            faker.pick(ADJECTIVES),
            faker.pick(NOUNS)
        )));
    }
    if hint.named(&["title", "subject", "headline", "label", "caption"]) {
        let words = faker.between(3, 5) as usize;
        return numbered(capitalized(&sentence(faker, words)));
    }
    if hint.named(&[
        "description",
        "body",
        "content",
        "text",
        "bio",
        "summary",
        "note",
        "notes",
        "comment",
        "message",
        "details",
        "about",
        "instructions",
    ]) {
        let words = faker.between(6, 12) as usize;
        return numbered(format!("{}.", capitalized(&sentence(faker, words))));
    }
    if hint.named(&["city", "town"]) {
        return numbered(faker.pick(CITIES).to_string());
    }
    if hint.named(&["country"]) {
        return numbered(faker.pick(COUNTRIES).to_string());
    }
    if hint.named(&["region", "state", "province", "county"]) {
        return numbered(faker.pick(REGIONS).to_string());
    }
    if hint.named(&["street", "address", "line", "line1", "line2"]) {
        return format!("{} {}", n(faker), faker.pick(STREETS));
    }
    if hint.named(&["zip", "zipcode", "postal", "postcode"]) {
        return format!("{:05}", n(faker) * 7 % 100_000);
    }
    if hint.named(&["phone", "mobile", "tel", "telephone", "fax"]) {
        return format!("+1555{:07}", n(faker) * 7919 % 10_000_000);
    }
    if hint.named(&["slug"]) {
        let slug = format!("{}-{}", faker.pick(ADJECTIVES), faker.pick(NOUNS));
        return match suffix {
            Some(n) => format!("{slug}-{n}"),
            None => slug,
        };
    }
    if hint.named(&["color", "colour"]) {
        return format!("#{:06x}", faker.draw() % 0x100_0000);
    }
    if hint.named(&["code", "sku", "reference", "ref", "number", "serial"]) {
        let letters: String = (0..3)
            .map(|_| (b'A' + (faker.draw() % 26) as u8) as char)
            .collect();
        return format!("{letters}-{:04}", n(faker) % 10_000);
    }
    if hint.named(&["password", "secret", "token", "key", "hash"]) {
        return (0..20)
            .map(|_| {
                let chars = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
                chars[(faker.draw() % chars.len() as u64) as usize] as char
            })
            .collect();
    }
    if hint.named(&["currency"]) {
        return faker.pick(CURRENCIES).to_string();
    }
    if hint.named(&["language", "locale", "lang"]) {
        return faker.pick(LANGUAGES).to_string();
    }
    if hint.named(&["ip"]) {
        let n = n(faker);
        return format!("10.{}.{}.{}", faker.between(0, 255), n / 256 % 256, n % 256);
    }
    let words = faker.between(2, 3) as usize;
    numbered(sentence(faker, words))
}

/// The text within the length its rules allow, still unique.
fn fit(faker: &mut Faker, mut text: String, hint: &Hint, suffix: Option<u64>) -> String {
    let (min, max) = hint.length();
    let min = min.unwrap_or(0);
    while text.chars().count() < min {
        text.push(' ');
        text.push_str(faker.pick(WORDS));
    }
    if let Some(max) = max
        && text.chars().count() > max
    {
        let end = suffix.map(|n| n.to_string()).unwrap_or_default();
        let keep = max.saturating_sub(end.chars().count());
        let mut cut: String = text.chars().take(keep).collect();
        // A text cut on a space would end with one.
        while cut.ends_with(' ') && cut.chars().count() + end.chars().count() > min {
            cut.pop();
        }
        text = cut + &end;
        while text.chars().count() < min {
            text.push('x');
        }
    }
    text
}

fn sentence(faker: &mut Faker, words: usize) -> String {
    (0..words)
        .map(|_| faker.pick(WORDS))
        .collect::<Vec<_>>()
        .join(" ")
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The usual range of a number named so.
fn usual(hint: &Hint, integer: bool) -> (f64, f64) {
    let money = hint.named(&[
        "cents", "price", "amount", "total", "cost", "balance", "fee", "subtotal", "salary",
        "budget",
    ]);
    if money {
        // In cents for an integer.
        return if integer || hint.named(&["cents"]) {
            (100.0, 50_000.0)
        } else {
            (1.0, 500.0)
        };
    }
    let ranges: &[(&[&str], (f64, f64))] = &[
        (&["latitude", "lat"], (-90.0, 90.0)),
        (&["longitude", "lng", "lon"], (-180.0, 180.0)),
        (
            &["quantity", "qty", "count", "items", "seats", "guests"],
            (1.0, 10.0),
        ),
        (&["stock", "inventory"], (0.0, 200.0)),
        (&["age"], (18.0, 80.0)),
        (&["year"], (1990.0, 2026.0)),
        (&["rating", "stars"], (1.0, 5.0)),
        (
            &["score", "percent", "percentage", "discount", "progress"],
            (0.0, 100.0),
        ),
        (&["minutes", "duration"], (5.0, 120.0)),
        (&["seconds"], (1.0, 3600.0)),
        (
            &["weight", "height", "width", "length", "size"],
            (1.0, 100.0),
        ),
        (
            &["position", "rank", "order", "sort", "priority", "level"],
            (1.0, 100.0),
        ),
    ];
    ranges
        .iter()
        .find(|(names, _)| hint.named(names))
        .map(|(_, range)| *range)
        .unwrap_or((1.0, 1000.0))
}

/// A number within its rules, its type's range and, when they allow, its usual range.
fn number(faker: &mut Faker, hint: &Hint, low: f64, high: f64, integer: bool) -> f64 {
    let (min, max) = hint.bounds();
    let low = min.map_or(low, |m| m.max(low));
    let high = max.map_or(high, |m| m.min(high));
    let (usual_low, usual_high) = usual(hint, integer);
    let (mut from, mut to) = (usual_low.max(low), usual_high.min(high));
    if from > to {
        (from, to) = (low, high.min(low + 1000.0));
    }
    if integer {
        let (from, to) = (from.ceil() as i64, to.floor() as i64);
        if hint.unique {
            let span = (to - from + 1).max(1) as u64;
            return (from + ((faker.unique() - 1) % span) as i64) as f64;
        }
        return faker.between(from, to.max(from)) as f64;
    }
    let cents = faker.between((from * 100.0).ceil() as i64, (to * 100.0).floor() as i64);
    cents as f64 / 100.0
}

macro_rules! integers {
    ($($t:ty),*) => {$(
        impl Fake for $t {
            fn fake(faker: &mut Faker, hint: &Hint) -> $t {
                number(faker, hint, <$t>::MIN as f64, <$t>::MAX as f64, true) as $t
            }
        }
    )*};
}

integers!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

impl Fake for f64 {
    fn fake(faker: &mut Faker, hint: &Hint) -> f64 {
        number(faker, hint, -1e12, 1e12, false)
    }
}

impl Fake for bool {
    fn fake(faker: &mut Faker, _: &Hint) -> bool {
        faker.chance(50)
    }
}

impl<T: Fake> Fake for Option<T> {
    /// Filled, but for a file: a test sets `None` when it matters.
    fn fake(faker: &mut Faker, hint: &Hint) -> Option<T> {
        T::fake_optional(faker, hint)
    }
}

impl<T: Fake> Fake for Patch<T> {
    fn fake(faker: &mut Faker, hint: &Hint) -> Patch<T> {
        Patch::Set(T::fake(faker, hint))
    }
}

impl Faker {
    /// A number in `0.0..1.0`.
    pub fn unit(&mut self) -> f64 {
        (self.draw() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Where places are drawn: the factory's reference point, or Null Island. A little inside
    /// the radius, which the database measures on the spheroid and Balise on a sphere.
    fn reference(&self) -> (Point, f64) {
        let (center, radius) = self.around.unwrap_or((FAKE_CENTER, FAKE_RADIUS));
        (center, radius * 0.995)
    }

    /// A point within `radius` of `center`, uniformly over the disc.
    fn point_around(&mut self, center: Point, radius: f64) -> Point {
        let bearing = self.unit() * std::f64::consts::TAU;
        center.destination(bearing, radius * self.unit().sqrt())
    }

    /// A simple ring of 6 to 12 corners around `center`, none beyond `size`, counter-clockwise.
    fn ring_around(&mut self, center: Point, size: f64) -> Vec<Point> {
        let corners = self.between(6, 12) as usize;
        let mut ring: Vec<Point> = (0..corners)
            .map(|i| {
                let jitter = 0.5 + 0.5 * self.unit();
                let bearing =
                    -(i as f64 + 0.5 * self.unit()) * std::f64::consts::TAU / corners as f64;
                center.destination(bearing, size * jitter)
            })
            .collect();
        ring.push(ring[0]);
        ring
    }
}

impl Fake for Point {
    /// Within the factory's reference radius of its center, or of Null Island.
    fn fake(faker: &mut Faker, _: &Hint) -> Point {
        let (center, radius) = faker.reference();
        faker.point_around(center, radius)
    }
}

impl Fake for Polygon {
    /// A simple polygon within the factory's reference radius: one part, and two apart in about
    /// one row of eight.
    fn fake(faker: &mut Faker, _: &Hint) -> Polygon {
        let (center, radius) = faker.reference();
        let parts = match faker.chance(12) {
            true => {
                let bearing = faker.unit() * std::f64::consts::TAU;
                [bearing, bearing + std::f64::consts::PI]
                    .map(|bearing| center.destination(bearing, radius * 0.5))
                    .into_iter()
                    .map(|at| vec![faker.ring_around(at, radius * 0.2)])
                    .collect()
            }
            false => {
                let at = faker.point_around(center, radius * 0.5);
                vec![vec![faker.ring_around(at, radius * 0.5)]]
            }
        };
        Polygon::new(parts).expect("rings are closed and have corners")
    }
}

impl Fake for crate::json::Value {
    /// An empty object: there are no rules to draw around.
    fn fake(_: &mut Faker, _: &Hint) -> crate::json::Value {
        crate::json::Value::Object(Vec::new())
    }
}

impl<T: Fake> Fake for Json<T> {
    fn fake(faker: &mut Faker, hint: &Hint) -> Json<T> {
        Json(T::fake(faker, hint))
    }
}

impl<T: Fake> Fake for Map<T> {
    /// One to three keys, named `key1`…; the values have no rules.
    fn fake(faker: &mut Faker, hint: &Hint) -> Map<T> {
        let item = Hint {
            rules: &[],
            inherited: &[],
            ..*hint
        };
        let count = faker.between(1, 3);
        (1..=count)
            .map(|n| (format!("key{n}"), T::fake(faker, &item)))
            .collect()
    }
}

impl<T: Fake> Fake for Vec<T> {
    /// One to three items, within the length its rules allow; the items have no rules.
    fn fake(faker: &mut Faker, hint: &Hint) -> Vec<T> {
        let (min, max) = hint.length();
        let low = min.unwrap_or(usize::from(max != Some(0)));
        let high = max.unwrap_or(usize::MAX).min(low.max(3));
        let count = faker.between(low as i64, high as i64) as usize;
        let item = Hint {
            rules: &[],
            inherited: &[],
            ..*hint
        };
        (0..count).map(|_| T::fake(faker, &item)).collect()
    }
}

/// A gray pixel: an image a page shows, as small as a PNG gets.
pub(crate) const PIXEL: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x01\x00\x00\x00\x01\x08\x00\x00\x00\x00\x3a\x7e\x9b\x55\x00\x00\x00\x0a\x49\x44\x41\x54\x78\xda\x63\xb8\x00\x00\x00\xd2\x00\xd1\x76\x51\x74\x3a\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";

impl Fake for crate::file::StoredFile {
    /// A PNG of one pixel, written to `storage.dir/fakes`: a route sends it, a page shows it.
    fn fake(_: &mut Faker, _: &Hint) -> crate::file::StoredFile {
        crate::file::StoredFile::write("fakes", "png", PIXEL)
    }

    /// None: a file is added after its row, and a row without it is the first state a test
    /// starts from. `.set(|s| s.photo = Some(…))` gives one.
    fn fake_optional(_: &mut Faker, _: &Hint) -> Option<crate::file::StoredFile> {
        None
    }
}

impl Fake for Date {
    /// In the last two years; a birth date, between 1950 and 2005.
    fn fake(faker: &mut Faker, hint: &Hint) -> Date {
        let today = Date::today().days_since_epoch();
        let days = match hint.named(&["birth", "birthday", "birthdate", "born", "dob"]) {
            true => faker.between(-7305, 12_784) as i32,
            false => today - faker.between(0, 730) as i32,
        };
        Date::from_days_since_epoch(days).unwrap_or_else(Date::today)
    }
}

impl Fake for DateTime {
    /// Now for `created_at` and `updated_at`; in the next month for what expires or is due;
    /// in the last year otherwise.
    fn fake(faker: &mut Faker, hint: &Hint) -> DateTime {
        let now = DateTime::now();
        if matches!(hint.field, "created_at" | "updated_at") {
            return now;
        }
        let ahead = hint.named(&[
            "expires",
            "expiry",
            "due",
            "deadline",
            "until",
            "ends",
            "scheduled",
            "starts",
            "next",
            "renews",
        ]);
        let seconds = faker.between(60, 365 * 86_400) as u64;
        let span = std::time::Duration::from_secs(seconds);
        match ahead {
            true => now + span / 12,
            false => now - span,
        }
    }
}

impl Fake for Time {
    /// A quarter of an hour, during the day.
    fn fake(faker: &mut Faker, _: &Hint) -> Time {
        let quarter = faker.between(32, 79);
        Time::new((quarter / 4) as u8, (quarter % 4 * 15) as u8, 0).expect("a time of the day")
    }
}

/// A field's fake value, as the derives write it: `(&Field::<T>::new()).make(faker, hint)`.
/// A type without fake values is one the derive reports already (`CMP0010`): it is not
/// reported a second time here.
#[doc(hidden)]
pub struct Field<T>(std::marker::PhantomData<T>);

impl<T> Field<T> {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Field<T> {
        Field(std::marker::PhantomData)
    }
}

#[doc(hidden)]
pub trait FakeField<T> {
    fn make(&self, faker: &mut Faker, hint: &Hint) -> T;
}

impl<T: Fake> FakeField<T> for Field<T> {
    fn make(&self, faker: &mut Faker, hint: &Hint) -> T {
        T::fake(faker, hint)
    }
}

/// Found after `FakeField`, for a type that has no fake values.
#[doc(hidden)]
pub trait NoFake<T> {
    fn make(&self, faker: &mut Faker, hint: &Hint) -> T;
}

impl<T> NoFake<T> for &Field<T> {
    fn make(&self, _: &mut Faker, hint: &Hint) -> T {
        unreachable!(
            "`{}.{}` has a type the derive refused",
            hint.owner, hint.field
        )
    }
}

pub use crate::input::inherited;

/// A variant of an enum that derives `Enum`.
pub fn variant<T: crate::enums::Enum>(faker: &mut Faker) -> T {
    T::from_index((faker.draw() % T::VALUES.len() as u64) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hint(field: &'static str, rules: &'static [Rule]) -> Hint {
        Hint {
            rules,
            ..Hint::plain("Order", field)
        }
    }

    #[test]
    fn the_same_seed_gives_the_same_values() {
        let draw = |seed| {
            let mut faker = Faker::new(seed);
            (0..5)
                .map(|_| String::fake(&mut faker, &hint("name", &[])))
                .collect::<Vec<_>>()
        };
        assert_eq!(draw(7), draw(7));
        assert_ne!(draw(7), draw(8));
    }

    #[test]
    fn values_follow_their_rules_and_names() {
        let mut faker = Faker::new(1);
        for _ in 0..200 {
            let email = String::fake(&mut faker, &hint("contact", &[Rule::Email]));
            assert!(crate::input::rules::email_text(&email).is_ok(), "{email}");
            let url = String::fake(&mut faker, &hint("site", &[]));
            assert!(crate::input::rules::url_text(&url).is_ok(), "{url}");
            const SHORT: &[Rule] = &[Rule::Length {
                min: Some(2),
                max: Some(4),
            }];
            let short = String::fake(&mut faker, &hint("note", SHORT));
            assert!((2..=4).contains(&short.chars().count()), "{short:?}");
            const BOUNDS: &[Rule] = &[
                Rule::Min {
                    value: 1.0,
                    shown: "1",
                },
                Rule::Max {
                    value: 100.0,
                    shown: "100",
                },
            ];
            let quantity = u32::fake(&mut faker, &hint("quantity", BOUNDS));
            assert!((1..=10).contains(&quantity));
            let tiny = u8::fake(&mut faker, &hint("stock", &[]));
            assert!(tiny <= 200);
            let price = i64::fake(&mut faker, &hint("unit_price_cents", &[]));
            assert!((100..=50_000).contains(&price));
            let latitude = f64::fake(&mut faker, &hint("latitude", &[]));
            assert!((-90.0..=90.0).contains(&latitude));
        }
    }

    #[test]
    fn unique_values_never_repeat() {
        let mut faker = Faker::new(3);
        let unique = Hint {
            unique: true,
            ..hint("email", &[])
        };
        let emails: std::collections::HashSet<String> = (0..500)
            .map(|_| String::fake(&mut faker, &unique))
            .collect();
        assert_eq!(emails.len(), 500);
        const SHORT: &[Rule] = &[Rule::Length {
            min: None,
            max: Some(6),
        }];
        let short = Hint {
            unique: true,
            ..hint("code", SHORT)
        };
        let codes: std::collections::HashSet<String> =
            (0..500).map(|_| String::fake(&mut faker, &short)).collect();
        assert_eq!(codes.len(), 500);
        assert!(codes.iter().all(|c| c.chars().count() <= 6));
    }

    #[test]
    fn places_are_drawn_within_the_reference_radius() {
        let center = Point::lat_lon(89.9, 179.9).unwrap();
        let mut faker = Faker::new(3);
        for _ in 0..300 {
            faker.around = Some((center, 500.0));
            let point = Point::fake(&mut faker, &hint("location", &[]));
            assert!(center.sphere_distance(&point) <= 500.0);
            let area = Polygon::fake(&mut faker, &hint("outline", &[]));
            for part in area.parts() {
                for ring in part {
                    assert!(ring.iter().all(|p| center.sphere_distance(p) <= 500.0));
                }
            }
        }
        faker.around = None;
        let point = Point::fake(&mut faker, &hint("location", &[]));
        assert!(FAKE_CENTER.sphere_distance(&point) <= FAKE_RADIUS);
        let mut other = Faker::new(3);
        assert_eq!(
            Point::fake(&mut other, &hint("location", &[])),
            Point::fake(&mut Faker::new(3), &hint("location", &[]))
        );
    }
}
