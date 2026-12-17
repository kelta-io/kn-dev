//! Kn-dev spec p9/09 R15–R17: provisioning by a provider bound to an org node. **Security path**
//! (the parent's).
//!
//! The email's domain must be an `ACTIVE` email domain at the provider's node or below (R15,
//! C3); the provider's `emailDomains` is never read. The mapped profile is judged against
//! `provisioning.ceiling` by spec p9/07 R6 ([`core_metadata::ceiling::judge`]) in the write's
//! transaction, at every create and every reapply (C5), so a profile that later gained a
//! permission is refused then. A refusal writes nothing.

use axum::http::StatusCode;
use core_authz::error::ApiError;
use core_metadata::ceiling::{self, Ceiling};
use core_metadata::store::{Record, Tx};
use core_metadata::{Pipeline, PlatformWriter, Request, auth_methods};
use core_tenancy::email_domains;
use kn_db::{Db, TenantTx};
use serde_json::json;
use uuid::Uuid;

use super::{
    ATTRIBUTES, Acted, Body, Outcome, PROVISIONED_EVENT, PROVISIONING_CEILING, PROVISIONING_DOMAIN_NOT_VERIFIED,
    PROVISIONING_NODE_UNRESOLVED, PROVISIONING_UNMAPPED, PROVISIONING_USER, Placed, Provider, Provisioned,
    REMAPPED_EVENT, Remapped, Rules, audited, condition_refused, conflict, create_user, existing, profile_id,
    record_id, refused, store_receipt, stored,
};

/// The `org-assignments` collection.
const ORG_ASSIGNMENTS: &str = "org-assignments";

/// The node of the `ACTIVE` email domain of `email` at `top` or below, if any (R15).
pub(crate) async fn domain_node(tx: &mut TenantTx<'_>, top: Uuid, email: &str) -> Result<Option<Uuid>, ApiError> {
    let Some(domain) = email_domains::domain_of(email) else {
        return Ok(None);
    };
    let tenant = tx.tenant().as_uuid();
    Ok(sqlx::query_scalar(
        "SELECT d.org_node_id FROM org_node_email_domain d \
         JOIN org_node_closure c ON c.tenant_id = d.tenant_id AND c.ancestor_id = $3 \
              AND c.descendant_id = d.org_node_id \
         WHERE d.tenant_id = $1 AND d.domain = $2 AND d.status = 'ACTIVE'",
    )
    .bind(tenant)
    .bind(domain)
    .bind(top)
    .fetch_optional(tx.conn())
    .await?)
}

/// Where a provider places a user it creates or reapplies (kn-dev spec p9/09 R15, p10/14 R5, R6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// A node-bound provider: the `ACTIVE` email domain at this node or below.
    Under(Uuid),
    /// A tenant-wide provider, `placement.by: emailDomain`: the node of any `ACTIVE` domain row.
    EmailDomain,
    /// A tenant-wide provider, `placement.by: claim`: the node whose `externalKey` the claim at
    /// this pointer holds.
    Claim(String),
}

impl Place {
    /// The provider's place, `None` for a tenant-wide provider that places at the root.
    pub(super) fn of(provider: &Provider, rules: &Rules) -> Option<Self> {
        if let Some(top) = provider.org_node {
            return Some(Self::Under(top));
        }
        let placement = rules.placement.as_ref()?;
        match placement.by.as_str() {
            "emailDomain" => Some(Self::EmailDomain),
            "claim" => placement.claim.clone().map(Self::Claim),
            _ => None,
        }
    }

    /// The node `email` or the claims place a user at (R6).
    async fn resolve(
        &self,
        tx: &mut TenantTx<'_>,
        email: &str,
        claims: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Uuid, ApiError> {
        let tenant = tx.tenant().as_uuid();
        let unresolved = || {
            conflict(
                PROVISIONING_NODE_UNRESOLVED,
                "No node resolves for this user: the provider places no one at the root",
            )
        };
        match self {
            Self::Under(top) => domain_node(tx, *top, email).await?.ok_or_else(not_verified),
            Self::EmailDomain => {
                let Some(domain) = email_domains::domain_of(email) else {
                    return Err(unresolved());
                };
                sqlx::query_scalar(
                    "SELECT d.org_node_id FROM org_node_email_domain d \
                     JOIN org_node n ON n.tenant_id = d.tenant_id AND n.id = d.org_node_id \
                     WHERE d.tenant_id = $1 AND d.domain = $2 AND d.status = 'ACTIVE' \
                       AND n.status = 'ACTIVE' AND n.id <> d.tenant_id",
                )
                .bind(tenant)
                .bind(domain)
                .fetch_optional(tx.conn())
                .await?
                .ok_or_else(unresolved)
            }
            Self::Claim(pointer) => {
                let Some(key) = claims.get(pointer).and_then(serde_json::Value::as_str) else {
                    return Err(unresolved());
                };
                sqlx::query_scalar(
                    "SELECT n.id FROM org_node n WHERE n.tenant_id = $1 AND n.external_key = $2 \
                       AND n.status = 'ACTIVE' AND n.id <> n.tenant_id",
                )
                .bind(tenant)
                .bind(key)
                .fetch_optional(tx.conn())
                .await?
                .ok_or_else(unresolved)
            }
        }
    }

    /// The node every live assignment must lie at or below for the attribute rule (R9).
    fn within(&self, node: Uuid) -> Uuid {
        match self {
            Self::Under(top) => *top,
            _ => node,
        }
    }
}

fn not_verified() -> ApiError {
    conflict(
        PROVISIONING_DOMAIN_NOT_VERIFIED,
        "The email's domain is not a verified email domain of the provider's node",
    )
}

/// C5: spec p9/07 R6 with the provider's ceiling as the granting profile. A ceiling that names
/// no profile grants nothing (`not-listed`).
async fn over_ceiling(tx: &mut TenantTx<'_>, rules: &Rules, profile: Uuid) -> Result<Option<Ceiling>, ApiError> {
    let granter = match rules.ceiling.as_deref() {
        Some(name) => ceiling::profile_facts_named(tx, name).await?,
        None => None,
    };
    let Some(granter) = granter else {
        return Ok(Some(Ceiling::NotListed));
    };
    let Some(target) = ceiling::profile_facts(tx, profile).await? else {
        return Ok(Some(Ceiling::NotListed));
    };
    Ok(ceiling::judge(&granter, &target))
}

fn ceiling_refused(refusal: &Ceiling) -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        PROVISIONING_CEILING,
        "The mapped profile is above the provider's ceiling",
    )
    .with_meta(refusal.meta())
}

fn assignments(pipeline: &Pipeline) -> Result<&core_model::Collection, ApiError> {
    pipeline
        .registry()
        .get(ORG_ASSIGNMENTS)
        .ok_or_else(|| ApiError::internal(&"org-assignments is not in the registry"))
}

/// R16: a node-bound provider's create.
pub(super) async fn node_create(
    pipeline: &Pipeline,
    tx: &mut TenantTx<'_>,
    provider: &Provider,
    place: &Place,
    rules: &Rules,
    body: &Body,
) -> Result<Acted, ApiError> {
    let email = body.email.as_deref().unwrap_or_default().trim().to_ascii_lowercase();
    let node = place.resolve(tx, &email, &body.claims).await?;
    if let Some(claim) = rules.failed_condition(&body.claims) {
        return Err(condition_refused(claim));
    }
    if let Some(user) = existing(tx, body, &email).await? {
        return Ok((Outcome::Existing, user, Vec::new(), None));
    }
    let profile_name = rules.profile(&body.claims).map(str::to_owned);
    let profile = match &profile_name {
        Some(name) => profile_id(tx, name).await?,
        None => None,
    };
    if let Some(profile) = profile
        && let Some(refusal) = over_ceiling(tx, rules, profile).await?
    {
        return Err(ceiling_refused(&refusal));
    }
    let profile_name = profile_name.filter(|_| profile.is_some());
    let status = if profile.is_some() {
        rules.status.clone()
    } else {
        "PENDING_ACTIVATION".to_owned()
    };
    // No root assignment (spec p9/02 R3): the user's one assignment is at the domain's node.
    let (user, skipped, mut pending) = create_user(pipeline, tx, rules, body, &email, &status, None).await?;
    store_receipt(tx, body, user, &provider.name).await?;
    let assignment = match profile {
        Some(profile) => {
            let mut record = Record::new();
            record.insert("user".to_owned(), json!(user.to_string()));
            record.insert("orgNode".to_owned(), json!(node.to_string()));
            record.insert("profile".to_owned(), json!(profile.to_string()));
            let request = Request::platform(PlatformWriter::FEDERATION, None, None);
            let written = pipeline
                .create(&mut Tx::Tenant(tx), &request, assignments(pipeline)?, record)
                .await
                .map_err(refused)?;
            pending.extend(written.pending);
            Some(record_id(&written.record)?)
        }
        None => None,
    };
    let details = Provisioned {
        provider: &provider.name,
        status: &status,
        profile: profile_name.as_deref(),
        skipped,
        org_node: Some(node),
        assignment: Some(assignment),
    };
    pending.push(audited(pipeline, tx, PROVISIONED_EVENT, user, &details).await?);
    let placed = Placed {
        org_node: node,
        assignment,
    };
    Ok((Outcome::Created, user, pending, Some(placed)))
}

/// The user's email, as stored.
async fn email_of(tx: &mut TenantTx<'_>, user: Uuid) -> Result<String, ApiError> {
    let tenant = tx.tenant().as_uuid();
    let email: Option<String> = sqlx::query_scalar("SELECT email FROM platform_user WHERE tenant_id = $1 AND id = $2")
        .bind(tenant)
        .bind(user)
        .fetch_one(tx.conn())
        .await?;
    Ok(email.unwrap_or_default().to_ascii_lowercase())
}

/// The user's assignment at `node` (any status) and its profile's id and name.
async fn assignment_at(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    node: Uuid,
) -> Result<Option<(Uuid, Uuid, Option<String>)>, ApiError> {
    let tenant = tx.tenant().as_uuid();
    Ok(sqlx::query_as(
        "SELECT a.id, a.profile_id, p.name FROM org_assignment a \
         LEFT JOIN profile p ON p.tenant_id = a.tenant_id AND p.id = a.profile_id \
         WHERE a.tenant_id = $1 AND a.user_id = $2 AND a.org_node_id = $3 FOR UPDATE OF a",
    )
    .bind(tenant)
    .bind(user)
    .bind(node)
    .fetch_optional(tx.conn())
    .await?)
}

/// Whether every live assignment of `user` lies at `top` or below (R17's attribute rule).
async fn all_within(tx: &mut TenantTx<'_>, user: Uuid, top: Uuid) -> Result<bool, ApiError> {
    let tenant = tx.tenant().as_uuid();
    Ok(sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM org_assignment a WHERE a.tenant_id = $1 AND a.user_id = $2 \
         AND a.status = 'ACTIVE' AND NOT EXISTS (SELECT 1 FROM org_node_closure c \
         WHERE c.tenant_id = a.tenant_id AND c.ancestor_id = $3 AND c.descendant_id = a.org_node_id))",
    )
    .bind(tenant)
    .bind(user)
    .bind(top)
    .fetch_one(tx.conn())
    .await?)
}

/// R17: a node-bound provider's reapply.
pub(super) async fn node_reapply(
    pipeline: &Pipeline,
    db: &Db,
    tx: &mut TenantTx<'_>,
    provider: &Provider,
    place: &Place,
    rules: &Rules,
    body: &Body,
) -> Result<Acted, ApiError> {
    let user = body.user_id.unwrap_or_default();
    let not_user = || {
        conflict(
            PROVISIONING_USER,
            "The user is not an active user federation may update",
        )
    };
    // The users write's guards before any row lock: a change of an assignment's profile bumps
    // its user's security epoch, which asserts the early metadata guard (kn-dev spec p9/02 R9).
    Tx::Tenant(tx)
        .security_fence(super::users(pipeline)?)
        .await
        .map_err(refused)?;
    let Some((status, kind, _, _, current)) = stored(tx, user).await? else {
        return Err(not_user());
    };
    if status != "ACTIVE" || kind == "SERVICE" {
        return Err(not_user());
    }
    let grant = core_authz::principal::grant_held(db, tx.tenant(), user)
        .await
        .map_err(|e| ApiError::busy(&e))?;
    if grant {
        return Err(not_user());
    }
    // R15: a linked user's current email.
    let email = email_of(tx, user).await?;
    let node = place.resolve(tx, &email, &body.claims).await?;
    if let Some(claim) = rules.failed_condition(&body.claims) {
        return Err(condition_refused(claim));
    }
    let Some(to_profile) = rules.profile(&body.claims).map(str::to_owned) else {
        return Err(conflict(PROVISIONING_UNMAPPED, "The rules give no profile"));
    };
    let Some(to_id) = profile_id(tx, &to_profile).await? else {
        return Err(conflict(PROVISIONING_UNMAPPED, "The rules give no profile"));
    };
    let held = assignment_at(tx, user, node).await?;
    let mut changed: Vec<&'static str> = Vec::new();
    let mut pending = Vec::new();
    let mut from_profile = None;
    let request = Request::platform(PlatformWriter::FEDERATION, None, None);
    if let Some((assignment, profile, name)) = &held {
        // C5: judged at every reapply, the unchanged profile too.
        if let Some(refusal) = over_ceiling(tx, rules, to_id).await? {
            return Err(ceiling_refused(&refusal));
        }
        if *profile != to_id {
            let mut changes = Record::new();
            changes.insert("profile".to_owned(), json!(to_id.to_string()));
            let written = pipeline
                .update(
                    &mut Tx::Tenant(tx),
                    &request,
                    assignments(pipeline)?,
                    *assignment,
                    changes,
                )
                .await
                .map_err(refused)?;
            pending.extend(written.pending);
            changed.push("profileId");
            from_profile = Some(name.clone());
        }
    }
    let (attributes, skipped) = rules.attributes(&body.claims);
    if all_within(tx, user, place.within(node)).await? {
        let mut changes = Record::new();
        for field in ATTRIBUTES {
            if let Some(value) = attributes.get(field)
                && current.get(field) != Some(value)
            {
                changes.insert(field.to_owned(), value.clone());
                changed.push(field);
            }
        }
        if !changes.is_empty() {
            let users = super::users(pipeline)?;
            let written = pipeline
                .update(&mut Tx::Tenant(tx), &request, users, user, changes)
                .await
                .map_err(refused)?;
            pending.extend(written.pending);
        }
    }
    let assignment = held.map(|(id, _, _)| id);
    let placed = Placed {
        org_node: node,
        assignment,
    };
    if changed.is_empty() {
        return Ok((Outcome::Unchanged, user, Vec::new(), Some(placed)));
    }
    auth_methods::guard_in(tx, [core_model::kernel::USERS])
        .await
        .map_err(refused)?;
    let profile_changed = changed.contains(&"profileId");
    let details = Remapped {
        provider: &provider.name,
        changed,
        from_profile: from_profile.as_ref().map(Option::as_deref),
        to_profile: profile_changed.then_some(to_profile.as_str()),
        skipped,
        org_node: Some(node),
        assignment: Some(assignment),
    };
    pending.push(audited(pipeline, tx, REMAPPED_EVENT, user, &details).await?);
    Ok((Outcome::Updated, user, pending, Some(placed)))
}
