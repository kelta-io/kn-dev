//! `oauth2-client-credentials` (kn-dev spec p10/16 R5, R6, R9): the destination check of the
//! `connectors.oauth2` capability, the token response's parse, and the stored token's lifetime.
//! Pure: the HTTP call is kn-core's, through `kn-egress`. The token is a [`Secret`]: no `Serialize`,
//! no `Debug` value.

use kn_config::Secret;

/// The most bytes of a token endpoint's answer read (R6).
pub const RESPONSE_CAP: usize = 64 * 1024;
/// A missing `expires_in` is this many seconds (R6).
pub const DEFAULT_EXPIRES_IN: u64 = 300;
/// The seeded `connectors.oauth2.skew-seconds` (R6).
pub const DEFAULT_SKEW_SECONDS: u64 = 60;
/// The seeded `connectors.oauth2.max-ttl-seconds` (R6).
pub const DEFAULT_MAX_TTL_SECONDS: u64 = 3600;

/// Why a token answer is refused: static text, never the answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenError {
    /// The answer is over [`RESPONSE_CAP`].
    TooLarge,
    /// Not a JSON object with a string `access_token`.
    Malformed,
    /// A `token_type` other than `Bearer` (R6: `CREDENTIAL_UNAVAILABLE`).
    NotBearer,
}

impl TokenError {
    /// The `cause` text.
    pub fn cause(self) -> &'static str {
        match self {
            Self::TooLarge => "token-response-too-large",
            Self::Malformed => "token-response-malformed",
            Self::NotBearer => "token-type-not-bearer",
        }
    }
}

/// A minted token: the secret and how long the vendor said it lives.
pub struct Token {
    /// The `access_token`.
    pub access_token: Secret<String>,
    /// `expires_in`, seconds ([`DEFAULT_EXPIRES_IN`] when absent).
    pub expires_in: u64,
}

/// R6: parses a `200` answer. The body is read up to the cap by the caller; this refuses a longer
/// one anyway.
pub fn parse_token(body: &[u8]) -> Result<Token, TokenError> {
    if body.len() > RESPONSE_CAP {
        return Err(TokenError::TooLarge);
    }
    let value: serde_json::Value = serde_json::from_slice(body).map_err(|_| TokenError::Malformed)?;
    let object = value.as_object().ok_or(TokenError::Malformed)?;
    let token = object
        .get("access_token")
        .and_then(|v| v.as_str())
        .filter(|t| !t.is_empty() && t.len() <= 8192 && t.bytes().all(|b| (0x21..0x7f).contains(&b)))
        .ok_or(TokenError::Malformed)?;
    if let Some(kind) = object.get("token_type") {
        if !kind.as_str().is_some_and(|k| k.eq_ignore_ascii_case("bearer")) {
            return Err(TokenError::NotBearer);
        }
    } else {
        return Err(TokenError::NotBearer);
    }
    let expires_in = match object.get("expires_in") {
        None => DEFAULT_EXPIRES_IN,
        Some(v) => v.as_u64().filter(|n| *n > 0).ok_or(TokenError::Malformed)?,
    };
    Ok(Token {
        access_token: Secret::new(token.to_owned()),
        expires_in,
    })
}

/// R6: the stored lifetime, `min(expires_in, max_ttl)` seconds from `now` (Unix seconds).
pub fn expires_at(now: i64, expires_in: u64, max_ttl: u64) -> i64 {
    let ttl = i64::try_from(expires_in.min(max_ttl)).unwrap_or(i64::MAX / 2);
    now.saturating_add(ttl)
}

/// R6: whether a stored token must be replaced: absent, or expiring within `skew` seconds.
pub fn needs_refresh(stored_expires_at: Option<i64>, now: i64, skew: u64) -> bool {
    let skew = i64::try_from(skew).unwrap_or(i64::MAX / 2);
    stored_expires_at.is_none_or(|at| at.saturating_sub(skew) <= now)
}

/// The credential row `connectors.oauth2` checks before its secret is opened: no value.
#[derive(Clone, Copy, Debug)]
pub struct OAuth2Credential<'a> {
    /// Its type key.
    pub credential_type: &'a str,
    /// `active`.
    pub active: bool,
    /// Whether a secret is sealed.
    pub secret_set: bool,
    /// Its normalized `apiBaseUrl` property.
    pub api_base_url: Option<&'a str>,
}

/// `connectors.oauth2`'s checks (R6) on the credential the `apis` item names: the type, `active`,
/// a secret, and `apiBaseUrl` equal to the API's normalized base URL. A refusal's reason is the
/// error's `cause`.
pub fn check_destination(credential: Option<&OAuth2Credential<'_>>, base_url: &str) -> Result<(), &'static str> {
    let Some(credential) = credential else {
        return Err("missing");
    };
    if credential.credential_type != crate::capabilities::OAUTH2_TYPE {
        return Err("wrong-type");
    }
    if !credential.active {
        return Err("inactive");
    }
    if credential.api_base_url != Some(base_url) {
        return Err("binding-mismatch");
    }
    if !credential.secret_set {
        return Err("no-secret");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    /// Spec p10/16 R5, R6: only a bearer token is taken.
    #[test]
    fn token_type_must_be_bearer() {
        let ok = parse_token(br#"{"access_token":"abc.def","token_type":"BEARER","expires_in":120}"#).unwrap();
        assert_eq!(ok.access_token.expose(), "abc.def");
        assert_eq!(ok.expires_in, 120);
        for body in [
            &br#"{"access_token":"abc","token_type":"mac"}"#[..],
            br#"{"access_token":"abc"}"#,
            br#"{"access_token":"abc","token_type":7}"#,
        ] {
            assert_eq!(parse_token(body).err(), Some(TokenError::NotBearer));
        }
        for body in [
            &br#"{"token_type":"Bearer"}"#[..],
            br#"[]"#,
            b"nope",
            br#"{"access_token":"has space","token_type":"Bearer"}"#,
            br#"{"access_token":"a","token_type":"Bearer","expires_in":-1}"#,
        ] {
            assert_eq!(parse_token(body).err(), Some(TokenError::Malformed));
        }
    }

    /// R6: a missing `expires_in` is 300 seconds; an answer over 64 KiB is refused.
    #[test]
    fn response_cap() {
        let token = parse_token(br#"{"access_token":"abc","token_type":"Bearer"}"#).unwrap();
        assert_eq!(token.expires_in, DEFAULT_EXPIRES_IN);
        let big = vec![b' '; RESPONSE_CAP + 1];
        assert_eq!(parse_token(&big).err(), Some(TokenError::TooLarge));
        assert_eq!(TokenError::TooLarge.cause(), "token-response-too-large");
    }

    /// R6: the cap on the lifetime and the skew.
    #[test]
    fn lifetime_and_skew() {
        assert_eq!(expires_at(1000, 7200, 3600), 4600);
        assert_eq!(expires_at(1000, 10, 3600), 1010);
        assert!(needs_refresh(None, 0, 60));
        assert!(needs_refresh(Some(1050), 1000, 60));
        assert!(!needs_refresh(Some(1100), 1000, 60));
    }

    /// R6: the destination check, as p6/10 C6's.
    #[test]
    fn destination_is_the_apis_own() {
        let credential = |kind, active, set, base| OAuth2Credential {
            credential_type: kind,
            active,
            secret_set: set,
            api_base_url: base,
        };
        let base = "https://api.example.com/v1";
        let kind = crate::capabilities::OAUTH2_TYPE;
        assert_eq!(
            check_destination(Some(&credential(kind, true, true, Some(base))), base),
            Ok(())
        );
        assert_eq!(check_destination(None, base), Err("missing"));
        assert_eq!(
            check_destination(Some(&credential("api-key", true, true, Some(base))), base),
            Err("wrong-type")
        );
        assert_eq!(
            check_destination(Some(&credential(kind, false, true, Some(base))), base),
            Err("inactive")
        );
        assert_eq!(
            check_destination(
                Some(&credential(kind, true, true, Some("https://other.example.com"))),
                base
            ),
            Err("binding-mismatch")
        );
        assert_eq!(
            check_destination(Some(&credential(kind, true, false, Some(base))), base),
            Err("no-secret")
        );
    }
}
