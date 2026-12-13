//! The message protocol `kn.realtime.v1` (kn-protocol `asyncapi/realtime.v1.yaml`,
//! `schemas/realtime/realtime-{client,server}-message.v1.schema.json`; spec p2/02 → Messages):
//! one JSON object per text frame, named by its `type`.

use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The subprotocol a client must offer and core selects (spec p2/02 C20).
pub const SUBPROTOCOL: &str = "kn.realtime.v1";

/// The handshake's refusal detail when [`SUBPROTOCOL`] is not offered.
pub const SUBPROTOCOL_REQUIRED: &str = "Subprotocol kn.realtime.v1 required";

/// The close codes (spec p2/02 → Close codes).
pub mod close {
    /// The client closed.
    pub const NORMAL: u16 = 1000;
    /// A binary frame.
    pub const UNSUPPORTED: u16 = 1003;
    /// Over `realtime.socket.client-messages-per-minute`.
    pub const POLICY: u16 = 1008;
    /// A frame over `realtime.socket.max-message-bytes`.
    pub const TOO_BIG: u16 = 1009;
    /// An internal error.
    pub const INTERNAL: u16 = 1011;
    /// The replica is shutting down.
    pub const RESTART: u16 = 1012;
    /// A connection limit, or a subscribe whose scope kept changing while it was decided.
    pub const TRY_AGAIN_LATER: u16 = 1013;
    /// Re-authenticate: expired or revoked token, user not `ACTIVE` or without `API_ACCESS`,
    /// tenant not routable.
    pub const REAUTHENTICATE: u16 = 4001;
}

/// `code` of a malformed message.
pub const INVALID_MESSAGE: &str = "INVALID_MESSAGE";
/// `code` of a message whose `type` is unknown.
pub const UNKNOWN_TYPE: &str = "UNKNOWN_TYPE";
/// `code` over `realtime.socket.max-subscriptions`.
pub const SUBSCRIPTION_LIMIT: &str = "SUBSCRIPTION_LIMIT";
/// `code` of a list read's `404`.
pub const NOT_FOUND: &str = "NOT_FOUND";
/// `code` of a list read's `403`.
pub const FORBIDDEN: &str = "FORBIDDEN";

/// A client message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientMessage {
    /// `{"type":"subscribe","collection":…}`.
    Subscribe(String),
    /// `{"type":"unsubscribe","collection":…}`.
    Unsubscribe(String),
    /// `{"type":"view.subscribe","subscriptionId":…,"view":…}` (spec p2/29).
    ViewSubscribe {
        /// A fresh id per attempt.
        subscription: Uuid,
        /// The view's natural key.
        view: String,
    },
    /// `{"type":"view.unsubscribe","subscriptionId":…}`.
    ViewUnsubscribe(Uuid),
}

/// An `error` message: what a client branches on (`code`), for people (`detail`), and the
/// collection it concerns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorMessage {
    /// One of the five codes.
    pub code: &'static str,
    /// The text.
    pub detail: String,
    /// The collection the failed request named.
    pub collection: Option<String>,
}

impl ErrorMessage {
    fn invalid(detail: &str) -> Self {
        Self {
            code: INVALID_MESSAGE,
            detail: detail.to_owned(),
            collection: None,
        }
    }

    /// A `view.subscribe` that reuses a subscription id.
    pub fn invalid_id() -> Self {
        Self::invalid("A subscriptionId is used once per socket")
    }

    /// A `view.subscribe` over `realtime.socket.max-subscriptions`.
    pub fn watch_limit() -> Self {
        Self {
            code: SUBSCRIPTION_LIMIT,
            detail: "Too many subscriptions".to_owned(),
            collection: None,
        }
    }

    /// The message's JSON text.
    pub fn text(&self) -> String {
        let mut object = Map::new();
        object.insert("type".into(), json!("error"));
        object.insert("code".into(), json!(self.code));
        object.insert("detail".into(), json!(self.detail));
        if let Some(collection) = &self.collection {
            object.insert("collection".into(), json!(collection));
        }
        Value::Object(object).to_string()
    }
}

/// Parses one text frame. Unknown members are ignored.
pub fn parse(text: &str) -> Result<ClientMessage, ErrorMessage> {
    let Ok(Value::Object(object)) = serde_json::from_str::<Value>(text) else {
        return Err(ErrorMessage::invalid("Message must be a JSON object"));
    };
    let Some(Value::String(kind)) = object.get("type") else {
        return Err(ErrorMessage::invalid("Member type must be a string"));
    };
    let collection = || match object.get("collection") {
        Some(Value::String(name)) if !name.is_empty() => Ok(name.clone()),
        _ => Err(ErrorMessage::invalid("Member collection must be a non-empty string")),
    };
    let subscription = || match object
        .get("subscriptionId")
        .and_then(Value::as_str)
        .map(Uuid::parse_str)
    {
        Some(Ok(id)) if !id.is_nil() => Ok(id),
        _ => Err(ErrorMessage::invalid("Member subscriptionId must be a non-nil UUID")),
    };
    match kind.as_str() {
        "subscribe" => Ok(ClientMessage::Subscribe(collection()?)),
        "unsubscribe" => Ok(ClientMessage::Unsubscribe(collection()?)),
        "view.subscribe" => {
            let view = match object.get("view") {
                Some(Value::String(name)) if is_view_key(name) => name.clone(),
                _ => return Err(ErrorMessage::invalid("Member view must be a view key")),
            };
            Ok(ClientMessage::ViewSubscribe {
                subscription: subscription()?,
                view,
            })
        }
        "view.unsubscribe" => Ok(ClientMessage::ViewUnsubscribe(subscription()?)),
        other => Err(ErrorMessage {
            code: UNKNOWN_TYPE,
            detail: format!("Unknown message type: {other}"),
            collection: None,
        }),
    }
}

fn is_view_key(name: &str) -> bool {
    let segment = |s: &str| {
        s.starts_with(|c: char| c.is_ascii_lowercase())
            && s.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    name.len() <= 100 && name.contains('.') && name.split('.').all(segment)
}

/// `{"type":"subscribed","collection":…}`.
pub fn subscribed(collection: &str) -> String {
    json!({"type": "subscribed", "collection": collection}).to_string()
}

/// `{"type":"unsubscribed","collection":…}`.
pub fn unsubscribed(collection: &str) -> String {
    json!({"type": "unsubscribed", "collection": collection}).to_string()
}

/// `{"type":"manifest.changed"}` (spec p2/33 R26): re-read the manifest. It carries nothing else.
pub fn manifest_changed() -> String {
    json!({ "type": "manifest.changed" }).to_string()
}

/// `{"type":"resync"}`.
pub fn resync() -> String {
    json!({"type": "resync"}).to_string()
}

/// `{"type":"error","code":"SUBSCRIPTION_LIMIT",…}`.
pub fn subscription_limit(collection: &str) -> ErrorMessage {
    ErrorMessage {
        code: SUBSCRIPTION_LIMIT,
        detail: "Subscription limit reached".into(),
        collection: Some(collection.to_owned()),
    }
}

/// A record change as the socket sends it: five members, no record data (spec p2/02 C2).
pub fn record_changed(collection: &str, change_type: &str, record_id: &str, timestamp: &str) -> String {
    json!({
        "type": "record.changed",
        "collection": collection,
        "changeType": change_type,
        "recordId": record_id,
        "timestamp": timestamp,
    })
    .to_string()
}

/// An event's timestamp as the socket sends it: RFC 3339 in UTC, milliseconds.
pub fn timestamp(t: jiff::Timestamp) -> String {
    t.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn error(text: &str) -> (String, String) {
        let e = parse(text).unwrap_err();
        (e.code.to_owned(), e.detail)
    }

    /// R8, C6: each malformed message has its code and detail; unknown members are ignored.
    #[test]
    fn parse_errors_keep_todays_texts() {
        let invalid = |d: &str| (INVALID_MESSAGE.to_owned(), d.to_owned());
        for text in ["not json", "[1]", "\"subscribe\"", "null", "3"] {
            assert_eq!(error(text), invalid("Message must be a JSON object"), "{text}");
        }
        for text in ["{}", r#"{"type": 1}"#, r#"{"type": null}"#] {
            assert_eq!(error(text), invalid("Member type must be a string"), "{text}");
        }
        for text in [
            r#"{"type": "subscribe"}"#,
            r#"{"type": "subscribe", "collection": ""}"#,
            r#"{"type": "unsubscribe", "collection": 3}"#,
        ] {
            assert_eq!(
                error(text),
                invalid("Member collection must be a non-empty string"),
                "{text}"
            );
        }
        for kind in ["presence.join", "chat.join", "ping", "Subscribe"] {
            assert_eq!(
                error(&json!({"type": kind, "collection": "x"}).to_string()),
                (UNKNOWN_TYPE.to_owned(), format!("Unknown message type: {kind}"))
            );
        }
        assert_eq!(
            parse(r#"{"type": "subscribe", "collection": "orders", "extra": true}"#),
            Ok(ClientMessage::Subscribe("orders".into()))
        );
        assert_eq!(
            parse(r#"{"collection": "orders", "type": "unsubscribe"}"#),
            Ok(ClientMessage::Unsubscribe("orders".into()))
        );
    }

    /// C2: a change has exactly `type`, `collection`, `changeType`, `recordId` and `timestamp`.
    #[test]
    fn record_changed_has_exactly_five_members() {
        let t: jiff::Timestamp = "2026-11-02T10:15:30.123456Z".parse().unwrap();
        let text = record_changed(
            "orders",
            "UPDATED",
            "0195a1b2-0000-7000-8000-000000000001",
            &timestamp(t),
        );
        let value: Value = serde_json::from_str(&text).unwrap();
        let keys: Vec<&str> = value.as_object().unwrap().keys().map(String::as_str).collect();
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, ["changeType", "collection", "recordId", "timestamp", "type"]);
        assert_eq!(value["type"], "record.changed");
        assert_eq!(value["timestamp"], "2026-11-02T10:15:30.123Z");
    }

    /// Kn-dev spec p9/05 R22: a change names no node, whatever binding hears it.
    #[test]
    fn record_changed_carries_no_node() {
        let text = record_changed("orders", "CREATED", "id-1", "2026-11-02T10:15:30.123Z");
        let value: Value = serde_json::from_str(&text).unwrap();
        for member in ["orgNode", "orgNodeId", "org_node_id", "node"] {
            assert!(value.get(member).is_none(), "{member} in {text}");
        }
    }

    /// The error message carries `collection` only when it concerns one.
    #[test]
    fn error_carries_its_collection() {
        let limit: Value = serde_json::from_str(&subscription_limit("orders").text()).unwrap();
        assert_eq!(
            limit,
            json!({"type": "error", "code": "SUBSCRIPTION_LIMIT", "detail": "Subscription limit reached", "collection": "orders"})
        );
        let invalid: Value = serde_json::from_str(&parse("[]").unwrap_err().text()).unwrap();
        assert!(invalid.get("collection").is_none());
    }
}
