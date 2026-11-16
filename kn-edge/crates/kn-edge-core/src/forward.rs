//! The forwarded handshake of a `ws` route (kn-dev spec p2/02 E9, E10).
//!
//! Step 3 strips the client's `Upgrade` and `Connection` like every hop-by-hop header; on a `ws`
//! route the edge sets them again (`Upgrade: websocket`, `Connection: Upgrade`) so the service
//! sees the upgrade. `Sec-WebSocket-Protocol` is forwarded as one header holding the offered
//! entries without the `kn.bearer.` one, in their order (none left: no header, and the service
//! refuses the handshake). `Sec-WebSocket-Extensions` is removed: no `permessage-deflate`.
//! `Sec-WebSocket-Key` and `Sec-WebSocket-Version` pass unchanged; the service's `101` (its
//! `Sec-WebSocket-Accept` and chosen protocol) passes back unchanged.

use http::header::{CONNECTION, HeaderName, SEC_WEBSOCKET_EXTENSIONS, SEC_WEBSOCKET_PROTOCOL, UPGRADE};
use http::{HeaderMap, HeaderValue};

use crate::credential::Offered;

/// Adds a `ws` route's request edits to a plan's `remove` and `set`.
pub fn ws_request_edits(offered: &Offered, remove: &mut Vec<HeaderName>, set: &mut HeaderMap) {
    remove.extend([SEC_WEBSOCKET_PROTOCOL, SEC_WEBSOCKET_EXTENSIONS]);
    set.insert(UPGRADE, HeaderValue::from_static("websocket"));
    set.insert(CONNECTION, HeaderValue::from_static("Upgrade"));
    if !offered.protocols.is_empty()
        && let Ok(value) = HeaderValue::from_str(&offered.protocols.join(", "))
    {
        set.insert(SEC_WEBSOCKET_PROTOCOL, value);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn edits(values: &[&'static str]) -> (Vec<HeaderName>, HeaderMap) {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append(SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static(value));
        }
        let offered = Offered::read(&headers).unwrap();
        let (mut remove, mut set) = (Vec::new(), HeaderMap::new());
        ws_request_edits(&offered, &mut remove, &mut set);
        (remove, set)
    }

    #[test]
    fn ws_forwards_protocols_without_bearer() {
        let (remove, set) = edits(&["kn.realtime.v2, kn.bearer.t1", "kn.realtime.v1"]);
        assert!(remove.contains(&SEC_WEBSOCKET_PROTOCOL));
        let forwarded: Vec<_> = set.get_all(SEC_WEBSOCKET_PROTOCOL).iter().collect();
        assert_eq!(forwarded, ["kn.realtime.v2, kn.realtime.v1"]);
        assert!(!format!("{set:?}").contains("t1"));
    }

    #[test]
    fn ws_without_other_protocols_forwards_none() {
        let (remove, set) = edits(&["kn.bearer.t1"]);
        assert!(remove.contains(&SEC_WEBSOCKET_PROTOCOL));
        assert!(!set.contains_key(SEC_WEBSOCKET_PROTOCOL));
    }

    #[test]
    fn ws_sets_the_upgrade_and_drops_extensions() {
        let (remove, set) = edits(&["kn.realtime.v1"]);
        assert!(remove.contains(&SEC_WEBSOCKET_EXTENSIONS));
        assert!(!set.contains_key(SEC_WEBSOCKET_EXTENSIONS));
        assert_eq!(set[UPGRADE], "websocket");
        assert_eq!(set[CONNECTION], "Upgrade");
    }
}
