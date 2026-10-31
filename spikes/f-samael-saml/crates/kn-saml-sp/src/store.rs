//! In-memory stores. Kelta Next: NATS KV (sessions already live there), with `create`
//! (insert-if-absent) for the replay cache so two pods cannot both accept one assertion.

use crate::mapping::MappedUser;
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const PENDING_TTL: Duration = Duration::from_secs(600);

#[derive(Debug, Clone)]
pub struct PendingAuthn {
    pub id: String,
    pub reg: String,
    pub relay_state: String,
    pub return_to: String,
    pub expires: Instant,
}

#[derive(Debug, Clone, Serialize)]
pub struct Session {
    pub sid: String,
    pub reg: String,
    pub name_id: String,
    pub name_id_format: Option<String>,
    pub session_index: Option<String>,
    pub assertion_id: String,
    pub encrypted_assertion: bool,
    pub user: MappedUser,
}

#[derive(Debug, Clone)]
pub struct PendingLogout {
    pub id: String,
    pub reg: String,
    pub post_logout: Option<String>,
    pub expires: Instant,
}

#[derive(Default)]
pub struct Stores {
    pending_authn: Mutex<HashMap<String, PendingAuthn>>,
    sessions: Mutex<HashMap<String, Session>>,
    replay: Mutex<HashMap<(String, String), DateTime<Utc>>>,
    pending_logout: Mutex<HashMap<String, PendingLogout>>,
}

impl Stores {
    pub fn put_pending(&self, p: PendingAuthn) {
        let mut m = self.pending_authn.lock().expect("lock");
        let now = Instant::now();
        m.retain(|_, v| v.expires > now);
        m.insert(p.id.clone(), p);
    }

    /// Pending requests that this browser started (ids from its binding cookie) for `reg`.
    pub fn pending_for(&self, reg: &str, browser_ids: &[String]) -> Vec<PendingAuthn> {
        let m = self.pending_authn.lock().expect("lock");
        let now = Instant::now();
        browser_ids
            .iter()
            .filter_map(|id| m.get(id))
            .filter(|p| p.reg == reg && p.expires > now)
            .cloned()
            .collect()
    }

    pub fn take_pending(&self, id: &str) -> Option<PendingAuthn> {
        self.pending_authn.lock().expect("lock").remove(id)
    }

    /// True if the assertion id was not seen before (and records it).
    pub fn replay_insert(&self, issuer: &str, assertion_id: &str, until: DateTime<Utc>) -> bool {
        let mut m = self.replay.lock().expect("lock");
        let now = Utc::now();
        m.retain(|_, exp| *exp > now);
        let key = (issuer.to_string(), assertion_id.to_string());
        if m.contains_key(&key) {
            return false;
        }
        m.insert(key, until);
        true
    }

    pub fn put_session(&self, s: Session) {
        self.sessions.lock().expect("lock").insert(s.sid.clone(), s);
    }
    pub fn session(&self, sid: &str) -> Option<Session> {
        self.sessions.lock().expect("lock").get(sid).cloned()
    }
    pub fn remove_session(&self, sid: &str) -> Option<Session> {
        self.sessions.lock().expect("lock").remove(sid)
    }
    /// IdP-initiated logout: end the sessions of this subject at this registration.
    pub fn remove_subject(&self, reg: &str, name_id: &str, session_index: Option<&str>) -> usize {
        let mut m = self.sessions.lock().expect("lock");
        let before = m.len();
        m.retain(|_, s| {
            !(s.reg == reg
                && s.name_id == name_id
                && session_index.is_none_or(|i| s.session_index.as_deref() == Some(i)))
        });
        before - m.len()
    }
    pub fn session_count(&self) -> usize {
        self.sessions.lock().expect("lock").len()
    }

    pub fn put_logout(&self, l: PendingLogout) {
        let mut m = self.pending_logout.lock().expect("lock");
        let now = Instant::now();
        m.retain(|_, v| v.expires > now);
        m.insert(l.id.clone(), l);
    }
    pub fn take_logout(&self, id: &str) -> Option<PendingLogout> {
        self.pending_logout.lock().expect("lock").remove(id)
    }
}
