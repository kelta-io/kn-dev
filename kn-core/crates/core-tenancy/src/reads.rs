//! The tenant reads of the internal API (spec p1/06 → Internal tenancy API): `/internal/tenants`
//! and `/internal/tenants/{id}` answer from the `tenant` table in a `PlatformTx` labelled
//! `internal-tenants`, never from the registry, so a pod that has not applied an event yet still
//! answers the committed state (finding 3). The shapes are kn-protocol's
//! `schemas/internal/tenancy-tenant.v1.schema.json`.

use kn_db::{Db, TenantId};
use kn_service::TenantStatus;
use serde_json::{Value, json};

use crate::registry::{self, Tenant, TenantReadError};

/// The label of the internal reads' platform transactions.
pub const INTERNAL_TX: &str = "internal-tenants";

/// A tenant as the internal API serves it.
pub fn tenant_doc(tenant: &Tenant) -> Value {
    json!({
        "id": tenant.id.as_uuid(),
        "slug": tenant.slug,
        "name": tenant.name,
        "status": tenant.status.as_str(),
        "edition": tenant.edition,
        "statusChangedAt": tenant.status_changed_at.to_string(),
        "parentTenantId": tenant.parent_tenant_id().map(|id| id.as_uuid()),
    })
}

/// Every tenant that is not `DECOMMISSIONED`, by slug (`GET /internal/tenants`).
pub async fn tenants(db: &Db) -> Result<Vec<Tenant>, TenantReadError> {
    let mut tx = db.begin_platform(INTERNAL_TX).await?;
    let all = registry::read_all(&mut tx).await?;
    tx.commit().await?;
    Ok(all
        .into_iter()
        .filter(|t| t.status != TenantStatus::Decommissioned)
        .collect())
}

/// The tenant `id`, whatever its status (`GET /internal/tenants/{id}`).
pub async fn tenant(db: &Db, id: TenantId) -> Result<Option<Tenant>, TenantReadError> {
    let mut tx = db.begin_platform(INTERNAL_TX).await?;
    let found = registry::read_one(&mut tx, id).await?;
    tx.commit().await?;
    Ok(found)
}

/// The tenant with `slug`, whatever its status (`GET /internal/tenants/by-slug/{slug}`).
pub async fn tenant_by_slug(db: &Db, slug: &str) -> Result<Option<Tenant>, TenantReadError> {
    let mut tx = db.begin_platform(INTERNAL_TX).await?;
    let found = registry::read_by_slug(&mut tx, slug).await?;
    tx.commit().await?;
    Ok(found)
}
