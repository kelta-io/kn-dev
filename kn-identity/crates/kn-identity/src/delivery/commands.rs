//! Closed public command input; recipients, issuer URLs, variables, purpose and client IDs
//! are never caller choices. Runtime handlers obtain authority separately from Core A.
use crate::audit::Staged;
use crate::audit::links::{self, Acting};
use axum::http::StatusCode;
use kn_jsonapi::{ErrorObject, Source};
use serde::{Deserialize, Deserializer};
use uuid::Uuid;

/// The fixed link-issuance commands: spec p2/17's two credential commands and kn-dev spec
/// p5/03's verification mail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// First password for an ACTIVE INTERNAL user without a credential.
    Invite,
    /// Mailed reset with immediate force-change/revocation of existing OIDC access.
    Reset,
    /// A verification link for an ACTIVE non-SERVICE user with an unverified email (kn-dev spec
    /// p5/03 C11): the caller itself, or a user it manages in its own tenant.
    Verify,
}
impl Command {
    /// JSON:API resource type shared by request and accepted answer.
    pub fn resource_type(self) -> &'static str {
        match self {
            Self::Invite => "user-invitations",
            Self::Reset => "admin-password-resets",
            Self::Verify => "email-verifications",
        }
    }
    /// Core's exact admitted action.
    pub fn action(self) -> crate::core_client::security::Action {
        match self {
            Self::Invite => crate::core_client::security::Action::InviteFirstPassword,
            Self::Reset => crate::core_client::security::Action::AdminReset,
            Self::Verify => crate::core_client::security::Action::EmailVerification,
        }
    }
    /// Immutable link/intent purpose, determined by the route rather than input.
    pub fn purpose(self) -> super::crypto::Purpose {
        match self {
            Self::Invite => super::crypto::Purpose::FirstPassword,
            Self::Reset => super::crypto::Purpose::AdminReset,
            Self::Verify => super::crypto::Purpose::EmailVerification,
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    data: Data,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Data {
    #[serde(rename = "type")]
    kind: String,
    attributes: Attributes,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Attributes {
    user_id: Uuid,
    #[serde(default, deserialize_with = "optional_uuid")]
    tenant_id: Option<Uuid>,
}
fn optional_uuid<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Uuid>, D::Error> {
    Uuid::deserialize(d).map(Some)
}
/// Secret-free validated target tuple, with no caller-controlled delivery content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    /// Required target user.
    pub user: Uuid,
    /// Explicit target tenant, absent means the caller issuer's tenant.
    pub tenant: Option<Uuid>,
}
/// Preserves the shared JSON:API40 type/client-ID errors, then rejects unknown/duplicate
/// members and null optional tenant IDs through a closed struct decoder.
#[allow(clippy::result_large_err)]
pub fn parse(body: &str, command: Command) -> Result<Target, ErrorObject> {
    parse_as(body, command.resource_type())
}

/// [`parse`] for the resource type `kind` (spec p2/17's two commands and kn-dev spec p5/04's
/// `account-unlocks`, whose body is the same).
#[allow(clippy::result_large_err)]
pub fn parse_as(body: &str, kind: &str) -> Result<Target, ErrorObject> {
    let attributes = crate::web::create_attributes(body, kind)?;
    for name in ["userId", "tenantId"] {
        let value = attributes.get(name);
        if name == "tenantId" && value.is_none() {
            continue;
        }
        let prefix = if name == "userId" {
            crate::wire::USER
        } else {
            crate::wire::TENANT
        };
        if value
            .and_then(serde_json::Value::as_str)
            .and_then(|value| crate::wire::stored(prefix, value))
            .is_none_or(|id| id.is_nil())
        {
            return Err(ErrorObject::new(
                StatusCode::BAD_REQUEST,
                "INVALID_ID",
                format!("A wire id with the prefix {prefix} is required"),
            )
            .with_source(Source::Pointer(format!("/data/attributes/{name}"))));
        }
    }
    let invalid = || {
        ErrorObject::new(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", "Invalid command payload")
            .with_source(Source::Pointer("/data/attributes".to_owned()))
    };
    // Kn-dev spec p10/09 R40: the ids are wire ids; the closed decoder reads the stored UUIDs.
    let mut document: serde_json::Value = serde_json::from_str(body).map_err(|_| invalid())?;
    for (name, prefix) in [("userId", crate::wire::USER), ("tenantId", crate::wire::TENANT)] {
        if let Some(slot) = document.pointer_mut(&format!("/data/attributes/{name}"))
            && let Some(id) = slot.as_str().and_then(|text| crate::wire::stored(prefix, text))
        {
            *slot = serde_json::Value::String(id.to_string());
        }
    }
    let request: Document = serde_json::from_value(document).map_err(|_| invalid())?;
    if request.data.kind != kind {
        return Err(invalid());
    }
    let attributes = request.data.attributes;
    if attributes.user_id.is_nil() || attributes.tenant_id.is_some_and(|id| id.is_nil()) {
        return Err(invalid());
    }
    Ok(Target {
        user: attributes.user_id,
        tenant: attributes.tenant_id,
    })
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Kn-dev spec p5/04 C11 (review finding 4): every administrator command runs only for a
    /// user's code-flow token. A PAT, a service principal's (or principal-grant) token, a
    /// connected app's token and a delegated token (`act`) are `403` before core or the target is
    /// asked; no caller is `401`. (An ID token never reaches a route: the edge admits only access
    /// tokens, `oidc::userinfo`.)
    #[sqlx::test(migrations = false)]
    async fn only_a_users_code_flow_token_runs_a_command(
        pool: sqlx::postgres::PgPoolOptions,
        connect: sqlx::postgres::PgConnectOptions,
    ) {
        let s = crate::it::stack(pool, connect).await;
        let caller = crate::it::delivery::fixture_command_manager(&s).await;
        let actor = s.service_user().await;
        s.h.core.track_principal_reads(0);
        for kind in ["user-invitations", "admin-password-resets", crate::unlock::TYPE] {
            let path = format!("/acme/{kind}");
            let body = json!({"data":{"type":kind,"attributes":{"userId":Uuid::now_v7()}}}).to_string();
            let signed = s.h.assertion(s.tenant, Some(caller.user_id), "POST", &path);
            let payload = signed.split('.').nth(1).unwrap();
            let claims: serde_json::Value =
                serde_json::from_slice(&crate::util::b64url_decode(payload).unwrap()).unwrap();
            let mut cases = Vec::new();
            for amr in ["pat", "service", "app", "delegated"] {
                let mut refused = claims.clone();
                refused["amr"] = json!(amr);
                if amr == "delegated" {
                    refused["act"] = json!(actor.to_string());
                }
                cases.push((amr.to_owned(), refused, 403));
            }
            // `act` beside `oidc` is no valid assertion at all (kn-service refuses it: `401`).
            let mut anonymous = claims.clone();
            let object = anonymous.as_object_mut().unwrap();
            object.remove("sub");
            object.remove("amr");
            cases.push(("no caller".to_owned(), anonymous, 401));
            for (case, claims, status) in cases {
                let answer = s
                    .http
                    .post(format!("http://{}{path}", s.served.addr))
                    .header("kn-assertion", s.h.signer.sign_claims(&claims))
                    .header("content-type", "application/vnd.api+json")
                    .body(body.clone())
                    .send()
                    .await
                    .unwrap();
                assert_eq!(answer.status().as_u16(), status, "{kind}: {case}");
            }
        }
        assert!(s.h.core.security_requests().is_empty(), "core was never asked");
        assert_eq!(s.h.core.peak_principal_reads(), 0);
    }
    #[test]
    fn fixed_commands_refuse_delivery_overrides_duplicates_and_null_tenant() {
        for command in [Command::Invite, Command::Reset] {
            let good = json!({"data":{"type":command.resource_type(),"attributes":{"userId":crate::wire::wire(crate::wire::USER, Uuid::from_u128(1))}}});
            assert_eq!(parse(&good.to_string(), command).unwrap().user, Uuid::from_u128(1));
            for name in [
                "to",
                "recipient",
                "actionUrl",
                "templateKey",
                "variables",
                "clientId",
                "purpose",
            ] {
                let mut bad = good.clone();
                bad["data"]["attributes"][name] = json!("synthetic");
                assert!(parse(&bad.to_string(), command).is_err());
            }
            let mut bad = good.clone();
            bad["data"]["attributes"]["tenantId"] = json!(null);
            assert!(parse(&bad.to_string(), command).is_err());
            let duplicate = good.to_string().replace(
                "\"userId\":",
                &format!("\"userId\":\"{}\",\"userId\":", Uuid::from_u128(2)),
            );
            assert!(parse(&duplicate, command).is_err());
        }
    }
}

/// Secret-free accepted command result. This confirms commit, never Notify/SMTP delivery.
#[derive(Clone, Copy, Debug)]
pub struct Accepted {
    /// Stable sealed intent identity.
    pub id: Uuid,
    /// Fixed capability expiry established at final B.
    pub expires_at: jiff::Timestamp,
}
/// Closed refusal classes; raw dependency/SQL errors never escape the command operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    /// Missing/invalid interactive caller.
    #[error("authentication required")]
    Unauthorized,
    /// Current caller authority does not permit this action/protection.
    #[error("forbidden")]
    Forbidden,
    /// Authorized target does not exist.
    #[error("user not found")]
    NotFound,
    /// Current target is not eligible for either credential purpose.
    #[error("target is not an active internal user")]
    Ineligible,
    /// First-password invitation cannot replace an existing credential.
    #[error("credential already exists")]
    CredentialExists,
    /// Administrative reset requires an existing credential.
    #[error("credential missing")]
    CredentialMissing,
    /// A portal invite's target is a grant holder, or no `magic-link` method is offered to it
    /// (kn-dev spec p5/10 → Portal invites).
    #[error("no magic-link method is offered to the user")]
    MagicLinkNotOffered,
    /// Bounded dependency/current-state verification failed; no issuance fallback.
    #[error("identity delivery unavailable")]
    Unavailable,
    /// A verification target that is not ACTIVE, is SERVICE or has no email (kn-dev spec p5/03).
    #[error("target cannot verify an email")]
    Unverifiable,
    /// The target's email is already verified (kn-dev spec p5/03).
    #[error("email already verified")]
    AlreadyVerified,
    /// The window's verification links are spent; the seconds until the oldest leaves it.
    #[error("too many verification requests")]
    Throttled(u64),
}
impl From<crate::core_client::security::Error> for Failure {
    fn from(error: crate::core_client::security::Error) -> Self {
        use crate::core_client::security::Error;
        match error {
            Error::Unauthorized => Self::Unauthorized,
            Error::Forbidden => Self::Forbidden,
            Error::NotFound => Self::NotFound,
            Error::Unavailable => Self::Unavailable,
        }
    }
}
// F13: KV/session purges are safely conservative and cannot be rolled back with SQL. This
// value-free Drop guard records that possibility even when the aggregate future is canceled.
struct ResetAudit {
    tenant: Uuid,
    user: Uuid,
    actor: (Uuid, Uuid),
    sessions: Option<usize>,
    outcome: &'static str,
}
impl Drop for ResetAudit {
    fn drop(&mut self) {
        tracing::info!(target:"security",action="identity.admin_reset.decision",tenant_id=%self.tenant,user_id=%self.user,
            actor_tenant_id=%self.actor.0,actor_user_id=%self.actor.1,sessions_may_have_ended=true,
            sessions_purged=?self.sessions,commit_outcome=self.outcome,"administrative reset outcome");
    }
}
struct Plan<'a> {
    state: &'a crate::web::Identity,
    admission: &'a crate::core_client::security::CallerAdmission,
    command: Command,
    tenant: Uuid,
    user: Uuid,
    issuer: String,
    ttl: std::time::Duration,
    /// `identity.portal-invite.ttl-seconds` (kn-dev spec p5/10).
    portal_ttl: std::time::Duration,
    /// The tenant's sign-in data and the target's live assignments, read outside the locks: a
    /// portal invite needs a `magic-link` method that allows one of them (kn-dev spec p9/02 R33),
    /// so a `PORTAL` target without them is unavailable.
    sign_in: Option<(
        crate::core_client::sign_in::SignInData,
        Vec<crate::core_client::LiveAssignment>,
    )>,
    limit: usize,
    context: &'a kn_nats::EventContext,
    /// `identity.email-verification.window-seconds` (only [`Command::Verify`] counts).
    window: std::time::Duration,
    /// `identity.email-verification.max-requests`.
    max_per_window: u64,
}
impl Plan<'_> {
    async fn commit(
        &self,
        mut tx: kn_db::TenantTx<'_>,
        lock: crate::store::sql::UserLock,
        current: super::fence::Current,
    ) -> Result<Accepted, Failure> {
        use super::{
            crypto::{FrozenRequest, Identity},
            store,
        };
        use crate::core_client::security::Resource;
        use crate::store::{
            revoke::{Reason, Revocations, Selector},
            sql,
        };
        use std::collections::BTreeMap;
        if !self.admission.current(
            self.command.action(),
            self.tenant,
            Resource::User { user_id: self.user },
            current.now,
        ) {
            return Err(Failure::Unavailable);
        }
        self.admission
            .bind_deadline(&mut tx, current.now, current.clock_started)
            .map_err(|_| Failure::Unavailable)?;
        // kn-dev spec p5/10 → Portal invites: a `PORTAL` target gets a sign-in link, and a grant
        // holder target none, whoever asks.
        let portal = self.command == Command::Invite && current.row.user_type == crate::core_client::sign_in::PORTAL;
        if portal && current.protected {
            return Err(Failure::MagicLinkNotOffered);
        }
        if !self.admission.permits_protection(current.protected) {
            return Err(Failure::Forbidden);
        }
        let recipient = if self.command == Command::Verify {
            let eligible =
                current.row.tenant_active && current.row.status == "ACTIVE" && current.row.user_type != "SERVICE";
            let recipient = current.recipient().filter(|_| eligible).ok_or(Failure::Unverifiable)?;
            // kn-dev spec p5/03 C11: the window's links are counted under the user lock.
            let (count, oldest) = sql::links_since(
                &mut tx,
                Some(self.user),
                super::crypto::Purpose::EmailVerification.as_str(),
                self.window,
            )
            .await
            .map_err(|_| Failure::Unavailable)?;
            if u64::try_from(count).unwrap_or(u64::MAX) >= self.max_per_window {
                let age = oldest.unwrap_or(0.0).max(0.0);
                let left = self.window.as_secs_f64() - age;
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let retry = left.ceil().max(1.0) as u64;
                return Err(Failure::Throttled(retry));
            }
            recipient
        } else if portal {
            if !(current.row.tenant_active && current.row.status == "ACTIVE") {
                return Err(Failure::Ineligible);
            }
            let Some(recipient) = current.recipient() else {
                return Err(Failure::Ineligible);
            };
            let (data, live) = self.sign_in.as_ref().ok_or(Failure::Unavailable)?;
            let found = core_identity_data::signin::by_id(&mut tx, self.user)
                .await
                .map_err(|_| Failure::Unavailable)?;
            let offered = found
                .as_ref()
                .is_some_and(|(row, _)| data.magic_link_allowing(&row.user_type, live).is_some());
            if !offered {
                return Err(Failure::MagicLinkNotOffered);
            }
            recipient
        } else {
            if !current.active_internal() {
                return Err(Failure::Ineligible);
            }
            let Some(recipient) = current.recipient() else {
                return Err(Failure::Ineligible);
            };
            // A sign-in link sets no password, so only a first-password invite or a reset looks.
            let has = sql::has_credential(&mut tx, self.user)
                .await
                .map_err(|_| Failure::Unavailable)?;
            match (self.command, has) {
                (Command::Invite, true) => return Err(Failure::CredentialExists),
                (Command::Reset, false) => return Err(Failure::CredentialMissing),
                _ => {}
            }
            recipient
        };
        let purpose = if portal {
            super::crypto::Purpose::PortalInvite
        } else {
            self.command.purpose()
        };
        let mut revocations = Revocations::new();
        let mut reset_audit = None;
        if self.command == Command::Reset {
            if !sql::force_password_change(&mut tx, &lock)
                .await
                .map_err(|_| Failure::Unavailable)?
            {
                return Err(Failure::CredentialMissing);
            }
            revocations
                .revoke(&self.state.outbox, &mut tx, &lock, Selector::User, Reason::AdminReset)
                .await
                .map_err(|_| Failure::Unavailable)?;
            reset_audit = Some(ResetAudit {
                tenant: self.tenant,
                user: self.user,
                actor: self.admission.actor(),
                sessions: None,
                outcome: "NOT_COMMITTED",
            });
            let sessions = crate::password::forced::end_sessions(self.state, &tx, &lock)
                .await
                .ok_or(Failure::Unavailable)?;
            if let Some(audit) = &mut reset_audit {
                audit.sessions = Some(sessions);
            }
        }
        let epoch = store::credential_epoch(&mut tx, &lock)
            .await
            .map_err(|_| Failure::Unavailable)?;
        let token = crate::claim::new_token();
        let link = Uuid::now_v7();
        let id = Uuid::now_v7();
        let expires_at = current.now + if portal { self.portal_ttl } else { self.ttl };
        let identity =
            Identity::new(self.tenant, id, self.user, Some(link), purpose).map_err(|_| Failure::Unavailable)?;
        // Kn-dev spec p9/08 R17: the recipient's node, on the mail and on its link.
        let node = super::node::of_recipient(&mut tx, &lock)
            .await
            .map_err(|_| Failure::Unavailable)?;
        let action = if self.command == Command::Verify {
            crate::recovery::verify_url(&self.issuer, &token.token)
        } else if portal {
            crate::magic_link::url(&self.issuer, &token.token)
        } else {
            crate::claim::url(&self.issuer, &token.token)
        };
        let action = super::node::link(action, node);
        let expires = expires_at.to_string();
        let mut variables = BTreeMap::from([("actionUrl", action.expose().as_str()), ("expiresAt", expires.as_str())]);
        if let Some(name) = current.row.first_name.as_deref().filter(|name| !name.trim().is_empty()) {
            variables.insert("firstName", name);
        }
        if self.command == Command::Verify {
            variables.insert("email", recipient);
        }
        let request = FrozenRequest::freeze(identity, recipient, variables, node, self.limit)
            .map_err(|_| Failure::Unavailable)?;
        let envelope = self
            .state
            .delivery_key
            .seal(identity, &request)
            .map_err(|_| Failure::Unavailable)?;
        let actor = self.admission.actor();
        let revoked = store::insert_link(
            &mut tx,
            &lock,
            store::NewLink {
                id: link,
                row: sql::NewLink {
                    user_id: self.user,
                    token_hash: &token.hash,
                    login: recipient,
                    expires_at,
                    created_by_tenant_id: Some(actor.0),
                    created_by_user_id: Some(actor.1),
                    minted_by_platform_admin: self.admission.platform_admin(),
                },
                purpose,
                generation: &current.generation,
                credential_epoch: epoch,
                resume: None,
                headless: None,
                activates: false,
            },
        )
        .await
        .map_err(|_| Failure::Unavailable)?;
        store::insert_intent(
            &mut tx,
            &lock,
            store::NewIntent {
                identity,
                work: None,
                generation: &current.generation,
                credential_epoch: epoch,
                protected: current.protected,
                envelope: &envelope,
                expires_at: Some(expires_at),
                org_node: node,
            },
        )
        .await
        .map_err(|_| Failure::Unavailable)?;
        let wake = super::queue::wake(&self.state.outbox, &mut tx, &lock, id, self.context)
            .await
            .map_err(|_| Failure::Unavailable)?;
        if let Some(audit) = &mut reset_audit {
            audit.outcome = "COMMIT_UNCONFIRMED";
        }
        let mut staged = Staged::new();
        let acting = Acting::caller(self.tenant, actor);
        links::stage_minted(
            &self.state.audit,
            &mut tx,
            &mut staged,
            &acting,
            self.user,
            link,
            expires_at,
            purpose,
        )
        .await
        .map_err(|_| Failure::Unavailable)?;
        if self.command == Command::Verify {
            let event = acting
                .on(crate::audit::events::email_verification_requested(actor.1, self.user))
                .build()
                .map_err(|_| Failure::Unavailable)?;
            staged
                .enqueue(&self.state.audit, &mut tx, event)
                .await
                .map_err(|_| Failure::Unavailable)?;
        }
        revocations
            .commit_audited(&self.state.outbox, tx, vec![wake], staged, &self.state.audit)
            .await
            .map_err(|_| Failure::Unavailable)?;
        if let Some(audit) = &mut reset_audit {
            audit.outcome = "COMMITTED";
        }
        for old in revoked {
            crate::claim::audit(
                "claim_link.revoked",
                old,
                self.tenant,
                self.user,
                Some(actor),
                Some("superseded"),
            );
        }
        crate::claim::audit("claim_link.minted", link, self.tenant, self.user, Some(actor), None);
        Ok(Accepted { id, expires_at })
    }
}
/// Runs caller admission and target observation outside locks, then one atomic link/intent/
/// outbox decision under the original finite request budget. A changed observation replans
/// only after rollback and never resets that budget. Notify is never called here.
pub async fn execute(
    state: &crate::web::Identity,
    ctx: &crate::web::TenantCtx,
    target: Target,
    command: Command,
    context: &kn_nats::EventContext,
) -> Result<Accepted, Failure> {
    use super::fence;
    use crate::core_client::security::{AdmissionRequest, Resource};
    let controls = state.settings.platform().delivery();
    let deadline = tokio::time::Instant::now() + controls.decision_deadline;
    let tenant = target.tenant.unwrap_or(ctx.id());
    let request =
        AdmissionRequest::for_context(ctx, command.action(), tenant, Resource::User { user_id: target.user })?;
    let admission = state.core.security_admit(request, deadline).await?;
    let tenant_meta = state.tenants.by_id(tenant).ok_or(Failure::Unavailable)?;
    let tenant_id = kn_db::TenantId::from_uuid(tenant).map_err(|_| Failure::Unavailable)?;
    let tenant_values = tokio::time::timeout_at(deadline, state.settings.tenant(tenant_id))
        .await
        .map_err(|_| Failure::Unavailable)?
        .map_err(|_| Failure::Unavailable)?;
    let recovery = tenant_values.recovery();
    let ttl = if command == Command::Verify {
        recovery.verify_ttl
    } else {
        tenant_values.claim_link_ttl()
    };
    // A portal invite's offer check (kn-dev spec p5/10), read outside every lock; best effort, so
    // an `INTERNAL` target never waits on it.
    let sign_in = if command == Command::Invite {
        let data = tokio::time::timeout_at(
            deadline,
            state
                .core
                .sign_in_data(tenant, crate::core_client::sign_in::Query::default(), &[]),
        )
        .await
        .ok()
        .and_then(Result::ok);
        let live = tokio::time::timeout_at(deadline, crate::assignments::live_of_user(state, tenant, target.user))
            .await
            .ok()
            .and_then(Result::ok);
        data.zip(live)
    } else {
        None
    };
    let plan = Plan {
        state,
        admission: &admission,
        command,
        tenant,
        user: target.user,
        issuer: state.issuer.tenant_issuer(&tenant_meta.slug),
        ttl,
        portal_ttl: tenant_values.portal_invite_ttl(),
        sign_in,
        limit: controls.max_request_bytes,
        context,
        window: recovery.verify_window,
        max_per_window: recovery.verify_max_per_window,
    };
    let scope = crate::store::scope(tenant_id);
    if command == Command::Verify {
        // The flag is read after admission, so it discloses nothing the caller may not manage. A
        // verification that lands after this read only makes the mail redundant.
        let principal = tokio::time::timeout_at(deadline, state.core.principal(tenant, target.user))
            .await
            .map_err(|_| Failure::Unavailable)?;
        match principal {
            Ok(principal) if principal.email_verified => return Err(Failure::AlreadyVerified),
            Ok(_) | Err(crate::core_client::CoreError::NotFound) => {}
            Err(_) => return Err(Failure::Unavailable),
        }
    }
    loop {
        if tokio::time::Instant::now() >= deadline {
            return Err(Failure::Unavailable);
        }
        let observed = match state.core.security_subject(tenant, target.user, deadline).await {
            Ok(observed) => Some(observed),
            Err(crate::core_client::security::Error::NotFound) => None,
            Err(error) => return Err(error.into()),
        };
        let mut tx = tokio::time::timeout_at(
            deadline,
            state.db.begin_tenant(&scope, kn_db::NodeBinding::root("test")),
        )
        .await
        .map_err(|_| Failure::Unavailable)?
        .map_err(|_| Failure::Unavailable)?;
        let lock = fence::lock(&mut tx, target.user, deadline)
            .await
            .map_err(|_| Failure::Unavailable)?;
        let Some(observed) = observed else {
            // A404 observation is not authority to disclose a target after A expires. Prove
            // absence under the actual metadata/user locks and a fresh, still-current A.
            let row = core_identity_data::security::target(&mut tx, target.user)
                .await
                .map_err(|_| Failure::Unavailable)?;
            let clock_started = tokio::time::Instant::now();
            let now = crate::store::sql::fresh_now(&mut tx)
                .await
                .map_err(|_| Failure::Unavailable)?;
            if !admission.current(command.action(), tenant, Resource::User { user_id: target.user }, now) {
                return Err(Failure::Unavailable);
            }
            admission
                .bind_deadline(&mut tx, now, clock_started)
                .map_err(|_| Failure::Unavailable)?;
            tx.rollback().await.map_err(|_| Failure::Unavailable)?;
            if row.is_none() {
                return Err(Failure::NotFound);
            }
            continue;
        };
        match fence::target(&mut tx, &lock, &observed, deadline).await {
            Ok(Some(current)) => {
                let effective = admission
                    .effective_deadline(current.now, current.clock_started)
                    .map_err(|_| Failure::Unavailable)?
                    .min(current.deadline);
                // Own the transaction inside the bounded future: timeout cancels sequential KV
                // work and drops/rolls back B, rather than merely rejecting a later SQL commit.
                return tokio::time::timeout_at(effective, plan.commit(tx, lock, current))
                    .await
                    .map_err(|_| Failure::Unavailable)?;
            }
            Ok(None) => {
                let clock_started = tokio::time::Instant::now();
                let now = crate::store::sql::fresh_now(&mut tx)
                    .await
                    .map_err(|_| Failure::Unavailable)?;
                if !admission.current(command.action(), tenant, Resource::User { user_id: target.user }, now) {
                    return Err(Failure::Unavailable);
                }
                admission
                    .bind_deadline(&mut tx, now, clock_started)
                    .map_err(|_| Failure::Unavailable)?;
                tx.rollback().await.map_err(|_| Failure::Unavailable)?;
                return Err(Failure::NotFound);
            }
            Err(fence::Error::Replan) => {
                tx.rollback().await.map_err(|_| Failure::Unavailable)?;
            }
            Err(fence::Error::Unavailable) => return Err(Failure::Unavailable),
        }
    }
}

impl Failure {
    pub(crate) fn object(self) -> ErrorObject {
        let (status, code, detail) = match self {
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "Authentication required"),
            Self::Forbidden => (
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "Current caller cannot perform this action",
            ),
            Self::NotFound => (StatusCode::NOT_FOUND, "NOT_FOUND", "User not found"),
            Self::Ineligible => (
                StatusCode::BAD_REQUEST,
                "INVALID_PAYLOAD",
                "The user is not an ACTIVE INTERNAL user",
            ),
            Self::CredentialExists => (
                StatusCode::CONFLICT,
                "CREDENTIAL_EXISTS",
                "The user already has a credential",
            ),
            Self::CredentialMissing => (StatusCode::CONFLICT, "CREDENTIAL_MISSING", "The user has no credential"),
            Self::MagicLinkNotOffered => (
                StatusCode::CONFLICT,
                "MAGIC_LINK_NOT_OFFERED",
                "No magic-link method is offered to the user",
            ),
            Self::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "SERVICE_UNAVAILABLE",
                "The service is unavailable",
            ),
            Self::Unverifiable => (
                StatusCode::BAD_REQUEST,
                "INVALID_PAYLOAD",
                "The user is not an ACTIVE user with an email",
            ),
            Self::AlreadyVerified => (
                StatusCode::CONFLICT,
                "EMAIL_ALREADY_VERIFIED",
                "The user's email is already verified",
            ),
            Self::Throttled(_) => (
                StatusCode::TOO_MANY_REQUESTS,
                "TOO_MANY_ATTEMPTS",
                "Too many verification requests; try again later",
            ),
        };
        let error = ErrorObject::new(status, code, detail);
        if matches!(self, Self::Ineligible | Self::Unverifiable) {
            error.with_source(Source::Pointer("/data/attributes/userId".to_owned()))
        } else {
            error
        }
    }
}
/// kn-dev spec p5/04 C11 (review finding 4): the allowlist of every administrator command (the two
/// of spec p2/17 and the unlock). The caller is a user's access token from the code flow: a
/// subject, `amr` `oidc`, no `act`. Anything else, a PAT, a service principal's or a connected
/// app's token, a delegated token and any token kind added later, is `403` before the target is
/// looked up; no caller is `401`.
pub(crate) fn code_flow_caller(assertion: &kn_service::assertion::Assertion) -> Result<(), Failure> {
    use kn_service::assertion::Amr;
    if assertion.subject.is_none() {
        return Err(Failure::Unauthorized);
    }
    if assertion.amr != Some(Amr::Oidc) || assertion.actor.is_some() {
        return Err(Failure::Forbidden);
    }
    Ok(())
}

struct Http<'a> {
    state: &'a crate::web::Identity,
    ctx: &'a crate::web::TenantCtx,
    request: &'a kn_service::RequestId,
    path: &'a str,
}
impl Http<'_> {
    async fn answer(&self, body: &str, command: Command) -> axum::response::Response {
        use crate::web::{api_created, api_error};
        if let Err(failure) = code_flow_caller(&self.ctx.assertion) {
            return api_error(self.request, self.path, failure.object());
        }
        let target = match parse(body, command) {
            Ok(target) => target,
            Err(error) => return api_error(self.request, self.path, error),
        };
        // kn-dev spec p5/03 C11: a verification is never asked for another tenant's user.
        if command == Command::Verify && target.tenant.is_some_and(|tenant| tenant != self.ctx.id()) {
            return api_error(self.request, self.path, Failure::Forbidden.object());
        }
        let context = kn_nats::EventContext {
            correlation_id: Some(self.request.as_str().to_owned()),
            user_id: self.ctx.assertion.subject,
            // Kn-dev spec p9/06 R36: the caller's bound node.
            org_node: self.ctx.assertion.binding.map(|binding| binding.node),
        };
        match execute(self.state, self.ctx, target, command, &context).await {
            Err(Failure::Throttled(seconds)) => {
                let mut response = api_error(self.request, self.path, Failure::Throttled(seconds).object());
                response
                    .headers_mut()
                    .insert(axum::http::header::RETRY_AFTER, axum::http::HeaderValue::from(seconds));
                response
            }
            Err(error) => api_error(self.request, self.path, error.object()),
            Ok(accepted) => {
                let resource = kn_jsonapi::Resource::new(command.resource_type(), accepted.id.to_string())
                    .attribute("state", "PENDING")
                    .attribute("expiresAt", accepted.expires_at.to_string());
                let mut response = api_created(self.request, self.path, resource);
                if response.status() == StatusCode::CREATED {
                    *response.status_mut() = StatusCode::ACCEPTED;
                }
                response
            }
        }
    }
}
macro_rules! command_handler {
    ($(#[$doc:meta])* $name:ident => $command:expr) => {
        $(#[$doc])*
        pub async fn $name(
            axum::extract::State(state):axum::extract::State<crate::web::AppState>,
            axum::extract::Path(slug):axum::extract::Path<String>,
            method:axum::http::Method,
            uri:axum::http::Uri,
            request_id:kn_service::RequestId,
            headers:axum::http::HeaderMap,
            body:String,
        )->axum::response::Response {
            use axum::response::IntoResponse as _;
            let ctx=match crate::web::resolve(&state,&headers,&method,&uri,&slug) {Ok(ctx)=>ctx,Err(refusal)=>return refusal.into_response()};
            let http=Http {state:&state,ctx:&ctx,request:&request_id,path:uri.path()};
            let mut response=http.answer(&body,$command).await;
            crate::pages::security_headers(response.headers_mut());
            crate::web::cors(&headers,&state.settings.platform().cors_origins(),false,&mut response);
            response
        }
    };
}
command_handler!(
    /// Authenticated OIDC-only `POST I/user-invitations`, with secret-free202 commit receipt.
    invite => Command::Invite
);
command_handler!(
    /// Authenticated OIDC-only `POST I/admin-password-resets`, revoking current OIDC access
    /// in the same decision that creates the reset link/sealed intent.
    reset => Command::Reset
);
command_handler!(
    /// Authenticated OIDC-only `POST I/email-verifications` (kn-dev spec p5/03 C11): the caller's
    /// own verification mail, or a managed user's; `202` with the intent, never the link.
    verify => Command::Verify
);

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod http_tests {
    use super::*;
    use crate::testing::{Served, harness_with, lazy_db};
    #[tokio::test]
    async fn credential_commands_refuse_anonymous_before_target_or_dependency_lookup() {
        let h = harness_with(lazy_db(), vec![], false).await;
        let tenant = h.tenant("acme").await;
        let served = Served::start(h.state.clone()).await;
        for command in [Command::Invite, Command::Reset] {
            let path = format!("/acme/{}", command.resource_type());
            let body =
                serde_json::json!({"data":{"type":command.resource_type(),"attributes":{"userId":Uuid::now_v7()}}})
                    .to_string();
            let (status, headers, body) = h
                .call(&served, tenant, "POST", &path, Some(("application/vnd.api+json", body)))
                .await;
            assert_eq!(status, 401);
            assert_eq!(headers["cache-control"], "no-store");
            let error: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(error["errors"][0]["code"], "UNAUTHORIZED");
        }
        served.stop().await;
    }
}
