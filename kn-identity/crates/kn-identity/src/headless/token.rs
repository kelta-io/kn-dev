//! A link-code at `POST I/oauth2/token` (kn-dev spec p5/11 → The token step): `grant_type`
//! `authorization_code`, the code a `ksl_` link-code, PKCE always. The token endpoint hands any
//! code with the prefix here after client authentication.
//!
//! 1. Only a portal app of the issuer's tenant presents a link-code; any other client gets
//!    `invalid_grant`.
//! 2. The link in the issuer tenant's `TenantTx`. A redeemed link presented again by its own
//!    request's client with its `redirect_uri` revokes the grant it issued (`code-reuse`); from
//!    anyone else it revokes nothing.
//! 3. The client, the redirect URI and PKCE against the stored request: a mismatch is
//!    `invalid_grant` and leaves the link open.
//! 4. A `PORTAL_SIGNUP` link first activates its user at core (no transaction open): `404`/`409`
//!    revoke it `ineligible`; unreachable is `503`, the link stays open.
//! 5. Under the user lock: the link again, the user's checks, the conditional redeem, the other
//!    credential links superseded, the grant (no session), the audit entries, one commit.
//! 6. After the commit: core's login stamp and the email stamp (p5/03 C10).

use axum::http::HeaderMap;
use axum::response::Response;
use kn_config::Secret;
use kn_db::TenantId;
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

use super::core::Activation;
use super::store::{self, LinkCode};
use crate::audit::Staged;
use crate::audit::events;
use crate::audit::links::{self, Acting};
use crate::clients::Client;
use crate::core_client::security;
use crate::delivery::crypto::Purpose;
use crate::delivery::fence;
use crate::oidc::claims::{Issue, issue};
use crate::oidc::refresh;
use crate::oidc::token::TokenError;
use crate::store::revoke::{Reason, Selector};
use crate::store::sql::{self, GrantInsertError, NewGrant, NewRefresh};
use crate::util::{b64url, sha256};
use crate::web::{Identity, TenantCtx};

const INVALID_GRANT: TokenError = TokenError::BadRequest("invalid_grant", "The code is not valid.");

/// What the request presented besides the code.
pub struct Presented<'a> {
    /// The authenticated client.
    pub client: &'a Client,
    /// `redirect_uri`.
    pub redirect_uri: Option<&'a str>,
    /// `code_verifier`.
    pub verifier: Option<&'a str>,
}

fn is_verifier(v: &str) -> bool {
    (43..=128).contains(&v.len())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

/// Step 3: the stored request's client, redirect URI (byte for byte) and S256 challenge.
pub fn matches(link: &LinkCode, presented: &Presented<'_>) -> bool {
    presented.client.client_id == link.client_id
        && presented.redirect_uri == Some(link.redirect_uri.as_str())
        && presented
            .verifier
            .is_some_and(|v| is_verifier(v) && b64url(&sha256(v.as_bytes())) == link.code_challenge)
}

impl From<sqlx::Error> for TokenError {
    fn from(_: sqlx::Error) -> Self {
        Self::Unavailable
    }
}

/// The link-code grant: steps 1 to 6.
///
/// # Errors
///
/// `invalid_grant` for every refused code, `503` when a dependency failed.
pub async fn grant(
    state: &Identity,
    ctx: &TenantCtx,
    _headers: &HeaderMap,
    code: &str,
    presented: Presented<'_>,
) -> Result<Response, TokenError> {
    // 1. A portal app only.
    if state
        .connected_apps
        .portal_app(ctx.id(), &presented.client.client_id)
        .is_none()
    {
        return Err(INVALID_GRANT);
    }
    if presented.verifier.is_some_and(|v| !is_verifier(v)) {
        return Err(TokenError::BadRequest("invalid_request", "code_verifier is not valid."));
    }
    let Some(hash) = crate::claim::link_code_hash(code) else {
        return Err(INVALID_GRANT);
    };
    let tenant = ctx.tenant_id().ok_or(TokenError::Unavailable)?;
    let scope = crate::store::scope(tenant);
    // 2. The link, in any state.
    let link = {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:headless/token"))
            .await
            .map_err(|_| TokenError::Unavailable)?;
        let link = store::link_code(&mut tx, &hash, false).await?;
        tx.commit().await.map_err(|_| TokenError::Unavailable)?;
        link
    };
    let Some(link) = link else {
        return Err(INVALID_GRANT);
    };
    if link.redeemed {
        // Only the request's own client with its redirect URI proves it held the code.
        if presented.client.client_id == link.client_id && presented.redirect_uri == Some(link.redirect_uri.as_str()) {
            refresh::revoke_in_own_tx(state, ctx, link.user_id, Selector::Code(&hash), Reason::CodeReuse)
                .await
                .map_err(|_| TokenError::Unavailable)?;
        }
        return Err(INVALID_GRANT);
    }
    // 3. The stored request; a mismatch spends nothing.
    if !link.open || !matches(&link, &presented) {
        return Err(INVALID_GRANT);
    }
    let values = state
        .settings
        .tenant(tenant)
        .await
        .map_err(|_| TokenError::Unavailable)?;
    let deadline = Instant::now() + state.settings.platform().delivery().decision_deadline;
    // 4. A signup's activation at core, with no transaction open.
    let mut generation = link.subject_generation.clone().ok_or(TokenError::Unavailable)?;
    if link.purpose == Purpose::PortalSignup.as_str() {
        let timeout = state.settings.platform().core_timeout();
        match state
            .signups
            .activate(
                tenant.as_uuid(),
                link.user_id,
                &link.login,
                &link.client_id,
                &generation,
                timeout,
            )
            .await
        {
            Activation::Active {
                subject_generation,
                activated: wrote,
            } => {
                generation = subject_generation;
                if wrote {
                    record_completed(state, tenant, &link).await;
                }
            }
            Activation::Ineligible => {
                revoke_ineligible(state, tenant, &link, deadline).await?;
                return Err(INVALID_GRANT);
            }
            Activation::Unavailable => return Err(TokenError::Unavailable),
        }
    }
    // 5. The redemption under the user lock.
    let answer = timeout_at(
        deadline,
        redeem(
            state,
            ctx,
            tenant,
            &values,
            &link,
            &hash,
            &generation,
            presented.client,
            deadline,
        ),
    )
    .await
    .map_err(|_| TokenError::Unavailable)??;
    // 6. After the commit.
    if let Err(error) = state.core.record_login(ctx.id(), link.user_id).await {
        tracing::warn!(%error, "recording the login failed; the sign-in stands");
    }
    let purpose = Purpose::parse(&link.purpose).map_err(|_| TokenError::Unavailable)?;
    crate::recovery::stamp_after_redeem(state, tenant, link.user_id, &link.login, purpose).await;
    crate::claim::audit("claim_link.redeemed", link.id, ctx.id(), link.user_id, None, None);
    tracing::info!(
        target: "security",
        action = "sign_in.succeeded",
        tenant_id = %ctx.id(),
        user_id = %link.user_id,
        "headless sign-in"
    );
    Ok(answer)
}

/// `portal-signup.completed`, once: only the activation that wrote it records it.
async fn record_completed(state: &Identity, tenant: TenantId, link: &LinkCode) {
    let written = async {
        let scope = crate::store::scope(tenant);
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:headless/token"))
            .await
            .ok()?;
        let event = events::portal_signup_completed(link.user_id, &link.client_id)
            .build()
            .ok()?;
        let mut staged = Staged::new();
        staged.enqueue(&state.audit, &mut tx, event).await.ok()?;
        staged.commit(&state.audit, tx).await.ok()
    }
    .await;
    if written.is_none() {
        tracing::warn!(tenant_id = %tenant.as_uuid(), user_id = %link.user_id, "signup activated, its audit entry failed");
    }
}

/// Revokes `link` `ineligible` under its user's lock, with `claim-link.revoked`.
async fn revoke_ineligible(
    state: &Identity,
    tenant: TenantId,
    link: &LinkCode,
    deadline: Instant,
) -> Result<(), TokenError> {
    let scope = crate::store::scope(tenant);
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:headless/token"))
        .await
        .map_err(|_| TokenError::Unavailable)?;
    let lock = fence::lock(&mut tx, link.user_id, deadline)
        .await
        .map_err(|_| TokenError::Unavailable)?;
    let revoked = store::revoke(&mut tx, &lock, link.id, "ineligible").await?;
    let mut staged = Staged::new();
    links::stage_revoked(&state.audit, &mut tx, &mut staged, &Acting::system(), link.user_id)
        .await
        .map_err(|_| TokenError::Unavailable)?;
    staged
        .commit(&state.audit, tx)
        .await
        .map_err(|_| TokenError::Unavailable)?;
    if revoked {
        crate::claim::audit(
            "claim_link.revoked",
            link.id,
            tenant.as_uuid(),
            link.user_id,
            None,
            Some("ineligible"),
        );
    }
    Ok(())
}

#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "the redemption's steps under one lock"
)]
async fn redeem(
    state: &Identity,
    ctx: &TenantCtx,
    tenant: TenantId,
    values: &crate::settings::Values,
    link: &LinkCode,
    hash: &Secret<[u8; 32]>,
    generation: &str,
    client: &Client,
    deadline: Instant,
) -> Result<Response, TokenError> {
    let user = link.user_id;
    let scope = crate::store::scope(tenant);
    let data = crate::pages::read::sign_in_data(state, ctx, &[])
        .await
        .map_err(|_| TokenError::Unavailable)?;
    // Kn-dev spec p9/02 R15, R33: the user's live assignments, read before the lock (no core call
    // under it). `None`: no active user at the link's address.
    let found = match state.core.lookup(ctx.id(), &link.login).await {
        Ok(found) if found.user_id == user => Some(found),
        Ok(_) | Err(crate::core_client::CoreError::NotFound) => None,
        Err(crate::core_client::CoreError::Unavailable(_)) => return Err(TokenError::Unavailable),
    };
    // The tenant's `magic-link` method for the user's type (a tenant has at most one).
    let magic_link = |user_type: &str| {
        data.methods
            .iter()
            .find(|m| m.kind == crate::core_client::sign_in::MAGIC_LINK_KIND && m.signs_in(user_type))
    };
    loop {
        let observation = match state.core.security_subject(tenant.as_uuid(), user, deadline).await {
            Ok(value) => Some(value),
            Err(security::Error::NotFound) => None,
            Err(_) => return Err(TokenError::Unavailable),
        };
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:headless/token"))
            .await
            .map_err(|_| TokenError::Unavailable)?;
        let lock = fence::lock(&mut tx, user, deadline)
            .await
            .map_err(|_| TokenError::Unavailable)?;
        let current = match &observation {
            Some(observation) => match fence::target(&mut tx, &lock, observation, deadline).await {
                Ok(value) => value,
                Err(fence::Error::Replan) => {
                    tx.rollback().await.map_err(|_| TokenError::Unavailable)?;
                    continue;
                }
                Err(fence::Error::Unavailable) => return Err(TokenError::Unavailable),
            },
            None => None,
        };
        // The link again, locked: a parallel redemption may have spent it.
        let Some(locked) = store::link_code(&mut tx, hash, true).await? else {
            return Err(INVALID_GRANT);
        };
        if locked.id != link.id || !locked.open {
            return Err(INVALID_GRANT);
        }
        // The user: ACTIVE, the generation the link expects, its address, offered, no grant.
        let fresh = core_identity_data::signin::by_id(&mut tx, user).await?;
        let platform_admin = observation.as_ref().is_some_and(|o| o.platform_admin());
        let eligible = match (&current, &fresh) {
            (Some(current), Some((row, _))) => {
                current.row.tenant_active
                    && current.row.status == "ACTIVE"
                    && current.row.user_type == "PORTAL"
                    && current.generation.as_str() == generation
                    && current.recipient() == Some(link.login.as_str())
                    && !current.protected
                    && !platform_admin
                    && magic_link(&row.user_type).is_some()
            }
            _ => false,
        };
        if !eligible {
            let revoked = store::revoke(&mut tx, &lock, link.id, "ineligible").await?;
            let mut staged = Staged::new();
            links::stage_revoked(&state.audit, &mut tx, &mut staged, &Acting::system(), user)
                .await
                .map_err(|_| TokenError::Unavailable)?;
            staged
                .commit(&state.audit, tx)
                .await
                .map_err(|_| TokenError::Unavailable)?;
            if revoked {
                crate::claim::audit(
                    "claim_link.revoked",
                    link.id,
                    tenant.as_uuid(),
                    user,
                    None,
                    Some("ineligible"),
                );
            }
            return Err(INVALID_GRANT);
        }
        let Some((row, _)) = fresh else {
            return Err(TokenError::Unavailable);
        };
        let Some(method) = magic_link(&row.user_type) else {
            return Err(TokenError::Unavailable);
        };
        // Kn-dev spec p9/02 R15: the default rule, without a picker; R33: the method's `profiles`
        // judged on the live assignments. None the method allows: nothing is spent.
        let Some(chosen) = found
            .as_ref()
            .and_then(|found| crate::assignments::non_interactive(found, method, state.clock.now()))
        else {
            tx.rollback().await.map_err(|_| TokenError::Unavailable)?;
            return Err(INVALID_GRANT);
        };
        // Headless sign-in has no MFA step (C12): the link stays open for a hosted sign-in. R33:
        // the rule is the picked profile's; kn-dev spec p9/09 R27: and the picked node's.
        let live = found.as_ref().map_or(&[][..], |found| found.assignments.as_slice());
        let target = crate::assignments::target_of(live, &chosen);
        let done = match crate::mfa::decide(&mut tx, &lock, method, target, crate::mfa::rule::Idp::default()).await? {
            crate::mfa::Decision::Done(done) => done,
            crate::mfa::Decision::Step(_) => {
                tx.rollback().await.map_err(|_| TokenError::Unavailable)?;
                return Err(INVALID_GRANT);
            }
        };
        if !sql::redeem_link(&mut tx, link.id).await? {
            return Err(INVALID_GRANT);
        }
        let superseded = sql::supersede_credential_links(&mut tx, user).await?;
        crate::magic_link::store::cancel_mail(&mut tx, &lock, &superseded).await?;
        crate::magic_link::store::cancel_mail(&mut tx, &lock, &[link.id]).await?;
        let subject = crate::oidc::claims::Subject {
            user_id: row.user_id,
            email: Some(row.email.clone()),
            profile_id: row.profile_id,
            profile_name: row.profile_name.clone(),
            user_type: row.user_type.clone(),
            display_name: row.display_name.clone(),
            email_verified: row.email_verified,
            binding: None,
        }
        .bound(chosen.pick, Some(chosen.profile_id), Some(chosen.profile_name.clone()));
        let issued_at = sql::now(&mut tx).await.map_err(|_| TokenError::Unavailable)?;
        let refresh_token = if client.refresh_tokens {
            let (expires_at, family_expires_at) = refresh::lifetimes_for(values, client, issued_at, None);
            Some((refresh::new_token(), expires_at, family_expires_at))
        } else {
            None
        };
        let amr = done.amr().to_vec();
        let tokens = issue(
            &state.keys,
            &Issue {
                issuer: &ctx.issuer,
                tenant_id: ctx.id(),
                client,
                scope: &link.scope,
                subject: &subject,
                auth_time: issued_at,
                nonce: link.nonce.as_deref(),
                sid: None,
                acr: None,
                amr: &amr,
                issued_at,
            },
        );
        let grant_id = Uuid::now_v7();
        let inserted = sql::insert_grant(
            &mut tx,
            &lock,
            &NewGrant {
                id: grant_id,
                client_id: &client.client_id,
                session_sid: None,
                code_hash: Some(hash),
                scope: &link.scope,
                auth_time: issued_at,
                acr: None,
                amr: &amr,
                access_jti: tokens.access_jti,
                access_expires_at: tokens.access_expires_at,
                device: Default::default(),
                refresh: refresh_token
                    .as_ref()
                    .map(|(token, expires_at, family_expires_at)| NewRefresh {
                        hash: Secret::new(*token.hash.expose()),
                        expires_at: *expires_at,
                        family_expires_at: *family_expires_at,
                    }),
                binding: chosen.pick.bound(),
                sign_in_method: Some(&method.name),
                method: Some(crate::session::MethodId::of(method)),
            },
        )
        .await;
        match inserted {
            Ok(()) => {}
            Err(GrantInsertError::CodeReused) => return Err(INVALID_GRANT),
            Err(GrantInsertError::Db(_)) => return Err(TokenError::Unavailable),
        }
        let mut audit = Staged::new();
        for builder in [
            events::headless_sign_in_succeeded(user, &link.client_id, &method.name, &link.purpose),
            events::claim_link_redeemed_for(user, link.id, &link.purpose, Some(&link.client_id)),
        ] {
            let event = builder.build().map_err(|_| TokenError::Unavailable)?;
            audit
                .enqueue(&state.audit, &mut tx, event)
                .await
                .map_err(|_| TokenError::Unavailable)?;
        }
        links::stage_revoked(&state.audit, &mut tx, &mut audit, &Acting::user(user), user)
            .await
            .map_err(|_| TokenError::Unavailable)?;
        crate::connected_apps::audit::commit_user_issue_with(
            &state.audit,
            tx,
            client,
            &crate::connected_apps::audit::UserIssue {
                grant_id,
                jti: tokens.access_jti,
                grant_type: "authorization_code",
                scope: &link.scope,
                exp: tokens.access_expires_at,
                subject: user,
            },
            values.app_audit_window(),
            audit,
        )
        .await
        .map_err(|_| TokenError::Unavailable)?;
        for old in &superseded {
            crate::claim::audit(
                "claim_link.revoked",
                *old,
                tenant.as_uuid(),
                user,
                None,
                Some("superseded"),
            );
        }
        crate::metrics::connected_app_token("authorization_code", "issued");
        crate::assignments::record_use(state, ctx.id(), chosen.pick.assignment).await;
        return Ok(refresh::token_answer(
            client,
            &refresh::RefreshCookie::of(state, ctx),
            &tokens,
            &link.scope,
            refresh_token
                .as_ref()
                .map(|(token, expires_at, _)| (token, *expires_at)),
            issued_at,
        ));
    }
}
