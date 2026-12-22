//! What a handler receives and returns, independent of the HTTP library underneath.
//!
//! The route macro turns each handler into a [`HandlerFn`]: it extracts every parameter with
//! [`FromRequest`], calls the handler, and turns its result into a [`Response`] with
//! [`IntoResponse`]. Extractors and response types implement these traits.

use std::future::Future;
use std::pin::Pin;

use crate::body::RequestBody;
use crate::error::Error;
use crate::limits::Limits;

/// The parts of a request that handlers can read.
#[derive(Debug, Default)]
pub struct Request {
    pub method: Method,
    /// The path without the API base: `/orders/ord_01JB…`.
    pub path: String,
    /// Path parameters not read yet, in the order they appear in the route: `("id", "ord_01JB…")`.
    pub params: Vec<(String, String)>,
    /// The query string, without `?`.
    pub query: String,
    /// Header names in lowercase.
    pub headers: Vec<(String, String)>,
    /// Not read yet: `Body<T>` reads it, after every other parameter.
    pub body: RequestBody,
    /// The route's limits.
    pub limits: Limits,
    pub request_id: String,
    /// Whether error responses show location, fix and cause (dev only).
    pub error_details: bool,
    /// What a parameter read once keeps for the others of the request: the session's user,
    /// read by a guard and by the handler.
    pub cache: Cache,
}

/// Values kept for the rest of a request, one per type.
#[derive(Default)]
pub struct Cache(Vec<Box<dyn std::any::Any + Send>>);

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Cache({} values)", self.0.len())
    }
}

impl Cache {
    /// The value of this type kept, if any.
    pub fn get<T: Clone + Send + 'static>(&self) -> Option<T> {
        self.0
            .iter()
            .find_map(|value| value.downcast_ref::<T>())
            .cloned()
    }

    /// Keeps `value`, in place of the one of its type kept before.
    pub fn insert<T: Send + 'static>(&mut self, value: T) {
        self.0.retain(|kept| !kept.is::<T>());
        self.0.push(Box::new(value));
    }
}

impl Request {
    /// The first value of a header, by its lowercase name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// A response, before it is written to the connection.
#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
    /// The error this response answers, for the logs; never sent.
    pub error: Option<Error>,
    /// A file sent from the disk after the headers, in place of `body`.
    pub file: Option<crate::file::StoredFile>,
    /// What feeds the channel this response allows a subscription to.
    #[doc(hidden)]
    pub source: Option<Source>,
}

/// The work that feeds a channel, not started yet: `Channel::fed_by`.
#[doc(hidden)]
pub struct Source {
    pub work: crate::task::TaskFuture,
    /// Where `fed_by` was called, for the logs.
    pub at: &'static std::panic::Location<'static>,
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Source({}:{})", self.at.file(), self.at.line())
    }
}

impl Response {
    /// A JSON response with this status.
    pub fn json(status: u16, body: String) -> Response {
        Response {
            status,
            headers: vec![("content-type", "application/json".to_string())],
            body: body.into_bytes(),
            error: None,
            file: None,
            source: None,
        }
    }
}

/// The HTTP methods a request or route uses. Routes declare `GET`, `POST`, `PUT`, `PATCH`, or
/// `DELETE`; every non-channel `GET` route also answers `HEAD`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum Method {
    #[default]
    Get,
    Head,
    Post,
    Put,
    Patch,
    Delete,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Head => "HEAD",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        }
    }

    /// The method named `name`, if Balise routes it.
    pub fn parse(name: &str) -> Option<Method> {
        match name {
            "GET" => Some(Method::Get),
            "HEAD" => Some(Method::Head),
            "POST" => Some(Method::Post),
            "PUT" => Some(Method::Put),
            "PATCH" => Some(Method::Patch),
            "DELETE" => Some(Method::Delete),
            _ => None,
        }
    }
}

/// A boxed future that returns a response.
pub type ResponseFuture = Pin<Box<dyn Future<Output = Response> + Send>>;

/// What a guard's result does to the request: nothing, or the response that refuses it.
#[doc(hidden)]
pub fn guarded(result: Result<(), Error>, request: &Request) -> Option<Response> {
    result.err().map(|error| error.respond(request))
}

/// A handler once its parameters and result are erased: what the router stores.
pub type HandlerFn = fn(Request) -> ResponseFuture;

/// A handler parameter that Balise builds from the request.
#[diagnostic::on_unimplemented(
    message = "CMP0006: `{Self}` cannot be a handler parameter",
    label = "Balise cannot provide this parameter",
    note = "fix: Use `Path<T>`, `Query<T>`, `Body<T>`, `RequestId`, `Headers`, or a service such as `Db` or `CurrentUser`.",
    note = "more: balise explain CMP0006"
)]
pub trait FromRequest: Sized {
    /// The value, or the error to answer instead (a `422`, a `401`…).
    fn from_request(request: &mut Request) -> impl Future<Output = Result<Self, Error>> + Send;
}

/// Extracts one parameter. The route macro calls it once per parameter, so that a type
/// Balise cannot provide is reported once, on the parameter itself.
pub async fn extract<T: FromRequest>(request: &mut Request) -> Result<T, Response> {
    match T::from_request(request).await {
        Ok(value) => Ok(value),
        Err(error) => Err(error.respond(request)),
    }
}

/// Turns a handler's result into a response, reported on the return type when it cannot.
pub fn respond<T: IntoResponse>(value: T, request: &Request) -> Response {
    let _guard = crate::watch::enter(crate::watch::Call::Response, None);
    value.into_response(request)
}

/// A handler's result, turned into a response.
#[diagnostic::on_unimplemented(
    message = "CMP0007: `{Self}` cannot be returned from a handler",
    label = "not a response type",
    note = "fix: Return a struct that derives `Output`, a `Vec` of them, `Created<T>`, `NoContent`, `Redirect` or a `StoredFile`, or a `Result` of one of these.",
    note = "more: balise explain CMP0007"
)]
pub trait IntoResponse {
    /// What it answers, which sets the default budgets of its route.
    const ANSWERS: Answers = Answers::Item;

    /// The request gives errors their request ID and how much detail they show.
    fn into_response(self, request: &Request) -> Response;
}

/// What a route answers: one item, a list, no body, or a stored file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answers {
    Item,
    List,
    Nothing,
    /// A `StoredFile`: its size was limited when it was uploaded.
    File,
}

/// What `T` answers, read by the route macro without requiring `T: IntoResponse`: a type that
/// is no response is reported once, where the handler returns it, and answers an item here.
#[doc(hidden)]
pub struct AnswersOf<T>(std::marker::PhantomData<T>);

impl<T> AnswersOf<T> {
    pub const fn new() -> AnswersOf<T> {
        AnswersOf(std::marker::PhantomData)
    }
}

impl<T> Default for AnswersOf<T> {
    fn default() -> AnswersOf<T> {
        AnswersOf::new()
    }
}

#[doc(hidden)]
pub trait KnownAnswers {
    fn answers(&self) -> Answers;
}

impl<T: IntoResponse> KnownAnswers for AnswersOf<T> {
    fn answers(&self) -> Answers {
        T::ANSWERS
    }
}

#[doc(hidden)]
pub trait UnknownAnswers {
    fn answers(&self) -> Answers {
        Answers::Item
    }
}

impl<T> UnknownAnswers for &AnswersOf<T> {}
