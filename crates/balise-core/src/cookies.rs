//! Cookies: read from a request, and set on its response once it succeeds, so that a session
//! started in a transaction that rolled back is never given to the client. No public API for
//! now: the `auth` module's sessions and devices are the only cookies.

use std::cell::RefCell;
use std::future::Future;

use crate::handler::Response;

/// The cookies of a request: those it came with, and those it sets.
struct Jar {
    /// Its `Cookie` headers, as they came.
    received: Vec<(String, String)>,
    set: RefCell<Vec<String>>,
}

tokio::task_local! {
    static JAR: Jar;
}

/// Runs a request's `future`, which [`received`] reads the cookies of `headers` in, then
/// adds the cookies it set to its response, when the response is not an error.
pub async fn scoped(
    headers: Vec<(String, String)>,
    future: impl Future<Output = Response>,
) -> Response {
    let jar = Jar {
        received: headers
            .into_iter()
            .filter(|(header, _)| header == "cookie")
            .collect(),
        set: RefCell::new(Vec::new()),
    };
    let (mut response, set) = JAR
        .scope(jar, async {
            let response = future.await;
            let set = JAR.with(|jar| std::mem::take(&mut *jar.set.borrow_mut()));
            (response, set)
        })
        .await;
    if response.status < 400 {
        let cookies = set.into_iter().map(|cookie| ("set-cookie", cookie));
        response.headers.extend(cookies);
    }
    response
}

/// Sets a cookie, as `Set-Cookie` writes it, on the response of the request running;
/// outside a request, nothing.
pub fn set(cookie: String) {
    let _ = JAR.try_with(|jar| jar.set.borrow_mut().push(cookie));
}

/// The value of the cookie `name` the request running came with; outside a request, none.
pub fn received(name: &str) -> Option<String> {
    JAR.try_with(|jar| read(&jar.received, name).map(str::to_string))
        .ok()
        .flatten()
}

/// The value of the cookie `name`, in the `Cookie` headers of a request.
pub fn read<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .filter(|(header, _)| header == "cookie")
        .flat_map(|(_, value)| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cookie_is_read_among_others() {
        let headers = vec![
            ("accept".to_string(), "*/*".to_string()),
            (
                "cookie".to_string(),
                "theme=dark; session=abc=; x=1".to_string(),
            ),
        ];
        assert_eq!(read(&headers, "session"), Some("abc="));
        assert_eq!(read(&headers, "theme"), Some("dark"));
        assert_eq!(read(&headers, "none"), None);
    }
}
