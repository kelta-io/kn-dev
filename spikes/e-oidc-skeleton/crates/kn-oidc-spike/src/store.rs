//! In-memory state. Each map stands in for a real store (RESULT.md §6):
//!
//! | here | Kelta Next |
//! |---|---|
//! | `pending` | NATS KV bucket, TTL = pending-login setting |
//! | `sessions` | NATS KV bucket (spike h), idle TTL, revocation watch |
//! | `codes` | NATS KV with TTL, or a Postgres row; single use needs compare-and-swap |
//! | `access` / `refresh` / `families` | identity's private Postgres schema |
//!
//! Bearer values (codes, refresh tokens) are stored by SHA-256 key, never as-is.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::authorize::AuthorizationRequest;
use crate::claims::ClaimsRequest;
use crate::util::{now, random_token, token_key};

#[derive(Debug, Clone)]
pub struct Session {
    pub sid: String,
    pub sub: String,
    /// Milliseconds, so `max_age` decisions are not rounded.
    pub auth_time_ms: i64,
    pub expires_at: i64,
}

impl Session {
    pub fn auth_time(&self) -> i64 {
        self.auth_time_ms / 1000
    }
}

#[derive(Debug, Clone)]
pub struct PendingLogin {
    pub request: AuthorizationRequest,
    pub expires_at: i64,
}

/// What a code or a refresh token stands for.
#[derive(Debug, Clone)]
pub struct Grant {
    pub client_id: String,
    pub sub: String,
    pub scope: Vec<String>,
    pub auth_time: i64,
    pub sid: String,
    pub claims: ClaimsRequest,
    /// `acr` to put in ID tokens, when the request asked for one.
    pub acr: Option<String>,
    /// One family per authorization code. Every token minted from that code or its refresh
    /// chain carries it, so revoking the family revokes them all.
    pub family: String,
}

#[derive(Debug, Clone)]
pub struct CodeRecord {
    pub grant: Grant,
    pub redirect_uri: String,
    pub nonce: Option<String>,
    pub code_challenge: Option<String>,
    pub expires_at: i64,
    pub used: bool,
}

#[derive(Debug, Clone)]
pub struct AccessRecord {
    pub grant: Grant,
    pub expires_at: i64,
}

#[derive(Debug, Clone)]
pub struct RefreshRecord {
    pub grant: Grant,
    pub expires_at: i64,
    pub used: bool,
}

pub enum Redeem {
    Ok(Box<CodeRecord>),
    Missing,
    Expired,
    /// Second use: the family has been revoked as a side effect (RFC 6749 4.1.2).
    Reused,
    /// The caller's check failed (client, redirect URI, PKCE); the code stays unused.
    Rejected(&'static str),
}

pub enum Rotate {
    Ok(Box<RefreshRecord>),
    Missing,
    Expired,
    Revoked,
    /// A rotated-out token came back: the family has been revoked (RFC 9700 4.14.2).
    Reused,
}

#[derive(Default)]
pub struct MemoryStore {
    pending: Mutex<HashMap<String, PendingLogin>>,
    sessions: Mutex<HashMap<String, Session>>,
    codes: Mutex<HashMap<String, CodeRecord>>,
    access: Mutex<HashMap<String, AccessRecord>>,
    refresh: Mutex<HashMap<String, RefreshRecord>>,
    revoked_families: Mutex<HashMap<String, i64>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl MemoryStore {
    // ── sign-in in progress ──────────────────────────────────────────────────────────────

    pub fn put_pending(&self, request: AuthorizationRequest, ttl: i64) -> String {
        let id = random_token();
        lock(&self.pending).insert(
            id.clone(),
            PendingLogin {
                request,
                expires_at: now() + ttl,
            },
        );
        id
    }

    pub fn get_pending(&self, id: &str) -> Option<PendingLogin> {
        let mut m = lock(&self.pending);
        match m.get(id) {
            Some(p) if p.expires_at > now() => Some(p.clone()),
            Some(_) => {
                m.remove(id);
                None
            }
            None => None,
        }
    }

    pub fn take_pending(&self, id: &str) -> Option<PendingLogin> {
        lock(&self.pending)
            .remove(id)
            .filter(|p| p.expires_at > now())
    }

    // ── sessions ─────────────────────────────────────────────────────────────────────────

    pub fn create_session(&self, sub: &str, auth_time_ms: i64, ttl: i64) -> Session {
        let s = Session {
            sid: random_token(),
            sub: sub.to_owned(),
            auth_time_ms,
            expires_at: now() + ttl,
        };
        lock(&self.sessions).insert(s.sid.clone(), s.clone());
        s
    }

    /// Look up a live session and extend its idle timeout.
    pub fn touch_session(&self, sid: &str, ttl: i64) -> Option<Session> {
        let mut m = lock(&self.sessions);
        let t = now();
        match m.get_mut(sid) {
            Some(s) if s.expires_at > t => {
                s.expires_at = t + ttl;
                Some(s.clone())
            }
            Some(_) => {
                m.remove(sid);
                None
            }
            None => None,
        }
    }

    pub fn end_session(&self, sid: &str) {
        lock(&self.sessions).remove(sid);
    }

    // ── authorization codes ──────────────────────────────────────────────────────────────

    pub fn put_code(&self, record: CodeRecord) -> String {
        let code = random_token();
        lock(&self.codes).insert(token_key(&code), record);
        code
    }

    /// Single use: the first redeem that passes `check` marks the code used and returns it;
    /// any later redeem revokes the family and reports `Reused`. The used record is kept until
    /// it expires so reuse stays detectable.
    pub fn redeem_code(
        &self,
        code: &str,
        check: impl FnOnce(&CodeRecord) -> Result<(), &'static str>,
    ) -> Redeem {
        let key = token_key(code);
        let mut m = lock(&self.codes);
        let Some(rec) = m.get_mut(&key) else {
            return Redeem::Missing;
        };
        if rec.used {
            let family = rec.grant.family.clone();
            drop(m);
            self.revoke_family(&family);
            return Redeem::Reused;
        }
        if rec.expires_at <= now() {
            m.remove(&key);
            return Redeem::Expired;
        }
        if let Err(why) = check(rec) {
            return Redeem::Rejected(why);
        }
        rec.used = true;
        Redeem::Ok(Box::new(rec.clone()))
    }

    // ── tokens ───────────────────────────────────────────────────────────────────────────

    pub fn put_access(&self, jti: &str, record: AccessRecord) {
        lock(&self.access).insert(jti.to_owned(), record);
    }

    /// A live, unrevoked access token by its `jti`.
    pub fn access(&self, jti: &str) -> Option<AccessRecord> {
        let rec = lock(&self.access).get(jti).cloned()?;
        if rec.expires_at <= now() || self.family_revoked(&rec.grant.family) {
            return None;
        }
        Some(rec)
    }

    pub fn put_refresh(&self, record: RefreshRecord) -> String {
        let token = random_token();
        lock(&self.refresh).insert(token_key(&token), record);
        token
    }

    /// Refresh-token rotation: a token works once; presenting it again revokes its family.
    pub fn rotate_refresh(&self, token: &str, client_id: &str) -> Rotate {
        let key = token_key(token);
        let mut m = lock(&self.refresh);
        let Some(rec) = m.get_mut(&key) else {
            return Rotate::Missing;
        };
        if rec.grant.client_id != client_id {
            // Not this client's token: say nothing about it (RFC 6749 6).
            return Rotate::Missing;
        }
        let family = rec.grant.family.clone();
        if rec.used {
            drop(m);
            self.revoke_family(&family);
            return Rotate::Reused;
        }
        if rec.expires_at <= now() {
            m.remove(&key);
            return Rotate::Expired;
        }
        rec.used = true;
        let out = rec.clone();
        drop(m);
        if self.family_revoked(&family) {
            return Rotate::Revoked;
        }
        Rotate::Ok(Box::new(out))
    }

    pub fn revoke_family(&self, family: &str) {
        lock(&self.revoked_families).insert(family.to_owned(), now());
    }

    pub fn family_revoked(&self, family: &str) -> bool {
        lock(&self.revoked_families).contains_key(family)
    }

    /// Drop expired entries. A real store does this with TTLs.
    pub fn sweep(&self) {
        let t = now();
        lock(&self.pending).retain(|_, v| v.expires_at > t);
        lock(&self.sessions).retain(|_, v| v.expires_at > t);
        lock(&self.codes).retain(|_, v| v.expires_at > t);
        lock(&self.access).retain(|_, v| v.expires_at > t);
        lock(&self.refresh).retain(|_, v| v.expires_at > t);
    }
}
