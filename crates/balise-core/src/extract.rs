//! Extractors: what a handler declares as parameters.
//!
//! `Path`, `Query` and `Body` give the value itself: the route macro unwraps them, so that in
//! the handler's body `id: Path<OrderId>` is an `OrderId`. `RequestId` is a service and stays
//! as it is.

use std::fmt;
use std::future::Future;

use crate::error::Error;
use crate::error_codes::{
    ErrorCode, HTTP0010, VAL0001, VAL0002, VAL0003, VAL0004, VAL0005, VAL0006, VAL0007, VAL0009,
};
use crate::handler::{FromRequest, Request};
use crate::input::{Fields, Input, InputLink};
use crate::json;

/// A field that did not pass, with the code of its cause: `quantity`, `VAL0006`,
/// `must be at most 100`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldError {
    pub field: String,
    pub code: &'static ErrorCode,
    pub message: String,
}

impl FieldError {
    /// A required field is absent or `null` (`VAL0004`).
    pub fn missing(field: &str) -> FieldError {
        FieldError::new(field, VAL0004, &[])
    }

    /// A value cannot be read as the declared type (`VAL0005`): `expected` and `found` read
    /// like `a whole number` and `text`.
    pub fn wrong_type(field: &str, expected: &str, found: &str) -> FieldError {
        FieldError::new(field, VAL0005, &[("expected", expected), ("found", found)])
    }

    /// A geometry that is not a valid place or area (`VAL0009`): `reason` reads like
    /// `latitude 91 is not between -90 and 90`.
    pub fn invalid(field: &str, reason: &str) -> FieldError {
        FieldError::new(field, VAL0009, &[("reason", reason)])
    }

    /// A value breaks a declared rule (`VAL0006`): `rule` reads like `must be at most 100`.
    pub fn rule(field: &str, rule: &str) -> FieldError {
        FieldError::new(field, VAL0006, &[("rule", rule)])
    }

    /// A field the `Input` does not declare (`VAL0007`), with the closest declared name.
    pub fn unknown(field: &str, closest: Option<&str>) -> FieldError {
        let suggestion = closest
            .map(|name| format!("; did you mean `{name}`?"))
            .unwrap_or_default();
        FieldError::new(field, VAL0007, &[("suggestion", &suggestion)])
    }

    /// A field refused by the database, with the code of the error and its arguments: a
    /// unique key taken (`DB0027`).
    pub fn coded(field: &str, code: &'static ErrorCode, args: &[(&str, &str)]) -> FieldError {
        FieldError::new(field, code, args)
    }

    fn new(field: &str, code: &'static ErrorCode, args: &[(&str, &str)]) -> FieldError {
        FieldError {
            field: field.to_string(),
            code,
            message: code.format_message(args),
        }
    }
}

/// Every field that did not pass, so that all of them can be fixed at once.
pub type FieldErrors = Vec<FieldError>;

/// Path parameters: `Path<OrderId>` for one, `Path<(ShopId, OrderId)>` for several, in order.
#[doc(alias("params", "url"))]
pub struct Path<T>(T);

/// The query string, read into an `Input`.
#[doc(alias("querystring", "filters"))]
pub struct Query<T>(T);

/// The body, read into an `Input`: JSON, or `multipart/form-data` when it has `File` fields.
/// It is read after every other parameter, so a request they reject is never read.
#[doc(alias("json", "payload"))]
pub struct Body<T>(T);

macro_rules! unwrap_value {
    ($($wrapper:ident),*) => {$(
        impl<T> $wrapper<T> {
            /// The value itself. Called by the code the route macro generates.
            #[doc(hidden)]
            pub fn __into_value(self) -> T {
                self.0
            }
        }
    )*};
}

unwrap_value!(Path, Query, Body);

/// A value read from one path segment, and written back into one: what a channel's
/// publisher puts in its path.
pub trait FromParam: Sized {
    /// What the value must look like, as error messages say it: `a whole number`.
    const EXPECTED: &'static str;
    fn from_param(text: &str) -> Option<Self>;
    /// The segment [`from_param`](Self::from_param) reads back as this value.
    fn to_param(&self) -> String;
}

impl FromParam for String {
    const EXPECTED: &'static str = "text";
    fn from_param(text: &str) -> Option<Self> {
        Some(text.to_string())
    }
    fn to_param(&self) -> String {
        self.clone()
    }
}

impl FromParam for bool {
    const EXPECTED: &'static str = "boolean (`true` or `false`)";
    fn from_param(text: &str) -> Option<Self> {
        text.parse().ok()
    }
    fn to_param(&self) -> String {
        self.to_string()
    }
}

macro_rules! integer_param {
    ($($t:ty),*) => {$(
        impl FromParam for $t {
            const EXPECTED: &'static str = "whole number";
            fn from_param(text: &str) -> Option<Self> {
                text.parse().ok()
            }
            fn to_param(&self) -> String {
                self.to_string()
            }
        }
    )*};
}

integer_param!(i16, i32, i64, isize, u8, u16, u32, u64, usize);

/// What a `Path` reads: one parameter, or a tuple of them; and their segments, written back.
pub trait PathValue: Sized {
    fn from_params(request: &mut Request) -> Result<Self, Error>;
    fn to_params(&self) -> Vec<String>;
}

impl<T: FromParam> PathValue for T {
    fn from_params(request: &mut Request) -> Result<Self, Error> {
        next_param(request)
    }
    fn to_params(&self) -> Vec<String> {
        vec![self.to_param()]
    }
}

macro_rules! tuple_path {
    ($($name:ident),*) => {
        impl<$($name: FromParam),*> PathValue for ($($name,)*) {
            fn from_params(request: &mut Request) -> Result<Self, Error> {
                Ok(($(next_param::<$name>(request)?,)*))
            }
            #[allow(non_snake_case)]
            fn to_params(&self) -> Vec<String> {
                let ($($name,)*) = self;
                vec![$($name.to_param()),*]
            }
        }
    };
}

tuple_path!(A, B);
tuple_path!(A, B, C);
tuple_path!(A, B, C, D);

fn next_param<T: FromParam>(request: &mut Request) -> Result<T, Error> {
    // The route macro checks that there is one `Path` value per parameter.
    let (name, value) = if request.params.is_empty() {
        (String::new(), String::new())
    } else {
        request.params.remove(0)
    };
    T::from_param(&value).ok_or_else(|| {
        Error::coded(
            404,
            HTTP0010,
            &[
                ("name", &name),
                ("expected", T::EXPECTED),
                ("value", &value),
            ],
        )
    })
}

impl<T: PathValue + Send> FromRequest for Path<T> {
    fn from_request(request: &mut Request) -> impl Future<Output = Result<Self, Error>> + Send {
        let value = T::from_params(request).map(Path);
        async move { value }
    }
}

impl<T: Input + Send> FromRequest for Query<T> {
    fn from_request(request: &mut Request) -> impl Future<Output = Result<Self, Error>> + Send {
        let mut pairs = query_pairs(&request.query);
        // On a paginated route, the page keys belong to `PageParams`.
        if request.limits.page.is_some() {
            pairs.retain(|(key, _)| !crate::page::KEYS.contains(&key.as_str()));
        }
        request.cache.insert(Links(T::links));
        let value = T::from_fields(Fields::from_query(pairs))
            .map(Query)
            .map_err(validation_failed);
        async move { value }
    }
}

impl<T: Input + Send> FromRequest for Body<T> {
    async fn from_request(request: &mut Request) -> Result<Self, Error> {
        read_body(request).await.map(Body)
    }
}

/// The links of the request's input, kept for the response: a database error on a nested
/// input is named from the field that holds it.
#[derive(Clone, Copy)]
pub(crate) struct Links(fn(&str, &mut Vec<InputLink>));

impl Links {
    pub(crate) fn of(request: &Request) -> Option<Vec<InputLink>> {
        let Links(links) = request.cache.get::<Links>()?;
        let mut out = Vec::new();
        links("", &mut out);
        Some(out)
    }
}

const JSON: &str = "application/json";

/// Reads the body as JSON, or as multipart when the `Input` has files.
async fn read_body<T: Input>(request: &mut Request) -> Result<T, Error> {
    request.cache.insert(Links(T::links));
    let content_type = request.header("content-type").map(str::to_string);
    let essence = content_type
        .as_deref()
        .map(|value| value.split(';').next().unwrap_or_default().trim());
    let unsupported = |expected: &str| {
        let found = essence.unwrap_or_default();
        let expected = format!("`{expected}`");
        Error::coded(
            415,
            VAL0003,
            &[("content_type", found), ("expected", &expected)],
        )
    };
    #[cfg(feature = "runtime")]
    if !T::FILES.is_empty() {
        const MULTIPART: &str = "multipart/form-data";
        let content_type = match essence {
            Some(essence) if essence.eq_ignore_ascii_case(MULTIPART) => content_type.as_deref(),
            _ => return Err(unsupported(MULTIPART)),
        };
        let text_size = request.limits.text_size;
        let fields = crate::multipart::read(
            &mut request.body,
            content_type.unwrap_or_default(),
            T::FILES,
            text_size,
        )
        .await?;
        return T::from_fields(fields).map_err(validation_failed);
    }
    if let Some(essence) = essence
        && !essence.eq_ignore_ascii_case(JSON)
    {
        return Err(unsupported(JSON));
    }
    let bytes = request.body.bytes().await?;
    let value =
        json::parse(&bytes).map_err(|cause| Error::coded(400, VAL0002, &[("cause", &cause)]))?;
    let fields = Fields::from_json(value).map_err(|kind| {
        let cause = format!("expected an object, found {kind}");
        Error::coded(400, VAL0002, &[("cause", &cause)])
    })?;
    T::from_fields(fields).map_err(validation_failed)
}

pub(crate) fn validation_failed(fields: FieldErrors) -> Error {
    let names: Vec<&str> = fields.iter().map(|f| f.field.as_str()).collect();
    Error::coded(422, VAL0001, &[("names", &names.join(", "))]).with_fields(fields)
}

/// `a=1&b=x%20y` gives `("a", "1")` and `("b", "x y")`; `+` is a space.
pub(crate) fn query_pairs(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let decode = |text: &str| crate::text::percent_decode(&text.replace('+', " "));
            (decode(key), decode(value))
        })
        .collect()
}

/// The request's identifier, as it appears in logs: `req_7f3a2c`.
#[doc(alias("correlation", "traceid"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestId(String);

impl RequestId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromRequest for RequestId {
    fn from_request(request: &mut Request) -> impl Future<Output = Result<Self, Error>> + Send {
        let id = RequestId(request.request_id.clone());
        async move { Ok(id) }
    }
}

/// The headers of the request, read by a guard or a handler: `headers.get("x-job")`, and
/// `headers.bearer()` for the token of `Authorization`. The values are never logged: `Debug`
/// shows the names only.
///
/// ```ignore
/// #[balise::guard]
/// async fn cron_only(headers: Headers, secret: State<CronSecret>) -> Result<()> {
///     match headers.bearer_is(&secret.0) {
///         true => Ok(()),
///         false => Err(CronError::Unauthorized.into()),
///     }
/// }
/// ```
#[doc(alias(
    "header",
    "request_header",
    "authorization",
    "cron",
    "webhook",
    "secret"
))]
#[derive(Clone, PartialEq, Eq)]
pub struct Headers(Vec<(String, String)>);

impl Headers {
    /// The first value of a header, whatever the case of `name`: `headers.get("X-Job")`.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// The token of `Authorization: Bearer <token>`: `None` when the header is absent, uses
    /// another scheme, or has an empty token.
    pub fn bearer(&self) -> Option<&str> {
        let value = self.get("authorization")?;
        let (scheme, token) = value.split_once(' ')?;
        let token = token.trim();
        (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
    }

    /// Whether the bearer token is `secret`, compared in constant time, so that the time
    /// taken does not tell how much of a guess is right. A missing token is `false`, and so is
    /// an empty `secret`.
    pub fn bearer_is(&self, secret: &str) -> bool {
        match self.bearer() {
            Some(token) => {
                !secret.is_empty() && constant_time_eq(token.as_bytes(), secret.as_bytes())
            }
            None => false,
        }
    }
}

/// Compares two byte strings without stopping at the first difference. The lengths are folded
/// into the result and the longer string is walked in full, so a wrong length takes as long
/// as a wrong byte.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= usize::from(x ^ y);
    }
    std::hint::black_box(diff) == 0
}

impl fmt::Debug for Headers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut names = f.debug_list();
        for (name, _) in &self.0 {
            names.entry(&format_args!("{name}"));
        }
        names.finish()
    }
}

impl FromRequest for Headers {
    fn from_request(request: &mut Request) -> impl Future<Output = Result<Self, Error>> + Send {
        let headers = Headers(request.headers.clone());
        async move { Ok(headers) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> Headers {
        Headers(
            pairs
                .iter()
                .map(|(n, v)| (n.to_string(), v.to_string()))
                .collect(),
        )
    }

    #[test]
    fn a_header_is_read_whatever_the_case_of_its_name() {
        let h = headers(&[("x-api-key", "k1"), ("x-api-key", "k2")]);
        assert_eq!(h.get("X-Api-Key"), Some("k1"));
        assert_eq!(h.get("x-other"), None);
    }

    #[test]
    fn the_bearer_token_is_read_from_authorization() {
        let bearer = |value: &str| {
            headers(&[("authorization", value)])
                .bearer()
                .map(String::from)
        };
        assert_eq!(bearer("Bearer abc").as_deref(), Some("abc"));
        assert_eq!(bearer("bearer abc").as_deref(), Some("abc"));
        assert_eq!(bearer("Basic abc"), None);
        assert_eq!(bearer("Bearer "), None);
        assert_eq!(bearer("Bearer"), None);
        assert_eq!(headers(&[]).bearer(), None);
    }

    #[test]
    fn bearer_is_compares_the_whole_token() {
        let h = headers(&[("authorization", "Bearer s3cret")]);
        assert!(h.bearer_is("s3cret"));
        assert!(!h.bearer_is("s3cre"));
        assert!(!h.bearer_is("s3cret!"));
        assert!(!h.bearer_is("S3cret"));
        assert!(!h.bearer_is(""));
        assert!(!headers(&[]).bearer_is("s3cret"));
        assert!(!headers(&[("authorization", "Basic s3cret")]).bearer_is("s3cret"));
    }

    #[test]
    fn debug_shows_the_names_and_never_the_values() {
        let h = headers(&[("authorization", "Bearer s3cret"), ("x-api-key", "k")]);
        let shown = format!("{h:?}");
        assert!(shown.contains("authorization") && shown.contains("x-api-key"));
        assert!(!shown.contains("s3cret"));
    }

    fn request(params: &[(&str, &str)]) -> Request {
        Request {
            params: params
                .iter()
                .map(|(n, v)| (n.to_string(), v.to_string()))
                .collect(),
            request_id: "req_000001".into(),
            ..Request::default()
        }
    }

    #[test]
    fn path_values_are_read_in_order_and_parsed() {
        let mut req = request(&[("shop_id", "7"), ("id", "ord_1")]);
        let (shop, order) = <(u32, String)>::from_params(&mut req).unwrap();
        assert_eq!((shop, order.as_str()), (7, "ord_1"));
    }

    #[test]
    fn an_invalid_path_value_is_a_404_naming_it() {
        let mut req = request(&[("id", "abc")]);
        let response = u32::from_params(&mut req)
            .unwrap_err()
            .render("req_000001", false);
        assert_eq!(response.status, 404);
        assert_eq!(
            String::from_utf8(response.body).unwrap(),
            r#"{"error":{"code":"HTTP0010","message":"`id` in the path is not a valid whole number: `abc`","request_id":"req_000001"}}"#
        );
    }

    #[test]
    fn query_strings_are_decoded() {
        assert_eq!(
            query_pairs("status=pending&note=a+b%21&flag"),
            [
                ("status".into(), "pending".into()),
                ("note".into(), "a b!".into()),
                ("flag".into(), String::new())
            ]
        );
    }
}
