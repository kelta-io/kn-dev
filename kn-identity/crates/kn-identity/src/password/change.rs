//! The self-service password change, `POST I/auth/password/change` (spec p1/09b → Password
//! change (self-service), C15; kn-protocol `openapi/identity/account.yaml`).
//!
//! Authentication first, as userinfo does: a bearer access token of this issuer
//! ([`verify_bearer`]), whose `jti` names a grant token of this tenant and `sub` with a grant
//! that is not revoked; then the principal must be `ACTIVE`, the lookup by its email must find
//! the same user, and the grant must be no older than the user's or the tenant's
//! `statusChangedAt`. Every refusal is `401` `UNAUTHORIZED` with `WWW-Authenticate: Bearer
//! error="invalid_token"`. The session cookie is not a credential.
//!
//! Then, in the contract's order: the body, the current password (sign-in's equal work and
//! equal timing; wrong, locked and missing answer alike), new ≠ current, the rules. On success,
//! one `TenantTx` under the user lock re-reads the caller's grant (revoked since: `401`), writes
//! the hash with the rehash guard (a miss is `409`), revokes every grant of the user except the
//! caller's and purges every session key of the user, the caller's included (finding 13).
//!
//! `currentPassword`, `newPassword` and the bearer token are secrets from parsing on; the body
//! is never logged or traced (finding 6).

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use kn_config::Secret;
use serde_json::Value;
use tokio::time::Instant;

use crate::core_client::CoreError;
use crate::oidc::signin::{CredentialCheck, check_credential};
use crate::oidc::userinfo::{bearer_of, verify_bearer};
use crate::pages::{CURRENT_PASSWORD_INCORRECT, PASSWORD_CHANGED_MEANWHILE, PASSWORD_REUSED, security_headers};
use crate::password::forced::{end_sessions, refused, sessions_ended};
use crate::password::{pad_failure, policy};
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql::{self, LiveGrant};
use crate::web::{ApiError, AppState, Identity, TenantCtx, api_errors, cors, request_id, resolve};

/// The JSON:API type of the body.
pub const TYPE: &str = "password-changes";
/// The pointer of `currentPassword`.
pub const CURRENT_POINTER: &str = "/data/attributes/currentPassword";
/// The pointer of `newPassword`.
pub const NEW_POINTER: &str = "/data/attributes/newPassword";
/// The detail of every refused bearer, grant or user check (`errors.yaml` `UNAUTHORIZED`).
pub const INVALID_TOKEN: &str = "Invalid or expired JWT token";

const NOT_JSON: &str = "Request body is missing or could not be parsed as JSON";
const NOT_OBJECT: &str = "Request body must be a JSON object";
const REQUIRED: &str = "Field is required";
const NOT_STRING: &str = "Invalid type, expected STRING";
const VALIDATION: &str = "Validation Error";
const BAD_REQUEST: &str = "Bad Request";

/// The parsed body: both passwords, secrets from parsing on.
#[derive(Debug)]
pub struct ChangeBody {
    /// `currentPassword`.
    pub current: Secret<String>,
    /// `newPassword`.
    pub new: Secret<String>,
}

/// One field error of the body (`required` or `type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldError {
    /// `required` or `type`.
    pub code: &'static str,
    /// Its fixed detail.
    pub detail: &'static str,
    /// `/data/attributes/<name>`.
    pub pointer: &'static str,
}

/// Why the body was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum BodyError {
    /// `INVALID_PAYLOAD` with this detail.
    Payload(&'static str),
    /// One field error per bad attribute.
    Fields(Vec<FieldError>),
}

/// Reads `{"data":{"type":"password-changes","attributes":{"currentPassword","newPassword"}}}`.
/// A body that is not JSON, or not an object with a `data` object of that type (with
/// `attributes`, when present, an object), is `INVALID_PAYLOAD`; a missing, null, empty or
/// non-string attribute is a field error.
pub fn parse_body(body: &str) -> Result<ChangeBody, BodyError> {
    let mut value: Value = serde_json::from_str(body).map_err(|_| BodyError::Payload(NOT_JSON))?;
    let data = value
        .as_object_mut()
        .and_then(|o| o.get_mut("data"))
        .and_then(Value::as_object_mut)
        .ok_or(BodyError::Payload(NOT_OBJECT))?;
    if data.get("type").and_then(Value::as_str) != Some(TYPE) {
        return Err(BodyError::Payload(NOT_OBJECT));
    }
    let mut empty = serde_json::Map::new();
    let attributes = match data.get_mut("attributes") {
        None | Some(Value::Null) => &mut empty,
        Some(Value::Object(attributes)) => attributes,
        Some(_) => return Err(BodyError::Payload(NOT_OBJECT)),
    };
    let mut errors = Vec::new();
    let mut take = |name: &str, pointer: &'static str| match attributes.remove(name) {
        Some(Value::String(text)) if !text.is_empty() => Some(Secret::new(text)),
        None | Some(Value::Null) | Some(Value::String(_)) => {
            errors.push(FieldError {
                code: "required",
                detail: REQUIRED,
                pointer,
            });
            None
        }
        Some(_) => {
            errors.push(FieldError {
                code: "type",
                detail: NOT_STRING,
                pointer,
            });
            None
        }
    };
    let current = take("currentPassword", CURRENT_POINTER);
    let new = take("newPassword", NEW_POINTER);
    match (current, new) {
        (Some(current), Some(new)) => Ok(ChangeBody { current, new }),
        _ => Err(BodyError::Fields(errors)),
    }
}

/// The answers of one request: the request id and path of its error documents.
struct Answers<'a> {
    request_id: String,
    path: &'a str,
}

impl Answers<'_> {
    fn errors(&self, status: StatusCode, errors: &[ApiError<'_>]) -> Response {
        api_errors(status, &self.request_id, self.path, errors)
    }

    fn one(&self, status: StatusCode, code: &str, title: &str, detail: &str, pointer: Option<&str>) -> Response {
        self.errors(
            status,
            &[ApiError {
                code,
                title,
                detail,
                pointer,
            }],
        )
    }

    fn unauthorized(&self) -> Response {
        let mut response = self.one(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "Unauthorized",
            INVALID_TOKEN,
            None,
        );
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static(r#"Bearer error="invalid_token""#),
        );
        response
    }

    fn unavailable(&self, retry: bool) -> Response {
        let mut response = self.one(
            StatusCode::SERVICE_UNAVAILABLE,
            "SERVICE_UNAVAILABLE",
            "Service Unavailable",
            "The service is unavailable",
            None,
        );
        if retry {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        }
        response
    }

    fn body(&self, error: &BodyError) -> Response {
        match error {
            BodyError::Payload(detail) => {
                self.one(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", BAD_REQUEST, detail, None)
            }
            BodyError::Fields(fields) => {
                let errors: Vec<ApiError<'_>> = fields
                    .iter()
                    .map(|f| ApiError {
                        code: f.code,
                        title: VALIDATION,
                        detail: f.detail,
                        pointer: Some(f.pointer),
                    })
                    .collect();
                self.errors(StatusCode::BAD_REQUEST, &errors)
            }
        }
    }

    fn validation(&self, details: &[String]) -> Response {
        let errors: Vec<ApiError<'_>> = details
            .iter()
            .map(|detail| ApiError {
                code: "VALIDATION_FAILED",
                title: VALIDATION,
                detail,
                pointer: Some(NEW_POINTER),
            })
            .collect();
        self.errors(StatusCode::BAD_REQUEST, &errors)
    }
}

/// Why authentication refused the caller.
enum Refused {
    /// `401`.
    Unauthorized,
    /// `503`: core or the database could not answer.
    Unavailable,
}

/// The authenticated caller.
struct Caller {
    grant: LiveGrant,
    user: uuid::Uuid,
    email: String,
    display_name: String,
}

/// Authentication (spec p1/09b → Password change (self-service), contract `changePassword`).
async fn authenticate(state: &Identity, ctx: &TenantCtx, headers: &HeaderMap) -> Result<Caller, Refused> {
    // A bearer in the `Authorization` header only: the body is a JSON:API document.
    let token = Secret::new(bearer_of(headers, "").ok_or(Refused::Unauthorized)?);
    let bearer = verify_bearer(&state.keys, &ctx.issuer, token.expose(), state.clock.now())
        .map_err(|_| Refused::Unauthorized)?;
    let scope = ctx.scope().ok_or(Refused::Unavailable)?;
    let grant = async {
        let mut tx = state.db.begin_tenant(&scope).await.ok()?;
        let grant = sql::live_grant_of_access(&mut tx, bearer.jti, bearer.user).await.ok()?;
        tx.commit().await.ok()?;
        Some(grant)
    }
    .await
    .ok_or(Refused::Unavailable)?
    .ok_or(Refused::Unauthorized)?;
    let principal = match state.core.principal(ctx.id(), bearer.user).await {
        Ok(p) if p.status == "ACTIVE" => p,
        Ok(_) | Err(CoreError::NotFound) => return Err(Refused::Unauthorized),
        Err(CoreError::Unavailable(_)) => return Err(Refused::Unavailable),
    };
    let user = match state.core.lookup(ctx.id(), &principal.email).await {
        Ok(user) if user.user_id == bearer.user => user,
        Ok(_) | Err(CoreError::NotFound) => return Err(Refused::Unauthorized),
        Err(CoreError::Unavailable(_)) => return Err(Refused::Unavailable),
    };
    let tenant_changed = state
        .tenants
        .by_id(ctx.id())
        .map_or(ctx.tenant.status_changed_at, |t| t.status_changed_at);
    let created = grant.created_at;
    if created < principal.status_changed_at || created < user.status_changed_at || created < tenant_changed {
        return Err(Refused::Unauthorized);
    }
    Ok(Caller {
        grant,
        user: user.user_id,
        email: user.email,
        display_name: user.display_name,
    })
}

/// Why the change transaction did not commit.
enum Unchanged {
    /// The caller's grant was revoked after authentication: `401` (review finding 2).
    Unauthorized,
    /// The stored hash changed since it was read (finding 14).
    Conflict,
    /// The database, the outbox or KV failed.
    Unavailable,
}

/// `POST I/auth/password/change`.
pub async fn change(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: String,
) -> Response {
    let started = Instant::now();
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let answers = Answers {
        request_id: request_id(&headers),
        path: uri.path(),
    };
    let mut response = run(&state, &ctx, &headers, body, &answers, started).await;
    security_headers(response.headers_mut());
    cors(
        &headers,
        &state.settings.platform().cors_origins(),
        false,
        &mut response,
    );
    response
}

async fn run(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    body: String,
    answers: &Answers<'_>,
    started: Instant,
) -> Response {
    let caller = match authenticate(state, ctx, headers).await {
        Ok(caller) => caller,
        Err(Refused::Unauthorized) => return answers.unauthorized(),
        Err(Refused::Unavailable) => return answers.unavailable(false),
    };
    let parsed = parse_body(&body);
    drop(body);
    let ChangeBody { current, new } = match parsed {
        Ok(body) => body,
        Err(error) => return answers.body(&error),
    };
    let (Some(tenant_id), Some(scope)) = (ctx.tenant_id(), ctx.scope()) else {
        return answers.unavailable(false);
    };
    let Ok(values) = state.settings.tenant(tenant_id).await else {
        return answers.unavailable(false);
    };
    let reused = new.expose() == current.expose();
    let matched = match check_credential(state, &scope, &values, Some(caller.user), current).await {
        CredentialCheck::Matched(matched) => matched,
        CredentialCheck::Failed => {
            refused(ctx, caller.user, "current-password");
            pad_failure(started, values.min_failure()).await;
            return answers.one(
                StatusCode::BAD_REQUEST,
                "CURRENT_PASSWORD_INVALID",
                BAD_REQUEST,
                CURRENT_PASSWORD_INCORRECT,
                Some(CURRENT_POINTER),
            );
        }
        CredentialCheck::Busy => return answers.unavailable(true),
        CredentialCheck::Unavailable => return answers.unavailable(false),
    };
    if reused {
        refused(ctx, caller.user, "reused");
        return answers.validation(&[PASSWORD_REUSED.to_owned()]);
    }
    let violations = policy::violations(
        &values.password_rules(),
        new.expose(),
        &caller.email,
        &caller.display_name,
    );
    if !violations.is_empty() {
        refused(ctx, caller.user, "rule");
        return answers.validation(&violations);
    }
    let hashed = match state.hasher.hash(new, values.argon2(), values.hash_queue()).await {
        Ok(Some(hash)) => hash,
        Ok(None) => return answers.unavailable(false),
        Err(_) => return answers.unavailable(true),
    };
    let changed = async {
        let mut tx = state
            .db
            .begin_tenant(&scope)
            .await
            .map_err(|_| Unchanged::Unavailable)?;
        let lock = sql::lock_user(&mut tx, caller.user)
            .await
            .map_err(|_| Unchanged::Unavailable)?;
        // The caller's grant again, under the lock: a revoke (end-session, a sweep, another
        // change) that committed since authentication ends this request with `401`.
        if !sql::grant_is_live(&mut tx, &lock, caller.grant.id)
            .await
            .map_err(|_| Unchanged::Unavailable)?
        {
            return Err(Unchanged::Unauthorized);
        }
        let credential = &matched.credential;
        let written = sql::change_password(&mut tx, &lock, credential.id, &credential.password_hash, &hashed)
            .await
            .map_err(|_| Unchanged::Unavailable)?;
        if !written {
            return Err(Unchanged::Conflict);
        }
        let mut revocations = Revocations::new();
        revocations
            .revoke(
                &state.outbox,
                &mut tx,
                &lock,
                Selector::UserExcept(caller.grant.id),
                Reason::PasswordChange,
            )
            .await
            .map_err(|_| Unchanged::Unavailable)?;
        let sessions = end_sessions(state, &tx, &lock).await.ok_or(Unchanged::Unavailable)?;
        let grants = revocations
            .commit(&state.outbox, tx)
            .await
            .map_err(|_| Unchanged::Unavailable)?;
        Ok((grants.len(), sessions))
    }
    .await;
    let (grants, sessions) = match changed {
        Ok(done) => done,
        Err(Unchanged::Unauthorized) => return answers.unauthorized(),
        Err(Unchanged::Conflict) => {
            refused(ctx, caller.user, "conflict");
            return answers.one(
                StatusCode::CONFLICT,
                "CONFLICT",
                "Conflict",
                PASSWORD_CHANGED_MEANWHILE,
                None,
            );
        }
        Err(Unchanged::Unavailable) => return answers.unavailable(false),
    };
    sessions_ended(ctx, caller.user, sessions);
    tracing::info!(
        target: "security",
        action = "password.changed",
        tenant_id = %ctx.id(),
        user_id = %caller.user,
        client_id = %caller.grant.client_id,
        grant_id = %caller.grant.id,
        grants,
        sessions,
        "password changed"
    );
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;
    use crate::testing::{harness, lazy_db};

    fn body(current: Value, new: Value) -> String {
        json!({"data": {"type": TYPE, "attributes": {"currentPassword": current, "newPassword": new}}}).to_string()
    }

    #[test]
    fn body_parsing() {
        let parsed = parse_body(&body(json!("old one"), json!("new one"))).unwrap();
        assert_eq!(parsed.current.expose(), "old one");
        assert_eq!(parsed.new.expose(), "new one");
        for bad in [
            "",
            "not json",
            "[]",
            r#"{"data": []}"#,
            r#"{"data": {"type": "users"}}"#,
        ] {
            assert!(matches!(parse_body(bad), Err(BodyError::Payload(_))), "{bad}");
        }
        assert_eq!(parse_body("").unwrap_err(), BodyError::Payload(NOT_JSON));
        assert_eq!(
            parse_body(r#"{"data": {"type": "password-changes", "attributes": 1}}"#).unwrap_err(),
            BodyError::Payload(NOT_OBJECT)
        );
        let BodyError::Fields(errors) = parse_body(&body(json!(""), json!(5))).unwrap_err() else {
            panic!("field errors expected");
        };
        assert_eq!(
            errors,
            vec![
                FieldError {
                    code: "required",
                    detail: REQUIRED,
                    pointer: CURRENT_POINTER
                },
                FieldError {
                    code: "type",
                    detail: NOT_STRING,
                    pointer: NEW_POINTER
                },
            ]
        );
        let BodyError::Fields(errors) = parse_body(r#"{"data": {"type": "password-changes"}}"#).unwrap_err() else {
            panic!("field errors expected");
        };
        assert_eq!(errors.len(), 2);
    }

    /// C15: the session cookie is not a credential. A request with only a session cookie (and
    /// an access token in the body or the query, which are ignored) is `401` with the challenge,
    /// before any database or core call.
    #[tokio::test]
    async fn cookie_is_not_a_credential() {
        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        let path = "/acme/auth/password/change?access_token=x";
        let mut headers = HeaderMap::new();
        headers.insert("kn-assertion", h.assertion(tenant, None, "POST", path).parse().unwrap());
        let user = uuid::Uuid::now_v7();
        headers.insert(
            header::COOKIE,
            format!("__Host-s-{tenant}={user}.aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
                .parse()
                .unwrap(),
        );
        headers.insert(
            header::CONTENT_TYPE,
            "application/x-www-form-urlencoded".parse().unwrap(),
        );
        headers.insert("x-request-id", "req-7".parse().unwrap());
        let response = change(
            State(h.state.clone()),
            Path("acme".to_owned()),
            Method::POST,
            path.parse().unwrap(),
            headers,
            "access_token=x".to_owned(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            response.headers()[header::WWW_AUTHENTICATE],
            r#"Bearer error="invalid_token""#
        );
        assert_eq!(response.headers()[header::CONTENT_TYPE], crate::web::JSON_API);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 16).await.unwrap();
        let answer: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            answer,
            json!({"errors": [{
                "status": "401", "code": "UNAUTHORIZED", "title": "Unauthorized",
                "detail": INVALID_TOKEN,
                "meta": {"requestId": "req-7", "path": "/acme/auth/password/change"},
            }]})
        );
        assert!(h.core.logins().is_empty());
    }
}
