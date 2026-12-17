//! Browser sessions (spec p1/09a → Sessions; Q18): one cookie per tenant, named
//! `__Host-<cookie-name>-<tenant id>` on an `https` issuer and `<cookie-name>-<tenant id>` on a
//! loopback `http` one. Before sign-in it holds an anonymous id (256 bits); sign-in replaces it
//! with `<userId>.<new id>` and writes `u.<tenantId>.<userId>.<sha256(id)>` to
//! `KN_IDENTITY_SESSIONS`. `Secure` follows the issuer base's scheme, never a forwarded header.
//!
//! Spec p1/09b → Browser sessions: a session has two limits, the absolute `expiresAt` and the
//! idle limit (`identity.session.idle-timeout-seconds`, read when the session is used), both
//! checked on every read ([`read`]); the KV TTL, min(idle, `expiresAt` − now), is cleanup only.
//! Only the authorization endpoint touches a session ([`touch`]), at most once per tenth of the
//! idle limit, and a touch never brings back a key that is gone. Ending a session purges its key
//! unconditionally, under the user lock ([`purge`]); [`list`] finds a user's sessions.

use std::time::Duration;

use axum::http::HeaderMap;
use axum::http::header::COOKIE;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::settings::SameSite;
use crate::store::kv::{Bucket, Expires, KvError, KvStore, Read};
use crate::store::sql::UserLock;
use crate::util::sha256_hex;

/// The largest session value.
pub const SESSION_MAX_BYTES: usize = 4096;

/// The cookie of one tenant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookieSpec {
    /// The full name.
    pub name: String,
    /// `Secure` (and the `__Host-` prefix): the issuer base is `https`.
    pub secure: bool,
    /// `SameSite`.
    pub same_site: SameSite,
}

impl CookieSpec {
    /// The cookie of `tenant` for an issuer base that is `https` when `secure`.
    pub fn new(base_name: &str, tenant: Uuid, secure: bool, same_site: SameSite) -> Self {
        let name = if secure {
            format!("__Host-{base_name}-{tenant}")
        } else {
            format!("{base_name}-{tenant}")
        };
        Self {
            name,
            secure,
            same_site,
        }
    }

    /// The notice cookie's name (R9): the session cookie's plus `-notice`.
    pub fn notice_name(&self) -> String {
        format!("{}-notice", self.name)
    }

    fn attributes(&self, max_age: Duration) -> String {
        let mut out = format!(
            "; Path=/; Max-Age={}; HttpOnly; SameSite={}",
            max_age.as_secs(),
            self.same_site.as_str()
        );
        if self.secure {
            out.push_str("; Secure");
        }
        out
    }

    /// `Set-Cookie` of `value` for `max_age`.
    pub fn set(&self, value: &str, max_age: Duration) -> String {
        format!("{}={value}{}", self.name, self.attributes(max_age))
    }

    /// `Set-Cookie` of the notice (`expired`, `Max-Age=60`).
    pub fn set_notice(&self) -> String {
        format!(
            "{}=expired{}",
            self.notice_name(),
            self.attributes(Duration::from_secs(60))
        )
    }

    /// `Set-Cookie` that clears the notice.
    pub fn clear_notice(&self) -> String {
        format!("{}={}", self.notice_name(), self.attributes(Duration::ZERO))
    }
}

/// The value of the cookie `name`, if sent once.
pub fn read_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let mut found = None;
    for header in headers.get_all(COOKIE) {
        let Ok(text) = header.to_str() else { continue };
        for pair in text.split(';') {
            if let Some((k, v)) = pair.trim().split_once('=')
                && k == name
            {
                if found.is_some() {
                    return None;
                }
                found = Some(v.to_owned());
            }
        }
    }
    found
}

/// What the cookie holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CookieValue {
    /// An anonymous id.
    Anonymous(String),
    /// A signed-in session: the user and the session id.
    Session {
        /// The user.
        user: Uuid,
        /// The session id (never stored; its SHA-256 names the key).
        id: String,
    },
}

fn is_token(text: &str) -> bool {
    text.len() == 43
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Reads a cookie value; anything else is no cookie.
pub fn parse(value: &str) -> Option<CookieValue> {
    match value.split_once('.') {
        Some((user, id)) => {
            let user = Uuid::parse_str(user).ok()?;
            is_token(id).then(|| CookieValue::Session {
                user,
                id: id.to_owned(),
            })
        }
        None => is_token(value).then(|| CookieValue::Anonymous(value.to_owned())),
    }
}

/// The KV key of a session.
pub fn session_key(tenant: Uuid, user: Uuid, id: &str) -> String {
    format!("{}{}", user_prefix(tenant, user), sha256_hex(id.as_bytes()))
}

/// The key prefix of `user`'s sessions: `u.<tenantId>.<userId>.`.
pub fn user_prefix(tenant: Uuid, user: Uuid) -> String {
    format!("u.{tenant}.{user}.")
}

/// The user a session key of `tenant` names, if it is one.
pub fn user_of_key(tenant: Uuid, key: &str) -> Option<Uuid> {
    let rest = key.strip_prefix(&format!("u.{tenant}."))?;
    let (user, hash) = rest.split_once('.')?;
    (hash.len() == 64).then_some(())?;
    Uuid::parse_str(user).ok()
}

/// The browser binding of a pending request (C5): the SHA-256 of the cookie value.
pub fn binding(cookie_value: &str) -> String {
    sha256_hex(cookie_value.as_bytes())
}

/// A session in `KN_IDENTITY_SESSIONS`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    /// The public id the ID token's `sid` carries (UUIDv7; never the cookie value, C24).
    pub public_sid: Uuid,
    /// The sign-in time.
    pub auth_time: Timestamp,
    /// `password`.
    pub acr: Option<String>,
    /// The user type at sign-in.
    pub user_type: String,
    /// The database's `now()` at sign-in (spec 09b finding 2).
    pub created_at: Timestamp,
    /// The last use at the authorization endpoint (spec 09b → Browser sessions): the idle
    /// window runs from here.
    pub touched_at: Timestamp,
    /// The absolute end (C31).
    pub expires_at: Timestamp,
    /// The `auth-methods` row that signed the session in, for a federated sign-in (kn-dev spec
    /// p5/06): absent on a password session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_method: Option<String>,
    /// The federated identity (`identity.federated_identity.id`) that opened the session: an
    /// unlink ends exactly these sessions (spec p5/06 C14).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub federated_identity: Option<Uuid>,
    /// The session's `amr` (kn-dev spec p5/05 C18): the method and the second factor the sign-in
    /// completed with; the ID token carries it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub amr: Vec<String>,
    /// (kn-dev spec p9/09 R34) The `auth-methods` row's id that signed the session in, the
    /// password method's included. Absent on a session older than the slice: it is judged by its
    /// name, and only a tenant-wide method of that name counts ([`MethodRecord`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_method_id: Option<Uuid>,
    /// (R34) That method's node: the tenant's id for a tenant-wide method.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_method_node: Option<Uuid>,
    /// (kn-dev spec p10/14 R22) The ID token's `sid`, ≤ 255 characters; absent when the provider
    /// sent none. A back-channel logout token with this `sid` ends the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idp_sid: Option<String>,
    /// (kn-dev spec p10/14 R29) The provider's `sessionMaxAgeSeconds` cap on this session's refresh
    /// family, in seconds; absent when the provider has none. The code and the grant carry it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_cap_seconds: Option<u64>,
}

/// A sign-in method as a sign-in proved it (kn-dev spec p9/09 R34): its `auth-methods` id and its
/// method node (`None`: tenant-wide). A session and a grant record it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MethodId {
    /// The row's id.
    pub id: Uuid,
    /// Its node, `None` for a tenant-wide method.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<Uuid>,
}

impl MethodId {
    /// The id and node of `method`.
    pub fn of(method: &crate::core_client::sign_in::SignInMethod) -> Self {
        Self {
            id: method.id,
            node: method.org_node_id,
        }
    }

    /// The node as a session and a grant store it: the tenant's id for a tenant-wide method.
    pub fn stored_node(self, tenant: Uuid) -> Uuid {
        self.node.unwrap_or(tenant)
    }
}

/// The sign-in method a session or a grant recorded (kn-dev spec p9/09 R34), as
/// [`crate::assignments::picker::method_of`] finds it again: by `id` and `node` when it recorded
/// them; else (a session or grant older than the slice, all tenant-wide) by `name` (`None`: the
/// password method), a tenant-wide method only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MethodRecord<'a> {
    /// The method's name (`None`: a password session or grant).
    pub name: Option<&'a str>,
    /// The recorded id.
    pub id: Option<Uuid>,
    /// The recorded node as stored (the tenant's id for a tenant-wide method).
    pub node: Option<Uuid>,
}

impl<'a> MethodRecord<'a> {
    /// The record of a session or grant that stored `name`, `id` and `node`.
    pub fn new(name: Option<&'a str>, id: Option<Uuid>, node: Option<Uuid>) -> Self {
        Self { name, id, node }
    }

    /// Whether `method` is the recorded one: by id and node, or (no id) by name at the tenant.
    pub fn matches(&self, tenant: Uuid, method: &crate::core_client::sign_in::SignInMethod) -> bool {
        match self.id {
            Some(id) => method.id == id && method.org_node_id.unwrap_or(tenant) == self.node.unwrap_or(tenant),
            None => {
                method.org_node_id.is_none()
                    && match self.name {
                        Some(name) => method.name == name,
                        None => method.kind == crate::core_client::sign_in::PASSWORD_KIND,
                    }
            }
        }
    }
}

impl Expires for Session {
    fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

impl Session {
    /// A session signed in at `auth_time`, created at the database's `created_at`, ending after
    /// `max_age` (absolute, C31).
    pub fn new(auth_time: Timestamp, created_at: Timestamp, user_type: String, max_age: Duration) -> Self {
        Self {
            public_sid: Uuid::now_v7(),
            auth_time,
            acr: Some("password".to_owned()),
            user_type,
            created_at,
            touched_at: auth_time,
            expires_at: auth_time + max_age,
            auth_method: None,
            federated_identity: None,
            amr: Vec::new(),
            auth_method_id: None,
            auth_method_node: None,
            idp_sid: None,
            refresh_cap_seconds: None,
        }
    }

    /// A session opened by the federated identity `identity` through the method `method` (spec
    /// p5/06 → Success): no `acr` (the IdP's authentication is not Kelta's `password`), the
    /// IdP's `auth_time`, created at the database's `created_at`, ending `max_age` after `now`.
    pub fn federated(
        now: Timestamp,
        auth_time: Timestamp,
        created_at: Timestamp,
        user_type: String,
        max_age: Duration,
        method: &str,
        identity: Uuid,
    ) -> Self {
        Self {
            public_sid: Uuid::now_v7(),
            auth_time,
            acr: None,
            user_type,
            created_at,
            touched_at: now,
            expires_at: now + max_age,
            auth_method: Some(method.to_owned()),
            federated_identity: Some(identity),
            amr: Vec::new(),
            auth_method_id: None,
            auth_method_node: None,
            idp_sid: None,
            refresh_cap_seconds: None,
        }
    }

    /// Kn-dev spec p10/14 R22, R28, R29: what the provider adds to a federated session: the ID
    /// token's `sid` (kept when 1 to 255 characters) and the provider's cap, which ends the
    /// session at the earlier of the tenant's limit and `touched_at` plus the cap, and rides to the
    /// refresh family.
    #[must_use]
    pub fn with_provider(mut self, sid: Option<&str>, cap_seconds: Option<u64>) -> Self {
        self.idp_sid = sid
            .filter(|sid| (1..=255).contains(&sid.chars().count()))
            .map(str::to_owned);
        if let Some(cap) = cap_seconds {
            let ends = self.touched_at + Duration::from_secs(cap);
            self.expires_at = self.expires_at.min(ends);
            self.refresh_cap_seconds = Some(cap);
        }
        self
    }

    /// The method this session recorded (kn-dev spec p9/09 R34).
    pub fn method_record(&self) -> MethodRecord<'_> {
        MethodRecord::new(self.auth_method.as_deref(), self.auth_method_id, self.auth_method_node)
    }

    /// The recorded method as a code carries it to its grant (R34); `None` on a session older
    /// than the slice.
    pub fn method_id(&self, tenant: Uuid) -> Option<MethodId> {
        self.auth_method_id.map(|id| MethodId {
            id,
            node: self.auth_method_node.filter(|node| *node != tenant),
        })
    }

    /// Records the method that signed this session in, at `tenant` (R34).
    pub fn record_method(&mut self, method: MethodId, tenant: Uuid) {
        self.auth_method_id = Some(method.id);
        self.auth_method_node = Some(method.stored_node(tenant));
    }

    /// Valid at `now` under the idle limit `idle`: `now < touchedAt + idle` and
    /// `now < expiresAt` (spec 09b → Idle and absolute).
    pub fn is_live(&self, now: Timestamp, idle: Duration) -> bool {
        now < self.touched_at + idle && now < self.expires_at
    }

    /// A touch is due: `now − touchedAt ≥ idle / 10`.
    pub fn touch_due(&self, now: Timestamp, idle: Duration) -> bool {
        let since = now.duration_since(self.touched_at);
        since >= jiff::SignedDuration::try_from(idle / 10).unwrap_or(jiff::SignedDuration::MAX)
    }

    /// The KV TTL at `now`: min(idle, `expiresAt` − now), at least one second. Cleanup only: the
    /// read path decides validity from the value.
    pub fn ttl(&self, now: Timestamp, idle: Duration) -> Duration {
        let left = Duration::try_from(self.expires_at.duration_since(now)).unwrap_or(Duration::ZERO);
        idle.min(left).max(Duration::from_secs(1))
    }
}

/// The session of `key` when it is live at `now` under `idle`: present, readable, before its
/// `expiresAt` and inside its idle window.
///
/// # Errors
///
/// KV unavailable: the caller answers `503`.
pub async fn read(kv: &KvStore, key: &str, now: Timestamp, idle: Duration) -> Result<Option<Read<Session>>, KvError> {
    Ok(kv
        .read::<Session>(Bucket::Sessions, key, now)
        .await?
        .filter(|read| read.value.is_live(now, idle)))
}

/// Touches the live session `read` of `key` at the authorization endpoint (spec 09b → Touch).
///
/// When a touch is due, a compare-and-swap at the revision read writes `touchedAt = now` with the
/// TTL min(idle, `expiresAt` − now). On a wrong sequence it re-reads and retries once, writing
/// only when the re-read is live with the same `publicSid` and `expiresAt` still ahead; a second
/// conflict gives up (best effort) and keeps the session as re-read. A missing, deleted or
/// purged key answers `None` ("no session"): a touch never creates a key, so it cannot bring back
/// a session that a sign-out purged.
///
/// # Errors
///
/// KV unavailable: the caller answers `503`.
pub async fn touch(
    kv: &KvStore,
    key: &str,
    read: Read<Session>,
    now: Timestamp,
    idle: Duration,
) -> Result<Option<Session>, KvError> {
    if !read.value.touch_due(now, idle) {
        return Ok(Some(read.value));
    }
    let public_sid = read.value.public_sid;
    let expires_at = read.value.expires_at;
    let mut current = read;
    for attempt in 0..2 {
        let touched = Session {
            touched_at: now,
            ..current.value.clone()
        };
        let ttl = touched.ttl(now, idle);
        match kv
            .update(
                Bucket::Sessions,
                key,
                &touched,
                current.revision,
                ttl,
                SESSION_MAX_BYTES,
            )
            .await
        {
            Ok(_) => return Ok(Some(touched)),
            Err(KvError::Conflict) => {}
            Err(KvError::TooLarge) => return Err(KvError::Unavailable("session value too large".to_owned())),
            Err(e) => return Err(e),
        }
        let Some(again) = self::read(kv, key, now, idle).await? else {
            return Ok(None);
        };
        if again.value.public_sid != public_sid || again.value.expires_at != expires_at {
            return Ok(None);
        }
        if attempt == 1 || !again.value.touch_due(now, idle) {
            return Ok(Some(again.value));
        }
        current = again;
    }
    Ok(Some(current.value))
}

/// One key of a user's session listing and its value, when it is still readable and before its
/// `expiresAt`.
#[derive(Clone, Debug)]
pub struct Listed {
    /// The KV key.
    pub key: String,
    /// The value; `None` when it expired or cannot be read (the key is dead either way).
    pub value: Option<Session>,
}

/// The sessions of `user` (spec 09b → Listing): a headers-only listing of
/// `u.<tenantId>.<userId>.>`, then a read of each value. Never on a hot path: end-session,
/// password change and the sweeps.
///
/// # Errors
///
/// KV unavailable.
pub async fn list(kv: &KvStore, tenant: Uuid, user: Uuid, now: Timestamp) -> Result<Vec<Listed>, KvError> {
    let filter = format!("{}>", user_prefix(tenant, user));
    let mut listed = Vec::new();
    for key in kv.keys(Bucket::Sessions, &filter).await? {
        let value = kv.read::<Session>(Bucket::Sessions, &key, now).await?.map(|r| r.value);
        listed.push(Listed { key, value });
    }
    Ok(listed)
}

/// The users with a session key in `tenant` (one listing of `u.<tenantId>.>`, bounded by
/// [`crate::store::kv::Listing::Tenant`]): the tenant sweep and the gap sweep.
///
/// # Errors
///
/// KV unavailable.
pub async fn users_with_sessions(kv: &KvStore, tenant: Uuid) -> Result<Vec<Uuid>, KvError> {
    let mut users: Vec<Uuid> = kv
        .tenant_keys(Bucket::Sessions, &format!("u.{tenant}.>"))
        .await?
        .iter()
        .filter_map(|key| user_of_key(tenant, key))
        .collect();
    users.sort_unstable();
    users.dedup();
    Ok(users)
}

/// Why a session write under the user lock was refused or failed.
#[derive(Debug, thiserror::Error)]
pub enum LockedWriteError {
    /// The key is not a session of the locked user, or the lock is not this transaction's.
    #[error("the session is not the locked user's")]
    NotLocked,
    /// KV unavailable: the caller rolls back and answers `503`.
    #[error(transparent)]
    Kv(#[from] KvError),
}

fn check_locked(tx: &kn_db::TenantTx<'_>, lock: &UserLock, key: &str) -> Result<(), LockedWriteError> {
    lock.check(tx).map_err(|_| LockedWriteError::NotLocked)?;
    if !key.starts_with(&user_prefix(tx.tenant().as_uuid(), lock.user())) {
        return Err(LockedWriteError::NotLocked);
    }
    Ok(())
}

/// Starts a session: creates `key` holding `session` with `ttl`, inside `tx`, which holds `lock`,
/// before the commit (spec 09b → Ending, review finding 7). A password change or a sweep purges
/// under the same lock, so it either ran before this sign-in re-checked the hash, or runs after
/// and purges this session too. The key must be a session of the locked user.
///
/// # Errors
///
/// [`LockedWriteError::NotLocked`] for a key of another user or a lock of another transaction;
/// [`LockedWriteError::Kv`] when KV fails or the key exists.
pub async fn create(
    kv: &KvStore,
    tx: &kn_db::TenantTx<'_>,
    lock: &UserLock,
    key: &str,
    session: &Session,
    ttl: Duration,
) -> Result<(), LockedWriteError> {
    check_locked(tx, lock, key)?;
    kv.create(Bucket::Sessions, key, session, ttl, SESSION_MAX_BYTES)
        .await?;
    Ok(())
}

/// Ends a session: purges `key` unconditionally (no expected sequence, so a concurrent touch can
/// neither fail it nor bring the key back), inside `tx`, which holds `lock`, before the commit
/// (spec 09b → Ending, Q12). The key must be a session of the locked user.
///
/// # Errors
///
/// [`LockedWriteError::NotLocked`] for a key of another user or a lock of another transaction;
/// [`LockedWriteError::Kv`] when KV fails.
pub async fn purge(kv: &KvStore, tx: &kn_db::TenantTx<'_>, lock: &UserLock, key: &str) -> Result<(), LockedWriteError> {
    check_locked(tx, lock, key)?;
    kv.purge_session(lock, key).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// R20, Q18: `__Host-` per tenant on https; no prefix and no `Secure` on http.
    #[test]
    fn cookie_name_per_tenant_with_host_prefix() {
        let t = Uuid::from_u128(7);
        let https = CookieSpec::new("kelta_auth_session", t, true, SameSite::Lax);
        assert_eq!(https.name, format!("__Host-kelta_auth_session-{t}"));
        let set = https.set("v", Duration::from_secs(28_800));
        assert_eq!(
            set,
            format!("__Host-kelta_auth_session-{t}=v; Path=/; Max-Age=28800; HttpOnly; SameSite=Lax; Secure")
        );
        assert!(!set.contains("Domain"));
        let http = CookieSpec::new("kelta_auth_session", t, false, SameSite::Strict);
        assert_eq!(http.name, format!("kelta_auth_session-{t}"));
        assert!(!http.set("v", Duration::from_secs(1)).contains("Secure"));
        assert!(http.set("v", Duration::from_secs(1)).contains("SameSite=Strict"));
    }

    /// Finding 13: `Secure` comes from the issuer's scheme; a forwarded header changes nothing.
    #[test]
    fn secure_follows_the_issuer_scheme_not_forwarded_headers() {
        let issuer = crate::config::IssuerBase::parse("https://auth.test").unwrap();
        let spec = CookieSpec::new("s", Uuid::nil(), issuer.is_secure(), SameSite::Lax);
        assert!(spec.secure);
        let loopback = crate::config::IssuerBase::parse("http://localhost:8080").unwrap();
        assert!(!CookieSpec::new("s", Uuid::nil(), loopback.is_secure(), SameSite::Lax).secure);
    }

    /// C31: the end is absolute, from the sign-in time.
    #[test]
    fn max_age_is_absolute() {
        let now = Timestamp::now();
        let session = Session::new(now, now, "INTERNAL".into(), Duration::from_secs(60));
        assert_eq!(session.expires_at, now + Duration::from_secs(60));
    }

    #[test]
    fn cookie_values() {
        let id = crate::util::random_token();
        assert_eq!(parse(&id), Some(CookieValue::Anonymous(id.clone())));
        let user = Uuid::now_v7();
        assert_eq!(
            parse(&format!("{user}.{id}")),
            Some(CookieValue::Session { user, id: id.clone() })
        );
        assert_eq!(parse("short"), None);
        assert_eq!(parse(&format!("not-a-uuid.{id}")), None);
        let mut headers = HeaderMap::new();
        headers.insert(COOKIE, "a=1; b=2".parse().unwrap());
        assert_eq!(read_cookie(&headers, "b").as_deref(), Some("2"));
        headers.append(COOKIE, "b=3".parse().unwrap());
        assert_eq!(read_cookie(&headers, "b"), None, "a doubled cookie is no cookie");
    }

    #[test]
    fn notice_cookie() {
        let spec = CookieSpec::new("s", Uuid::nil(), true, SameSite::Lax);
        assert!(
            spec.set_notice()
                .starts_with(&format!("__Host-s-{}-notice=expired; Path=/; Max-Age=60", Uuid::nil()))
        );
        assert!(spec.clear_notice().contains("Max-Age=0"));
    }

    // Spec p1/09b → Browser sessions (C14): idle, touch, purge. Unit tests on the test clock:
    // every time is a `Timestamp` the test chooses; the in-memory KV's own TTL never runs out.

    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use bytes::Bytes;
    use futures::future::BoxFuture;

    use crate::store::kv::{Entry, Kv, Listing, MemoryKv};

    const IDLE: Duration = Duration::from_secs(1800);
    const MAX_AGE: Duration = Duration::from_secs(28_800);
    const KEY: &str = "u.t.u.k";

    fn t0() -> Timestamp {
        "2026-11-01T08:00:00Z".parse().unwrap()
    }

    fn at(secs: i64) -> Timestamp {
        t0() + jiff::SignedDuration::from_secs(secs)
    }

    async fn stored(kv: &KvStore, session: &Session) {
        kv.create(Bucket::Sessions, KEY, session, MAX_AGE, SESSION_MAX_BYTES)
            .await
            .unwrap();
    }

    fn updates(memory: &MemoryKv) -> Vec<Option<Duration>> {
        memory
            .calls()
            .into_iter()
            .filter(|(op, ..)| *op == "update")
            .map(|(_, _, _, ttl)| ttl)
            .collect()
    }

    /// C14: past `touchedAt + idle` the session is no session, though `expiresAt` is ahead and
    /// the key is still there.
    #[tokio::test]
    async fn idle_session_is_no_session() {
        let memory = Arc::new(MemoryKv::new());
        let kv = KvStore::new(memory.clone());
        let session = Session::new(t0(), t0(), "INTERNAL".into(), MAX_AGE);
        stored(&kv, &session).await;
        assert!(read(&kv, KEY, at(1799), IDLE).await.unwrap().is_some());
        assert!(read(&kv, KEY, at(1800), IDLE).await.unwrap().is_none());
        assert!(
            kv.read::<Session>(Bucket::Sessions, KEY, at(1800))
                .await
                .unwrap()
                .is_some(),
            "the key is there; the read path decides"
        );
        assert!(
            read(&kv, KEY, at(28_800), Duration::from_secs(86_400))
                .await
                .unwrap()
                .is_none()
        );
    }

    /// C14: a use less than idle / 10 after the last touch writes nothing; at idle / 10 it writes
    /// `touchedAt = now` with the TTL min(idle, `expiresAt` − now).
    #[tokio::test]
    async fn touch_is_throttled_to_a_tenth_of_idle() {
        let memory = Arc::new(MemoryKv::new());
        let kv = KvStore::new(memory.clone());
        stored(&kv, &Session::new(t0(), t0(), "INTERNAL".into(), MAX_AGE)).await;
        let early = read(&kv, KEY, at(179), IDLE).await.unwrap().unwrap();
        let kept = touch(&kv, KEY, early, at(179), IDLE).await.unwrap().unwrap();
        assert_eq!(kept.touched_at, t0());
        assert!(updates(&memory).is_empty(), "no write before idle / 10");
        let due = read(&kv, KEY, at(180), IDLE).await.unwrap().unwrap();
        let touched = touch(&kv, KEY, due, at(180), IDLE).await.unwrap().unwrap();
        assert_eq!(touched.touched_at, at(180));
        assert_eq!(updates(&memory), [Some(IDLE)]);
        let stored = read(&kv, KEY, at(1979), IDLE).await.unwrap().unwrap();
        assert_eq!(
            stored.value.touched_at,
            at(180),
            "the idle window restarts at the touch"
        );
    }

    /// C14: a touch never moves `expiresAt`, and its TTL never reaches past it.
    #[tokio::test]
    async fn touch_never_passes_max_age() {
        let memory = Arc::new(MemoryKv::new());
        let kv = KvStore::new(memory.clone());
        let session = Session::new(t0(), t0(), "INTERNAL".into(), MAX_AGE);
        stored(&kv, &session).await;
        let mut now = t0();
        // Use it every 20 minutes for the whole lifetime.
        while now < session.expires_at - jiff::SignedDuration::from_secs(600) {
            now += jiff::SignedDuration::from_secs(1200);
            let Some(live) = read(&kv, KEY, now, IDLE).await.unwrap() else {
                break;
            };
            let touched = touch(&kv, KEY, live, now, IDLE).await.unwrap().unwrap();
            assert_eq!(touched.expires_at, session.expires_at);
        }
        let last = updates(&memory).last().copied().flatten().unwrap();
        assert!(last < IDLE, "the last TTL is what is left of the lifetime: {last:?}");
        assert!(read(&kv, KEY, session.expires_at, IDLE).await.unwrap().is_none());
    }

    /// A KV that races every `update`: before forwarding it, another writer (`writes` times in
    /// all) touches the key, or a sign-out purges it.
    struct Racing {
        inner: Arc<MemoryKv>,
        writes: AtomicUsize,
        purge: bool,
        updates: AtomicUsize,
    }

    impl Kv for Racing {
        fn get<'a>(&'a self, bucket: Bucket, key: &'a str) -> BoxFuture<'a, Result<Option<Entry>, KvError>> {
            self.inner.get(bucket, key)
        }

        fn create<'a>(
            &'a self,
            bucket: Bucket,
            key: &'a str,
            value: Bytes,
            ttl: Duration,
        ) -> BoxFuture<'a, Result<u64, KvError>> {
            self.inner.create(bucket, key, value, ttl)
        }

        fn update<'a>(
            &'a self,
            bucket: Bucket,
            key: &'a str,
            value: Bytes,
            revision: u64,
            ttl: Duration,
        ) -> BoxFuture<'a, Result<u64, KvError>> {
            Box::pin(async move {
                self.updates.fetch_add(1, Ordering::SeqCst);
                if self.purge {
                    self.inner.purge(bucket, key, None).await?;
                } else if self.writes.load(Ordering::SeqCst) > 0 {
                    self.writes.fetch_sub(1, Ordering::SeqCst);
                    let current = self.inner.get(bucket, key).await?.unwrap();
                    self.inner
                        .update(bucket, key, current.value, current.revision, ttl)
                        .await?;
                }
                self.inner.update(bucket, key, value, revision, ttl).await
            })
        }

        fn purge<'a>(
            &'a self,
            bucket: Bucket,
            key: &'a str,
            revision: Option<u64>,
        ) -> BoxFuture<'a, Result<(), KvError>> {
            self.inner.purge(bucket, key, revision)
        }

        fn keys<'a>(
            &'a self,
            bucket: Bucket,
            filter: &'a str,
            listing: Listing,
        ) -> BoxFuture<'a, Result<Vec<String>, KvError>> {
            self.inner.keys(bucket, filter, listing)
        }
    }

    fn racing(writes: usize, purge: bool) -> (Arc<Racing>, KvStore) {
        let racing = Arc::new(Racing {
            inner: Arc::new(MemoryKv::new()),
            writes: AtomicUsize::new(writes),
            purge,
            updates: AtomicUsize::new(0),
        });
        (racing.clone(), KvStore::new(racing))
    }

    /// C14: a wrong sequence re-reads and retries once; a second one gives up (best effort) and
    /// keeps the session as re-read.
    #[tokio::test]
    async fn revision_conflict_retries_once() {
        let (once, kv) = racing(1, false);
        stored(&kv, &Session::new(t0(), t0(), "INTERNAL".into(), MAX_AGE)).await;
        let live = read(&kv, KEY, at(600), IDLE).await.unwrap().unwrap();
        let touched = touch(&kv, KEY, live, at(600), IDLE).await.unwrap().unwrap();
        assert_eq!(touched.touched_at, at(600), "the retry wrote");
        assert_eq!(once.updates.load(Ordering::SeqCst), 2);

        let (always, kv) = racing(usize::MAX, false);
        stored(&kv, &Session::new(t0(), t0(), "INTERNAL".into(), MAX_AGE)).await;
        let live = read(&kv, KEY, at(600), IDLE).await.unwrap().unwrap();
        let kept = touch(&kv, KEY, live, at(600), IDLE).await.unwrap().unwrap();
        assert_eq!(always.updates.load(Ordering::SeqCst), 2, "one retry, then give up");
        assert_eq!(
            kept.touched_at,
            t0(),
            "the session as re-read; the request still uses it"
        );
    }

    /// Finding 7: a touch racing a sign-out finds the key gone and answers "no session"; it never
    /// writes the key back.
    #[tokio::test]
    async fn touch_never_recreates_a_purged_session() {
        let (purging, kv) = racing(0, true);
        stored(&kv, &Session::new(t0(), t0(), "INTERNAL".into(), MAX_AGE)).await;
        let live = read(&kv, KEY, at(600), IDLE).await.unwrap().unwrap();
        assert!(touch(&kv, KEY, live, at(600), IDLE).await.unwrap().is_none());
        assert_eq!(purging.updates.load(Ordering::SeqCst), 1, "no retry on a gone key");
        assert!(
            kv.read::<Session>(Bucket::Sessions, KEY, at(600))
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            purging.inner.calls().iter().filter(|(op, ..)| *op == "create").count(),
            1,
            "the sign-in's create only: a touch never creates"
        );
        // A re-read that finds another session under the key (never the case for a random id,
        // but the rule holds) is no session either.
        let (_, kv) = racing(1, false);
        stored(&kv, &Session::new(t0(), t0(), "INTERNAL".into(), MAX_AGE)).await;
        let mut live = read(&kv, KEY, at(600), IDLE).await.unwrap().unwrap();
        live.value.public_sid = Uuid::now_v7();
        assert!(touch(&kv, KEY, live, at(600), IDLE).await.unwrap().is_none());
    }

    /// Finding 22: the idle limit is the caller's, read when the session is used: a session
    /// written under 1800 s ends at once when the limit drops to 300 s.
    #[tokio::test]
    async fn idle_limit_is_read_at_use() {
        let kv = KvStore::new(Arc::new(MemoryKv::new()));
        stored(&kv, &Session::new(t0(), t0(), "INTERNAL".into(), MAX_AGE)).await;
        assert!(read(&kv, KEY, at(400), IDLE).await.unwrap().is_some());
        assert!(
            read(&kv, KEY, at(400), Duration::from_secs(300))
                .await
                .unwrap()
                .is_none()
        );
        let value = serde_json::to_value(Session::new(t0(), t0(), "INTERNAL".into(), MAX_AGE)).unwrap();
        assert!(value.get("touchedAt").is_some());
        assert!(
            value.as_object().unwrap().keys().all(|k| !k.contains("idle")),
            "no idle limit is stored with the session"
        );
    }

    /// The TTL is min(idle, `expiresAt` − now), at least one second.
    #[test]
    fn ttl_is_idle_or_what_is_left() {
        let session = Session::new(t0(), t0(), "INTERNAL".into(), MAX_AGE);
        assert_eq!(session.ttl(t0(), IDLE), IDLE);
        assert_eq!(session.ttl(at(28_000), IDLE), Duration::from_secs(800));
        assert_eq!(session.ttl(at(30_000), IDLE), Duration::from_secs(1));
    }

    #[test]
    fn user_of_a_key() {
        let (tenant, user) = (Uuid::now_v7(), Uuid::now_v7());
        let key = session_key(tenant, user, "id");
        assert_eq!(user_of_key(tenant, &key), Some(user));
        assert_eq!(user_of_key(Uuid::now_v7(), &key), None);
        assert_eq!(user_of_key(tenant, &format!("u.{tenant}.{user}.short")), None);
    }

    /// Ending a session purges unconditionally, under the user lock; a session listing finds only
    /// the user's live keys.
    #[tokio::test]
    async fn list_and_users_with_sessions() {
        let kv = KvStore::new(Arc::new(MemoryKv::new()));
        let (tenant, ada, bob) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let session = Session::new(t0(), t0(), "INTERNAL".into(), MAX_AGE);
        for (user, id) in [(ada, "a1"), (ada, "a2"), (bob, "b1")] {
            kv.create(
                Bucket::Sessions,
                &session_key(tenant, user, id),
                &session,
                MAX_AGE,
                SESSION_MAX_BYTES,
            )
            .await
            .unwrap();
        }
        let listed = list(&kv, tenant, ada, t0()).await.unwrap();
        assert_eq!(listed.len(), 2);
        assert!(
            listed
                .iter()
                .all(|l| l.value.is_some() && l.key.starts_with(&user_prefix(tenant, ada)))
        );
        let mut users = vec![ada, bob];
        users.sort_unstable();
        assert_eq!(users_with_sessions(&kv, tenant).await.unwrap(), users);
        assert!(users_with_sessions(&kv, Uuid::now_v7()).await.unwrap().is_empty());
    }
}
