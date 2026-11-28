//! In production, the front end's build, which `balise::run!()` embeds: every `GET` outside
//! the API base is a file of it, or its `index.html` when the path names no file, so that
//! the routing of the page works. Files whose name holds the hash of their content are
//! cached for good; the others, `index.html` first, are asked again each time, and answered
//! `304` when they did not change. Each is sent compressed as it was built, as the browser
//! accepts it.

use std::hash::{DefaultHasher, Hasher};

use balise_core::config::Asset;
use balise_core::router::HEALTH_PATHS;
use bytes::Bytes;
use http_body_util::{BodyExt, Empty, Full};
use hyper::header::{
    ACCEPT_ENCODING, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, ETAG,
    HeaderMap, HeaderValue, IF_NONE_MATCH, VARY, X_CONTENT_TYPE_OPTIONS,
};
use hyper::{Method, Response, StatusCode};

/// A file whose name says its content: it never changes under that name.
const IMMUTABLE: &str = "public, max-age=31536000, immutable";
/// Any other: asked again each time, which its `ETag` answers in a few bytes.
const REVALIDATED: &str = "no-cache";

/// Whether a request is the front end's: outside the API base, and not a health check.
/// With the API at the root, every path is the API's.
pub fn serves(base: &str, path: &str) -> bool {
    let api = !base.is_empty()
        && path
            .strip_prefix(base)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
    !base.is_empty() && !api && !HEALTH_PATHS.contains(&path)
}

/// The files of the build, each with its `ETag`.
#[derive(Debug, Default)]
pub struct Assets {
    files: Vec<(&'static Asset, String)>,
}

impl Assets {
    pub fn new(assets: &'static [Asset]) -> Assets {
        let files = assets
            .iter()
            .map(|asset| {
                let mut hasher = DefaultHasher::new();
                hasher.write(asset.body);
                (asset, format!("\"{:016x}\"", hasher.finish()))
            })
            .collect();
        Assets { files }
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The answer to a request outside the API, or `None` when it is not for a file of the
    /// build: another method, or a missing file, which the router answers.
    pub fn answer(
        &self,
        method: &Method,
        path: &str,
        headers: &HeaderMap,
    ) -> Option<Response<crate::Body>> {
        if method != Method::GET && method != Method::HEAD {
            return None;
        }
        let name = path.trim_start_matches('/');
        let found = self.find(name).or_else(|| {
            // A path of the page's routing: `/orders/5`, not `/logo.png`.
            let last = name.rsplit('/').next().unwrap_or_default();
            match last.contains('.') {
                true => None,
                false => self.find("index.html"),
            }
        })?;
        let (asset, etag) = found;
        let cache = match hashed(asset.path) {
            true => IMMUTABLE,
            false => REVALIDATED,
        };
        let mut response = Response::builder()
            .header(CACHE_CONTROL, cache)
            .header(ETAG, etag)
            .header(X_CONTENT_TYPE_OPTIONS, "nosniff");
        if asset.gzip.is_some() || asset.brotli.is_some() {
            response = response.header(VARY, "accept-encoding");
        }
        if matches(headers, etag) {
            return response
                .status(StatusCode::NOT_MODIFIED)
                .body(Empty::new().boxed())
                .ok();
        }
        let accepted = |coding| accepts(headers, coding);
        let (body, coding) = match (asset.brotli, asset.gzip) {
            (Some(brotli), _) if accepted("br") => (brotli, Some("br")),
            (_, Some(gzip)) if accepted("gzip") => (gzip, Some("gzip")),
            _ => (asset.body, None),
        };
        if let Some(coding) = coding {
            response = response.header(CONTENT_ENCODING, coding);
        }
        let response = response
            .header(CONTENT_TYPE, content_type(asset.path))
            .header(CONTENT_LENGTH, body.len());
        let body = match *method == Method::HEAD {
            true => Empty::new().boxed(),
            false => Full::new(Bytes::from_static(body)).boxed(),
        };
        response.body(body).ok()
    }

    fn find(&self, name: &str) -> Option<(&'static Asset, &str)> {
        let name = match name.is_empty() {
            true => "index.html",
            false => name,
        };
        self.files
            .iter()
            .find(|(asset, _)| asset.path == name)
            .map(|(asset, etag)| (*asset, etag.as_str()))
    }
}

/// Whether the name ends with the hash of the content, as a bundler writes it:
/// `index-BXl3Hk2a.js`, `chunk.3f9a1c2e.css`. In `assets/`, where Vite writes only hashed
/// files, `-` and 8 characters of its hash, digits or not: `index-BETzRxpL.js`. Elsewhere, a
/// part of 8 letters or digits at least, one of them a digit, so that `dashboard.svg` is not
/// one.
fn hashed(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let hash_char = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let in_assets = path.trim_start_matches('/').starts_with("assets/");
    if in_assets
        && stem.len() > 9
        && stem.is_char_boundary(stem.len() - 9)
        && let Some(hash) = stem[stem.len() - 9..].strip_prefix('-')
        && hash.chars().all(hash_char)
    {
        return true;
    }
    let part = stem.rsplit(['-', '.']).next().unwrap_or(stem);
    part.len() >= 8 && part.chars().all(hash_char) && part.chars().any(|c| c.is_ascii_digit())
}

/// Whether `If-None-Match` names `etag`.
fn matches(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(|tag| tag.trim().trim_start_matches("W/"))
        .any(|tag| tag == etag || tag == "*")
}

/// Whether `Accept-Encoding` accepts `coding`, without `q=0`.
fn accepts(headers: &HeaderMap, coding: &str) -> bool {
    headers
        .get_all(ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|item| {
            let mut parts = item.split(';').map(str::trim);
            let name = parts.next().unwrap_or_default();
            let refused = parts.any(|p| {
                p.strip_prefix("q=")
                    .and_then(|q| q.parse::<f32>().ok())
                    .is_some_and(|q| q == 0.0)
            });
            name.eq_ignore_ascii_case(coding) && !refused
        })
}

/// The type of a file, from its extension.
fn content_type(path: &str) -> HeaderValue {
    let extension = path
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    let mime = match extension.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "txt" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        _ => "application/octet-stream",
    };
    HeaderValue::from_static(mime)
}

#[cfg(test)]
mod tests {
    use super::*;

    static BUILD: [Asset; 3] = [
        Asset {
            path: "index.html",
            body: b"<!doctype html>",
            gzip: None,
            brotli: None,
        },
        Asset {
            path: "assets/index-BXl3Hk2a.js",
            body: b"console.log(1)",
            gzip: Some(b"gzipped"),
            brotli: Some(b"brotli"),
        },
        Asset {
            path: "logo.svg",
            body: b"<svg/>",
            gzip: None,
            brotli: None,
        },
    ];

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.append(*name, HeaderValue::from_static(value));
        }
        headers
    }

    fn header(response: &Response<crate::Body>, name: &str) -> String {
        response
            .headers()
            .get(name)
            .map(|value| value.to_str().unwrap().to_string())
            .unwrap_or_default()
    }

    async fn body(response: Response<crate::Body>) -> Vec<u8> {
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec()
    }

    #[tokio::test]
    async fn files_are_served_compressed_and_cached_by_their_name() {
        let assets = Assets::new(&BUILD);
        let get = |path, pairs| assets.answer(&Method::GET, path, &headers(pairs));

        let script = get(
            "/assets/index-BXl3Hk2a.js",
            &[("accept-encoding", "gzip, br")],
        )
        .unwrap();
        assert_eq!(header(&script, "cache-control"), IMMUTABLE);
        assert_eq!(header(&script, "content-encoding"), "br");
        assert_eq!(header(&script, "vary"), "accept-encoding");
        assert_eq!(
            header(&script, "content-type"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(body(script).await, b"brotli");
        let script = get(
            "/assets/index-BXl3Hk2a.js",
            &[("accept-encoding", "br;q=0, gzip")],
        );
        assert_eq!(body(script.unwrap()).await, b"gzipped");
        let script = get("/assets/index-BXl3Hk2a.js", &[]).unwrap();
        assert_eq!(header(&script, "content-encoding"), "");
        assert_eq!(body(script).await, b"console.log(1)");

        // The page, at its root and at any path of its routing, asked again each time.
        let page = get("/", &[]).unwrap();
        assert_eq!(header(&page, "cache-control"), REVALIDATED);
        assert_eq!(header(&page, "content-type"), "text/html; charset=utf-8");
        let etag = header(&page, "etag");
        assert_eq!(
            body(get("/orders/5", &[]).unwrap()).await,
            b"<!doctype html>"
        );
        let unchanged = assets
            .answer(&Method::GET, "/orders", &{
                let mut headers = HeaderMap::new();
                headers.insert(IF_NONE_MATCH, etag.parse().unwrap());
                headers
            })
            .unwrap();
        assert_eq!(unchanged.status(), StatusCode::NOT_MODIFIED);

        assert_eq!(
            header(&get("/logo.svg", &[]).unwrap(), "cache-control"),
            REVALIDATED
        );
        // A file that is not there is the router's, as any method but `GET` and `HEAD`.
        assert!(get("/missing.png", &[]).is_none());
        assert!(
            assets
                .answer(&Method::POST, "/", &HeaderMap::new())
                .is_none()
        );

        let head = assets
            .answer(&Method::HEAD, "/logo.svg", &HeaderMap::new())
            .unwrap();
        assert_eq!(header(&head, "content-length"), "6");
        assert!(body(head).await.is_empty());
    }

    #[test]
    fn a_hash_is_told_from_a_name() {
        assert!(hashed("assets/index-BXl3Hk2a.js"));
        assert!(hashed("chunk.3f9a1c2e.css"));
        assert!(hashed("assets/vendor-a1b2_c3D.js"));
        assert!(!hashed("dashboard.svg"));
        assert!(!hashed("index.html"));
        assert!(!hashed("assets/my-component.js"));
        // Vite's hashes may have no digit, and `-` or `_` in them.
        assert!(hashed("assets/index-BETzRxpL.js"));
        assert!(hashed("/assets/index-D-_cXqPa.css"));
        assert!(!hashed("assets/BETzRxpL.js"));
        assert!(!hashed("logo-BETzRxpL.svg"));
    }

    #[test]
    fn the_front_end_has_what_is_outside_the_api() {
        assert!(serves("/api", "/"));
        assert!(serves("/api", "/orders/1"));
        assert!(serves("/api", "/apiary"));
        assert!(serves("/api", "/src/main.tsx"));
        assert!(!serves("/api", "/api"));
        assert!(!serves("/api", "/api/orders"));
        assert!(!serves("/api", "/health"));
        assert!(!serves("/api", "/ready"));
        assert!(!serves("", "/"));
    }
}
