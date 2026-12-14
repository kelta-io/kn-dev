//! The profile ceiling (kn-dev spec p9/07 R6): whether a granting profile may hand out a target
//! profile. One judge, used by delegated node administration (`core_authz::node_admin`, which
//! re-exports it), by the provisioning ceiling of a node-bound OIDC provider
//! ([`crate::oidc_providers`], kn-dev spec p9/09 R14) and by kn-core's JIT provisioning at a node
//! (p9/09 R16, R17). A security path (`.github/security-paths.yaml`).
//!
//! A target passes when all hold, judged in this order (the first failure is the reason):
//! (a) it is in the granter's `assignableProfiles` and is no service or delegation profile
//! (`not-listed`); (b) it holds no system permission the granter lacks (`exceeds-permissions`);
//! (c) its own `assignableProfiles` names no profile outside the granter's (`exceeds-ceiling`).

use std::collections::BTreeSet;

use kn_db::TenantTx;
use serde_json::Value;
use uuid::Uuid;

/// A profile as R6 compares it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileFacts {
    /// The profile's id.
    pub id: Uuid,
    /// Its name.
    pub name: String,
    /// The system permissions it holds.
    pub permissions: BTreeSet<String>,
    /// Its `assignableProfiles` (R5).
    pub assignable: BTreeSet<String>,
    /// A service or delegation profile: never assignable.
    pub service: bool,
}

/// Why R6 refuses a grant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ceiling {
    /// (a): the profile is not in the granter's `assignableProfiles`.
    NotListed,
    /// (b): the permissions the granter lacks.
    ExceedsPermissions(Vec<String>),
    /// (c): the `assignableProfiles` names the granter's lack.
    ExceedsCeiling(Vec<String>),
}

impl Ceiling {
    /// `meta.reason`.
    pub fn reason(&self) -> &'static str {
        match self {
            Ceiling::NotListed => "not-listed",
            Ceiling::ExceedsPermissions(_) => "exceeds-permissions",
            Ceiling::ExceedsCeiling(_) => "exceeds-ceiling",
        }
    }

    /// The `meta` members beside `reason`: `permissions` or `profiles`, as the case names them.
    pub fn meta(&self) -> serde_json::Map<String, Value> {
        let mut meta = serde_json::Map::new();
        meta.insert("reason".into(), Value::from(self.reason()));
        match self {
            Ceiling::ExceedsPermissions(names) => {
                meta.insert("permissions".into(), serde_json::json!(names));
            }
            Ceiling::ExceedsCeiling(names) => {
                meta.insert("profiles".into(), serde_json::json!(names));
            }
            Ceiling::NotListed => {}
        }
        meta
    }
}

/// R6: whether `granter` may grant `target`. A service or delegation profile is never granted.
pub fn judge(granter: &ProfileFacts, target: &ProfileFacts) -> Option<Ceiling> {
    if target.service || !granter.assignable.contains(&target.name) {
        return Some(Ceiling::NotListed);
    }
    let lacked: Vec<String> = target.permissions.difference(&granter.permissions).cloned().collect();
    if !lacked.is_empty() {
        return Some(Ceiling::ExceedsPermissions(lacked));
    }
    let wider: Vec<String> = target.assignable.difference(&granter.assignable).cloned().collect();
    if !wider.is_empty() {
        return Some(Ceiling::ExceedsCeiling(wider));
    }
    None
}

const PROFILE: &str = "SELECT id, name, coalesce(assignable_profiles, '[]'::jsonb), service_principal OR delegation \
     FROM profile WHERE tenant_id = $1 AND ($2::uuid IS NULL OR id = $2) AND ($3::text IS NULL OR name = $3)";
const PERMISSIONS: &str =
    "SELECT permission_name FROM profile_system_permission WHERE tenant_id = $1 AND profile_id = $2";

async fn facts(
    tx: &mut TenantTx<'_>,
    id: Option<Uuid>,
    name: Option<&str>,
) -> Result<Option<ProfileFacts>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row: Option<(Uuid, String, Value, bool)> = sqlx::query_as(PROFILE)
        .bind(tenant)
        .bind(id)
        .bind(name)
        .fetch_optional(tx.conn())
        .await?;
    let Some((id, name, assignable, service)) = row else {
        return Ok(None);
    };
    let permissions: Vec<(String,)> = sqlx::query_as(PERMISSIONS)
        .bind(tenant)
        .bind(id)
        .fetch_all(tx.conn())
        .await?;
    Ok(Some(ProfileFacts {
        id,
        name,
        permissions: permissions.into_iter().map(|(p,)| p).collect(),
        assignable: names(&assignable),
        service,
    }))
}

/// The profile `id` of `tx`'s tenant as R6 compares it, read in the write's transaction.
pub async fn profile_facts(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<ProfileFacts>, sqlx::Error> {
    facts(tx, Some(id), None).await
}

/// The profile named `name` of `tx`'s tenant as R6 compares it (a provider names profiles by
/// name, kn-dev spec p9/09 R14).
pub async fn profile_facts_named(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<ProfileFacts>, sqlx::Error> {
    facts(tx, None, Some(name)).await
}

fn names(value: &Value) -> BTreeSet<String> {
    value
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default()
}
