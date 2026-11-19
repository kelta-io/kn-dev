//! The enrolment page's QR code (kn-dev spec p5/05 C8): drawn here as an inline SVG, so the seed
//! never leaves the page and the page's CSP needs no image source.

use qrcodegen::{QrCode, QrCodeEcc};

/// The quiet zone, in modules (ISO/IEC 18004 asks for 4).
const QUIET: i32 = 4;

/// The SVG of `text`: one path of dark modules on a light square; `None` when the text does not
/// fit a QR code (an `otpauth` URI always does: its parts are bounded).
pub fn svg(text: &str) -> Option<String> {
    let code = QrCode::encode_text(text, QrCodeEcc::Medium).ok()?;
    let size = code.size();
    let full = size + QUIET * 2;
    let mut path = String::new();
    for y in 0..size {
        for x in 0..size {
            if code.get_module(x, y) {
                path.push_str(&format!("M{},{}h1v1h-1z", x + QUIET, y + QUIET));
            }
        }
    }
    Some(format!(
        "<svg id=\"mfa-qr\" xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {full} {full}\" width=\"240\" height=\"240\" \
         role=\"img\" shape-rendering=\"crispEdges\"><rect width=\"{full}\" height=\"{full}\" fill=\"#ffffff\"/>\
         <path d=\"{path}\" fill=\"#000000\"/></svg>"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_otpauth_uri_draws_one_path() {
        let svg = svg("otpauth://totp/Acme:ada%40example.test?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=Acme&algorithm=SHA1&digits=6&period=30").unwrap_or_default();
        assert!(svg.starts_with("<svg id=\"mfa-qr\""));
        assert_eq!(svg.matches("<path").count(), 1);
        assert!(!svg.contains("<script") && !svg.contains("href"));
    }
}
