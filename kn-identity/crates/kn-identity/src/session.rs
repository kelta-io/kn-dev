//! Browser sessions (spec p1/09a → Sessions; Q18): one cookie per tenant, named
//! `__Host-<cookie-name>-<tenant id>` on an `https` issuer and `<cookie-name>-<tenant id>` on a
//! loopback `http` one. Before sign-in it holds an anonymous id (256 bits); sign-in replaces it
//! with `<userId>.<new id>` and writes `u.<tenantId>.<userId>.<sha256(id)>` to
//! `KN_IDENTITY_SESSIONS`. `Secure` follows the issuer base's scheme, never a forwarded header.

use std::time::Duration;

use axum::http::HeaderMap;
use axum::http::header::COOKIE;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::settings::SameSite;
use crate::store::kv::Expires;
use crate::util::sha256_hex;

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
    format!("u.{tenant}.{user}.{}", sha256_hex(id.as_bytes()))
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
    /// The absolute end (C31).
    pub expires_at: Timestamp,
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
            expires_at: auth_time + max_age,
        }
    }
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
}
