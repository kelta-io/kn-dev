//! Where the credential of a `ws` handshake comes from (kn-dev spec p2/02 E2–E4).
//!
//! A browser's WebSocket can set no header but `Sec-WebSocket-Protocol`, so on a `ws` route the
//! access token may travel as one entry `kn.bearer.<token>` of that header, beside the protocol
//! the client speaks (`kn.realtime.v1`). Every `Sec-WebSocket-Protocol` header of the request is
//! read as one comma-separated list, entries trimmed. The credential comes from exactly one
//! source: `Authorization: Bearer`, or one bearer entry. The entry is read on `ws` routes only;
//! on every other route `Sec-WebSocket-Protocol` is never a credential. The token is never
//! logged, and [`Offered`] prints no entry in `Debug`.

use std::fmt;

use http::HeaderMap;
use http::header::SEC_WEBSOCKET_PROTOCOL;

/// The prefix of the subprotocol entry that carries the access token.
pub const BEARER_PREFIX: &str = "kn.bearer.";

/// The subprotocols a `ws` handshake offered, split into the bearer entry and the rest.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Offered {
    /// The `kn.bearer.` entries' tokens, in order (more than one is refused).
    bearer: Vec<String>,
    /// Every other entry, in order: what the service chooses from.
    pub protocols: Vec<String>,
}

impl fmt::Debug for Offered {
    /// Never a token: only how many bearer entries there were.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Offered")
            .field("bearer_entries", &self.bearer.len())
            .field("protocols", &self.protocols)
            .finish()
    }
}

/// The bearer entry is not one usable token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryRefusal {
    /// Two or more `kn.bearer.` entries.
    Several,
    /// `kn.bearer.` with nothing after it.
    Empty,
    /// A `Sec-WebSocket-Protocol` value that is not visible ASCII.
    Unreadable,
}

impl EntryRefusal {
    /// The reason in metrics and security events.
    pub fn as_str(self) -> &'static str {
        match self {
            EntryRefusal::Several => "ws-several-bearer-entries",
            EntryRefusal::Empty => "ws-empty-bearer-entry",
            EntryRefusal::Unreadable => "format",
        }
    }
}

impl Offered {
    /// Splits every `Sec-WebSocket-Protocol` header of `headers` (E2). Empty entries (`a,,b`)
    /// are dropped.
    pub fn read(headers: &HeaderMap) -> Result<Self, EntryRefusal> {
        let mut offered = Offered::default();
        for value in headers.get_all(SEC_WEBSOCKET_PROTOCOL) {
            let value = value.to_str().map_err(|_| EntryRefusal::Unreadable)?;
            for entry in value.split(',').map(str::trim).filter(|e| !e.is_empty()) {
                match entry.strip_prefix(BEARER_PREFIX) {
                    Some(token) => offered.bearer.push(token.to_owned()),
                    None => offered.protocols.push(entry.to_owned()),
                }
            }
        }
        Ok(offered)
    }

    /// The one bearer entry's token: `None` without an entry; a refusal for several entries or
    /// an empty one.
    pub fn token(&self) -> Result<Option<&str>, EntryRefusal> {
        match self.bearer.as_slice() {
            [] => Ok(None),
            [token] if token.is_empty() => Err(EntryRefusal::Empty),
            [token] => Ok(Some(token)),
            _ => Err(EntryRefusal::Several),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use http::HeaderValue;

    use super::*;

    fn offered(values: &[&str]) -> Result<Offered, EntryRefusal> {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append(SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_str(value).unwrap());
        }
        Offered::read(&headers)
    }

    #[test]
    fn bearer_entry_is_the_token() {
        let o = offered(&["kn.realtime.v1, kn.bearer.eyJ.a-b_c.d"]).unwrap();
        assert_eq!(o.token(), Ok(Some("eyJ.a-b_c.d")));
        assert_eq!(o.protocols, ["kn.realtime.v1"]);
    }

    #[test]
    fn bearer_entry_across_several_headers_is_one_list() {
        let o = offered(&["kn.realtime.v1", " kn.bearer.t1 ", "kn.realtime.v2,,"]).unwrap();
        assert_eq!(o.token(), Ok(Some("t1")));
        assert_eq!(o.protocols, ["kn.realtime.v1", "kn.realtime.v2"]);
    }

    #[test]
    fn bearer_entry_absent_is_none() {
        let o = offered(&["kn.realtime.v1"]).unwrap();
        assert_eq!(o.token(), Ok(None));
        assert_eq!(offered(&[]).unwrap().token(), Ok(None));
        // The prefix is exact: another case is a protocol, not a credential.
        let o = offered(&["KN.BEARER.t1"]).unwrap();
        assert_eq!(o.token(), Ok(None));
        assert_eq!(o.protocols, ["KN.BEARER.t1"]);
    }

    #[test]
    fn bearer_entry_twice_is_refused() {
        let o = offered(&["kn.bearer.t1, kn.realtime.v1", "kn.bearer.t1"]).unwrap();
        assert_eq!(o.token(), Err(EntryRefusal::Several));
    }

    #[test]
    fn bearer_entry_empty_is_refused() {
        let o = offered(&["kn.realtime.v1, kn.bearer."]).unwrap();
        assert_eq!(o.token(), Err(EntryRefusal::Empty));
    }

    #[test]
    fn bearer_entry_never_in_debug() {
        let o = offered(&["kn.realtime.v1, kn.bearer.secret-token"]).unwrap();
        let printed = format!("{o:?}");
        assert!(!printed.contains("secret-token"), "{printed}");
        assert!(printed.contains("bearer_entries: 1"), "{printed}");
    }
}
