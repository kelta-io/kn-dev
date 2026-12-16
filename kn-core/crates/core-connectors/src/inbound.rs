//! Inbound matching (spec p10/16 R22, R23): the pointers into a verified body, the status map and
//! what a message does to the request it names.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::status::Status;

/// What a mapped vendor status means.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Mapped {
    /// The request succeeded.
    Succeeded,
    /// The request failed.
    Failed,
    /// A progress notice.
    Pending,
}

/// The connector's `inbound` member, the parts the match reads.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Matching {
    /// Pointer to the vendor's delivery id.
    #[serde(default)]
    pub event_id_path: Option<String>,
    /// Pointer to the external reference.
    pub reference_path: String,
    /// Pointer to the vendor status.
    #[serde(default)]
    pub status_path: Option<String>,
    /// Vendor value to mapped status.
    #[serde(default)]
    pub status_map: BTreeMap<String, Mapped>,
}

/// What the verified body said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// The delivery id (the SHA-256 of the body when the pointer finds nothing).
    pub event_id: String,
    /// The external reference, when found.
    pub reference: Option<String>,
    /// The vendor's status text, when found.
    pub status_raw: Option<String>,
    /// Its mapping, when it has one.
    pub mapped: Option<Mapped>,
}

fn text_at(body: &Value, pointer: &str) -> Option<String> {
    match body.pointer(pointer)? {
        Value::String(s) if !s.is_empty() && s.len() <= 500 => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

impl Matching {
    /// R22: reads the event from a verified body.
    pub fn read(&self, body: &Value, raw: &[u8]) -> Event {
        let event_id = self
            .event_id_path
            .as_deref()
            .and_then(|p| text_at(body, p))
            .unwrap_or_else(|| Sha256::digest(raw).iter().map(|b| format!("{b:02x}")).collect());
        let status_raw = self.status_path.as_deref().and_then(|p| text_at(body, p));
        let mapped = status_raw.as_ref().and_then(|s| self.status_map.get(s)).copied();
        Event {
            event_id,
            reference: text_at(body, &self.reference_path),
            status_raw,
            mapped,
        }
    }
}

/// What the event does (R22, R23).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// No request has this reference: stored as an orphan, answered `202`.
    Orphan,
    /// The request is terminal: stored `ignored`, nothing changes.
    Ignored,
    /// A progress notice, or a status with no mapping: stored, nothing changes.
    NoChange,
    /// The request moves to this status.
    Apply(Status),
}

/// R22, R23: `request` is the status of the non-terminal request with this reference, or of the
/// terminal one the reference names; `None` when no request has it.
pub fn decide(event: &Event, request: Option<Status>) -> Decision {
    let Some(status) = request else { return Decision::Orphan };
    if status.is_terminal() {
        return Decision::Ignored;
    }
    let to = match event.mapped {
        Some(Mapped::Succeeded) => Status::Succeeded,
        Some(Mapped::Failed) => Status::Failed,
        Some(Mapped::Pending) | None => return Decision::NoChange,
    };
    if status.can_move_to(to) {
        Decision::Apply(to)
    } else {
        Decision::NoChange
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn matching() -> Matching {
        serde_json::from_value(json!({
            "eventIdPath": "/id", "referencePath": "/data/ref", "statusPath": "/data/state",
            "statusMap": {"done": "SUCCEEDED", "rejected": "FAILED", "working": "PENDING"}}))
        .unwrap()
    }

    /// R22: the pointers, the map, and the SHA-256 fallback for a missing delivery id.
    #[test]
    fn reads_the_event() {
        let body = json!({"id": "e1", "data": {"ref": "r-9", "state": "done"}});
        let event = matching().read(&body, b"x");
        assert_eq!(
            (event.event_id.as_str(), event.reference.as_deref()),
            ("e1", Some("r-9"))
        );
        assert_eq!(event.mapped, Some(Mapped::Succeeded));
        let none = matching().read(&json!({"data": {"ref": 7, "state": "weird"}}), b"{raw}");
        assert_eq!(none.event_id.len(), 64);
        assert_eq!(none.reference.as_deref(), Some("7"));
        assert_eq!((none.status_raw.as_deref(), none.mapped), (Some("weird"), None));
    }

    /// R22, R23: orphan, ignored, no change, apply.
    #[test]
    fn decisions() {
        let ev = |mapped| Event {
            event_id: "e".into(),
            reference: Some("r".into()),
            status_raw: None,
            mapped,
        };
        assert_eq!(decide(&ev(Some(Mapped::Succeeded)), None), Decision::Orphan);
        assert_eq!(
            decide(&ev(Some(Mapped::Succeeded)), Some(Status::Succeeded)),
            Decision::Ignored
        );
        assert_eq!(
            decide(&ev(Some(Mapped::Pending)), Some(Status::Pending)),
            Decision::NoChange
        );
        assert_eq!(decide(&ev(None), Some(Status::Pending)), Decision::NoChange);
        assert_eq!(
            decide(&ev(Some(Mapped::Failed)), Some(Status::Pending)),
            Decision::Apply(Status::Failed)
        );
        assert_eq!(
            decide(&ev(Some(Mapped::Succeeded)), Some(Status::Unknown)),
            Decision::Apply(Status::Succeeded)
        );
        // A message cannot finish a request that has not been sent.
        assert_eq!(
            decide(&ev(Some(Mapped::Succeeded)), Some(Status::Queued)),
            Decision::NoChange
        );
    }
}
