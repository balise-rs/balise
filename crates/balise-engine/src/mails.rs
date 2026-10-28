//! In dev, `/__balise/mails`: the mails the app sent, captured in the dev journal instead of
//! sent, as a page to read them and follow their links. `balise mails` shows the same.

use balise_core::json::Value;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::Response;

/// Where the page is.
pub const PAGE: &str = "/__balise/mails";

/// The page: the latest mail first.
pub fn page() -> Response<crate::Body> {
    let field = |mail: &Value, key: &str| match mail {
        Value::Object(fields) => fields
            .iter()
            .find(|(k, _)| k == key)
            .and_then(|(_, v)| match v {
                Value::String(text) => Some(text.clone()),
                _ => None,
            }),
        _ => None,
    };
    let mails: Vec<Value> = balise_core::journal::read()
        .into_iter()
        .filter(|record| field(record, "kind").as_deref() == Some("mail"))
        .collect();
    let mut body = String::from(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Mails · Balise</title><style>body{font:15px/1.5 system-ui,sans-serif;max-width:46rem;margin:2rem auto;padding:0 1rem}article{border:1px solid #8885;border-radius:8px;padding:1rem;margin:1rem 0}pre{white-space:pre-wrap;font:inherit}small{color:#888}</style></head><body><h1>Mails</h1><p><small>Captured in dev, never sent. The latest first.</small></p>",
    );
    if mails.is_empty() {
        body.push_str("<p>No mail yet.</p>");
    }
    for mail in mails.iter().rev() {
        let get = |key| escape(&field(mail, key).unwrap_or_default());
        body.push_str(&format!(
            "<article><strong>{}</strong><br><small>to {} · from {}</small><pre>{}</pre>",
            get("subject"),
            get("to"),
            get("from"),
            linked(&get("text"))
        ));
        if let Some(html) = field(mail, "html") {
            // The HTML part, in a frame of its own: its styles and scripts stay there.
            body.push_str(&format!(
                "<details><summary>HTML</summary><iframe sandbox srcdoc=\"{}\" style=\"width:100%;height:24rem;border:0\"></iframe></details>",
                escape(&html)
            ));
        }
        body.push_str("</article>");
    }
    body.push_str("</body></html>");
    let mut response = Response::new(Full::new(Bytes::from(body)).boxed());
    response.headers_mut().insert(
        hyper::header::CONTENT_TYPE,
        hyper::header::HeaderValue::from_static("text/html; charset=utf-8"),
    );
    response
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Escaped text with its links made links.
fn linked(text: &str) -> String {
    text.split_inclusive(char::is_whitespace)
        .map(|word| {
            let trimmed = word.trim_end();
            match trimmed.starts_with("https://") || trimmed.starts_with("http://") {
                true => format!(
                    "<a href=\"{trimmed}\">{trimmed}</a>{}",
                    &word[trimmed.len()..]
                ),
                false => word.to_string(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_in_a_text_are_followed() {
        assert_eq!(
            linked("Go to https://app.test/r?t=1 now"),
            "Go to <a href=\"https://app.test/r?t=1\">https://app.test/r?t=1</a> now"
        );
        assert_eq!(escape("<b>&\"</b>"), "&lt;b&gt;&amp;&quot;&lt;/b&gt;");
    }
}
