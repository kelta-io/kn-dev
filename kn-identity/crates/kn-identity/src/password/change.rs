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
use kn_audit::Actor;
use kn_config::Secret;
use kn_jsonapi::{ErrorObject, Resource, Source};
use kn_service::RequestId;
use serde_json::Value;
use tokio::time::Instant;

use crate::audit::attempt::{Attempt, Refusal, detach, limited};
use crate::audit::links::{self, Acting};
use crate::audit::outcome::{CONFLICT, POLICY, Purpose, settle_change};
use crate::audit::{Staged, events};
use crate::core_client::CoreError;
use crate::oidc::signin::{CredentialCheck, Matched, check_credential};
use crate::oidc::userinfo::{bearer_of, verify_bearer};
use crate::pages::{CURRENT_PASSWORD_INCORRECT, PASSWORD_CHANGED_MEANWHILE, PASSWORD_REUSED, security_headers};
use crate::password::forced::{list_sessions, live, purge_sessions, refused, sessions_ended};
use crate::password::{history, policy};
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql::{self, LiveGrant};
use crate::web::{
    AppState, Identity, REQUIRED, TenantCtx, api_created, api_error, api_errors, cors, create_attributes, field_error,
    resolve,
};

/// The JSON:API type of the body.
pub const TYPE: &str = "password-changes";
/// The pointer of `currentPassword`.
pub const CURRENT_POINTER: &str = "/data/attributes/currentPassword";
/// The pointer of `newPassword`.
pub const NEW_POINTER: &str = "/data/attributes/newPassword";
/// The detail of every refused bearer, grant or user check (`errors.yaml` `UNAUTHORIZED`).
pub const INVALID_TOKEN: &str = "Invalid or expired JWT token";

const NOT_STRING: &str = "Invalid type, expected STRING";
const BAD_REQUEST: &str = "Bad Request";

/// The parsed body: both passwords, secrets from parsing on.
#[derive(Debug)]
pub struct ChangeBody {
    /// `currentPassword`.
    pub current: Secret<String>,
    /// `newPassword`.
    pub new: Secret<String>,
}

/// Reads `{"data":{"type":"password-changes","attributes":{"currentPassword","newPassword"}}}`.
/// The document checks of [`create_attributes`] come first (`400` `INVALID_PAYLOAD`, `409`
/// `TYPE_CONFLICT`, `403` `CLIENT_ID_UNSUPPORTED`); then a missing, null, empty or non-string
/// attribute is a field error (`required`, `type`), one per bad attribute.
pub fn parse_body(body: &str) -> Result<ChangeBody, Vec<ErrorObject>> {
    let mut attributes = create_attributes(body, TYPE).map_err(|e| vec![e])?;
    let mut errors = Vec::new();
    let mut take = |name: &str, pointer: &'static str| match attributes.remove(name) {
        Some(Value::String(text)) if !text.is_empty() => Some(Secret::new(text)),
        None | Some(Value::Null) | Some(Value::String(_)) => {
            errors.push(field_error("required", REQUIRED, pointer));
            None
        }
        Some(_) => {
            errors.push(field_error("type", NOT_STRING, pointer));
            None
        }
    };
    let current = take("currentPassword", CURRENT_POINTER);
    let new = take("newPassword", NEW_POINTER);
    match (current, new) {
        (Some(current), Some(new)) => Ok(ChangeBody { current, new }),
        _ => Err(errors),
    }
}

/// The answers of one request: the request id and path of its documents.
struct Answers<'a> {
    request_id: &'a RequestId,
    path: &'a str,
}

impl Answers<'_> {
    fn errors(&self, status: StatusCode, errors: &[ErrorObject]) -> Response {
        api_errors(status, self.request_id, self.path, errors)
    }

    fn one(&self, error: ErrorObject) -> Response {
        api_error(self.request_id, self.path, error)
    }

    fn unauthorized(&self) -> Response {
        let mut response = self.one(ErrorObject::new(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            INVALID_TOKEN,
        ));
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static(r#"Bearer error="invalid_token""#),
        );
        response
    }

    /// `identity.password.history-refusal-limit` (kn-dev spec p5/04 C6).
    fn too_many(&self, retry_after: std::time::Duration) -> Response {
        let error = ErrorObject::new(
            StatusCode::TOO_MANY_REQUESTS,
            "TOO_MANY_ATTEMPTS",
            crate::pages::TOO_MANY_ATTEMPTS.en(),
        );
        limited(self.one(error), retry_after)
    }

    /// The member limit (spec p2/11 → Member limit).
    fn limited(&self, retry_after: std::time::Duration) -> Response {
        let error = ErrorObject::new(
            StatusCode::TOO_MANY_REQUESTS,
            "AUDIT_LIMIT_EXCEEDED",
            "Too many audited actions: try again later",
        );
        limited(self.one(error), retry_after)
    }

    /// `503`; `cause` is logged, never sent.
    fn unavailable(&self, retry: bool, cause: &'static str) -> Response {
        tracing::warn!(cause, "password change unavailable");
        let mut response = self.one(ErrorObject::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "SERVICE_UNAVAILABLE",
            "The service is unavailable",
        ));
        if retry {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        }
        response
    }

    fn body(&self, errors: &[ErrorObject]) -> Response {
        // One status for the document: a document refusal is alone; field errors are all `400`.
        let status = errors.first().map_or(StatusCode::BAD_REQUEST, ErrorObject::status);
        self.errors(status, errors)
    }

    fn validation(&self, details: &[String]) -> Response {
        let errors: Vec<ErrorObject> = details
            .iter()
            .map(|detail| field_error("VALIDATION_FAILED", detail.as_str(), NEW_POINTER))
            .collect();
        self.errors(StatusCode::BAD_REQUEST, &errors)
    }

    /// `201` with the `password-changes` resource (spec p2/40 A22): a new UUIDv7 and
    /// `changedAt`; no `Location`, no `links` (no read URL).
    fn changed(&self, at: jiff::Timestamp) -> Response {
        let resource = Resource::new(
            TYPE,
            crate::wire::wire(crate::wire::PASSWORD_CHANGE, uuid::Uuid::now_v7()),
        )
        .attribute("changedAt", at.to_string());
        api_created(self.request_id, self.path, resource)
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
    /// The user's live assignments (kn-dev spec p9/09 R29: their password policies).
    live: Vec<crate::core_client::LiveAssignment>,
}

/// Authentication (spec p1/09b → Password change (self-service), contract `changePassword`).
async fn authenticate(state: &Identity, ctx: &TenantCtx, headers: &HeaderMap) -> Result<Caller, Refused> {
    // A bearer in the `Authorization` header only: the body is a JSON:API document.
    let token = Secret::new(bearer_of(headers, "").ok_or(Refused::Unauthorized)?);
    let bearer = verify_bearer(&state.keys, &ctx.issuer, token.expose(), state.clock.now())
        .map_err(|_| Refused::Unauthorized)?;
    let scope = ctx.scope().ok_or(Refused::Unavailable)?;
    let grant = async {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:password/change"))
            .await
            .ok()?;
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
    let Some(email) = principal.email.as_deref() else {
        return Err(Refused::Unauthorized);
    };
    let user = match state.core.lookup(ctx.id(), email).await {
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
        live: user.assignments,
    })
}

/// Why the change transaction did not commit.
enum Unchanged {
    /// The caller's grant was revoked after authentication: `401` (review finding 2).
    Unauthorized,
    /// The stored hash changed since it was read (finding 14).
    Conflict,
    /// The new password breaks a rule that needs the user's own email or name, known only
    /// under the lock: `400`, like every other rule.
    Rules(Vec<String>),
    /// The member limit: `429`.
    Limited(std::time::Duration),
    /// The database, the outbox, KV or the audit lane failed.
    Unavailable,
}

impl Unchanged {
    fn audit(error: kn_audit::AuditError) -> Self {
        match error {
            kn_audit::AuditError::MemberLimited { retry_after } => Self::Limited(retry_after),
            _ => Self::Unavailable,
        }
    }
}

/// `POST I/auth/password/change`.
pub async fn change(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    body: String,
) -> Response {
    let started = Instant::now();
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let answers = Answers {
        request_id: &request_id,
        path: uri.path(),
    };
    let (task, id, path, task_headers) = (
        state.clone(),
        request_id.clone(),
        uri.path().to_owned(),
        headers.clone(),
    );
    let mut response = detach(
        &state,
        started,
        &request_id,
        || answers.unavailable(false, "the attempt task ended"),
        move |attempt| async move {
            let answers = Answers {
                request_id: &id,
                path: &path,
            };
            run(&task, attempt, &ctx, &task_headers, body, &answers, started).await
        },
    )
    .await;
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
    attempt: Attempt,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    body: String,
    answers: &Answers<'_>,
    started: Instant,
) -> Response {
    let deadline = started + state.settings.platform().delivery().decision_deadline;
    tokio::time::timeout_at(
        deadline,
        run_bounded(state, &attempt, ctx, headers, body, answers, deadline),
    )
    .await
    .unwrap_or_else(|_| answers.unavailable(false, "the decision deadline passed"))
}

async fn run_bounded(
    state: &Identity,
    attempt: &Attempt,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    body: String,
    answers: &Answers<'_>,
    deadline: Instant,
) -> Response {
    let caller = match authenticate(state, ctx, headers).await {
        Ok(caller) => caller,
        Err(Refused::Unauthorized) => return answers.unauthorized(),
        Err(Refused::Unavailable) => return answers.unavailable(false, "authentication unavailable"),
    };
    let parsed = parse_body(&body);
    drop(body);
    let ChangeBody { current, new } = match parsed {
        Ok(body) => body,
        Err(errors) => return answers.body(&errors),
    };
    let (Some(tenant_id), Some(scope)) = (ctx.tenant_id(), ctx.scope()) else {
        return answers.unavailable(false, "no tenant scope");
    };
    // A caller is authenticated by now, so a refused one holds no permit (spec p2/11 → Scope).
    if !attempt.admit(ctx, headers).await {
        return answers.unavailable(true, "address or tenant admission full");
    }
    let decided = match attempt.decide_member(caller.user) {
        Ok(decided) => decided,
        Err(Refusal::Closed) => return answers.unavailable(true, "audit lane closed"),
        Err(Refusal::Limited(retry_after)) => return answers.limited(retry_after),
    };
    let Ok(values) = state.settings.tenant(tenant_id).await else {
        return answers.unavailable(false, "tenant settings unavailable");
    };
    // Kn-dev spec p9/09 R29: the tenant's policy tightened by every live assignment's.
    let admitted = match state.core.password_policy(ctx.id(), deadline).await {
        Ok(value) => value.for_person(&caller.live),
        Err(_) => return answers.unavailable(false, "password policy unavailable"),
    };
    // Observed before the credential check and the hash, outside every lock: the final fence
    // compares it with the committed user and tenant epochs, so a lifecycle change (and its
    // reversal) that commits while the hash runs is refused instead of admitted (spec p2/17).
    let observed = match state.core.security_subject(ctx.id(), caller.user, deadline).await {
        Ok(value) => value,
        Err(_) => return answers.unavailable(false, "security subject unavailable"),
    };
    let reused = new.expose() == current.expose();
    // The history-refusal limit answers before any hash (kn-dev spec p5/04 C6).
    match history::limited(state, tenant_id, caller.user, admitted.refusal_limit()).await {
        Ok(None) => {}
        Ok(Some(retry)) => return answers.too_many(retry),
        Err(_) => return answers.unavailable(false, "history refusal limit unavailable"),
    }
    let purpose = Purpose::Change { user: caller.user };
    let checked = check_credential(
        attempt,
        decided,
        purpose,
        &scope,
        &values,
        Some(caller.user),
        current,
        crate::assignments::Verdict::Allowed,
    )
    .await;
    let matched = match checked {
        CredentialCheck::Matched(matched) => matched,
        CredentialCheck::Failed => {
            refused(ctx, caller.user, "current-password");
            return answers.one(
                ErrorObject::new(
                    StatusCode::BAD_REQUEST,
                    "CURRENT_PASSWORD_INVALID",
                    CURRENT_PASSWORD_INCORRECT.en(),
                )
                .with_title(BAD_REQUEST)
                .with_source(Source::Pointer(CURRENT_POINTER.into())),
            );
        }
        CredentialCheck::Busy => return answers.unavailable(true, "hashing queue full"),
        CredentialCheck::Unavailable => return answers.unavailable(false, "credential check unavailable"),
    };
    let Matched {
        credential, decided, ..
    } = *matched;
    // kn-dev spec p5/04 C6: the rules first, then new equals current, then the history.
    let violations = policy::violation_texts(&admitted.rules(), new.expose(), "", "");
    if !violations.is_empty() {
        refused(ctx, caller.user, "rule");
        if !settle_change(attempt, decided, caller.user, POLICY).await {
            return answers.unavailable(false, "settling the refusal failed");
        }
        return answers.validation(&violations);
    }
    if reused && history::count_refusal(state, tenant_id, caller.user).await.is_err() {
        return answers.unavailable(false, "counting the refusal failed");
    }
    let prepared = if reused {
        Err(history::Refused::Used)
    } else {
        let limits = history::Limits {
            depth: admitted.history_depth(),
            refusal_limit: admitted.refusal_limit(),
            argon2: admitted.argon2(),
            queue: values.hash_queue(),
        };
        history::prepare(
            state,
            tenant_id,
            caller.user,
            &new,
            history::Current::Compared,
            limits,
            deadline,
        )
        .await
    };
    let history::Prepared { hash: hashed, snapshot } = match prepared {
        Ok(prepared) => prepared,
        Err(history::Refused::Used) => {
            refused(ctx, caller.user, "reused");
            if !settle_change(attempt, decided, caller.user, POLICY).await {
                return answers.unavailable(false, "settling the refusal failed");
            }
            return answers.validation(&[PASSWORD_REUSED.en().to_owned()]);
        }
        Err(history::Refused::Limited(retry)) => return answers.too_many(retry),
        Err(history::Refused::Busy) => return answers.unavailable(true, "hashing queue full"),
        Err(history::Refused::Unavailable) => return answers.unavailable(false, "password history unavailable"),
    };
    let changed = async {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:password/change"))
            .await
            .map_err(|_| Unchanged::Unavailable)?;
        let lock = crate::delivery::fence::lock(&mut tx, caller.user, deadline)
            .await
            .map_err(|_| Unchanged::Unavailable)?;
        let current = crate::delivery::fence::target(&mut tx, &lock, &observed, deadline)
            .await
            .map_err(|e| match e {
                crate::delivery::fence::Error::Replan => Unchanged::Unauthorized,
                crate::delivery::fence::Error::Unavailable => Unchanged::Unavailable,
            })?
            .ok_or(Unchanged::Unauthorized)?;
        if !current.active_password_user() {
            return Err(Unchanged::Unauthorized);
        }
        let Some(recipient) = current.recipient() else {
            return Err(Unchanged::Unauthorized);
        };
        if !admitted.current(ctx.id(), current.now) {
            return Err(Unchanged::Unavailable);
        }
        admitted
            .bind_deadline(&mut tx, current.now, current.clock_started)
            .map_err(|_| Unchanged::Unavailable)?;
        let broken = policy::violation_texts(&admitted.rules(), new.expose(), recipient, &current.row.display_name);
        if !broken.is_empty() {
            return Err(Unchanged::Rules(broken));
        }
        let effective = admitted
            .effective_deadline(current.now, current.clock_started)
            .map_err(|_| Unchanged::Unavailable)?
            .min(current.deadline);
        tokio::time::timeout_at(effective, async {
            // The caller's grant again, under the lock: a revoke (end-session, a sweep, another
            // change) that committed since authentication ends this request with `401`.
            if !sql::grant_is_live(&mut tx, &lock, caller.grant.id)
                .await
                .map_err(|_| Unchanged::Unavailable)?
            {
                return Err(Unchanged::Unauthorized);
            }
            // Nothing replaced the credential or wrote an entry while the history was verified
            // (kn-dev spec p5/04 C6).
            if !snapshot
                .unchanged(&mut tx, &lock, Some(&credential.password_hash))
                .await
                .map_err(|_| Unchanged::Unavailable)?
            {
                return Err(Unchanged::Conflict);
            }
            let written = sql::change_password(
                &mut tx,
                &lock,
                credential.id,
                &credential.password_hash,
                &hashed,
                admitted.history_depth(),
                admitted.node_depth(),
            )
            .await
            .map_err(|_| Unchanged::Unavailable)?;
            if !written {
                return Err(Unchanged::Conflict);
            }
            let changed_at = sql::fresh_now(&mut tx).await.map_err(|_| Unchanged::Unavailable)?;
            let notice = crate::delivery::notices::enqueue(
                state,
                &mut tx,
                &lock,
                &current,
                crate::delivery::notices::Transition::PasswordChanged(changed_at),
            )
            .await
            .map_err(|_| Unchanged::Unavailable)?;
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
            // The event before the purge, which cannot roll back: a closed lane or the member limit
            // ends nothing.
            let listed = list_sessions(state, &tx, &lock).await.ok_or(Unchanged::Unavailable)?;
            let sessions = live(&listed);
            let event = events::password_changed(
                Actor::user(caller.user),
                caller.user,
                false,
                false,
                u32::try_from(sessions).unwrap_or(u32::MAX),
                None,
            );
            let event = attempt.stamp(event).build().map_err(|_| Unchanged::Unavailable)?;
            let mut audit = Staged::new();
            audit
                .enqueue(&state.audit, &mut tx, event)
                .await
                .map_err(Unchanged::audit)?;
            let actor = Acting::user(caller.user);
            links::stage_revoked(&state.audit, &mut tx, &mut audit, &actor, caller.user)
                .await
                .map_err(Unchanged::audit)?;
            purge_sessions(state, &tx, &lock, listed)
                .await
                .ok_or(Unchanged::Unavailable)?;
            let grants = revocations
                .commit_audited(&state.outbox, tx, vec![notice], audit, &state.audit)
                .await
                .map_err(|_| Unchanged::Unavailable)?;
            Ok((grants.len(), sessions))
        })
        .await
        .map_err(|_| Unchanged::Unavailable)?
    }
    .await;
    let (grants, sessions) = match changed {
        Ok(done) => done,
        Err(Unchanged::Unauthorized) => return answers.unauthorized(),
        Err(Unchanged::Limited(retry_after)) => return answers.limited(retry_after),
        Err(Unchanged::Conflict) => {
            refused(ctx, caller.user, "conflict");
            if !settle_change(attempt, decided, caller.user, CONFLICT).await {
                return answers.unavailable(false, "settling the refusal failed");
            }
            return answers.one(ErrorObject::new(
                StatusCode::CONFLICT,
                "CONFLICT",
                PASSWORD_CHANGED_MEANWHILE.en(),
            ));
        }
        Err(Unchanged::Rules(broken)) => {
            refused(ctx, caller.user, "rule");
            if !settle_change(attempt, decided, caller.user, POLICY).await {
                return answers.unavailable(false, "settling the refusal failed");
            }
            return answers.validation(&broken);
        }
        Err(Unchanged::Unavailable) => return answers.unavailable(false, "the change could not commit"),
    };
    history::clear_refusals(state, tenant_id, caller.user).await;
    sessions_ended(ctx, caller.user, sessions);
    tracing::info!(
        target: "security",
        action = "password.changed",
        tenant_id = %ctx.id(),
        user_id = %caller.user,
        client_id = %crate::clients::url::log_id(&caller.grant.client_id),
        grant_id = %caller.grant.id,
        grants,
        sessions,
        "password changed"
    );
    answers.changed(state.clock.now())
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

    fn refusal(body: &str) -> Vec<(StatusCode, String, Option<Source>)> {
        let Err(errors) = parse_body(body) else {
            panic!("{body} was accepted");
        };
        errors
            .iter()
            .map(|e| (e.status(), e.code().to_owned(), e.source().cloned()))
            .collect()
    }

    fn at(pointer: &str) -> Option<Source> {
        Some(Source::Pointer(pointer.to_owned()))
    }

    /// Spec p2/40 rule 6: the document checks first (`400`, `409` `TYPE_CONFLICT`, `403`
    /// `CLIENT_ID_UNSUPPORTED`), then one field error per bad attribute.
    #[test]
    fn body_parsing() {
        let parsed = parse_body(&body(json!("old one"), json!("new one"))).unwrap();
        assert_eq!(parsed.current.expose(), "old one");
        assert_eq!(parsed.new.expose(), "new one");
        let payload = vec![(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD".to_owned(), None)];
        for bad in [
            "",
            "not json",
            "[]",
            r#"{"data": []}"#,
            r#"{"data": {"type": "password-changes", "attributes": 1}}"#,
        ] {
            assert_eq!(refusal(bad), payload, "{bad}");
        }
        assert_eq!(
            refusal(r#"{"data": {"type": "users"}}"#),
            vec![(StatusCode::CONFLICT, "TYPE_CONFLICT".to_owned(), at("/data/type"))]
        );
        assert_eq!(
            refusal(r#"{"data": {"attributes": {}}}"#),
            vec![(StatusCode::BAD_REQUEST, "required".to_owned(), at("/data/type"))]
        );
        let with_id =
            json!({"data": {"type": TYPE, "id": "x", "attributes": {"currentPassword": "a", "newPassword": "b"}}});
        assert_eq!(
            refusal(&with_id.to_string()),
            vec![(
                StatusCode::FORBIDDEN,
                "CLIENT_ID_UNSUPPORTED".to_owned(),
                at("/data/id")
            )]
        );
        assert_eq!(
            refusal(&body(json!(""), json!(5))),
            vec![
                (StatusCode::BAD_REQUEST, "required".to_owned(), at(CURRENT_POINTER)),
                (StatusCode::BAD_REQUEST, "type".to_owned(), at(NEW_POINTER)),
            ]
        );
        assert_eq!(refusal(r#"{"data": {"type": "password-changes"}}"#).len(), 2);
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
        let response = change(
            State(h.state.clone()),
            Path("acme".to_owned()),
            Method::POST,
            path.parse().unwrap(),
            RequestId::parse("req-7").unwrap(),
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
            json!({"jsonapi": {"version": "1.1"}, "errors": [{
                "status": "401", "code": "UNAUTHORIZED", "title": "Unauthorized",
                "detail": INVALID_TOKEN,
                "meta": {"requestId": "req-7", "path": "/acme/auth/password/change"},
            }]})
        );
        assert!(h.core.logins().is_empty());
    }
}
