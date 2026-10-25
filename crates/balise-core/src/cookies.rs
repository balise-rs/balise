//! Cookies: read from a request, and set on its response once it succeeds, so that a session
//! started in a transaction that rolled back is never given to the client. No public API for
//! now: the `auth` module's sessions set the only cookie.

use std::cell::RefCell;
use std::future::Future;

use crate::handler::Response;

tokio::task_local! {
    static SET: RefCell<Vec<String>>;
}

/// Runs a request's `future`, then adds the cookies it set to its response, when the
/// response is not an error.
pub async fn scoped(future: impl Future<Output = Response>) -> Response {
    let (mut response, set) = SET
        .scope(RefCell::new(Vec::new()), async {
            let response = future.await;
            let set = SET.with(|set| std::mem::take(&mut *set.borrow_mut()));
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
    let _ = SET.try_with(|set| set.borrow_mut().push(cookie));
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
