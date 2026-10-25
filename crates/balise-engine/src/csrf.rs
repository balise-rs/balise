//! Cross-site requests refused (`SEC0001`): a request that may change something, sent by a
//! page of another site, as the browser says it. Nothing for the client to send: every
//! current browser writes `Sec-Fetch-Site`, and `Origin` before it; a request with neither
//! (`curl`, another server) carries no user's cookies by itself.

/// The origin of a request to refuse, as shown in its error; `None` to let it through.
pub(crate) fn refused(headers: &[(String, String)], trusted: &[String]) -> Option<String> {
    let header = |name: &str| {
        headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, value)| value.trim())
    };
    let origin = header("origin");
    let trusted = origin.is_some_and(|origin| {
        trusted
            .iter()
            .any(|t| t.eq_ignore_ascii_case(origin.trim_end_matches('/')))
    });
    let shown = || origin.unwrap_or("another origin").to_string();
    match header("sec-fetch-site") {
        // `none`: typed in the address bar, or a bookmark.
        Some("same-origin" | "none") => None,
        Some(_) if trusted => None,
        Some(_) => Some(shown()),
        None => match origin {
            None => None,
            Some(_) if trusted => None,
            Some(origin)
                if host_of(origin).is_some_and(|host| {
                    header("host").is_some_and(|h| h.eq_ignore_ascii_case(host))
                }) =>
            {
                None
            }
            Some(_) => Some(shown()),
        },
    }
}

/// `example.com:8080` for `https://example.com:8080`; nothing for `null`.
fn host_of(origin: &str) -> Option<&str> {
    let (_, host) = origin.split_once("://")?;
    Some(host.trim_end_matches('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn a_page_of_another_site_is_refused() {
        let trusted = vec!["https://app.example.com".to_string()];
        let refused = |pairs: &[(&str, &str)]| refused(&headers(pairs), &trusted);
        assert_eq!(refused(&[("sec-fetch-site", "same-origin")]), None);
        assert_eq!(refused(&[("sec-fetch-site", "none")]), None);
        assert_eq!(
            refused(&[
                ("sec-fetch-site", "cross-site"),
                ("origin", "https://evil.test")
            ]),
            Some("https://evil.test".into())
        );
        // A subdomain is another origin, unless trusted.
        assert!(
            refused(&[
                ("sec-fetch-site", "same-site"),
                ("origin", "https://x.example.com")
            ])
            .is_some()
        );
        assert_eq!(
            refused(&[
                ("sec-fetch-site", "same-site"),
                ("origin", "https://app.example.com")
            ]),
            None
        );
    }

    #[test]
    fn without_fetch_metadata_the_origin_is_the_hosts() {
        let refused = |pairs: &[(&str, &str)]| refused(&headers(pairs), &[]);
        assert_eq!(refused(&[]), None, "curl, another server");
        assert_eq!(
            refused(&[
                ("origin", "http://localhost:3000"),
                ("host", "localhost:3000")
            ]),
            None
        );
        assert!(refused(&[("origin", "https://evil.test"), ("host", "app.test")]).is_some());
        assert!(refused(&[("origin", "null"), ("host", "app.test")]).is_some());
    }
}
