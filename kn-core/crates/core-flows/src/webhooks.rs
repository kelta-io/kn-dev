//! Inbound webhooks (spec p3/14): the pure parts of the receiver `POST /{slug}/hooks/{flow}`.
//! kn-core's receiver (`kn_core::webhooks`) reads the request, the settings and the database, and
//! calls these in the spec's order:
//!
//! 1. C7, the request alone: [`body_cap`] (`413`), then [`media_type`] (`415`);
//! 2. C8 (a), the headers: [`signature::parse`];
//! 3. C8 (d), inside the vault's capability: [`signature::verify`];
//! 4. C9, after authentication: [`input`] (`400`, I-JSON object);
//! 5. C12, the run state: [`trigger`].

pub mod signature;

use std::collections::BTreeSet;
use std::fmt;

use serde::de::{DeserializeSeed, Deserializer, Error as _, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value, json};

/// The trigger type key (C1).
pub const TRIGGER_TYPE: &str = "webhook";
/// The credential type of its secret (C2).
pub const SECRET_TYPE: &str = "webhook-secret";

/// `flows.webhook.max-body-bytes` (C7).
pub const MAX_BODY_BYTES: &str = "flows.webhook.max-body-bytes";
/// `flows.webhook.tolerance-seconds` (C8 a).
pub const TOLERANCE_SECONDS: &str = "flows.webhook.tolerance-seconds";
/// `flows.webhook.max-concurrent-verifications` (C8 b).
pub const MAX_CONCURRENT_VERIFICATIONS: &str = "flows.webhook.max-concurrent-verifications";
/// `flows.webhook.max-queued-runs` (C9).
pub const MAX_QUEUED_RUNS: &str = "flows.webhook.max-queued-runs";

/// The room `$.trigger` and `$.run` take in a run state (C7).
pub const STATE_ROOM: u64 = 4096;

/// C7: the largest body the receiver takes, the smaller of `flows.webhook.max-body-bytes` and
/// `flows.run.max-state-bytes` less [`STATE_ROOM`].
pub fn body_cap(max_body_bytes: u64, max_state_bytes: u64) -> u64 {
    max_body_bytes.min(max_state_bytes.saturating_sub(STATE_ROOM))
}

/// C7: whether a request with these `Content-Type` and `Content-Encoding` values is taken: one
/// `Content-Type` of `application/json` or `application/*+json` (parameters ignored, case
/// ignored), and no `Content-Encoding` but `identity`. The receiver has no decompression layer:
/// the signature covers the octets as received.
pub fn media_type(content_types: &[&[u8]], content_encodings: &[&[u8]]) -> bool {
    let [content_type] = content_types else {
        return false;
    };
    let Ok(content_type) = std::str::from_utf8(content_type) else {
        return false;
    };
    let essence = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim_matches([' ', '\t'])
        .to_ascii_lowercase();
    let json = match essence.split_once('/') {
        Some(("application", "json")) => true,
        Some(("application", subtype)) => subtype
            .strip_suffix("+json")
            .is_some_and(|name| !name.is_empty() && name.bytes().all(token_char)),
        _ => false,
    };
    let identity = content_encodings.iter().all(|value| {
        std::str::from_utf8(value).is_ok_and(|text| {
            text.split(',')
                .all(|coding| coding.trim_matches([' ', '\t']).eq_ignore_ascii_case("identity"))
        })
    });
    json && identity
}

fn token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&b)
}

/// Why a body is not a run's input (C9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotInput {
    /// A byte-order mark, invalid UTF-8, invalid JSON, a duplicate member name or a lone
    /// surrogate: not I-JSON (RFC 7493).
    NotIJson,
    /// I-JSON, but not an object.
    NotAnObject,
}

/// C9: the body as the run's `$.input`: an I-JSON (RFC 7493) object, UTF-8 without a byte-order
/// mark and without duplicate member names.
pub fn input(body: &[u8]) -> Result<Value, NotInput> {
    if body.starts_with(&[0xef, 0xbb, 0xbf]) {
        return Err(NotInput::NotIJson);
    }
    let text = std::str::from_utf8(body).map_err(|_| NotInput::NotIJson)?;
    let mut deserializer = serde_json::Deserializer::from_str(text);
    let value = Strict.deserialize(&mut deserializer).map_err(|_| NotInput::NotIJson)?;
    deserializer.end().map_err(|_| NotInput::NotIJson)?;
    match value {
        Value::Object(_) => Ok(value),
        _ => Err(NotInput::NotAnObject),
    }
}

/// A JSON value that refuses a duplicate member name at any depth.
struct Strict;

impl<'de> DeserializeSeed<'de> for Strict {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Strict {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(Value::from(v))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(Value::from(v))
    }

    fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Value, E> {
        serde_json::Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| E::custom("a number outside IEEE 754"))
    }

    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_owned()))
    }

    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element_seed(Strict)? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut seen = BTreeSet::new();
        let mut members = Map::new();
        while let Some(name) = map.next_key::<String>()? {
            if !seen.insert(name.clone()) {
                return Err(A::Error::custom("a duplicate member name"));
            }
            let value = map.next_value_seed(Strict)?;
            members.insert(name, value);
        }
        Ok(Value::Object(members))
    }
}

/// C12: `$.trigger` of a webhook run: `{type, webhookId, sentAt, receivedAt}`, `sentAt` the
/// delivery's timestamp and `receivedAt` the receiver's clock, both RFC 3339. No header and no
/// query string joins it.
pub fn trigger(webhook_id: &str, sent_at: jiff::Timestamp, received_at: jiff::Timestamp) -> Value {
    json!({
        "type": TRIGGER_TYPE,
        "webhookId": webhook_id,
        "sentAt": sent_at.to_string(),
        "receivedAt": received_at.to_string(),
    })
}

/// C14: a flow's computed `webhookUrl`, `<public base URL>/<slug>/hooks/<name>` for a webhook
/// flow; `None` for any other trigger and while the base URL (`platform.public-base-url`) is
/// blank. A slug and a flow name are URL-safe by their grammars.
pub fn webhook_url(public_base_url: &str, slug: &str, name: &str, trigger_type: Option<&str>) -> Option<String> {
    let base = public_base_url.trim().trim_end_matches('/');
    if base.is_empty() || trigger_type != Some(TRIGGER_TYPE) {
        return None;
    }
    Some(format!("{base}/{slug}/hooks/{name}"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn webhook_url_is_null_without_a_public_base_url() {
        assert_eq!(webhook_url("", "acme", "orders", Some("webhook")), None);
        assert_eq!(webhook_url("  ", "acme", "orders", Some("webhook")), None);
        assert_eq!(
            webhook_url("https://app.example.com/", "acme", "orders", Some("webhook")).as_deref(),
            Some("https://app.example.com/acme/hooks/orders")
        );
        assert_eq!(
            webhook_url("https://app.example.com", "acme", "orders", Some("manual")),
            None
        );
        assert_eq!(webhook_url("https://app.example.com", "acme", "orders", None), None);
    }

    #[test]
    fn the_cap_is_the_smaller_of_the_setting_and_the_state_room() {
        // The defaults: 131072 against 1 MiB of state.
        assert_eq!(body_cap(131_072, 1_048_576), 131_072);
        // A small state cap wins, less the room `$.trigger` and `$.run` take.
        assert_eq!(body_cap(131_072, 65_536), 65_536 - 4096);
        assert_eq!(body_cap(1_048_576, 1_048_576), 1_048_576 - 4096);
        // Never below zero.
        assert_eq!(body_cap(1024, 1000), 0);
    }

    #[test]
    fn a_compressed_body_is_415() {
        let json: &[&[u8]] = &[b"application/json"];
        assert!(media_type(json, &[]));
        assert!(media_type(json, &[b"identity"]));
        assert!(media_type(json, &[b" Identity "]));
        for coding in [&b"gzip"[..], b"deflate", b"br", b"zstd", b"identity, gzip", b""] {
            assert!(!media_type(json, &[coding]), "{:?}", String::from_utf8_lossy(coding));
        }
        assert!(!media_type(json, &[b"identity", b"gzip"]));
    }

    #[test]
    fn only_json_media_types_are_taken() {
        for taken in [
            &b"application/json"[..],
            b"Application/JSON; charset=utf-8",
            b"application/cloudevents+json",
            b"application/vnd.example.event+json;v=2",
        ] {
            assert!(media_type(&[taken], &[]), "{:?}", String::from_utf8_lossy(taken));
        }
        for refused in [
            &b"text/json"[..],
            b"application/x-www-form-urlencoded",
            b"application/+json",
            b"application/jsonp",
            b"",
            b"multipart/form-data",
        ] {
            assert!(!media_type(&[refused], &[]), "{:?}", String::from_utf8_lossy(refused));
        }
        assert!(!media_type(&[], &[]));
        assert!(!media_type(&[b"application/json", b"application/json"], &[]));
    }

    #[test]
    fn a_body_that_is_not_i_json_is_400() {
        assert_eq!(input(br#"{"a": 1, "b": {"c": [1, 2]}}"#).unwrap()["b"]["c"][1], 2);
        assert_eq!(input(b"\xef\xbb\xbf{}"), Err(NotInput::NotIJson));
        assert_eq!(input(b"{\"a\": \"\xff\"}"), Err(NotInput::NotIJson));
        assert_eq!(input(br#"{"a": 1, "a": 2}"#), Err(NotInput::NotIJson));
        assert_eq!(input(br#"{"b": {"a": 1, "a": 2}}"#), Err(NotInput::NotIJson));
        assert_eq!(input(br#"{"b": [{"a": 1, "a": 2}]}"#), Err(NotInput::NotIJson));
        assert_eq!(input(br#"{"a": "\ud800"}"#), Err(NotInput::NotIJson));
        assert_eq!(input(br#"{"a": 1} x"#), Err(NotInput::NotIJson));
        assert_eq!(input(b""), Err(NotInput::NotIJson));
        assert_eq!(input(b"[1]"), Err(NotInput::NotAnObject));
        assert_eq!(input(b"\"text\""), Err(NotInput::NotAnObject));
        assert_eq!(input(b"null"), Err(NotInput::NotAnObject));
    }

    #[test]
    fn the_trigger_names_the_delivery_and_both_times() {
        let sent = jiff::Timestamp::from_second(1_614_265_330).unwrap();
        let received = jiff::Timestamp::from_second(1_614_265_331).unwrap();
        assert_eq!(
            trigger("msg_1", sent, received),
            json!({
                "type": "webhook",
                "webhookId": "msg_1",
                "sentAt": "2021-02-25T15:02:10Z",
                "receivedAt": "2021-02-25T15:02:11Z",
            })
        );
    }
}
