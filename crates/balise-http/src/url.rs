//! The URL of a call: its parts, and the target of a redirect.

/// What a call needs of its URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub tls: bool,
    /// The name to connect to, without the brackets of an IPv6 address.
    pub host: String,
    pub port: u16,
    /// `host` or `host:port`, as the `Host` header and the messages write it.
    pub authority: String,
    /// `/v1/latest?base=EUR`: what the request line holds.
    pub path_and_query: String,
}

impl Target {
    /// `scheme://authority/path`, without the query: what a fake is matched on.
    pub fn without_query(&self) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        let path = self.path_and_query.split('?').next().unwrap_or("/");
        format!("{scheme}://{}{path}", self.authority)
    }

    /// What a fake is compared on: `without_query` with the scheme and the host in lower
    /// case and no port that is the scheme's default, so that two spellings of one URL
    /// are one fake.
    #[cfg_attr(not(feature = "test"), allow(dead_code))]
    pub fn match_key(&self) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        let path = self.path_and_query.split('?').next().unwrap_or("/");
        let host = self.host.to_ascii_lowercase();
        let host = if host.contains(':') {
            format!("[{host}]")
        } else {
            host
        };
        let default = if self.tls { 443 } else { 80 };
        if self.port == default {
            format!("{scheme}://{host}{path}")
        } else {
            format!("{scheme}://{host}:{}{path}", self.port)
        }
    }

    /// The query as decoded pairs, in order: `?a=1&b=x%20y` gives `("a", "1")` and
    /// `("b", "x y")`; `+` is a space.
    #[cfg_attr(not(feature = "test"), allow(dead_code))]
    pub fn query_pairs(&self) -> Vec<(String, String)> {
        let query = self.path_and_query.split_once('?').map_or("", |(_, q)| q);
        query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
                let decode =
                    |text: &str| balise_core::text::percent_decode(&text.replace('+', " "));
                (decode(name), decode(value))
            })
            .collect()
    }

    #[cfg_attr(not(feature = "test"), allow(dead_code))]
    pub fn full(&self) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        format!("{scheme}://{}{}", self.authority, self.path_and_query)
    }
}

/// Reads an absolute `http://` or `https://` URL, or says why it is not one.
pub(crate) fn parse(url: &str) -> Result<Target, &'static str> {
    let url = url.trim();
    let url = url.split('#').next().unwrap_or(url);
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err("it is not an absolute URL, with its scheme and host");
    };
    let tls = match scheme.to_ascii_lowercase().as_str() {
        "https" => true,
        "http" => false,
        _ => return Err("its scheme is not `http` or `https`"),
    };
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if authority.contains('@') {
        return Err("it holds a user and a password: send them in a header, `.bearer(…)`");
    }
    let (host, port) = match authority.strip_prefix('[') {
        Some(inner) => {
            let (host, after) = inner
                .split_once(']')
                .ok_or("its IPv6 address is not closed")?;
            let port = match after.strip_prefix(':') {
                Some(port) => Some(port),
                None if after.is_empty() => None,
                None => return Err("its port is not a number"),
            };
            (host, port)
        }
        None => match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        },
    };
    if host.is_empty() {
        return Err("it has no host");
    }
    let port = match port {
        Some(port) => port.parse().map_err(|_| "its port is not a number")?,
        None if tls => 443,
        None => 80,
    };
    let path_and_query = match tail {
        "" => "/".to_string(),
        tail if tail.starts_with('?') => format!("/{tail}"),
        tail => tail.to_string(),
    };
    Ok(Target {
        tls,
        host: host.to_string(),
        port,
        authority: authority.to_string(),
        path_and_query,
    })
}

/// Where a `Location` header leads from `from`: an absolute URL, a path, or a relative path.
pub(crate) fn redirect(from: &Target, location: &str) -> Result<Target, &'static str> {
    if location.contains("://") {
        return parse(location);
    }
    let scheme = if from.tls { "https" } else { "http" };
    let path = if location.starts_with('/') {
        location.to_string()
    } else {
        let current = from.path_and_query.split('?').next().unwrap_or("/");
        let directory = &current[..=current.rfind('/').unwrap_or(0)];
        format!("{directory}{location}")
    };
    parse(&format!("{scheme}://{}{path}", from.authority))
}

/// Text as a query string writes it: everything but letters, digits and `-._~` as `%XX`.
pub(crate) fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// `url` with `pairs` added to its query string.
pub(crate) fn with_query(url: &str, pairs: &[(String, String)]) -> String {
    if pairs.is_empty() {
        return url.to_string();
    }
    let (base, fragment) = match url.split_once('#') {
        Some((base, fragment)) => (base, Some(fragment)),
        None => (url, None),
    };
    let mut out = base.to_string();
    let mut separator = match base.contains('?') {
        true if base.ends_with('?') || base.ends_with('&') => "",
        true => "&",
        false => "?",
    };
    for (name, value) in pairs {
        out.push_str(&format!("{separator}{}={}", encode(name), encode(value)));
        separator = "&";
    }
    if let Some(fragment) = fragment {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_url_is_read_into_its_parts() {
        let target = parse("https://api.frankfurter.dev/v1/latest?base=EUR#top").unwrap();
        assert_eq!(
            (target.tls, target.host.as_str(), target.port),
            (true, "api.frankfurter.dev", 443)
        );
        assert_eq!(target.path_and_query, "/v1/latest?base=EUR");
        let local = parse("http://localhost:8080").unwrap();
        assert_eq!((local.port, local.path_and_query.as_str()), (8080, "/"));
        assert_eq!(parse("http://[::1]:3000/x").unwrap().host, "::1");
        assert_eq!(parse("http://h?a=1").unwrap().path_and_query, "/?a=1");
    }

    #[test]
    fn a_query_is_read_decoded() {
        let target = parse("https://h/p?a=1&b=x%20y&c=a+b&d&a=2").unwrap();
        let pairs = target.query_pairs();
        assert_eq!(pairs[0], ("a".to_string(), "1".to_string()));
        assert_eq!(pairs[1], ("b".to_string(), "x y".to_string()));
        assert_eq!(pairs[2], ("c".to_string(), "a b".to_string()));
        assert_eq!(pairs[3], ("d".to_string(), String::new()));
        assert_eq!(pairs.len(), 5);
        assert!(parse("https://h/p").unwrap().query_pairs().is_empty());
    }

    #[test]
    fn a_url_that_cannot_be_called_says_why() {
        assert!(parse("api.example.com/x").is_err());
        assert!(parse("ftp://example.com").unwrap_err().contains("scheme"));
        assert!(
            parse("https://user:pw@example.com")
                .unwrap_err()
                .contains("user")
        );
        assert!(parse("https:///x").unwrap_err().contains("host"));
        assert!(
            parse("https://example.com:abc/")
                .unwrap_err()
                .contains("port")
        );
    }

    #[test]
    fn a_query_is_encoded_and_appended() {
        let pairs = vec![("q".to_string(), "a b&c".to_string())];
        assert_eq!(with_query("https://h/p", &pairs), "https://h/p?q=a%20b%26c");
        assert_eq!(
            with_query("https://h/p?x=1", &pairs),
            "https://h/p?x=1&q=a%20b%26c"
        );
    }

    #[test]
    fn a_redirect_is_resolved_from_where_it_came() {
        let from = parse("https://h/a/b?x=1").unwrap();
        assert_eq!(redirect(&from, "/c").unwrap().path_and_query, "/c");
        assert_eq!(redirect(&from, "d").unwrap().path_and_query, "/a/d");
        assert_eq!(redirect(&from, "http://o/z").unwrap().authority, "o");
    }
}
