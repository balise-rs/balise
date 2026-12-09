//! What `balise add` reads before adding a dependency: its versions in its registry (npm or
//! crates.io), with when each was published and what runs when it is installed, the names
//! of the most used packages it may be made to look like, and its known advisories
//! (osv.dev). Read with curl, on this machine.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use balise_core::error_codes::DEP0010;
use balise_core::json::{self, Value};

use crate::Failure;
use crate::tools::Machine;
use crate::value::{get, text};

/// How long a version waits before it is added, in seconds: pnpm's `minimumReleaseAge`.
pub const RELEASE_AGE: i64 = crate::pnpm::RELEASE_AGE as i64 * 60;

/// The names of the most used packages, from `tools/popular`.
const POPULAR: &str = include_str!("popular.txt");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ecosystem {
    Npm,
    Crate,
}

impl Ecosystem {
    /// As `balise add` names it: `npm`, `crate`.
    pub fn name(self) -> &'static str {
        match self {
            Ecosystem::Npm => "npm",
            Ecosystem::Crate => "crate",
        }
    }

    pub fn registry(self) -> &'static str {
        match self {
            Ecosystem::Npm => "npm",
            Ecosystem::Crate => "crates.io",
        }
    }

    /// Its page, to check a name on.
    pub fn page(self, name: &str) -> String {
        match self {
            Ecosystem::Npm => format!("https://www.npmjs.com/package/{name}"),
            Ecosystem::Crate => format!("https://crates.io/crates/{name}"),
        }
    }

    /// What its packages are called, in the plural.
    pub fn kind(self) -> &'static str {
        match self {
            Ecosystem::Npm => "npm packages",
            Ecosystem::Crate => "crates",
        }
    }

    fn osv(self) -> &'static str {
        match self {
            Ecosystem::Npm => "npm",
            Ecosystem::Crate => "crates.io",
        }
    }
}

/// `zod`, `zod@3`, `@tanstack/react-query@5.104.2`: a name, and the version asked, whole or
/// its first numbers.
pub fn wanted(text: &str) -> (&str, Option<&str>) {
    match text.rfind('@').filter(|at| *at > 0) {
        Some(at) => (&text[..at], Some(&text[at + 1..])),
        None => (text, None),
    }
}

/// A version of a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    /// Seconds since 1970-01-01T00:00:00Z.
    pub published: i64,
    /// Withdrawn: deprecated on npm, yanked on crates.io.
    pub withdrawn: bool,
    /// What runs when it is installed: `postinstall`, `install (node-gyp)`.
    pub scripts: Vec<String>,
}

/// The versions of `name`, or `None` when the registry has no such package.
pub fn releases(
    machine: &dyn Machine,
    root: &Path,
    ecosystem: Ecosystem,
    name: &str,
) -> Result<Option<Vec<Release>>, Failure> {
    let url = match ecosystem {
        Ecosystem::Npm => format!("https://registry.npmjs.org/{}", name.replace('/', "%2F")),
        Ecosystem::Crate => format!("https://crates.io/api/v1/crates/{name}"),
    };
    let Some(document) = fetch(machine, root, &url, None, ecosystem.registry())? else {
        return Ok(None);
    };
    Ok(Some(match ecosystem {
        Ecosystem::Npm => npm_releases(&document),
        Ecosystem::Crate => crate_releases(&document),
    }))
}

fn npm_releases(document: &Value) -> Vec<Release> {
    let times = get(document, "time");
    let Some(Value::Object(versions)) = get(document, "versions") else {
        return Vec::new();
    };
    versions
        .iter()
        .filter_map(|(version, manifest)| {
            let published = seconds_of(times.and_then(|t| text(t, version))?)?;
            let mut scripts: Vec<String> = ["preinstall", "install", "postinstall"]
                .iter()
                .filter(|script| {
                    get(manifest, "scripts").is_some_and(|s| text(s, script).is_some())
                })
                .map(|script| script.to_string())
                .collect();
            if scripts.is_empty() && matches!(get(manifest, "gypfile"), Some(Value::Bool(true))) {
                scripts.push("install (node-gyp)".into());
            }
            Some(Release {
                version: version.clone(),
                published,
                withdrawn: get(manifest, "deprecated").is_some(),
                scripts,
            })
        })
        .collect()
}

fn crate_releases(document: &Value) -> Vec<Release> {
    crate::value::array(document, "versions")
        .iter()
        .filter_map(|version| {
            Some(Release {
                version: text(version, "num")?.to_string(),
                published: seconds_of(text(version, "created_at")?)?,
                withdrawn: matches!(get(version, "yanked"), Some(Value::Bool(true))),
                scripts: Vec::new(),
            })
        })
        .collect()
}

/// Why no version could be picked: the newest there is, when there is one.
#[derive(Debug, PartialEq, Eq)]
pub enum NotPicked<'a> {
    /// No version is that one, or starts so.
    NoSuch,
    /// None old enough: the newest of those asked for.
    TooRecent(&'a Release),
}

/// The version to add: the one asked, or the newest of those starting with what is asked,
/// or the newest; not a pre-release nor withdrawn unless asked whole; published
/// [`RELEASE_AGE_DAYS`] ago at least.
pub fn pick<'a>(
    releases: &'a [Release],
    asked: Option<&str>,
    now: i64,
) -> Result<&'a Release, NotPicked<'a>> {
    let exact = asked.filter(|asked| asked.split('.').count() >= 3 || asked.contains('-'));
    let mut candidates: Vec<&Release> = releases
        .iter()
        .filter(|release| match (exact, asked) {
            (Some(exact), _) => release.version == exact,
            (None, Some(prefix)) => release.version.starts_with(&format!("{prefix}.")),
            (None, None) => true,
        })
        .filter(|release| {
            exact.is_some() || (!release.withdrawn && !is_pre_release(&release.version))
        })
        .collect();
    candidates.sort_by_key(|release| numbers(&release.version));
    let newest = *candidates.last().ok_or(NotPicked::NoSuch)?;
    candidates
        .into_iter()
        .rev()
        .find(|release| now - release.published >= RELEASE_AGE)
        .ok_or(NotPicked::TooRecent(newest))
}

fn is_pre_release(version: &str) -> bool {
    version.split('+').next().unwrap_or(version).contains('-')
}

/// `1.2.3` as numbers, to sort versions.
fn numbers(version: &str) -> Vec<u64> {
    version
        .split(['-', '+'])
        .next()
        .unwrap_or(version)
        .split('.')
        .map(|n| n.parse().unwrap_or(0))
        .collect()
}

/// `today`, `1 day ago`, `12 days ago`: whole days.
pub fn age(published: i64, now: i64) -> String {
    match (now - published).div_euclid(86_400) {
        n if n <= 0 => "today".into(),
        1 => "1 day ago".into(),
        n => format!("{n} days ago"),
    }
}

/// Seconds since 1970-01-01T00:00:00Z, now.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Seconds since the epoch of an RFC 3339 date in UTC (`2026-10-09T10:00:00.000Z`).
pub fn seconds_of(date: &str) -> Option<i64> {
    let time = date.get(11..19).unwrap_or("00:00:00");
    let mut parts = time.split(':').map(|p| p.parse::<i64>().ok());
    let (h, m, s) = (parts.next()??, parts.next()??, parts.next()??);
    Some(days_of(date)? * 86_400 + h * 3_600 + m * 60 + s)
}

/// Days since 1970-01-01 of an RFC 3339 date (`2026-10-09T…`).
pub fn days_of(date: &str) -> Option<i64> {
    let mut parts = date.get(..10)?.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    // Howard Hinnant's days_from_civil.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// The most used package whose name `name` is close to, without being it: one letter added,
/// removed, changed or two swapped, or the same once `-`, `_` and `.` are left out.
pub fn close_to(ecosystem: Ecosystem, name: &str) -> Option<&'static str> {
    let prefix = format!("{} ", ecosystem.name());
    let popular: Vec<&str> = POPULAR
        .lines()
        .filter_map(|line| line.strip_prefix(&prefix))
        .collect();
    let same = |a: &str, b: &str| match ecosystem {
        // crates.io takes `-` and `_` as one.
        Ecosystem::Crate => a.replace('-', "_") == b.replace('-', "_"),
        Ecosystem::Npm => a == b,
    };
    if popular.iter().any(|p| same(p, name)) {
        return None;
    }
    let bare = |n: &str| n.replace(['-', '_', '.'], "").to_lowercase();
    popular.into_iter().find(|popular| {
        bare(popular) == bare(name)
            || (popular.chars().count() >= 5 && distance(popular, name) == 1)
    })
}

/// The edits from `a` to `b`, a swap of two letters side by side being one.
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut rows = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in rows[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (rows[i - 1][j] + 1)
                .min(rows[i][j - 1] + 1)
                .min(rows[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[a.len()][b.len()]
}

/// The known advisories of each version, by osv.dev: `GHSA-…: summary`, or the id alone.
pub fn advisories(
    machine: &dyn Machine,
    root: &Path,
    ecosystem: Ecosystem,
    packages: &[(String, String)],
) -> Result<Vec<Vec<String>>, Failure> {
    if packages.is_empty() {
        return Ok(Vec::new());
    }
    let queries: Vec<String> = packages
        .iter()
        .map(|(name, version)| {
            let mut query = String::new();
            json::write_value(
                &mut query,
                &Value::Object(vec![
                    (
                        "package".into(),
                        Value::Object(vec![
                            ("name".into(), Value::String(name.clone())),
                            ("ecosystem".into(), Value::String(ecosystem.osv().into())),
                        ]),
                    ),
                    ("version".into(), Value::String(version.clone())),
                ]),
            );
            query
        })
        .collect();
    let body = format!("{{\"queries\":[{}]}}", queries.join(","));
    let url = "https://api.osv.dev/v1/querybatch";
    let answer = fetch(machine, root, url, Some(&body), "osv.dev")?.unwrap_or(Value::Null);
    let results = crate::value::array(&answer, "results");
    Ok((0..packages.len())
        .map(|i| {
            results.get(i).map_or(Vec::new(), |result| {
                crate::value::array(result, "vulns")
                    .iter()
                    .filter_map(|vuln| {
                        let id = text(vuln, "id")?;
                        Some(match text(vuln, "summary") {
                            Some(summary) => format!("{id}: {summary}"),
                            None => id.to_string(),
                        })
                    })
                    .collect()
            })
        })
        .collect())
}

/// A JSON document, `None` when the URL answers `404`; POSTed when there is a `body`.
fn fetch(
    machine: &dyn Machine,
    root: &Path,
    url: &str,
    body: Option<&str>,
    what: &str,
) -> Result<Option<Value>, Failure> {
    let mut args = vec![
        "-sS",
        "-L",
        "-m",
        "60",
        "-A",
        "balise-cli (https://github.com/balise-rs/balise)",
        "-w",
        "\n%{http_code}",
    ];
    if let Some(body) = body {
        args.extend([
            "-X",
            "POST",
            "-H",
            "content-type: application/json",
            "-d",
            body,
        ]);
    }
    args.push(url);
    let unreachable =
        |cause: &str| Failure::problem(DEP0010, &[("what", what), ("cause", cause)], &[]);
    let output = machine
        .output("curl", &args, root, &[])
        .map_err(|error| unreachable(&error))?;
    let (document, status) = output.trim_end().rsplit_once('\n').unwrap_or(("", &output));
    match status.trim() {
        "404" => Ok(None),
        "200" => json::parse(document.as_bytes())
            .map(Some)
            .map_err(|error| unreachable(&format!("an answer that is not JSON ({error})"))),
        status => Err(unreachable(&format!("it answered {status}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;

    /// A release published `days` days after the epoch.
    fn release(version: &str, days: i64) -> Release {
        Release {
            version: version.into(),
            published: days * DAY,
            withdrawn: false,
            scripts: Vec::new(),
        }
    }

    #[test]
    fn a_name_and_its_version_are_read() {
        assert_eq!(wanted("zod"), ("zod", None));
        assert_eq!(wanted("zod@3"), ("zod", Some("3")));
        assert_eq!(
            wanted("@tanstack/react-query"),
            ("@tanstack/react-query", None)
        );
        assert_eq!(
            wanted("@tanstack/react-query@5.1.0"),
            ("@tanstack/react-query", Some("5.1.0"))
        );
    }

    #[test]
    fn the_newest_version_old_enough_is_picked() {
        let today = 100 * DAY;
        let mut withdrawn = release("2.1.0", 10);
        withdrawn.withdrawn = true;
        let releases = [
            release("1.9.0", 10),
            release("2.0.0", 50),
            release("2.0.10", 80),
            withdrawn,
            release("2.2.0-beta.1", 20),
            release("2.3.0", 98),
        ];
        let picked = |asked| pick(&releases, asked, today).map(|r| r.version.as_str());
        assert_eq!(picked(None), Ok("2.0.10"));
        assert_eq!(picked(Some("1")), Ok("1.9.0"));
        assert_eq!(picked(Some("2.0")), Ok("2.0.10"));
        assert_eq!(picked(Some("2.2.0-beta.1")), Ok("2.2.0-beta.1"));
        assert_eq!(picked(Some("2.1.0")), Ok("2.1.0"));
        assert_eq!(picked(Some("3")), Err(NotPicked::NoSuch));
        assert_eq!(
            pick(&releases, Some("2.3.0"), today),
            Err(NotPicked::TooRecent(&releases[5]))
        );
    }

    #[test]
    fn a_version_is_old_enough_to_the_second_as_pnpm_counts() {
        let now = 1_000 * DAY;
        let mut young = release("2.0.0", 0);
        young.published = now - RELEASE_AGE + 1;
        let mut old = release("1.0.0", 0);
        old.published = now - RELEASE_AGE - 5;
        let releases = [old, young];
        // 6 days 23 h 59 min 59 s old: the day count would say 7.
        assert_eq!(
            pick(&releases, None, now).map(|r| r.version.as_str()),
            Ok("1.0.0")
        );
        assert_eq!(
            pick(&releases, None, now + 1).map(|r| r.version.as_str()),
            Ok("2.0.0")
        );
    }

    #[test]
    fn names_close_to_popular_ones_are_found() {
        assert_eq!(close_to(Ecosystem::Npm, "react"), None);
        assert_eq!(close_to(Ecosystem::Npm, "preact"), None);
        assert_eq!(close_to(Ecosystem::Npm, "loadsh"), Some("lodash"));
        assert_eq!(close_to(Ecosystem::Npm, "expresss"), Some("express"));
        assert_eq!(close_to(Ecosystem::Npm, "lo-dash"), Some("lodash"));
        assert_eq!(close_to(Ecosystem::Npm, "zzz-not-a-package-name"), None);
        assert_eq!(close_to(Ecosystem::Crate, "serde-json"), None);
        assert_eq!(close_to(Ecosystem::Crate, "sedre"), Some("serde"));
    }

    #[test]
    fn edits_are_counted_with_swaps() {
        assert_eq!(distance("lodash", "loadsh"), 1);
        assert_eq!(distance("express", "expres"), 1);
        assert_eq!(distance("abc", "abc"), 0);
        assert_eq!(distance("react", "vue"), 5);
    }

    #[test]
    fn dates_become_days_and_ages() {
        assert_eq!(days_of("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(days_of("2026-10-25T10:00:00.000Z"), Some(20_751));
        assert_eq!(seconds_of("1970-01-02T01:02:03.000Z"), Some(DAY + 3_723));
        assert_eq!(seconds_of("1970-01-02"), Some(DAY));
        assert_eq!(age(10 * DAY, 10 * DAY + 5), "today");
        assert_eq!(age(9 * DAY + 5, 10 * DAY), "today");
        assert_eq!(age(9 * DAY, 10 * DAY), "1 day ago");
        assert_eq!(age(DAY, 10 * DAY), "9 days ago");
    }
}
