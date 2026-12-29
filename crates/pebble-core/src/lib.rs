use std::collections::HashSet;

pub mod error;
pub mod signals;
pub mod snippet;
pub mod subject;
pub mod traits;
pub mod types;

pub use error::{PebbleError, Result};
pub use signals::MailSignals;
pub use snippet::{build_snippet, make_snippet, strip_html_for_snippet};
pub use subject::normalize_subject;
pub use types::*;

/// Key for matching a `cid:` reference to a Content-ID: angle brackets and
/// whitespace dropped, %XX escapes decoded (cid URLs may be URL-encoded, RFC
/// 2392) and case folded, since mailers disagree on both.
pub fn normalize_cid(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches(['<', '>']).trim();
    let bytes = trimmed.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(value) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                decoded.push(value);
                i += 3;
                continue;
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&decoded).to_lowercase()
}

/// Content-IDs of the images `html` shows, normalized. Only image sources
/// count: quoted text and remote URLs can also contain "cid:". `None` when
/// the HTML could not be parsed.
pub fn inline_image_cids(html: &str) -> Option<HashSet<String>> {
    let mut ids = HashSet::new();
    if !html
        .as_bytes()
        .windows(4)
        .any(|w| w.eq_ignore_ascii_case(b"cid:"))
    {
        return Some(ids);
    }
    let mut parser = lol_html::HtmlRewriter::new(
        lol_html::Settings {
            element_content_handlers: vec![lol_html::element!("img[src]", |el| {
                if let Some(src) = el.get_attribute("src") {
                    let src = src.trim();
                    if src.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("cid:")) {
                        let id = normalize_cid(&src[4..]);
                        if !id.is_empty() {
                            ids.insert(id);
                        }
                    }
                }
                Ok(())
            })],
            ..Default::default()
        },
        |_: &[u8]| {},
    );
    parser.write(html.as_bytes()).ok()?;
    parser.end().ok()?;
    Some(ids)
}
