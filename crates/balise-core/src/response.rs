//! What a handler can return, besides an `Output`: the status comes from the type.

use crate::error::Error;
use crate::file::StoredFile;
use crate::handler::{Answers, IntoResponse, Request, Response};
use crate::output::{Output, OutputValue};

/// `201 Created`, with the created resource: `Ok(Created(order.into()))`, or with the list of
/// them when the request creates several: `Ok(Created(photos))`, a `Vec` of views.
#[doc(alias("201", "status"))]
pub struct Created<T>(pub T);

/// `204 No Content`: the request succeeded and there is nothing to send back.
#[doc(alias("204", "empty"))]
pub struct NoContent;

/// `303 See Other`: the client goes to another page.
#[doc(alias("303", "location"))]
pub struct Redirect {
    location: String,
}

impl Redirect {
    /// Sends the client to `location`, such as `/orders`.
    pub fn to(location: impl Into<String>) -> Redirect {
        Redirect {
            location: location.into(),
        }
    }
}

fn json<T: OutputValue + ?Sized>(status: u16, value: &T) -> Response {
    let mut body = String::new();
    value.write_json(&mut body);
    Response::json(status, body)
}

impl<T: Output> IntoResponse for Created<T> {
    fn into_response(self, _: &Request) -> Response {
        json(201, &self.0)
    }
}

impl<T: Output> IntoResponse for Created<Vec<T>> {
    const ANSWERS: Answers = Answers::List;

    fn into_response(self, _: &Request) -> Response {
        json(201, &self.0)
    }
}

impl IntoResponse for NoContent {
    const ANSWERS: Answers = Answers::Nothing;

    fn into_response(self, _: &Request) -> Response {
        Response {
            status: 204,
            headers: Vec::new(),
            body: Vec::new(),
            error: None,
            file: None,
            source: None,
        }
    }
}

impl IntoResponse for Redirect {
    const ANSWERS: Answers = Answers::Nothing;

    fn into_response(self, _: &Request) -> Response {
        Response {
            status: 303,
            headers: vec![("location", self.location)],
            body: Vec::new(),
            error: None,
            file: None,
            source: None,
        }
    }
}

/// The file, sent from the disk with the type it was stored as. Its `ETag` is its name, which
/// no other file is given: a client that has it is answered `304`. `private, no-cache`: the
/// URL of a route can send another file tomorrow, and the file is the user's.
impl IntoResponse for StoredFile {
    const ANSWERS: Answers = Answers::File;

    fn into_response(self, request: &Request) -> Response {
        let etag = self.etag();
        let mut headers = vec![
            ("etag", etag.clone()),
            ("cache-control", "private, no-cache".to_string()),
        ];
        let fresh = request.header("if-none-match").is_some_and(|tags| {
            tags.split(',')
                .map(|tag| tag.trim().trim_start_matches("W/"))
                .any(|tag| tag == etag || tag == "*")
        });
        if fresh {
            return Response {
                status: 304,
                headers,
                body: Vec::new(),
                error: None,
                file: None,
                source: None,
            };
        }
        headers.push(("content-type", self.content_type().to_string()));
        headers.push(("x-content-type-options", "nosniff".to_string()));
        Response {
            status: 200,
            headers,
            body: Vec::new(),
            error: None,
            file: Some(self),
            source: None,
        }
    }
}

impl<T: Output> IntoResponse for Vec<T> {
    const ANSWERS: Answers = Answers::List;

    fn into_response(self, _: &Request) -> Response {
        json(200, &self)
    }
}

impl<T: IntoResponse> IntoResponse for Result<T, Error> {
    const ANSWERS: Answers = T::ANSWERS;

    fn into_response(self, request: &Request) -> Response {
        match self {
            Ok(value) => value.into_response(request),
            Err(error) => error.respond(request),
        }
    }
}
