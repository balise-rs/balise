//! `Error`: every error a request can end with, and the single error body.
//!
//! An error carries its status, code, message, fix, where it was raised in application code,
//! and its cause. How much of it reaches the client depends on the environment: everything in
//! dev; in prod, a `4xx` keeps its code and message, and a `5xx` becomes a generic `HTTP0500`.

use std::fmt;
use std::panic::Location;

use crate::error_codes::{EXT0001, ErrorCode, HTTP0500};
use crate::event::{Event, Level};
use crate::extract::FieldError;
use crate::handler::{Request, Response};
use crate::json::{self, Value};

/// What a handler returns when it can fail: `Result<OrderView>`.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// An error with a status and a code: from Balise, from an application's `AppError`, or any
/// other error converted by `?`.
///
/// It does not implement `std::error::Error`, so that `?` converts every error into it. Boxed,
/// so that a `Result` stays as small as its value.
#[doc(alias("exception"))]
pub struct Error(Box<Details>);

struct Details {
    status: u16,
    code: &'static ErrorCode,
    message: String,
    fix: String,
    /// The arguments the message states, for an app that shows it in another language.
    params: Vec<(String, String)>,
    fields: Vec<FieldError>,
    /// The model whose row the fields are about, so that a nested input names them.
    model: Option<&'static str>,
    /// Where it was raised in application code: file and line.
    location: Option<(&'static str, u32)>,
    detail: Option<String>,
    cause: Option<String>,
    /// The application's frames, for a panic.
    backtrace: Vec<String>,
    /// Headers of the response: `Retry-After`.
    headers: Vec<(&'static str, String)>,
}

/// The arguments a code's message states: those whose placeholder is in its template. An
/// argument only the fix uses, or only the cause, does not travel.
fn message_params(code: &ErrorCode, args: &[(&str, &str)]) -> Vec<(String, String)> {
    let template = code.message();
    args.iter()
        .filter(|(name, _)| template.contains(&format!("{{{name}}}")))
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

impl Error {
    /// The HTTP status: `409`.
    pub fn status(&self) -> u16 {
        self.0.status
    }

    /// The code: `ORD0001`.
    pub fn code(&self) -> &'static str {
        self.0.code.code()
    }

    pub fn message(&self) -> &str {
        &self.0.message
    }

    /// An error for a registered code, its message and fix filled with `args`.
    #[doc(hidden)]
    pub fn coded(status: u16, code: &'static ErrorCode, args: &[(&str, &str)]) -> Error {
        Error(Box::new(Details {
            status,
            code,
            message: code.format_message(args),
            fix: code.format_fix(args),
            params: message_params(code, args),
            fields: Vec::new(),
            model: None,
            location: None,
            detail: None,
            cause: None,
            backtrace: Vec::new(),
            headers: Vec::new(),
        }))
    }

    /// An application error, built by the code `AppError` generates.
    #[doc(hidden)]
    #[track_caller]
    pub fn app(
        status: u16,
        code: &'static ErrorCode,
        message: String,
        fix: String,
        params: Vec<(String, String)>,
    ) -> Error {
        Error(Box::new(Details {
            status,
            code,
            message,
            fix,
            params,
            fields: Vec::new(),
            model: None,
            location: Some(caller()),
            detail: None,
            cause: None,
            backtrace: Vec::new(),
            headers: Vec::new(),
        }))
    }

    /// An error whose message carries no data of its own: the names it lists are in `fields`.
    pub(crate) fn without_params(mut self) -> Error {
        self.0.params.clear();
        self
    }

    #[doc(hidden)]
    pub fn with_fields(mut self, fields: Vec<FieldError>) -> Error {
        self.0.fields = fields;
        self
    }

    /// The model whose row the field errors are about: the response names a field from the
    /// input of the request that carries it (`listing.url`), when that input is linked to it.
    #[doc(hidden)]
    pub fn with_model(mut self, model: &'static str) -> Error {
        self.0.model = Some(model);
        self
    }

    /// Names each field from the field of the request's input that holds the model's input,
    /// using the wire name when a field is renamed: `url` of `Listing` is `listing.url` (or
    /// `listing.listingUrl` when renamed, `listingUrl` at the root) when `listing` is an input
    /// linked to `Listing` that declares `url`. Two inputs at the same depth, an input with
    /// no link and the items of a list leave the name as it is.
    fn nest_fields(&mut self, request: &Request) {
        let Some(model) = self.0.model else { return };
        let Some(links) = crate::extract::Links::of(request) else {
            return;
        };
        for error in &mut self.0.fields {
            let found = |link: &&crate::input::InputLink| {
                link.model == model && link.fields.iter().any(|&(field, _)| field == error.field)
            };
            let depth = |link: &crate::input::InputLink| match link.path.is_empty() {
                true => 0,
                false => link.path.matches('.').count() + 1,
            };
            let Some(first) = links.iter().filter(found).min_by_key(|l| depth(l)) else {
                continue;
            };
            let nearest: Vec<_> = links
                .iter()
                .filter(found)
                .filter(|l| depth(l) == depth(first))
                .collect();
            if let [only] = nearest[..]
                && let Some(&(_, wire)) =
                    only.fields.iter().find(|&&(field, _)| field == error.field)
            {
                error.field = crate::input::join_path(&only.path, wire);
            }
        }
    }

    /// Sets where the error was raised, for tests that need a fixed location.
    #[doc(hidden)]
    pub fn at(mut self, file: &'static str, line: u32) -> Error {
        self.0.location = Some((file, line));
        self
    }

    /// Adds a header to the response: `Retry-After` with a `429`.
    #[doc(hidden)]
    pub fn with_header(mut self, name: &'static str, value: String) -> Error {
        self.0.headers.push((name, value));
        self
    }

    #[doc(hidden)]
    pub fn with_cause(mut self, cause: impl ToString) -> Error {
        self.0.cause = Some(cause.to_string());
        self
    }

    /// The response to a request. The error travels with it, outside the body, so that the
    /// engine logs it with the request's summary.
    #[doc(hidden)]
    pub fn respond(mut self, request: &Request) -> Response {
        self.nest_fields(request);
        self.into_response(&request.request_id, request.error_details)
    }

    /// Like [`respond`](Self::respond), outside a handler: for the router's own errors.
    #[doc(hidden)]
    pub fn into_response(self, request_id: &str, details: bool) -> Response {
        let mut response = self.render(request_id, details);
        response.error = Some(self);
        response
    }

    /// What the logs may say beyond the response: `No Order with id … for usr_…: it belongs
    /// to another user`. The response keeps the message.
    #[doc(hidden)]
    pub fn with_detail(mut self, detail: impl Into<String>) -> Error {
        self.0.detail = Some(detail.into());
        self
    }

    /// The response: `{"error": {"code", "message", "params"?, "fields"?, "location"?, "fix"?, "cause"?,
    /// "request_id"}}`. `details` adds location, fix and cause, and keeps a `5xx` as it is;
    /// without it, a `5xx` keeps its status with a generic `HTTP0500` body.
    #[doc(hidden)]
    pub fn render(&self, request_id: &str, details: bool) -> Response {
        let hidden = self.0.status >= 500 && !details;
        let (code, message) = match hidden {
            true => (HTTP0500, HTTP0500.message()),
            false => (self.0.code, self.0.message.as_str()),
        };
        let mut body = String::from(r#"{"error":{"code":"#);
        json::write_string(&mut body, code.code());
        body.push_str(r#","message":"#);
        json::write_string(&mut body, message);
        if !self.0.params.is_empty() && !hidden {
            body.push_str(r#","params":{"#);
            for (i, (name, value)) in self.0.params.iter().enumerate() {
                if i > 0 {
                    body.push(',');
                }
                json::write_string(&mut body, name);
                body.push(':');
                json::write_string(&mut body, value);
            }
            body.push('}');
        }
        if !self.0.fields.is_empty() && !hidden {
            body.push_str(r#","fields":{"#);
            for (i, field) in self.0.fields.iter().enumerate() {
                if i > 0 {
                    body.push(',');
                }
                json::write_string(&mut body, &field.field);
                body.push_str(r#":{"code":"#);
                json::write_string(&mut body, field.code.code());
                body.push_str(r#","rule":"#);
                json::write_string(&mut body, field.rule);
                body.push_str(r#","params":"#);
                field.params.write_json(&mut body);
                body.push_str(r#","message":"#);
                json::write_string(&mut body, &field.message);
                body.push('}');
            }
            body.push('}');
        }
        if details {
            if let Some(location) = self.0.location {
                body.push_str(r#","location":"#);
                json::write_string(&mut body, &format!("{}:{}", location.0, location.1));
            }
            body.push_str(r#","fix":"#);
            json::write_string(&mut body, &self.0.fix);
            if let Some(cause) = &self.0.cause {
                body.push_str(r#","cause":"#);
                json::write_string(&mut body, cause);
            }
        }
        body.push_str(r#","request_id":"#);
        json::write_string(&mut body, request_id);
        body.push_str("}}");
        // The status stays: a `503` tells a load balancer to retry, and reveals nothing.
        let mut response = Response::json(self.0.status, body);
        response.headers.extend(self.0.headers.iter().cloned());
        response
    }

    /// The event logged for a `5xx`, before the request's summary.
    #[doc(hidden)]
    pub fn event(&self) -> Event {
        let mut event = Event {
            location: self.location_text(),
            fix: Some(self.0.fix.clone()),
            cause: self.0.cause.clone(),
            detail: self.0.detail.clone(),
            ..Event::new(Level::Error, &self.0.message).with_code(self.0.code)
        };
        if !self.0.backtrace.is_empty() {
            let backtrace = crate::panic::backtrace_value(&self.0.backtrace);
            event.fields.push(("backtrace".into(), backtrace));
        }
        event
    }

    /// A panic, as a `500` (`RUN0006`): `what` reads like `` `orders::get` ``. Its location
    /// is where the panic was raised.
    #[doc(hidden)]
    pub fn panicked(what: &str, report: crate::panic::PanicReport) -> Error {
        let mut error = Error::coded(
            500,
            crate::error_codes::RUN0006,
            &[("what", what), ("message", &report.message)],
        );
        error.0.location = report.location;
        error.0.backtrace = report.backtrace;
        error
    }

    /// Adds the error to its request's summary: its code always; for a `4xx`, which has no
    /// event of its own, also what happened, where, and the fix.
    #[doc(hidden)]
    pub fn summarize(&self, summary: &mut Event) {
        summary.code = Some(self.0.code);
        if self.0.status < 500 {
            summary.detail = Some(self.0.detail.clone().unwrap_or(self.0.message.clone()));
            summary.location = self.location_text();
            summary.fix = Some(self.0.fix.clone());
            if !self.0.fields.is_empty() {
                let fields = self
                    .0
                    .fields
                    .iter()
                    .map(|field| {
                        let entry = Value::Object(vec![
                            (
                                "code".to_string(),
                                Value::String(field.code.code().to_string()),
                            ),
                            ("rule".to_string(), Value::String(field.rule.to_string())),
                            ("params".to_string(), field.params.to_value()),
                            ("message".to_string(), Value::String(field.message.clone())),
                        ]);
                        (field.field.clone(), entry)
                    })
                    .collect();
                summary
                    .fields
                    .push(("fields".to_string(), Value::Object(fields)));
            }
        }
    }

    fn location_text(&self) -> Option<String> {
        self.0.location.map(|(file, line)| format!("{file}:{line}"))
    }
}

#[track_caller]
fn caller() -> (&'static str, u32) {
    let location = Location::caller();
    (location.file(), location.line())
}

/// Any other error becomes a `500` (`EXT0001`) that keeps it as its cause, raised where `?`
/// converted it.
impl<E: std::error::Error + Send + Sync + 'static> From<E> for Error {
    #[track_caller]
    fn from(error: E) -> Error {
        let cause = error.to_string();
        let mut error = Error::coded(500, EXT0001, &[("cause", &cause)]).with_cause(cause);
        error.0.location = Some(caller());
        error
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {}: {}",
            self.0.status,
            self.0.code.code(),
            self.0.message
        )?;
        if let Some(location) = self.0.location {
            write!(f, " (at {}:{})", location.0, location.1)?;
        }
        if let Some(cause) = &self.0.cause {
            write!(f, ", caused by: {cause}")?;
        }
        Ok(())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.0.code.code(), self.0.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error_codes::HTTP0003;

    fn body(response: Response) -> String {
        String::from_utf8(response.body).unwrap()
    }

    fn failing() -> Result<u32> {
        let n: u32 = "x".parse()?;
        Ok(n)
    }

    #[test]
    fn question_mark_keeps_the_cause_and_where_it_was_raised() {
        let error = failing().unwrap_err();
        assert_eq!((error.status(), error.code()), (500, "EXT0001"));
        let line = line!() - 8;
        assert_eq!(
            format!("{error:?}"),
            format!(
                "500 EXT0001: invalid digit found in string (at crates/balise-core/src/error.rs:{line}), \
                 caused by: invalid digit found in string"
            )
        );
    }

    #[test]
    fn a_5xx_is_generic_without_details() {
        let error = failing().unwrap_err();
        assert_eq!(
            body(error.render("req_1", false)),
            r#"{"error":{"code":"HTTP0500","message":"Internal error","request_id":"req_1"}}"#
        );
        assert!(body(error.render("req_1", true)).contains(r#""cause":"invalid digit"#));
    }

    #[test]
    fn a_4xx_keeps_its_code_and_message_and_adds_the_fix_in_dev() {
        let error = Error::coded(404, HTTP0003, &[("method", "GET"), ("path", "/api/x")]);
        assert_eq!(
            body(error.render("req_1", false)),
            r#"{"error":{"code":"HTTP0003","message":"No route for GET /api/x","params":{"method":"GET","path":"/api/x"},"request_id":"req_1"}}"#
        );
        assert!(body(error.render("req_1", true)).contains(r#","fix":"#));
    }

    #[test]
    fn only_the_arguments_the_message_states_travel_as_params() {
        // `FILE0001`'s message states `field` and `limit`; `extra` is in no template.
        let error = Error::coded(
            413,
            crate::error_codes::FILE0001,
            &[("field", "photo"), ("limit", "1 KB"), ("extra", "x")],
        );
        let text = body(error.render("req_1", false));
        assert!(
            text.contains(r#""params":{"field":"photo","limit":"1 KB"}"#),
            "{text}"
        );
        assert!(!text.contains("extra"));
    }

    #[test]
    fn a_field_error_carries_its_rule_and_params_escaped() {
        use crate::extract::{FieldError, Params};
        use crate::input::Broken;
        let broken = Broken::new(
            "one_of",
            Params::new()
                .texts("values", &["a\"b", "c"])
                .number("min", 8),
            "must be one of",
        );
        let error = Error::coded(422, crate::error_codes::VAL0001, &[("names", "x")])
            .without_params()
            .with_fields(vec![FieldError::rule("x", broken)]);
        assert_eq!(
            body(error.render("req_1", false)),
            r#"{"error":{"code":"VAL0001","message":"Invalid fields: x","fields":{"x":{"code":"VAL0006","rule":"one_of","params":{"values":["a\"b","c"],"min":8},"message":"must be one of"}},"request_id":"req_1"}}"#
        );
    }

    #[test]
    fn a_5xx_without_details_hides_its_params() {
        let error = Error::coded(
            503,
            crate::error_codes::HTTP0003,
            &[("method", "GET"), ("path", "/secret")],
        );
        let text = body(error.render("req_1", false));
        assert!(
            !text.contains("params") && !text.contains("secret"),
            "{text}"
        );
        assert!(body(error.render("req_1", true)).contains(r#""params":{"method""#));
    }
}
