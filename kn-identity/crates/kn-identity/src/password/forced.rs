//! The forced change at sign-in (spec p1/09b → Forced change at sign-in, C16).
//!
//! A sign-in with the correct password of a credential flagged `force_change` (`kn bootstrap`
//! sets it) creates no session and no code: [`start`] takes the pending request, stores a change
//! ticket `t.<sha256(ticket)>` in `KN_IDENTITY_TICKETS` and answers the change form. [`submit`]
//! (`POST I/change-password`) checks the ticket, the browser binding and the passwords, writes
//! the new credential under the user lock, ends every grant and session of the user, writes the
//! new session under the same lock, and then finishes the sign-in as 09a does (C16).
//!
//! The ticket and every password are `Secret<String>` from parsing on; the post's body is never
//! logged or traced (finding 6).

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, Uri};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use kn_audit::Actor;
use kn_config::Secret;
use kn_service::RequestId;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;
use uuid::Uuid;

use crate::audit::attempt::{Attempt, Refusal, detach, limited};
use crate::audit::links::{self, Acting};
use crate::audit::outcome::{CONFLICT, POLICY, Purpose, settle_change};
use crate::audit::{Staged, events};
use crate::core_client::{CoreError, LoginMatch};
use crate::oidc::signin::{
    CredentialCheck, Matched, OTHER_BROWSER, check_credential, cookie_spec, finish_sign_in, origin_of, restart_sign_in,
    start_session,
};
use crate::oidc::{PENDING_OVERHEAD_BYTES, Pending};
use crate::pages::copy::Message;
use crate::pages::read::{tenant_pages, tenant_pages_at};
use crate::pages::{
    CURRENT_PASSWORD_INCORRECT, ChangeForm, PASSWORD_CHANGED_MEANWHILE, PASSWORD_REUSED, PASSWORDS_DIFFER,
    TOO_MANY_ATTEMPTS,
};
use crate::password::{history, policy};
use crate::session::{self, CookieValue};
use crate::settings::Values;
use crate::store::kv::{Bucket, Expires, KvError};
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql;
use crate::util::{random_token, sha256_hex};
use crate::web::{AppState, Identity, TenantCtx, pairs, resolve, set_cookie};

/// What a ticket value may hold beyond its pending request: the ids, the login, the binding and
/// the expiry.
pub const TICKET_OVERHEAD_BYTES: usize = 1024;

/// A change ticket in `KN_IDENTITY_TICKETS` (`t.<sha256(ticket)>`). The ticket itself is never
/// stored: only its hash names the key.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ticket {
    /// The tenant.
    pub tenant_id: Uuid,
    /// The user whose password must change.
    pub user_id: Uuid,
    /// Credential mutation epoch captured under the sign-in user lock. Missing old tickets fail closed.
    pub credential_epoch: i64,
    /// The user's email at sign-in (the lookup of the change form's password check).
    pub login: String,
    /// The pending request the sign-in took; the change finishes it.
    pub pending: Pending,
    /// The SHA-256 of the browser's cookie (C5): only that browser may post the form.
    pub binding: String,
    /// The end.
    pub expires_at: Timestamp,
    /// The sign-in found the password expired (kn-dev spec p5/04 C8, `reason: expired`): the
    /// form's notice says so. A ticket of a flagged credential has `false`.
    #[serde(default)]
    pub expired: bool,
    /// An expired ticket's `auth-methods` row name: the completed change's `sign-in.succeeded`
    /// names it (the expired sign-in wrote none, C8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_method: Option<String>,
    /// The `amr` of the sign-in the change continues (kn-dev spec p5/05 C6 → Order, C18): the MFA
    /// step is behind it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub amr: Vec<String>,
    /// The second factor that sign-in completed with (C15).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_factor: Option<crate::mfa::SecondFactor>,
    /// (kn-dev spec p9/09 R34) The method that sign-in proved: the session records it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<crate::session::MethodId>,
}

impl Expires for Ticket {
    fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

/// The key of `ticket`: `t.<sha256(ticket)>`.
pub fn ticket_key(ticket: &str) -> String {
    format!("t.{}", sha256_hex(ticket.as_bytes()))
}

/// The change form's fields. Every password and the ticket are secrets from parsing on; a
/// repeated field reads as empty.
#[derive(Debug)]
pub struct ForcedForm {
    /// `change_request`: the ticket.
    pub ticket: Secret<String>,
    /// `currentPassword`.
    pub current: Secret<String>,
    /// `newPassword`.
    pub new: Secret<String>,
    /// `confirmPassword`.
    pub confirm: Secret<String>,
    /// `authorize_url`: 09a's restart URL, checked before use.
    pub authorize_url: String,
}

impl ForcedForm {
    /// Reads the form body.
    pub fn parse(body: &str) -> Self {
        let mut fields: HashMap<String, Option<String>> = HashMap::new();
        for (name, value) in pairs(body) {
            match fields.entry(name) {
                Entry::Vacant(slot) => {
                    slot.insert(Some(value));
                }
                Entry::Occupied(mut slot) => {
                    slot.insert(None);
                }
            }
        }
        let mut take = |name: &str| fields.remove(name).flatten().unwrap_or_default();
        Self {
            ticket: Secret::new(take("change_request")),
            current: Secret::new(take("currentPassword")),
            new: Secret::new(take("newPassword")),
            confirm: Secret::new(take("confirmPassword")),
            authorize_url: take("authorize_url"),
        }
    }
}

/// A sign-in that proved the password of a flagged credential (spec p1/09b → Forced change at
/// sign-in): the pending request is already taken. Stores the ticket and answers the change
/// form. `cookie` is the browser's cookie, whose hash is the pending request's binding; an
/// anonymous one is set again for the ticket's lifetime.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn start(
    state: &Identity,
    ctx: &TenantCtx,
    values: &Values,
    found: &LoginMatch,
    pending: Pending,
    cookie: &str,
    credential_epoch: i64,
    expired: Option<String>,
    done: &crate::mfa::SecondFactorDone,
    pages: &crate::pages::Pages,
) -> Response {
    if credential_epoch <= 0 {
        return pages.unavailable();
    }
    let now = state.clock.now();
    let ttl = values.pending_ttl();
    let ticket = random_token();
    let value = Ticket {
        tenant_id: ctx.id(),
        user_id: found.user_id,
        credential_epoch,
        login: found.email.clone(),
        binding: pending.binding.clone(),
        pending,
        expires_at: now + ttl,
        expired: expired.is_some(),
        auth_method: expired,
        amr: done.amr().to_vec(),
        second_factor: done.second_factor(),
        method: done.method(),
    };
    let max_bytes = values.max_request_bytes() + PENDING_OVERHEAD_BYTES + TICKET_OVERHEAD_BYTES;
    if state
        .kv
        .create(Bucket::Tickets, &ticket_key(&ticket), &value, ttl, max_bytes)
        .await
        .is_err()
    {
        return pages.unavailable();
    }
    let action = ctx.path("/change-password");
    let form = ChangeForm {
        action: &action,
        change_request: &ticket,
        authorize_url: &value.pending.authorize_url,
        error: &[],
        expired: value.expired,
    };
    let mut response = pages.change_password(&form, &origin_of(&value.pending.grant.redirect_uri));
    if matches!(session::parse(cookie), Some(CookieValue::Anonymous(_))) {
        set_cookie(&mut response, &cookie_spec(state, ctx, values).set(cookie, ttl));
    }
    response
}

/// Why the change transaction did not commit.
enum Unchanged {
    /// The stored hash changed since it was read (finding 14).
    Conflict,
    /// The new password breaks a rule that needs the user's own email or name, known only
    /// under the lock.
    Rules(Vec<Message>),
    /// Another request used the ticket.
    TicketUsed,
    /// The member limit.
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

/// `POST I/change-password`.
pub async fn submit(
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
    let deadline = started + state.settings.platform().delivery().decision_deadline;
    let tenant_name = ctx.tenant.name.clone();
    let task = state.clone();
    detach(
        &state,
        started,
        &request_id,
        || state.pages.for_tenant(&tenant_name).unavailable(),
        move |attempt| async move {
            let tenant_name = ctx.tenant.name.clone();
            tokio::time::timeout_at(
                deadline,
                submit_bounded(task.clone(), attempt, ctx, headers, body, deadline),
            )
            .await
            .unwrap_or_else(|_| task.pages.for_tenant(&tenant_name).unavailable())
        },
    )
    .await
}
async fn submit_bounded(
    state: AppState,
    attempt: Attempt,
    ctx: crate::web::TenantCtx,
    headers: HeaderMap,
    body: String,
    deadline: Instant,
) -> Response {
    let form = ForcedForm::parse(&body);
    drop(body);
    // A tenant page: themed when the sign-in data reads, the built-in look otherwise (fail open);
    // the root's until the ticket is proven, then its request's (kn-dev spec p9/08 R15).
    let root = || tenant_pages(&state, &ctx, &headers);
    let values = state.settings.platform();
    let (Some(tenant_id), Some(scope)) = (ctx.tenant_id(), ctx.scope()) else {
        return root().await.unavailable();
    };
    let tenant_values = match state.settings.tenant(tenant_id).await {
        Ok(v) => v,
        Err(_) => return root().await.unavailable(),
    };
    let spec = cookie_spec(&state, &ctx, &values);
    let restart = || restart_sign_in(&state, &ctx, &headers, &spec, &form.authorize_url);
    if form.ticket.expose().is_empty() {
        return restart().await;
    }
    let key = ticket_key(form.ticket.expose());
    let read = match state.kv.read::<Ticket>(Bucket::Tickets, &key, state.clock.now()).await {
        Ok(Some(read)) if read.value.tenant_id == ctx.id() => read,
        Ok(_) => return restart().await,
        Err(_) => return root().await.unavailable(),
    };
    let ticket = read.value;
    let cookie = session::read_cookie(&headers, &spec.name);
    if cookie.as_deref().map(session::binding).as_deref() != Some(ticket.binding.as_str()) {
        return root().await.sign_in_error(OTHER_BROWSER);
    }
    let pages = tenant_pages_at(&state, &ctx, &headers, ticket.pending.branding_node()).await;
    let action = ctx.path("/change-password");
    let origin = origin_of(&ticket.pending.grant.redirect_uri);
    let refuse = |reason: &'static str, error: &[Message]| {
        refused(&ctx, ticket.user_id, reason);
        let form = ChangeForm {
            action: &action,
            change_request: form.ticket.expose(),
            authorize_url: &ticket.pending.authorize_url,
            error,
            expired: ticket.expired,
        };
        pages.change_password(&form, &origin)
    };
    if form.new.expose() != form.confirm.expose() {
        return refuse("confirmation", &[PASSWORDS_DIFFER.into()]);
    }
    // The ticket and the binding are proven, so a refused one holds no permit (spec p2/11 → Scope).
    if !attempt.admit(&ctx, &headers).await {
        return pages.unavailable();
    }
    let decided = match attempt.decide_member(ticket.user_id) {
        Ok(decided) => decided,
        Err(Refusal::Closed) => return pages.unavailable(),
        Err(Refusal::Limited(retry_after)) => {
            return limited(pages.unavailable(), retry_after);
        }
    };
    let found = match state.core.lookup(ctx.id(), &ticket.login).await {
        Ok(found) if found.user_id == ticket.user_id => Some(found),
        Ok(_) | Err(CoreError::NotFound) => None,
        Err(CoreError::Unavailable(_)) => return pages.unavailable(),
    };
    let observed = match found.as_ref() {
        Some(found) => match state.core.security_subject(ctx.id(), found.user_id, deadline).await {
            Ok(value) => Some(value),
            Err(_) => return pages.unavailable(),
        },
        None => None,
    };
    let reused = form.new.expose() == form.current.expose();
    // Kn-dev spec p9/09 R29: the tenant's policy tightened by every live assignment's.
    let assigned = found.as_ref().map_or(&[][..], |found| found.assignments.as_slice());
    let admitted = match state.core.password_policy(ctx.id(), deadline).await {
        Ok(value) => value.for_person(assigned),
        Err(_) => return pages.unavailable(),
    };
    // The history-refusal limit answers before any hash (kn-dev spec p5/04 C6).
    match history::limited(&state, tenant_id, ticket.user_id, admitted.refusal_limit()).await {
        Ok(None) => {}
        Ok(Some(retry)) => return limited(refuse("history-limit", &[TOO_MANY_ATTEMPTS.into()]), retry),
        Err(_) => return pages.unavailable(),
    }
    let user = found.as_ref().map(|f| f.user_id);
    let current = Secret::new(form.current.expose().clone());
    let purpose = Purpose::Change { user: ticket.user_id };
    let checked = check_credential(
        &attempt,
        decided,
        purpose,
        &scope,
        &tenant_values,
        user,
        current,
        crate::assignments::Verdict::Allowed,
    )
    .await;
    let (found, matched) = match (found, checked) {
        (Some(found), CredentialCheck::Matched(matched)) => (found, matched),
        (_, CredentialCheck::Busy | CredentialCheck::Unavailable) => {
            return pages.unavailable();
        }
        (_, CredentialCheck::Failed | CredentialCheck::Matched(_)) => {
            return refuse("current-password", &[CURRENT_PASSWORD_INCORRECT.into()]);
        }
    };
    let Matched {
        credential, decided, ..
    } = *matched;
    let settled = async |decided, reason| settle_change(&attempt, decided, ticket.user_id, reason).await;
    let Some(observed) = observed else {
        return refuse("current-password", &[CURRENT_PASSWORD_INCORRECT.into()]);
    };
    // kn-dev spec p5/04 C6: the rules first, then new equals current, then the history.
    let violations = policy::violations(&admitted.rules(), form.new.expose(), "", "");
    if !violations.is_empty() {
        if !settled(decided, POLICY).await {
            return pages.unavailable();
        }
        return refuse("rule", &violations);
    }
    if reused && history::count_refusal(&state, tenant_id, ticket.user_id).await.is_err() {
        return pages.unavailable();
    }
    let new = Secret::new(form.new.expose().clone());
    let prepared = if reused {
        Err(history::Refused::Used)
    } else {
        let limits = history::Limits {
            depth: admitted.history_depth(),
            refusal_limit: admitted.refusal_limit(),
            argon2: admitted.argon2(),
            queue: tenant_values.hash_queue(),
        };
        history::prepare(
            &state,
            tenant_id,
            found.user_id,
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
            if !settled(decided, POLICY).await {
                return pages.unavailable();
            }
            return refuse("reused", &[PASSWORD_REUSED.into()]);
        }
        Err(history::Refused::Limited(retry)) => {
            return limited(refuse("history-limit", &[TOO_MANY_ATTEMPTS.into()]), retry);
        }
        Err(history::Refused::Busy | history::Refused::Unavailable) => return pages.unavailable(),
    };
    let changed = async {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:password/forced"))
            .await
            .map_err(|_| Unchanged::Unavailable)?;
        let lock = crate::delivery::fence::lock(&mut tx, found.user_id, deadline)
            .await
            .map_err(|_| Unchanged::Unavailable)?;
        let current = crate::delivery::fence::target(&mut tx, &lock, &observed, deadline)
            .await
            .map_err(|e| match e {
                crate::delivery::fence::Error::Replan => Unchanged::Conflict,
                crate::delivery::fence::Error::Unavailable => Unchanged::Unavailable,
            })?
            .ok_or(Unchanged::Conflict)?;
        if !current.active_password_user() {
            return Err(Unchanged::Conflict);
        }
        let Some(recipient) = current.recipient() else {
            return Err(Unchanged::Conflict);
        };
        if !admitted.current(ctx.id(), current.now) {
            return Err(Unchanged::Unavailable);
        }
        admitted
            .bind_deadline(&mut tx, current.now, current.clock_started)
            .map_err(|_| Unchanged::Unavailable)?;
        let broken = policy::violations(
            &admitted.rules(),
            form.new.expose(),
            recipient,
            &current.row.display_name,
        );
        if !broken.is_empty() {
            return Err(Unchanged::Rules(broken));
        }
        let effective = admitted
            .effective_deadline(current.now, current.clock_started)
            .map_err(|_| Unchanged::Unavailable)?
            .min(current.deadline);
        tokio::time::timeout_at(effective, async {
            let epoch = crate::delivery::store::credential_epoch(&mut tx, &lock)
                .await
                .map_err(|_| Unchanged::Unavailable)?;
            if epoch != ticket.credential_epoch || ticket.credential_epoch <= 0 {
                return Err(Unchanged::Conflict);
            }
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
                &state,
                &mut tx,
                &lock,
                &current,
                crate::delivery::notices::Transition::PasswordChanged(changed_at),
            )
            .await
            .map_err(|_| Unchanged::Unavailable)?;
            // The event before the ticket's take and the purges, which cannot roll back: a closed
            // lane or the member limit spends nothing and ends nothing.
            let listed = list_sessions(&state, &tx, &lock).await.ok_or(Unchanged::Unavailable)?;
            let sessions = live(&listed);
            let event = events::password_changed(
                Actor::user(found.user_id),
                found.user_id,
                true,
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
            // An expired sign-in wrote no `sign-in.succeeded`: the completed change writes it
            // (kn-dev spec p5/04 C8, review finding 14). A flagged one wrote it at sign-in.
            if ticket.expired {
                let event = events::sign_in_succeeded(
                    found.user_id,
                    &ticket.pending.grant.client_id,
                    crate::oidc::signin::PASSWORD,
                    ticket.auth_method.as_deref().unwrap_or_default(),
                    None,
                    true,
                    (ticket.second_factor, None),
                );
                let event = attempt.stamp(event).build().map_err(|_| Unchanged::Unavailable)?;
                audit
                    .enqueue(&state.audit, &mut tx, event)
                    .await
                    .map_err(Unchanged::audit)?;
            }
            let actor = Acting::user(found.user_id);
            links::stage_revoked(&state.audit, &mut tx, &mut audit, &actor, found.user_id)
                .await
                .map_err(Unchanged::audit)?;
            match state.kv.take(Bucket::Tickets, &key, read.revision).await {
                Ok(()) => {}
                Err(KvError::Conflict) => return Err(Unchanged::TicketUsed),
                Err(_) => return Err(Unchanged::Unavailable),
            }
            let mut revocations = Revocations::new();
            revocations
                .revoke(&state.outbox, &mut tx, &lock, Selector::User, Reason::PasswordChange)
                .await
                .map_err(|_| Unchanged::Unavailable)?;
            purge_sessions(&state, &tx, &lock, listed)
                .await
                .ok_or(Unchanged::Unavailable)?;
            let db_now = sql::now(&mut tx).await.map_err(|_| Unchanged::Unavailable)?;
            // The new session under the same lock, after the purges and before the commit (review
            // finding 7): a later change or sweep ends it too.
            let done = crate::mfa::SecondFactorDone::carried(ticket.amr.clone(), ticket.second_factor, ticket.method);
            let started = start_session(&state, &ctx, &tenant_values, &found, &done, &tx, &lock, db_now)
                .await
                .map_err(|_| Unchanged::Unavailable)?;
            let grants = revocations
                .commit_audited(&state.outbox, tx, vec![notice], audit, &state.audit)
                .await
                .map_err(|_| Unchanged::Unavailable)?;
            Ok((started, grants.len(), sessions))
        })
        .await
        .map_err(|_| Unchanged::Unavailable)?
    }
    .await;
    let (started, grants, sessions) = match changed {
        Ok(done) => done,
        Err(Unchanged::Conflict) => {
            if !settled(decided, CONFLICT).await {
                return pages.unavailable();
            }
            return refuse("conflict", &[PASSWORD_CHANGED_MEANWHILE.into()]);
        }
        Err(Unchanged::Rules(broken)) => {
            if !settled(decided, POLICY).await {
                return pages.unavailable();
            }
            return refuse("rule", &broken);
        }
        Err(Unchanged::TicketUsed) => return restart().await,
        Err(Unchanged::Limited(retry_after)) => {
            return limited(pages.unavailable(), retry_after);
        }
        Err(Unchanged::Unavailable) => return pages.unavailable(),
    };
    history::clear_refusals(&state, tenant_id, found.user_id).await;
    sessions_ended(&ctx, found.user_id, sessions);
    tracing::info!(
        target: "security",
        action = "password.forced_change_completed",
        tenant_id = %ctx.id(),
        user_id = %found.user_id,
        grants,
        sessions,
        "password changed at sign-in"
    );
    finish_sign_in(
        &state,
        &ctx,
        &tenant_values,
        &spec,
        &ticket.pending,
        &found,
        started,
        &pages,
    )
    .await
}

/// Purges every session key of the locked user, for a path that writes no event naming the count
/// first. Answers how many live sessions ended; `None` when KV failed (the caller rolls back).
pub(crate) async fn end_sessions(state: &Identity, tx: &kn_db::TenantTx<'_>, lock: &sql::UserLock) -> Option<usize> {
    let listed = list_sessions(state, tx, lock).await?;
    let ended = live(&listed);
    purge_sessions(state, tx, lock, listed).await?;
    Some(ended)
}

/// The session keys of the locked user, the caller's included (spec p1/09b finding 13), under
/// `tx`'s user lock. `None` when KV failed (the caller rolls back).
pub(crate) async fn list_sessions(
    state: &Identity,
    tx: &kn_db::TenantTx<'_>,
    lock: &sql::UserLock,
) -> Option<Vec<session::Listed>> {
    session::list(&state.kv, tx.tenant().as_uuid(), lock.user(), state.clock.now())
        .await
        .ok()
}

/// How many of `listed` are live sessions.
pub(crate) fn live(listed: &[session::Listed]) -> usize {
    listed.iter().filter(|entry| entry.value.is_some()).count()
}

/// Purges `listed` under `tx`'s user lock. `None` when KV failed (the caller rolls back).
pub(crate) async fn purge_sessions(
    state: &Identity,
    tx: &kn_db::TenantTx<'_>,
    lock: &sql::UserLock,
    listed: Vec<session::Listed>,
) -> Option<()> {
    for entry in listed {
        session::purge(&state.kv, tx, lock, &entry.key).await.ok()?;
    }
    Some(())
}

/// The `security` line and the metric of sessions a password change ended.
pub(crate) fn sessions_ended(ctx: &TenantCtx, user: Uuid, sessions: usize) {
    if sessions == 0 {
        return;
    }
    let reason = Reason::PasswordChange.as_str();
    tracing::info!(
        target: "security",
        action = "session.ended",
        tenant_id = %ctx.id(),
        user_id = %user,
        reason,
        sessions,
        "sessions ended"
    );
    crate::metrics::sessions_ended(reason, sessions);
}

/// The `security` line of a refused change (reason class only).
pub(crate) fn refused(ctx: &TenantCtx, user: Uuid, reason: &'static str) {
    tracing::info!(
        target: "security",
        action = "password.change_refused",
        tenant_id = %ctx.id(),
        user_id = %user,
        reason,
        "password change refused"
    );
}
