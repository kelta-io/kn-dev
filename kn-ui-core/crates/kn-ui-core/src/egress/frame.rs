//! The frame document of `kn.html-document` (kn-dev spec p4/16 G8, p2/46 R44; a security path):
//! the server's sanitized HTML in a frame that can do nothing. The port of `html-document/frame.ts`,
//! byte for byte: its own CSP blocks every request but `data:` images and inline style, no
//! referrer, a fixed style. Remote images stay parked as `data-kn-remote-src` until the reader
//! asks; Load images rewrites that attribute to `src` in the string (no parse) and widens
//! `img-src` to `data: https:`. The renderer shows the document in a sandboxed frame (the web's
//! `sandbox=""`, a native content-only web view with scripts and network off).

/// The frame's CSP while remote images are blocked (exactly this text).
pub(crate) const CSP_BLOCKED: &str = "default-src 'none'; img-src data:; style-src 'unsafe-inline'; font-src 'none'; form-action 'none'; base-uri 'none'";

/// The frame's CSP after Load images: only `img-src` widens, to `data: https:`.
pub(crate) const CSP_IMAGES: &str = "default-src 'none'; img-src data: https:; style-src 'unsafe-inline'; font-src 'none'; form-action 'none'; base-uri 'none'";

const FRAME_STYLE: &str = "html{color-scheme:light}body{margin:0;padding:12px;background:Canvas;color:CanvasText;font:14px/1.5 system-ui,sans-serif;overflow-wrap:anywhere}img{max-width:100%;height:auto}img:not([src]){display:inline-block;min-width:16px;min-height:16px;outline:1px dashed GrayText}table{max-width:100%}pre{white-space:pre-wrap}";

pub(crate) const HEIGHT_MIN: i64 = 120;
pub(crate) const HEIGHT_MAX: i64 = 2000;
pub(crate) const HEIGHT_DEFAULT: i64 = 480;

/// Each parked image's `data-kn-remote-src="` after whitespace becomes `src="`; nothing else
/// changes (`loadRemoteImages`: the regex `(\s)data-kn-remote-src="`, JS `\s` included).
pub(crate) fn load_remote_images(html: &str) -> String {
    const NEEDLE: &str = "data-kn-remote-src=\"";
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find(NEEDLE) {
        let before = &rest[..at];
        let after_space = before.chars().next_back().is_some_and(js_space);
        out.push_str(before);
        if after_space {
            out.push_str("src=\"");
        } else {
            out.push_str(NEEDLE);
        }
        rest = &rest[at + NEEDLE.len()..];
    }
    out.push_str(rest);
    out
}

/// JavaScript's `\s`: Unicode white space and line terminators, and U+FEFF.
fn js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// The frame's whole document: its CSP first after `<head>` (the shell's Trusted Types policy
/// accepts a `srcdoc` only in that form), then no referrer, its style, and `html` as given.
pub(crate) fn frame_document(html: &str, images: bool) -> String {
    let csp = if images { CSP_IMAGES } else { CSP_BLOCKED };
    let body = if images {
        load_remote_images(html)
    } else {
        html.to_owned()
    };
    format!(
        "<!doctype html><html><head><meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\"><meta charset=\"utf-8\"><meta name=\"referrer\" content=\"no-referrer\"><style>{FRAME_STYLE}</style></head><body>{body}</body></html>"
    )
}

/// The frame's height: an integer clamped to the bounds, else the default.
pub(crate) fn frame_height(value: Option<&serde_json::Value>) -> i64 {
    match value.and_then(serde_json::Value::as_i64) {
        Some(height) => height.clamp(HEIGHT_MIN, HEIGHT_MAX),
        None => HEIGHT_DEFAULT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_load_only_after_whitespace() {
        let html = "<img data-kn-remote-src=\"https://x/a.png\"><img\tdata-kn-remote-src=\"https://x/b\"><p title=\"data-kn-remote-src=\"x\"></p>";
        assert_eq!(
            load_remote_images(html),
            "<img src=\"https://x/a.png\"><img\tsrc=\"https://x/b\"><p title=\"data-kn-remote-src=\"x\"></p>"
        );
    }

    #[test]
    fn the_document_starts_with_its_csp() {
        let blocked = frame_document("<p>hi</p>", false);
        assert!(blocked.starts_with(&format!(
            "<!doctype html><html><head><meta http-equiv=\"Content-Security-Policy\" content=\"{CSP_BLOCKED}\">"
        )));
        assert!(blocked.ends_with("<body><p>hi</p></body></html>"));
        let images = frame_document("<img data-kn-remote-src=\"https://a\">", true);
        assert!(images.contains(CSP_IMAGES));
        assert!(images.contains("<img src=\"https://a\">"));
    }

    #[test]
    fn heights_clamp() {
        assert_eq!(frame_height(Some(&serde_json::json!(50))), HEIGHT_MIN);
        assert_eq!(frame_height(Some(&serde_json::json!(5000))), HEIGHT_MAX);
        assert_eq!(frame_height(Some(&serde_json::json!(1.5))), HEIGHT_DEFAULT);
        assert_eq!(frame_height(None), HEIGHT_DEFAULT);
    }
}
