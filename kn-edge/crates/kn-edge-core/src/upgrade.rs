//! The WebSocket upgrade check on a `ws` route (kn-dev spec p2/02 E7).
//!
//! A `ws` route forwards only a valid RFC 6455 opening handshake: HTTP/1.1, `Upgrade:
//! websocket`, `Connection` naming `upgrade`, `Sec-WebSocket-Version: 13` and a
//! `Sec-WebSocket-Key` of 16 base64 bytes. Anything else is `400` before the credential is read,
//! so a bad upgrade answers the same whatever the token. The route table admits only `GET` on a
//! `ws` route, so any other method is already a `405` with `Allow: GET`.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http::header::{CONNECTION, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_VERSION, UPGRADE};
use http::{HeaderMap, Version};

/// Why a request on a `ws` route is not a WebSocket upgrade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpgradeRefusal {
    /// Not HTTP/1.1.
    Version,
    /// No `Upgrade: websocket`, or `Connection` does not name `upgrade`.
    NotUpgrade,
    /// `Sec-WebSocket-Version` missing or not `13` (the answer carries `Sec-WebSocket-Version: 13`).
    WebSocketVersion,
    /// `Sec-WebSocket-Key` missing, repeated or not 16 base64 bytes.
    Key,
}

impl UpgradeRefusal {
    /// The reason in metrics and security events.
    pub fn as_str(self) -> &'static str {
        match self {
            UpgradeRefusal::Version => "ws-not-http-1.1",
            UpgradeRefusal::NotUpgrade => "ws-not-an-upgrade",
            UpgradeRefusal::WebSocketVersion => "ws-version",
            UpgradeRefusal::Key => "ws-key",
        }
    }
}

/// Every comma-separated token of every `name` header, trimmed, ASCII-lowercased.
fn tokens(headers: &HeaderMap, name: http::header::HeaderName) -> impl Iterator<Item = String> + '_ {
    headers
        .get_all(name)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|t| t.trim().to_ascii_lowercase())
}

/// Checks the opening handshake of a request on a `ws` route (E7).
pub fn check(version: Version, headers: &HeaderMap) -> Result<(), UpgradeRefusal> {
    if version != Version::HTTP_11 {
        return Err(UpgradeRefusal::Version);
    }
    let upgrade = tokens(headers, UPGRADE).any(|t| t == "websocket");
    let connection = tokens(headers, CONNECTION).any(|t| t == "upgrade");
    if !upgrade || !connection {
        return Err(UpgradeRefusal::NotUpgrade);
    }
    let mut versions = headers.get_all(SEC_WEBSOCKET_VERSION).iter();
    match (versions.next(), versions.next()) {
        (Some(v), None) if v.as_bytes().trim_ascii() == b"13" => {}
        _ => return Err(UpgradeRefusal::WebSocketVersion),
    }
    let mut keys = headers.get_all(SEC_WEBSOCKET_KEY).iter();
    match (keys.next(), keys.next()) {
        (Some(key), None)
            if STANDARD
                .decode(key.as_bytes().trim_ascii())
                .is_ok_and(|k| k.len() == 16) =>
        {
            Ok(())
        }
        _ => Err(UpgradeRefusal::Key),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use http::HeaderValue;

    use super::*;

    const KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(*name, HeaderValue::from_str(value).unwrap());
        }
        map
    }

    fn valid() -> Vec<(&'static str, &'static str)> {
        vec![
            ("upgrade", "websocket"),
            ("connection", "Upgrade"),
            ("sec-websocket-version", "13"),
            ("sec-websocket-key", KEY),
        ]
    }

    fn without(name: &str) -> HeaderMap {
        headers(&valid().into_iter().filter(|(n, _)| *n != name).collect::<Vec<_>>())
    }

    fn with(name: &'static str, value: &str) -> HeaderMap {
        let mut pairs: Vec<(&'static str, &str)> = valid().into_iter().filter(|(n, _)| *n != name).collect();
        pairs.push((name, value));
        headers(&pairs)
    }

    #[test]
    fn a_valid_handshake_passes() {
        assert_eq!(check(Version::HTTP_11, &headers(&valid())), Ok(()));
        // Case-insensitive tokens, `Connection` with other tokens.
        assert_eq!(
            check(Version::HTTP_11, &with("connection", "keep-alive, UPGRADE")),
            Ok(())
        );
        assert_eq!(check(Version::HTTP_11, &with("upgrade", "WebSocket")), Ok(()));
    }

    #[test]
    fn a_plain_get_is_refused() {
        assert_eq!(
            check(Version::HTTP_11, &HeaderMap::new()),
            Err(UpgradeRefusal::NotUpgrade)
        );
        assert_eq!(
            check(Version::HTTP_11, &without("upgrade")),
            Err(UpgradeRefusal::NotUpgrade)
        );
        assert_eq!(
            check(Version::HTTP_11, &without("connection")),
            Err(UpgradeRefusal::NotUpgrade)
        );
        assert_eq!(
            check(Version::HTTP_11, &with("upgrade", "h2c")),
            Err(UpgradeRefusal::NotUpgrade)
        );
        assert_eq!(
            check(Version::HTTP_11, &with("connection", "close")),
            Err(UpgradeRefusal::NotUpgrade)
        );
    }

    #[test]
    fn only_http_1_1() {
        assert_eq!(
            check(Version::HTTP_10, &headers(&valid())),
            Err(UpgradeRefusal::Version)
        );
        assert_eq!(check(Version::HTTP_2, &headers(&valid())), Err(UpgradeRefusal::Version));
    }

    #[test]
    fn only_version_13() {
        assert_eq!(
            check(Version::HTTP_11, &without("sec-websocket-version")),
            Err(UpgradeRefusal::WebSocketVersion)
        );
        assert_eq!(
            check(Version::HTTP_11, &with("sec-websocket-version", "8")),
            Err(UpgradeRefusal::WebSocketVersion)
        );
        let mut twice = headers(&valid());
        twice.append(SEC_WEBSOCKET_VERSION, HeaderValue::from_static("13"));
        assert_eq!(check(Version::HTTP_11, &twice), Err(UpgradeRefusal::WebSocketVersion));
    }

    #[test]
    fn the_key_is_16_base64_bytes() {
        assert_eq!(
            check(Version::HTTP_11, &without("sec-websocket-key")),
            Err(UpgradeRefusal::Key)
        );
        assert_eq!(
            check(Version::HTTP_11, &with("sec-websocket-key", "not base64!")),
            Err(UpgradeRefusal::Key)
        );
        // 15 bytes.
        assert_eq!(
            check(Version::HTTP_11, &with("sec-websocket-key", "AAAAAAAAAAAAAAAAAAAA")),
            Err(UpgradeRefusal::Key)
        );
        let mut twice = headers(&valid());
        twice.append(SEC_WEBSOCKET_KEY, HeaderValue::from_static(KEY));
        assert_eq!(check(Version::HTTP_11, &twice), Err(UpgradeRefusal::Key));
    }
}
