//! The tamper-evident audit store (kn-dev spec p10/19 R22-R33). **Security path.**
//!
//! - [`Stored`]: what the audit writer stores with a row: its leaf, salt, commitments and chain
//!   class (R22), computed in the transaction that inserts it from `kn_audit::leaf`, the library the
//!   verifier shares.
//! - [`rows`]: a stored row read back as the `events.ndjson` object a verifier takes, so the sealer,
//!   the online verifier and the export all hash one shape.
//! - [`keys`]: the `audit_signing_key` ring (R27). [`seal`]: the sealer (R26). [`retention`]: whole
//!   blocks and the anchor (R29).

use kn_audit::leaf::{self, Facts, SALT_BYTES};
use kn_audit::{AuditEnvelope, CatalogEntry};
use serde_json::{Value, json};
use uuid::Uuid;

pub mod api;
pub mod cli;
pub mod export;
pub mod keys;
pub mod metrics;
pub mod platform;
pub mod port;
pub mod record;
pub mod retention;
pub mod rows;
pub mod seal;
pub mod verify;
pub mod verify_job;

#[cfg(test)]
mod it;

/// `occurred_at` at microsecond precision, UTC, the form a leaf hashes and the database stores.
pub fn format_micros(timestamp: &str) -> String {
    timestamp
        .parse::<jiff::Timestamp>()
        .map(|ts| ts.strftime("%Y-%m-%dT%H:%M:%S.%6fZ").to_string())
        .unwrap_or_else(|_| timestamp.to_owned())
}

/// `actor.via` as stored and hashed: `{type, userId, module, kind}`.
pub fn via_json(user_id: Uuid, module: Option<&str>, kind: Option<&str>) -> Value {
    json!({"type": "module", "userId": user_id, "module": module, "kind": kind})
}

/// A tenant-defined type's row facts (spec p10/19 R18): what the writer reads by `(tenant, name)`
/// for an event whose entry is `kn_audit::catalog::CUSTOM`.
#[derive(Clone, Debug)]
pub struct CustomType {
    /// `custom` or `touch`.
    pub category: String,
    /// `info` or `warning`.
    pub severity: String,
    /// The chain class.
    pub retention_class: String,
}

/// What a row is stored with beside its columns.
#[derive(Debug)]
pub struct Stored {
    /// `occurred_at` rounded to microseconds, bound as the column's text.
    pub occurred_at: String,
    /// The chain class.
    pub class: String,
    /// The leaf.
    pub leaf: [u8; 32],
    /// The row's salt.
    pub salt: [u8; SALT_BYTES],
    /// The commitments of its personal members, `name -> hex`.
    pub commitments: Value,
}

fn salt() -> [u8; SALT_BYTES] {
    *Uuid::new_v4().as_bytes()
}

/// The `details` paths an entry's schema marks `x-kn-personal` (none are seeded: spec p10/19
/// outcomes; a tenant's `custom.*` type names its own, R18).
fn personal_pointers(_entry: &CatalogEntry) -> Vec<String> {
    Vec::new()
}

impl Stored {
    /// A tenant row's leaf. `via` is the install behind a delegated actor: its module and kind.
    pub fn tenant(
        envelope: &AuditEnvelope,
        details: &Value,
        entry: &CatalogEntry,
        tenant: Uuid,
        via: Option<&(String, String)>,
        custom: Option<&CustomType>,
    ) -> Self {
        let payload = &envelope.payload;
        let actor = &payload.actor;
        let occurred_at = format_micros(&envelope.timestamp);
        let facts = Facts {
            occurred_at: occurred_at.clone(),
            event_type: envelope.event_type.clone(),
            category: custom.map_or_else(|| entry.category.to_owned(), |c| c.category.clone()),
            severity: custom.map_or_else(|| entry.severity.as_str().to_owned(), |c| c.severity.clone()),
            actor_type: actor.actor_type.as_str().to_owned(),
            actor_kind: actor.kind.as_str().to_owned(),
            actor_user_id: actor.user_id,
            actor_tenant_id: None,
            via: actor
                .via
                .as_ref()
                .map(|v| via_json(v.user_id, via.map(|(m, _)| m.as_str()), via.map(|(_, k)| k.as_str()))),
            org_node: Some(actor.org_node.unwrap_or(tenant)),
            org_assignment: actor.org_assignment,
            user: payload.user,
            target_type: payload.target.as_ref().map(|t| t.target_type.as_str().to_owned()),
            target_id: payload.target.as_ref().map(|t| t.id.clone()),
            target_tenant_id: None,
            correlation_id: envelope.correlation_id.clone(),
            details: details.clone(),
            actor_login: actor.login.clone(),
            client_ip: payload.client.as_ref().and_then(|c| c.ip.clone()),
            user_agent: payload.client.as_ref().and_then(|c| c.user_agent.clone()),
            target_name: payload.target.as_ref().and_then(|t| t.name.clone()),
        };
        let class = custom.map(|c| c.retention_class.clone());
        Self::of(tenant, envelope.event_id, entry, &facts, occurred_at, class)
    }

    /// A platform row's leaf (the tenant of its leaf is the nil UUID).
    pub fn platform(
        envelope: &AuditEnvelope,
        details: &Value,
        entry: &CatalogEntry,
        actor_user: Option<Uuid>,
        actor_tenant: Option<Uuid>,
        target_tenant: Option<Uuid>,
    ) -> Self {
        let payload = &envelope.payload;
        let actor = &payload.actor;
        let occurred_at = format_micros(&envelope.timestamp);
        let facts = Facts {
            occurred_at: occurred_at.clone(),
            event_type: entry.name.to_owned(),
            category: entry.category.to_owned(),
            severity: entry.severity.as_str().to_owned(),
            actor_type: actor.actor_type.as_str().to_owned(),
            actor_kind: actor.kind.as_str().to_owned(),
            actor_user_id: actor_user,
            actor_tenant_id: actor_tenant,
            via: None,
            org_node: None,
            org_assignment: None,
            user: None,
            target_type: payload.target.as_ref().map(|t| t.target_type.as_str().to_owned()),
            target_id: payload.target.as_ref().map(|t| t.id.clone()),
            target_tenant_id: target_tenant,
            correlation_id: envelope.correlation_id.clone(),
            details: details.clone(),
            actor_login: None,
            client_ip: payload.client.as_ref().and_then(|c| c.ip.clone()),
            user_agent: payload.client.as_ref().and_then(|c| c.user_agent.clone()),
            target_name: payload.target.as_ref().and_then(|t| t.name.clone()),
        };
        Self::of(Uuid::nil(), envelope.event_id, entry, &facts, occurred_at, None)
    }

    fn of(
        tenant: Uuid,
        id: Uuid,
        entry: &CatalogEntry,
        facts: &Facts,
        occurred_at: String,
        class: Option<String>,
    ) -> Self {
        let salt = salt();
        let leaf = leaf::write(tenant, id, facts, &salt, &personal_pointers(entry));
        Self {
            occurred_at,
            class: class.unwrap_or_else(|| entry.retention_class().to_owned()),
            leaf: leaf.leaf,
            salt,
            commitments: json!(leaf.commitments),
        }
    }
}

/// Adds the chain's routes (R27, R34, R36): the verifications, the exports and the public keys.
pub fn add<S>(routes: kn_service::Routes<S>) -> kn_service::Routes<S>
where
    S: Clone + Send + Sync + 'static,
    core_api::RecordsState<core_authz::RecordGate>: axum::extract::FromRef<S>,
    core_authz::AuthzState: axum::extract::FromRef<S>,
{
    use core_api::routes::{GET, LIST, NONE};
    routes
        .post_api(api::VERIFICATIONS_PATH, &NONE, api::start_verification)
        .get_api(api::VERIFICATIONS_PATH, &LIST, api::list_verifications)
        .get_api(api::VERIFICATION_PATH, &GET, api::one_verification)
        .post_api(api::EXPORTS_PATH, &NONE, api::start_export)
        .get_api(api::EXPORTS_PATH, &LIST, api::list_exports)
        .get_api(api::EXPORT_PATH, &GET, api::one_export)
        .get(api::PART_PATH, api::part)
        .delete(api::EXPORT_PATH, api::delete_export)
        .get_api(api::KEYS_PATH, &LIST, api::list_keys)
        // R40: the platform chain's, for a platform admin.
        .post_api(api::ADMIN_VERIFICATIONS_PATH, &NONE, api::admin_start_verification)
        .get_api(api::ADMIN_VERIFICATIONS_PATH, &LIST, api::admin_list_verifications)
        .get_api(api::ADMIN_VERIFICATION_PATH, &GET, api::admin_one_verification)
        .post_api(api::ADMIN_EXPORTS_PATH, &NONE, api::admin_start_export)
        .get_api(api::ADMIN_EXPORTS_PATH, &LIST, api::admin_list_exports)
        .get_api(api::ADMIN_EXPORT_PATH, &GET, api::admin_one_export)
        .get(api::ADMIN_PART_PATH, api::admin_part)
        .delete(api::ADMIN_EXPORT_PATH, api::admin_delete_export)
        .get_api(api::ADMIN_KEYS_PATH, &LIST, api::admin_list_keys)
        .post_api(record::RECORDS_PATH, &NONE, record::record)
        .post_api(record::TYPES_PATH, &NONE, record::create_type)
        .get_api(record::TYPES_PATH, &LIST, record::list_types)
        .get_api(record::TYPE_PATH, &GET, record::one_type)
        .delete(record::TYPE_PATH, record::delete_type)
}
