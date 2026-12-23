//! What the app is made of, as its dev build describes it to the tools: the types of its API
//! with their fields and rules, each route with its parameters, its responses and the errors
//! it can answer, and what the optional modules add. The derives and the route attributes
//! write the descriptions from the types the compiler resolves, never from the text of a
//! signature; `balise introspect` reads them, and so will the generated client.
//!
//! Dev builds only: the facade drops what the macros write for them from any other build,
//! without parsing it.

use std::marker::PhantomData;

use crate::config::Config;
use crate::config::load::Files;
use crate::document::Json;
use crate::error::Error;
use crate::error_codes::{
    ErrorCode, FILE0001, FILE0002, FILE0003, FILE0004, HTTP0010, HTTP0011, HTTP0012, VAL0001,
    VAL0002, VAL0003,
};
use crate::event::Event;
use crate::extract::{Body, FromParam, Headers, Path, Query, RequestId};
use crate::file::{File, FileSpec};
use crate::geo::{Point, Polygon};
use crate::input::{Input, Patch, Rule};
use crate::json::{Number, Value};
use crate::map::Map;
use crate::output::Output;
use crate::page::{NumberedPage, Page, PageParams};
use crate::registry::Route;
use crate::response::{Created, NoContent, Redirect};
use crate::state::{State, short_name};
use crate::time::{Date, DateTime, Time};

#[doc(hidden)]
pub use linkme as __linkme;

/// A type as the API reads or writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    Text,
    Bool,
    Integer {
        bits: u8,
        signed: bool,
    },
    Float,
    DateTime,
    Date,
    Time,
    /// The id of a model, as text with its prefix: `order_01jb…`.
    Id {
        model: &'static str,
        prefix: &'static str,
    },
    /// A place: GeoJSON `Point`.
    Point,
    /// An area: GeoJSON `Polygon` or `MultiPolygon`.
    Polygon,
    /// Any JSON value: `JsonValue`.
    Json,
    /// A file of a multipart body.
    File,
    /// A file sent from `storage.dir`: what a route returning a `StoredFile` answers.
    StoredFile,
    /// The value, or `null`.
    Optional(Box<Type>),
    List(Box<Type>),
    /// An object of any keys, every value of the type: `Map<f64>`.
    Map(Box<Type>),
    /// A type of the app, described once in [`Types`], by its path:
    /// `shop::orders::api::OrderView`.
    Named(&'static str),
    /// A page of items: `Page<T>`, or `NumberedPage<T>`.
    Page {
        items: Box<Type>,
        numbered: bool,
    },
    /// A type Balise does not describe, by its Rust name: its derive reports it already.
    Unknown(&'static str),
}

impl Type {
    /// As Rust writes it, with the short names of the app's types: `Option<OrderView>`.
    pub fn rust(&self) -> String {
        match self {
            Type::Text => "String".into(),
            Type::Bool => "bool".into(),
            Type::Integer { bits, signed } => {
                format!("{}{bits}", if *signed { 'i' } else { 'u' })
            }
            Type::Float => "f64".into(),
            Type::DateTime => "DateTime".into(),
            Type::Date => "Date".into(),
            Type::Time => "Time".into(),
            Type::Id { model, .. } => format!("Id<{model}>"),
            Type::Point => "Point".into(),
            Type::Polygon => "Polygon".into(),
            Type::Json => "JsonValue".into(),
            Type::File => "File".into(),
            Type::StoredFile => "StoredFile".into(),
            Type::Optional(inner) => format!("Option<{}>", inner.rust()),
            Type::List(inner) => format!("Vec<{}>", inner.rust()),
            Type::Map(inner) => format!("Map<{}>", inner.rust()),
            Type::Named(path) => name_of(path).into(),
            Type::Page { items, numbered } => match numbered {
                false => format!("Page<{}>", items.rust()),
                true => format!("NumberedPage<{}>", items.rust()),
            },
            Type::Unknown(rust) => short_name(rust).into(),
        }
    }

    pub fn to_value(&self) -> Value {
        let mut fields = vec![("kind".to_string(), text(self.kind()))];
        match self {
            Type::Integer { bits, signed } => {
                fields.push(("bits".into(), count(u64::from(*bits))));
                fields.push(("signed".into(), Value::Bool(*signed)));
            }
            Type::Id { model, prefix } => {
                fields.push(("model".into(), text(model)));
                fields.push(("prefix".into(), text(prefix)));
            }
            Type::Optional(inner) | Type::List(inner) | Type::Map(inner) => {
                fields.push(("of".into(), inner.to_value()));
            }
            Type::Named(path) => fields.push(("path".into(), text(path))),
            Type::Page { items, numbered } => {
                fields.push(("of".into(), items.to_value()));
                fields.push(("numbered".into(), Value::Bool(*numbered)));
            }
            Type::Unknown(rust) => fields.push(("rust".into(), text(rust))),
            _ => {}
        }
        Value::Object(fields)
    }

    fn kind(&self) -> &'static str {
        match self {
            Type::Text => "text",
            Type::Bool => "bool",
            Type::Integer { .. } => "integer",
            Type::Float => "float",
            Type::DateTime => "datetime",
            Type::Date => "date",
            Type::Time => "time",
            Type::Id { .. } => "id",
            Type::Point => "point",
            Type::Polygon => "polygon",
            Type::Json => "json",
            Type::File => "file",
            Type::StoredFile => "stored_file",
            Type::Optional(_) => "optional",
            Type::List(_) => "list",
            Type::Map(_) => "map",
            Type::Named(_) => "named",
            Type::Page { .. } => "page",
            Type::Unknown(_) => "unknown",
        }
    }
}

/// `OrderView`, from `shop::orders::api::OrderView`.
pub fn name_of(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

/// What a field of an input is when the client leaves it out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Absent {
    /// It must be sent.
    Required,
    /// `None`: an `Option`.
    Null,
    /// Unchanged: a `Patch` of a partial update.
    Unchanged,
    /// Its default: `#[input(default = …)]`.
    Default,
}

impl Absent {
    pub fn as_str(self) -> &'static str {
        match self {
            Absent::Required => "required",
            Absent::Null => "null",
            Absent::Unchanged => "unchanged",
            Absent::Default => "default",
        }
    }
}

/// A field of an `Input`, as the derive describes it.
#[derive(Debug, Clone)]
pub struct InputField {
    pub name: &'static str,
    pub ty: Type,
    pub absent: Absent,
    /// `#[input(default = …)]`, as written.
    pub default: Option<&'static str>,
    pub rules: &'static [Rule],
    /// The rules of the model the input is linked to, for this field.
    pub inherited: &'static [Rule],
    pub one_of: &'static [&'static str],
    pub secret: bool,
    pub file: Option<FileSpec>,
}

/// A field of an `Output`.
#[derive(Debug, Clone)]
pub struct OutputField {
    pub name: &'static str,
    pub ty: Type,
}

/// Where a type of the app is declared, as its derive gives it.
#[derive(Debug, Clone, Copy)]
pub struct Declared {
    /// `shop::orders::api::OrderView`.
    pub path: &'static str,
    pub file: &'static str,
    pub line: u32,
}

/// A type of the app: an input, an output, both, or an enum.
#[derive(Debug, Clone)]
pub struct NamedType {
    pub declared: Declared,
    /// As an `Input`: the model it is linked to, and its fields as they are read.
    pub input: Option<(Option<&'static str>, Vec<InputField>)>,
    /// The groups of `#[input(at_least_one(…))]`, by wire name.
    pub at_least_one: &'static [&'static [&'static str]],
    /// As an `Output`: the model it is made from, and its fields as they are written.
    pub output: Option<(Option<&'static str>, Vec<OutputField>)>,
    /// As an `Enum`: its values.
    pub values: Option<&'static [&'static str]>,
}

/// The types of the app the descriptions reach, each described once.
#[derive(Debug, Default)]
pub struct Types {
    named: Vec<NamedType>,
}

impl Types {
    /// An `Input`, with its fields; once, so that a type that holds itself ends.
    pub fn input(
        &mut self,
        declared: Declared,
        model: Option<&'static str>,
        at_least_one: &'static [&'static [&'static str]],
        fields: fn(&mut Types) -> Vec<InputField>,
    ) -> Type {
        let at = self.entry(declared);
        if self.named[at].input.is_none() {
            self.named[at].at_least_one = at_least_one;
            self.named[at].input = Some((model, Vec::new()));
            let fields = fields(self);
            self.named[at].input = Some((model, fields));
        }
        Type::Named(declared.path)
    }

    /// An `Output`, with its fields.
    pub fn output(
        &mut self,
        declared: Declared,
        from: Option<&'static str>,
        fields: fn(&mut Types) -> Vec<OutputField>,
    ) -> Type {
        let at = self.entry(declared);
        if self.named[at].output.is_none() {
            self.named[at].output = Some((from, Vec::new()));
            let fields = fields(self);
            self.named[at].output = Some((from, fields));
        }
        Type::Named(declared.path)
    }

    /// An `Enum`, with its values.
    pub fn values(&mut self, declared: Declared, values: &'static [&'static str]) -> Type {
        let at = self.entry(declared);
        self.named[at].values = Some(values);
        Type::Named(declared.path)
    }

    fn entry(&mut self, declared: Declared) -> usize {
        match self
            .named
            .iter()
            .position(|n| n.declared.path == declared.path)
        {
            Some(at) => at,
            None => {
                self.named.push(NamedType {
                    declared,
                    input: None,
                    at_least_one: &[],
                    output: None,
                    values: None,
                });
                self.named.len() - 1
            }
        }
    }

    pub fn named(&self) -> &[NamedType] {
        &self.named
    }

    /// Every type, by path.
    pub fn to_value(&self) -> Value {
        let mut named: Vec<&NamedType> = self.named.iter().collect();
        named.sort_by_key(|n| n.declared.path);
        Value::Array(named.into_iter().map(named_value).collect())
    }
}

fn named_value(named: &NamedType) -> Value {
    let declared = named.declared;
    let mut fields = vec![
        ("path".to_string(), text(declared.path)),
        ("name".into(), text(name_of(declared.path))),
        (
            "location".into(),
            text(&format!("{}:{}", declared.file, declared.line)),
        ),
    ];
    if let Some((model, input)) = &named.input {
        let mut input = vec![
            ("model".into(), model.map_or(Value::Null, text)),
            (
                "fields".into(),
                Value::Array(input.iter().map(input_field).collect()),
            ),
        ];
        if !named.at_least_one.is_empty() {
            let groups = named
                .at_least_one
                .iter()
                .map(|group| Value::Array(group.iter().map(|name| text(name)).collect()));
            input.push(("at_least_one".into(), Value::Array(groups.collect())));
        }
        fields.push(("input".into(), Value::Object(input)));
    }
    if let Some((from, output)) = &named.output {
        let output = output
            .iter()
            .map(|field| {
                Value::Object(vec![
                    ("name".into(), text(field.name)),
                    ("type".into(), field.ty.to_value()),
                ])
            })
            .collect();
        let output = Value::Object(vec![
            ("from".into(), from.map_or(Value::Null, text)),
            ("fields".into(), Value::Array(output)),
        ]);
        fields.push(("output".into(), output));
    }
    if let Some(values) = named.values {
        fields.push((
            "values".into(),
            Value::Array(values.iter().map(|v| text(v)).collect()),
        ));
    }
    Value::Object(fields)
}

fn input_field(field: &InputField) -> Value {
    let mut fields = vec![
        ("name".to_string(), text(field.name)),
        ("type".into(), field.ty.to_value()),
        ("absent".into(), text(field.absent.as_str())),
    ];
    if let Some(default) = field.default {
        fields.push(("default".into(), text(default)));
    }
    if !field.rules.is_empty() || !field.one_of.is_empty() {
        let mut rules = rules_value(field.rules);
        if !field.one_of.is_empty() {
            let values = field.one_of.iter().map(|v| text(v)).collect();
            rules.push(("one_of".into(), Value::Array(values)));
        }
        fields.push(("rules".into(), Value::Object(rules)));
    }
    if !field.inherited.is_empty() {
        fields.push((
            "inherited".into(),
            Value::Object(rules_value(field.inherited)),
        ));
    }
    if field.secret {
        fields.push(("secret".into(), Value::Bool(true)));
    }
    if let Some(file) = field.file {
        fields.push((
            "file".into(),
            Value::Object(vec![
                ("max_size".into(), count(file.max_size)),
                (
                    "types".into(),
                    Value::Array(file.types.iter().map(|t| text(t)).collect()),
                ),
                ("max_count".into(), count(u64::from(file.max_count))),
            ]),
        ));
    }
    Value::Object(fields)
}

/// Rules as JSON: `{"min": 1, "length": {"max": 500}, "email": true, "refuse": [{"by": "ends_with", "values": ["@gmail.com"], "message": "must be a work address"}]}`.
pub fn rules(rules: &[Rule]) -> Value {
    Value::Object(rules_value(rules))
}

fn rules_value(rules: &[Rule]) -> Vec<(String, Value)> {
    let number = |value: f64| match value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_992.0 {
        true => Value::Number(Number::Integer(value as i64)),
        false => Value::Number(Number::Float(value)),
    };
    let bounds = |min: Option<usize>, max: Option<usize>| {
        let bounds = [("min", min), ("max", max)].into_iter();
        let bounds = bounds.filter_map(|(key, b)| Some((key.to_string(), count(b? as u64))));
        Value::Object(bounds.collect())
    };
    let mut out: Vec<(String, Value)> = rules
        .iter()
        .filter_map(|rule| {
            Some(match rule {
                Rule::Min { value, .. } => ("min".to_string(), number(*value)),
                Rule::Max { value, .. } => ("max".into(), number(*value)),
                Rule::Length { min, max } => ("length".into(), bounds(*min, *max)),
                Rule::Email => ("email".into(), Value::Bool(true)),
                Rule::Url => ("url".into(), Value::Bool(true)),
                Rule::Refuse { .. } => return None,
            })
        })
        .collect();
    // Any number of `refuse` rules, in one list.
    let refused: Vec<Value> = rules
        .iter()
        .filter_map(|rule| match rule {
            Rule::Refuse {
                by,
                values,
                message,
            } => Some(Value::Object(vec![
                ("by".to_string(), text(by.name())),
                (
                    "values".into(),
                    Value::Array(values.iter().map(|v| text(v)).collect()),
                ),
                ("message".into(), text(message)),
            ])),
            _ => None,
        })
        .collect();
    if !refused.is_empty() {
        out.push(("refuse".into(), Value::Array(refused)));
    }
    out
}

/// A type an `Input` field can hold: implemented by `#[derive(Input)]` and `#[derive(Enum)]`,
/// and here for Balise's types.
pub trait DescribeInput {
    /// What the field is when the client leaves it out.
    const ABSENT: Absent = Absent::Required;
    fn describe(types: &mut Types) -> Type;
}

/// A type an `Output` field can hold: implemented by `#[derive(Output)]` and
/// `#[derive(Enum)]`, and here for Balise's types.
pub trait DescribeOutput {
    fn describe(types: &mut Types) -> Type;
}

macro_rules! leaves {
    ($($t:ty => $type:expr),* $(,)?) => {$(
        impl DescribeInput for $t {
            fn describe(_: &mut Types) -> Type {
                $type
            }
        }

        impl DescribeOutput for $t {
            fn describe(_: &mut Types) -> Type {
                $type
            }
        }
    )*};
}

const fn integer(bits: u8, signed: bool) -> Type {
    Type::Integer { bits, signed }
}

leaves!(
    String => Type::Text,
    bool => Type::Bool,
    i8 => integer(8, true),
    i16 => integer(16, true),
    i32 => integer(32, true),
    i64 => integer(64, true),
    isize => integer(64, true),
    u8 => integer(8, false),
    u16 => integer(16, false),
    u32 => integer(32, false),
    u64 => integer(64, false),
    usize => integer(64, false),
    f64 => Type::Float,
    DateTime => Type::DateTime,
    Date => Type::Date,
    Time => Type::Time,
    Point => Type::Point,
    Polygon => Type::Polygon,
    Value => Type::Json,
);

impl<T: DescribeInput> DescribeInput for Option<T> {
    const ABSENT: Absent = Absent::Null;
    fn describe(types: &mut Types) -> Type {
        Type::Optional(Box::new(T::describe(types)))
    }
}

impl<T: DescribeOutput> DescribeOutput for Option<T> {
    fn describe(types: &mut Types) -> Type {
        Type::Optional(Box::new(T::describe(types)))
    }
}

impl<T: DescribeInput> DescribeInput for Vec<T> {
    fn describe(types: &mut Types) -> Type {
        Type::List(Box::new(T::describe(types)))
    }
}

impl<T: DescribeOutput> DescribeOutput for Vec<T> {
    fn describe(types: &mut Types) -> Type {
        Type::List(Box::new(T::describe(types)))
    }
}

impl<T: DescribeInput> DescribeInput for Map<T> {
    fn describe(types: &mut Types) -> Type {
        Type::Map(Box::new(T::describe(types)))
    }
}

impl<T: DescribeOutput> DescribeOutput for Map<T> {
    fn describe(types: &mut Types) -> Type {
        Type::Map(Box::new(T::describe(types)))
    }
}

impl<T: DescribeInput> DescribeInput for Patch<T> {
    const ABSENT: Absent = Absent::Unchanged;
    fn describe(types: &mut Types) -> Type {
        T::describe(types)
    }
}

impl<T: DescribeInput> DescribeInput for Json<T> {
    fn describe(types: &mut Types) -> Type {
        T::describe(types)
    }
}

impl<T: DescribeOutput> DescribeOutput for Json<T> {
    fn describe(types: &mut Types) -> Type {
        T::describe(types)
    }
}

impl DescribeInput for File {
    fn describe(_: &mut Types) -> Type {
        Type::File
    }
}

impl<T: DescribeOutput> DescribeOutput for Page<T> {
    fn describe(types: &mut Types) -> Type {
        let items = Box::new(T::describe(types));
        Type::Page {
            items,
            numbered: false,
        }
    }
}

impl<T: DescribeOutput> DescribeOutput for NumberedPage<T> {
    fn describe(types: &mut Types) -> Type {
        let items = Box::new(T::describe(types));
        Type::Page {
            items,
            numbered: true,
        }
    }
}

/// A type as the macros describe it: `(&Probe::<T>::new()).input(types)`. Without a
/// description, the type is one they report already (`CMP0010`, `CMP0006`…): here, it is
/// `Type::Unknown`, or nothing, rather than a second error.
#[doc(hidden)]
pub struct Probe<T>(PhantomData<T>);

impl<T> Probe<T> {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Probe<T> {
        Probe(PhantomData)
    }
}

#[doc(hidden)]
pub trait InputProbe {
    fn input(&self, types: &mut Types) -> (Type, Absent);
}

impl<T: DescribeInput> InputProbe for Probe<T> {
    fn input(&self, types: &mut Types) -> (Type, Absent) {
        (T::describe(types), T::ABSENT)
    }
}

/// Found after `InputProbe`, for a type without a description.
#[doc(hidden)]
pub trait NoInput {
    fn input(&self, types: &mut Types) -> (Type, Absent);
}

impl<T> NoInput for &Probe<T> {
    fn input(&self, _: &mut Types) -> (Type, Absent) {
        (Type::Unknown(std::any::type_name::<T>()), Absent::Required)
    }
}

#[doc(hidden)]
pub trait OutputProbe {
    fn output(&self, types: &mut Types) -> Type;
}

impl<T: DescribeOutput> OutputProbe for Probe<T> {
    fn output(&self, types: &mut Types) -> Type {
        T::describe(types)
    }
}

#[doc(hidden)]
pub trait NoOutput {
    fn output(&self, types: &mut Types) -> Type;
}

impl<T> NoOutput for &Probe<T> {
    fn output(&self, _: &mut Types) -> Type {
        Type::Unknown(std::any::type_name::<T>())
    }
}

#[doc(hidden)]
pub trait ParamProbe {
    fn param(&self, route: &mut RouteBuilder);
}

impl<T: DescribeParam> ParamProbe for Probe<T> {
    fn param(&self, route: &mut RouteBuilder) {
        T::describe(route);
    }
}

#[doc(hidden)]
pub trait NoParam {
    fn param(&self, route: &mut RouteBuilder);
}

impl<T> NoParam for &Probe<T> {
    fn param(&self, _: &mut RouteBuilder) {}
}

#[doc(hidden)]
pub trait ResponseProbe {
    fn response(&self, route: &mut RouteBuilder);
}

impl<T: DescribeResponse> ResponseProbe for Probe<T> {
    fn response(&self, route: &mut RouteBuilder) {
        T::describe(route);
    }
}

#[doc(hidden)]
pub trait NoResponse {
    fn response(&self, route: &mut RouteBuilder);
}

impl<T> NoResponse for &Probe<T> {
    fn response(&self, _: &mut RouteBuilder) {}
}

/// Where a parameter of a handler comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Path,
    Query,
    Body,
    /// `PageParams`: the page keys of the query string.
    Page,
    /// What Balise provides, not the client: `Db`, `State<T>`, `RequestId`, `Headers`.
    Service,
}

impl Place {
    pub fn as_str(self) -> &'static str {
        match self {
            Place::Path => "path",
            Place::Query => "query",
            Place::Body => "body",
            Place::Page => "page",
            Place::Service => "service",
        }
    }
}

/// A parameter of a handler: a path value by its name, the query or the body by its type, a
/// service by its name.
#[derive(Debug, Clone)]
pub struct Param {
    pub place: Place,
    pub name: String,
    pub ty: Option<Type>,
    /// A body with files, sent as `multipart/form-data`.
    pub multipart: bool,
}

/// A response of a route, by its status: with a body, or none.
#[derive(Debug, Clone)]
pub struct Answer {
    pub status: u16,
    pub ty: Option<Type>,
}

/// An error a route can answer, and what raises it: a parameter, or the place in the
/// handler that names it.
#[derive(Debug, Clone)]
pub struct Raise {
    pub status: u16,
    pub code: &'static ErrorCode,
    pub by: String,
}

/// What a route's description gathers.
pub struct RouteBuilder<'a> {
    types: &'a mut Types,
    /// The names of its path parameters not described yet, in order.
    path: std::vec::IntoIter<String>,
    params: Vec<Param>,
    answers: Vec<Answer>,
    errors: Vec<Raise>,
}

impl RouteBuilder<'_> {
    pub fn types(&mut self) -> &mut Types {
        self.types
    }

    /// The next path parameter.
    pub fn path_value(&mut self, ty: Type) {
        let name = self.path.next().unwrap_or_default();
        self.param(Place::Path, name, Some(ty));
    }

    pub fn param(&mut self, place: Place, name: impl Into<String>, ty: Option<Type>) {
        self.params.push(Param {
            place,
            name: name.into(),
            ty,
            multipart: false,
        });
    }

    pub fn answers(&mut self, status: u16, ty: Option<Type>) {
        self.answers.push(Answer { status, ty });
    }

    pub fn raises(&mut self, status: u16, code: &'static ErrorCode, by: impl Into<String>) {
        self.errors.push(Raise {
            status,
            code,
            by: by.into(),
        });
    }
}

/// A handler parameter, described: where it comes from, and the errors it answers. Every
/// type that implements `FromRequest` implements it.
pub trait DescribeParam {
    fn describe(route: &mut RouteBuilder);
}

/// The values of a `Path`: one, or a tuple of them.
pub trait DescribePath {
    fn describe(types: &mut Types) -> Vec<Type>;
}

impl<T: FromParam + DescribeInput> DescribePath for T {
    fn describe(types: &mut Types) -> Vec<Type> {
        vec![T::describe(types)]
    }
}

macro_rules! tuple_path {
    ($($name:ident),*) => {
        impl<$($name: FromParam + DescribeInput),*> DescribePath for ($($name,)*) {
            fn describe(types: &mut Types) -> Vec<Type> {
                vec![$($name::describe(types)),*]
            }
        }
    };
}

tuple_path!(A, B);
tuple_path!(A, B, C);
tuple_path!(A, B, C, D);

impl<T: DescribePath> DescribeParam for Path<T> {
    fn describe(route: &mut RouteBuilder) {
        let values = T::describe(route.types());
        let shown: Vec<String> = values.iter().map(Type::rust).collect();
        let by = match shown.as_slice() {
            [one] => format!("Path<{one}>"),
            many => format!("Path<({})>", many.join(", ")),
        };
        for ty in values {
            route.path_value(ty);
        }
        route.raises(404, HTTP0010, by);
    }
}

impl<T: Input + DescribeInput> DescribeParam for Query<T> {
    fn describe(route: &mut RouteBuilder) {
        let ty = T::describe(route.types());
        let by = format!("Query<{}>", ty.rust());
        route.param(Place::Query, "", Some(ty));
        route.raises(422, VAL0001, by);
    }
}

impl<T: Input + DescribeInput> DescribeParam for Body<T> {
    fn describe(route: &mut RouteBuilder) {
        let ty = T::describe(route.types());
        let by = format!("Body<{}>", ty.rust());
        let multipart = !T::FILES.is_empty();
        route.param(Place::Body, "", Some(ty));
        if let Some(param) = route.params.last_mut() {
            param.multipart = multipart;
        }
        route.raises(415, VAL0003, &by);
        route.raises(413, HTTP0011, &by);
        route.raises(408, HTTP0012, &by);
        route.raises(422, VAL0001, &by);
        match multipart {
            false => route.raises(400, VAL0002, &by),
            true => {
                route.raises(413, FILE0001, &by);
                route.raises(415, FILE0002, &by);
                route.raises(413, FILE0003, &by);
                route.raises(400, FILE0004, &by);
            }
        }
    }
}

impl DescribeParam for PageParams {
    fn describe(route: &mut RouteBuilder) {
        route.param(Place::Page, "PageParams", None);
        route.raises(422, VAL0001, "PageParams");
    }
}

impl<T: Send + Sync + 'static> DescribeParam for State<T> {
    fn describe(route: &mut RouteBuilder) {
        let name = format!("State<{}>", short_name(std::any::type_name::<T>()));
        route.param(Place::Service, name, None);
    }
}

impl DescribeParam for Headers {
    fn describe(route: &mut RouteBuilder) {
        route.param(Place::Service, "Headers", None);
    }
}

impl DescribeParam for RequestId {
    fn describe(route: &mut RouteBuilder) {
        route.param(Place::Service, "RequestId", None);
    }
}

/// What a handler returns, described: its status, and its body. Every type that implements
/// `IntoResponse` implements it.
pub trait DescribeResponse {
    fn describe(route: &mut RouteBuilder);
}

impl<T: Output + DescribeOutput> DescribeResponse for T {
    fn describe(route: &mut RouteBuilder) {
        let ty = T::describe(route.types());
        route.answers(200, Some(ty));
    }
}

impl<T: Output + DescribeOutput> DescribeResponse for Created<T> {
    fn describe(route: &mut RouteBuilder) {
        let ty = T::describe(route.types());
        route.answers(201, Some(ty));
    }
}

impl<T: Output + DescribeOutput> DescribeResponse for Created<Vec<T>> {
    fn describe(route: &mut RouteBuilder) {
        let ty = Type::List(Box::new(T::describe(route.types())));
        route.answers(201, Some(ty));
    }
}

impl DescribeResponse for NoContent {
    fn describe(route: &mut RouteBuilder) {
        route.answers(204, None);
    }
}

impl DescribeResponse for Redirect {
    fn describe(route: &mut RouteBuilder) {
        route.answers(303, None);
    }
}

impl<T: Output + DescribeOutput> DescribeResponse for Vec<T> {
    fn describe(route: &mut RouteBuilder) {
        let ty = Type::List(Box::new(T::describe(route.types())));
        route.answers(200, Some(ty));
    }
}

impl DescribeResponse for crate::file::StoredFile {
    fn describe(route: &mut RouteBuilder) {
        route.answers(200, Some(Type::StoredFile));
    }
}

impl<T: DescribeResponse> DescribeResponse for Result<T, Error> {
    fn describe(route: &mut RouteBuilder) {
        T::describe(route);
    }
}

/// A route's description, as its attribute writes it.
pub struct RouteDescription {
    /// `module_path!()` and the function: the `Route` it describes.
    pub module: &'static str,
    pub function: &'static str,
    pub describe: fn(&mut RouteBuilder),
    /// The paths its handler's body names that may be variants of an `AppError`.
    pub raised: &'static [Raised],
}

/// A guard's description, as `#[balise::guard]` writes it: added to each route it guards.
pub struct GuardDescription {
    /// `module_path!()` and the function: the `Guard` it describes.
    pub module: &'static str,
    pub function: &'static str,
    pub file: &'static str,
    pub describe: fn(&mut RouteBuilder),
    pub raised: &'static [Raised],
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static GUARD_DESCRIPTIONS: [GuardDescription];

#[doc(hidden)]
#[macro_export]
macro_rules! __register_guard_description {
    ($name:ident, $description:expr) => {
        #[$crate::describe::__linkme::distributed_slice($crate::describe::GUARD_DESCRIPTIONS)]
        #[linkme(crate = $crate::describe::__linkme)]
        static $name: $crate::describe::GuardDescription = $description;
    };
}

/// A path in a handler's body that may name a variant of an `AppError`:
/// `OrderError::Cancelled`, at its line.
pub struct Raised {
    pub path: &'static str,
    pub line: u32,
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static ROUTE_DESCRIPTIONS: [RouteDescription];

#[doc(hidden)]
#[macro_export]
macro_rules! __register_route_description {
    ($name:ident, $description:expr) => {
        #[$crate::describe::__linkme::distributed_slice($crate::describe::ROUTE_DESCRIPTIONS)]
        #[linkme(crate = $crate::describe::__linkme)]
        static $name: $crate::describe::RouteDescription = $description;
    };
}

/// The variants of an `AppError`, as its derive registers them.
pub struct AppErrors {
    /// The enum: `OrderError`.
    pub name: &'static str,
    pub module: &'static str,
    pub variants: &'static [AppErrorVariant],
}

pub struct AppErrorVariant {
    pub name: &'static str,
    pub status: u16,
    pub code: &'static ErrorCode,
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static APP_ERRORS: [AppErrors];

#[doc(hidden)]
#[macro_export]
macro_rules! __register_app_errors {
    ($name:ident, $errors:expr) => {
        #[$crate::describe::__linkme::distributed_slice($crate::describe::APP_ERRORS)]
        #[linkme(crate = $crate::describe::__linkme)]
        static $name: $crate::describe::AppErrors = $errors;
    };
}

/// What an optional module adds to the description: the ORM, its models.
pub struct Module {
    pub name: &'static str,
    pub describe: fn(&Config, &Files) -> Result<Value, Event>,
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static MODULE_DESCRIPTIONS: [Module];

#[doc(hidden)]
#[macro_export]
macro_rules! __register_module_description {
    ($name:ident, $module:expr) => {
        #[$crate::describe::__linkme::distributed_slice($crate::describe::MODULE_DESCRIPTIONS)]
        #[linkme(crate = $crate::describe::__linkme)]
        static $name: $crate::describe::Module = $module;
    };
}

/// The optional modules built in, with what they add.
pub fn modules() -> &'static [Module] {
    &MODULE_DESCRIPTIONS
}

/// A route, described.
#[derive(Debug, Clone)]
pub struct Described {
    /// The guards that run before its handler: `admin::admins_only`.
    pub guards: Vec<String>,
    pub params: Vec<Param>,
    pub answers: Vec<Answer>,
    /// By status, then code.
    pub errors: Vec<Raise>,
}

/// The description of `route`, its types added to `types`; `None` for a route without one.
pub fn route(route: &Route, types: &mut Types) -> Option<Described> {
    route_in(
        &ROUTE_DESCRIPTIONS,
        &GUARD_DESCRIPTIONS,
        &APP_ERRORS,
        route,
        types,
    )
}

fn route_in(
    descriptions: &[RouteDescription],
    guards: &[GuardDescription],
    app_errors: &'static [AppErrors],
    route: &Route,
    types: &mut Types,
) -> Option<Described> {
    let description = descriptions
        .iter()
        .find(|d| d.module == route.module && d.function == route.function)?;
    let names: Vec<String> = route
        .path
        .split('/')
        .filter_map(|s| s.strip_prefix('{').and_then(|s| s.strip_suffix('}')))
        .map(str::to_string)
        .collect();
    let mut builder = RouteBuilder {
        types,
        path: names.into_iter(),
        params: Vec::new(),
        answers: Vec::new(),
        errors: Vec::new(),
    };
    // Its guards, as if its handler took their parameters and raised their errors.
    let mut guarding: Vec<&GuardDescription> = guards
        .iter()
        .filter(|guard| {
            route.module == guard.module
                || (route.module.strip_prefix(guard.module)).is_some_and(|r| r.starts_with("::"))
        })
        .collect();
    guarding.sort_by_key(|guard| guard.module.len());
    for guard in &guarding {
        (guard.describe)(&mut builder);
        for raised in guard.raised {
            if let Some(variant) = app_error(app_errors, raised.path, guard.module) {
                let by = format!("{}:{}", guard.file, raised.line);
                builder.raises(variant.status, variant.code, by);
            }
        }
    }
    (description.describe)(&mut builder);
    for raised in description.raised {
        if let Some(variant) = app_error(app_errors, raised.path, route.module) {
            let by = format!("{}:{}", route.file, raised.line);
            builder.raises(variant.status, variant.code, by);
        }
    }
    let RouteBuilder {
        mut params,
        answers,
        mut errors,
        ..
    } = builder;
    // A service the guard and the handler both take is one parameter.
    let mut seen: Vec<(Place, String)> = Vec::new();
    params.retain(|param| {
        let key = (param.place, param.name.clone());
        let new = param.place != Place::Service || !seen.contains(&key);
        seen.push(key);
        new
    });
    let guards = guarding
        .iter()
        .map(|guard| {
            let module = guard.module.rsplit("::").next().unwrap_or(guard.module);
            format!("{module}::{}", guard.function)
        })
        .collect();
    errors.sort_by_key(|e| (e.status, e.code.code()));
    errors.dedup_by(|a, b| a.code.code() == b.code.code() && a.by == b.by);
    Some(Described {
        guards,
        params,
        answers,
        errors,
    })
}

/// The variant `path` names, `OrderError::Cancelled`, among the `AppError`s of the app: of
/// the enum whose module is closest to `module` when two have the name.
fn app_error(
    app_errors: &'static [AppErrors],
    path: &str,
    module: &str,
) -> Option<&'static AppErrorVariant> {
    let mut segments: Vec<&str> = path.split("::").collect();
    let variant = segments.pop()?;
    let name = segments.pop()?;
    // `api::OrderError`, `crate::orders::api::OrderError`: the module ends as written.
    let written = |errors: &AppErrors| {
        segments
            .iter()
            .rev()
            .zip(errors.module.rsplit("::"))
            .all(|(a, b)| a == &b || matches!(*a, "crate" | "super" | "self"))
    };
    let shared = |errors: &AppErrors| {
        errors
            .module
            .split("::")
            .zip(module.split("::"))
            .take_while(|(a, b)| a == b)
            .count()
    };
    app_errors
        .iter()
        .filter(|errors| errors.name == name && written(errors))
        .max_by_key(|errors| shared(errors))?
        .variants
        .iter()
        .find(|v| v.name == variant)
}

impl Described {
    /// Its parameters, responses and errors, as JSON fields.
    pub fn to_fields(&self) -> Vec<(String, Value)> {
        let params = self
            .params
            .iter()
            .map(|param| {
                let mut fields = vec![("in".to_string(), text(param.place.as_str()))];
                if !param.name.is_empty() {
                    fields.push(("name".into(), text(&param.name)));
                }
                if let Some(ty) = &param.ty {
                    fields.push(("type".into(), ty.to_value()));
                }
                if param.multipart {
                    fields.push(("multipart".into(), Value::Bool(true)));
                }
                Value::Object(fields)
            })
            .collect();
        let answers = self
            .answers
            .iter()
            .map(|answer| {
                Value::Object(vec![
                    ("status".into(), count(u64::from(answer.status))),
                    (
                        "type".into(),
                        answer.ty.as_ref().map_or(Value::Null, Type::to_value),
                    ),
                ])
            })
            .collect();
        let errors = self
            .errors
            .iter()
            .map(|error| {
                Value::Object(vec![
                    ("status".into(), count(u64::from(error.status))),
                    ("code".into(), text(error.code.code())),
                    ("title".into(), text(error.code.title())),
                    ("message".into(), text(error.code.message())),
                    ("raised_by".into(), text(&error.by)),
                ])
            })
            .collect();
        let mut fields = Vec::new();
        if !self.guards.is_empty() {
            let guards = self.guards.iter().map(|g| text(g)).collect();
            fields.push(("guards".into(), Value::Array(guards)));
        }
        fields.extend([
            ("params".into(), Value::Array(params)),
            ("responses".into(), Value::Array(answers)),
            ("errors".into(), Value::Array(errors)),
        ]);
        fields
    }
}

fn text(text: &str) -> Value {
    Value::Text(text.to_string())
}

fn count(n: u64) -> Value {
    Value::Number(Number::Unsigned(n))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::FieldErrors;
    use crate::handler::{Method, Request, ResponseFuture};
    use crate::input::Fields;

    struct Filters;

    impl Input for Filters {
        fn from_fields(_: Fields) -> Result<Filters, FieldErrors> {
            Ok(Filters)
        }
    }

    impl DescribeInput for Filters {
        fn describe(types: &mut Types) -> Type {
            let declared = Declared {
                path: "app::orders::Filters",
                file: "src/orders/mod.rs",
                line: 3,
            };
            types.input(declared, None, &[], |types| {
                let (ty, absent) = Probe::<Option<Vec<u32>>>::new().input(types);
                vec![InputField {
                    name: "ids",
                    ty,
                    absent,
                    default: None,
                    rules: &[Rule::Min {
                        value: 1.0,
                        shown: "1",
                    }],
                    inherited: &[],
                    one_of: &[],
                    secret: false,
                    file: None,
                }]
            })
        }
    }

    struct View;

    impl Output for View {
        fn write_json(&self, _: &mut String) {}
    }

    impl DescribeOutput for View {
        fn describe(types: &mut Types) -> Type {
            let declared = Declared {
                path: "app::orders::View",
                file: "src/orders/mod.rs",
                line: 9,
            };
            types.output(declared, None, |types| {
                vec![OutputField {
                    name: "next",
                    ty: Probe::<Option<Page<View>>>::new().output(types),
                }]
            })
        }
    }

    fn invoke(_: Request) -> ResponseFuture {
        unreachable!("never called")
    }

    static CANCELLED: ErrorCode = ErrorCode::app("ORD0001", "", "Cancelled", "", "");

    static ERRORS: [AppErrors; 2] = [
        AppErrors {
            name: "OrderError",
            module: "app::shops::api",
            variants: &[],
        },
        AppErrors {
            name: "OrderError",
            module: "app::orders::api",
            variants: &[AppErrorVariant {
                name: "Cancelled",
                status: 409,
                code: &CANCELLED,
            }],
        },
    ];

    #[test]
    fn whole_bounds_stay_integers_up_to_two_to_the_53() {
        const BOUNDS: &[Rule] = &[
            Rule::Min {
                value: -5_000_000_000.0,
                shown: "-5000000000",
            },
            Rule::Max {
                value: 9_007_199_254_740_992.0,
                shown: "9007199254740992",
            },
        ];
        let mut out = String::new();
        crate::json::write_value(&mut out, &rules(BOUNDS));
        assert_eq!(out, r#"{"min":-5000000000,"max":9007199254740992}"#);
    }

    #[test]
    fn a_route_is_described_by_its_types() {
        let route = Route {
            method: Method::Get,
            path: "/shops/{shop_id}/orders/{id}",
            module: "app::orders",
            function: "get",
            file: "src/orders/mod.rs",
            line: 12,
            invoke,
            states: &[],
            files: &[],
            page: None,
            channel: false,
            answers: || crate::handler::Answers::Item,
        };
        let description = RouteDescription {
            module: "app::orders",
            function: "get",
            describe: |route| {
                Probe::<Path<(u32, String)>>::new().param(route);
                Probe::<Query<Filters>>::new().param(route);
                (&Probe::<std::fs::File>::new()).param(route);
                Probe::<Result<Vec<View>, Error>>::new().response(route);
            },
            raised: &[
                Raised {
                    path: "OrderError::Cancelled",
                    line: 14,
                },
                Raised {
                    path: "OrderStatus::Pending",
                    line: 15,
                },
            ],
        };
        let mut types = Types::default();
        let described = route_in(&[description], &[], &ERRORS, &route, &mut types).unwrap();
        let params: Vec<(Place, &str, Option<String>)> = described
            .params
            .iter()
            .map(|p| (p.place, p.name.as_str(), p.ty.as_ref().map(Type::rust)))
            .collect();
        assert_eq!(
            params,
            [
                (Place::Path, "shop_id", Some("u32".into())),
                (Place::Path, "id", Some("String".into())),
                (Place::Query, "", Some("Filters".into())),
            ]
        );
        assert_eq!(
            described.answers[0].ty.as_ref().map(Type::rust).as_deref(),
            Some("Vec<View>")
        );
        let errors: Vec<(u16, &str, &str)> = described
            .errors
            .iter()
            .map(|e| (e.status, e.code.code(), e.by.as_str()))
            .collect();
        assert_eq!(
            errors,
            [
                (404, "HTTP0010", "Path<(u32, String)>"),
                (409, "ORD0001", "src/orders/mod.rs:14"),
                (422, "VAL0001", "Query<Filters>"),
            ]
        );

        // Each type once, a type that holds itself included.
        let mut out = String::new();
        crate::json::write_value(&mut out, &types.to_value());
        assert_eq!(
            out,
            r#"[{"path":"app::orders::Filters","name":"Filters","location":"src/orders/mod.rs:3","input":{"model":null,"fields":[{"name":"ids","type":{"kind":"optional","of":{"kind":"list","of":{"kind":"integer","bits":32,"signed":false}}},"absent":"null","rules":{"min":1}}]}},{"path":"app::orders::View","name":"View","location":"src/orders/mod.rs:9","output":{"from":null,"fields":[{"name":"next","type":{"kind":"optional","of":{"kind":"page","of":{"kind":"named","path":"app::orders::View"},"numbered":false}}}]}}]"#
        );
    }
}
