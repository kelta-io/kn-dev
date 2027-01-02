//! P6/15 B2: resolve a policy against one current authorization/schema bundle. The caller
//! supplies the durable revision read in its own tenant transaction. This code never opens a
//! second connection, guesses a Guest principal, or loads an authorization bundle on demand.

use core_metadata::hooks::{DeleteEffect, EffectHook, HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::spec::{Kind, Tenancy};
use core_model::{AuthorizationVersion, Collection};
use core_settings::public_media::{self, Policy};
use futures::future::BoxFuture;
use kn_db::{TenantId, TenantTx};
use kn_outbox::PendingReceipt;
use kn_settings::SETTING_VALUES;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;

use super::{Action, Bundle, Subject, TenantAuthorization};
use crate::access::Visibility;

/// Both collections and the catalog reference are resolved by stable id in the same bundle.
/// The receipt capability uses this stamp again for the ordinary record pipeline.
#[derive(Clone, Debug)]
pub struct Binding {
    /// The exact current authorization and metadata stamp.
    pub stamp: AuthorizationVersion,
    /// The resolved active media collection.
    pub media: Collection,
    /// The resolved active catalog collection.
    pub catalog: Collection,
    /// The current name of the fixed lookup field.
    pub catalog_field: String,
}

/// The result of a closed policy binding or unavailable authoritative state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingError {
    /// The current authorization or setting head cannot be verified.
    Unavailable,
    /// A current policy binding or admission does not hold.
    Invalid {
        /// The offending configuration member.
        field: &'static str,
        /// The bounded explanation.
        detail: &'static str,
    },
}

fn invalid(field: &'static str, detail: &'static str) -> BindingError {
    BindingError::Invalid { field, detail }
}

fn collection<'a>(bundle: &'a Bundle, id: Uuid, field: &'static str) -> Result<&'a Collection, BindingError> {
    bundle
        .served
        .values()
        .find(|(candidate, collection)| {
            *candidate == id
                && collection.identity.as_ref().is_some_and(|identity| identity.id == id)
                && collection.origin == core_model::registry::Origin::User
                && collection.spec.tenancy == Tenancy::Tenant
                && collection.spec.kind == Kind::Data
        })
        .map(|(_, collection)| collection)
        .ok_or(invalid(field, "must name an active tenant-owned data collection"))
}

fn binding(bundle: &Bundle, policy: &Policy) -> Result<Binding, BindingError> {
    let media = collection(bundle, policy.collection_id, "collectionId")?;
    let catalog = collection(bundle, policy.catalog_collection_id, "catalogCollectionId")?;
    let field = media
        .fields
        .iter()
        .find(|field| field.id == Some(policy.catalog_reference_field_id) && field.companion_of.is_none())
        .ok_or(invalid(
            "catalogReferenceFieldId",
            "must name a field of the media collection",
        ))?;
    if field.spec.type_key != "LOOKUP"
        || field.target() != Some(catalog.name())
        || field.spec.server_only
        || field.spec.system_maintained
        || field.spec.encrypted
        || field.audit
        || field.spec.formula.is_some()
        || field.derive.is_some()
        || media.spec.row_owner_fields().any(|name| name == field.name())
    {
        return Err(invalid(
            "catalogReferenceFieldId",
            "must be a writable LOOKUP to the selected catalog, without an owner, computed or internal binding",
        ));
    }
    if policy.guest_read_enabled || policy.guest_intake_enabled {
        let Some(profile) = bundle.compiled.guest_profile() else {
            return Err(invalid(
                "guestReadEnabled",
                "the current tenant must have Guest admission enabled",
            ));
        };
        let profile_fields = bundle.fields.profile(profile).ok_or(BindingError::Unavailable)?;
        let access = profile_fields.access(media.name());
        let allows = |collection, action| {
            bundle
                .compiled
                .decide(Subject::Guest, collection, action)
                .map(|decision| decision.allows())
                .map_err(|_| BindingError::Unavailable)
        };
        if !bundle.compiled.held(profile).contains("API_ACCESS") || !allows(policy.catalog_collection_id, Action::Read)?
        {
            return Err(invalid(
                "catalogCollectionId",
                "Guest must have API access and catalog read",
            ));
        }
        if (policy.guest_read_enabled && !allows(policy.collection_id, Action::Read)?)
            || access.visibility(field.name()) == Visibility::Hidden
        {
            return Err(invalid(
                "guestReadEnabled",
                "Guest must be able to read the media record and its catalog binding",
            ));
        }
        if media.fields.iter().any(|other| {
            !other.audit
                && !other.spec.server_only
                // P6/15 B2 and R17 allow core record dates. P10/08 adds this
                // reserved, platform-maintained timestamp to every user collection.
                && !(other.name() == core_model::tree::ERASED_AT_FIELD
                    && other.spec.system_maintained
                    && other.spec.type_key == "DATETIME")
                && other.name() != field.name()
                && access.visibility(other.name()) != Visibility::Hidden
        }) || media
            .to_many
            .iter()
            .any(|relationship| access.visibility(&relationship.name) != Visibility::Hidden)
        {
            return Err(invalid(
                "collectionId",
                "Guest may see only the catalog binding and ordinary audit metadata",
            ));
        }
        if policy.guest_intake_enabled {
            if !allows(policy.collection_id, Action::Create)?
                || access.visibility(field.name()) != Visibility::Visible
                || access
                    .admission(policy.guest_read_enabled)
                    .closes(core_metadata::admission::Write::Create)
            {
                return Err(invalid(
                    "guestIntakeEnabled",
                    "Guest must have create and catalog binding write access",
                ));
            }
            // Only the lookup is supplied. Every other required field must be generated by the
            // ordinary pipeline or have a declared non-null default. The actual create still
            // checks the defaults, constraints, validation, reference and row rules.
            if media.fields.iter().any(|other| {
                other.required
                    && !other.audit
                    && other.companion_of.is_none()
                    && other.name() != field.name()
                    && other.spec.default.as_ref().is_none_or(Value::is_null)
                    && other.spec.type_key != "AUTO_NUMBER"
                    && other.spec.formula.is_none()
                    && other.derive.is_none()
                    && other.spec.rollup.is_none()
            }) {
                return Err(invalid(
                    "guestIntakeEnabled",
                    "fixed Guest intake cannot satisfy a required media field",
                ));
            }
        }
    }
    let stamp = bundle.metadata.version;
    let catalog_field = field.name().to_owned();
    // The ordinary record gate requires the collection to carry the exact usable metadata
    // version. Stamp the copies from this bundle, just as other runtime record targets do.
    let mut media = media.clone();
    let mut catalog = catalog.clone();
    media.authorization_version = Some(stamp);
    catalog.authorization_version = Some(stamp);
    Ok(Binding {
        stamp,
        media,
        catalog,
        catalog_field,
    })
}

impl TenantAuthorization {
    /// Resolve a signed public collection name through the exact current metadata bundle.
    pub fn public_media_collection_id(&self, tenant: TenantId, head: i64, name: &str) -> Result<Uuid, BindingError> {
        if !self.guest_converged(tenant, head) {
            return Err(BindingError::Unavailable);
        }
        self.snapshots
            .with_usable(tenant, |bundle, _| {
                if u64::try_from(head).ok() != Some(bundle.metadata.version.generation) {
                    return Err(BindingError::Unavailable);
                }
                bundle
                    .served
                    .get(name)
                    .and_then(|(id, collection)| collection.identity.as_ref().map(|_| *id))
                    .ok_or(invalid("collectionId", "media collection is absent"))
            })
            .unwrap_or(Err(BindingError::Unavailable))
    }

    /// Check the exact durable head against a usable snapshot with no request-side rebuild.
    pub fn public_media_binding(&self, tenant: TenantId, head: i64, policy: &Policy) -> Result<Binding, BindingError> {
        if !self.guest_converged(tenant, head) {
            return Err(BindingError::Unavailable);
        }
        self.snapshots
            .with_usable(tenant, |bundle, _| {
                if u64::try_from(head).ok() != Some(bundle.metadata.version.generation) {
                    return Err(BindingError::Unavailable);
                }
                binding(bundle, policy)
            })
            .unwrap_or(Err(BindingError::Unavailable))
    }
}

/// The setting validator participates in the normal write pipeline. A missing bundle or a changed
/// generation closes new bindings/activation. A withdrawal or unchanged disabled binding remains
/// possible even if the referenced data definition has since been removed.
struct ValidatePolicies(Option<Arc<TenantAuthorization>>);

/// Bind the private policy validator and transactional head effects to settings writes.
pub fn bind(builder: HooksBuilder, authorization: Option<&Arc<TenantAuthorization>>) -> HooksBuilder {
    builder
        .validator(
            SETTING_VALUES,
            "public-media-bindings",
            Arc::new(ValidatePolicies(authorization.cloned())),
        )
        .effect(SETTING_VALUES, "public-media-policy-head", Arc::new(PolicyHeadEffect))
        .delete_effect(
            SETTING_VALUES,
            "public-media-policy-withdrawal",
            Arc::new(PolicyHeadEffect),
        )
}

fn unavailable() -> WriteError {
    WriteError::Unavailable {
        code: "SERVICE_UNAVAILABLE",
        detail: "Public media authorization is unavailable".to_owned(),
        retry_after_secs: 1,
    }
}

impl ValidatorHook for ValidatePolicies {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        Box::pin(async move {
            if after.get("key").and_then(Value::as_str) != Some(public_media::KEY) {
                return Ok(Vec::new());
            }
            let Some(value) = after.get("value") else {
                return Ok(Vec::new());
            };
            let policies = match public_media::parse(value) {
                Ok(policies) => policies,
                Err(problems) => {
                    return Ok(problems
                        .into_iter()
                        .map(|problem| {
                            FieldError::new(&format!("value{}", problem.path), problem.code, problem.message)
                        })
                        .collect());
                }
            };
            if policies.is_empty() {
                return Ok(Vec::new());
            }
            let previous = before
                .and_then(|record| record.get("value"))
                .and_then(|value| public_media::parse(value).ok())
                .unwrap_or_default();
            let checks: Vec<_> = policies
                .iter()
                .enumerate()
                .filter(|(_, policy)| {
                    policy.guest_read_enabled
                        || policy.guest_intake_enabled
                        || !previous.iter().any(|old| {
                            old.collection_id == policy.collection_id
                                && old.catalog_collection_id == policy.catalog_collection_id
                                && old.catalog_reference_field_id == policy.catalog_reference_field_id
                        })
                })
                .collect();
            if checks.is_empty() {
                return Ok(Vec::new());
            }
            let authorization = self.0.as_ref().ok_or_else(unavailable)?;
            let tenant = tx.tenant().ok_or_else(unavailable)?;
            let query =
                sqlx::query_scalar::<_, i64>("SELECT revision FROM authz_revision WHERE tenant_id = $1 FOR SHARE")
                    .bind(tenant.as_uuid());
            let head = match tx {
                Tx::Tenant(tx) => query.fetch_one(tx.conn()).await?,
                Tx::PlatformFor(tx, _) | Tx::Platform(tx) => query.fetch_one(tx.conn()).await?,
            };
            let mut problems = Vec::new();
            for (index, policy) in checks {
                match authorization.public_media_binding(tenant, head, policy) {
                    Ok(_) => {}
                    Err(BindingError::Unavailable) => return Err(unavailable()),
                    Err(BindingError::Invalid { field, detail }) => {
                        problems.push(FieldError::new(&format!("value/{index}/{field}"), "crossCheck", detail))
                    }
                }
            }
            Ok(problems)
        })
    }

    fn reads(&self, _: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::AnyUpdate, SETTING_VALUES, &["key", "value"])
    }
}

/// Independent monotonic policy and publication epochs in the authoritative setting write.
/// `authorization` is the exact current durable metadata/grant revision, not a configuration hash.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Revision {
    /// The generation that fences uncommitted intents.
    pub policy: i64,
    /// The generation that fences structural and read-revoked publication receipts.
    pub publication: i64,
    /// The compatible intake epoch, unchanged by a pure opening of Guest read.
    pub intake: i64,
    /// The durable tenant authorization revision.
    pub authorization: u64,
}

/// A checked policy, its stable binding, and current durable revisions.
#[derive(Clone, Debug)]
pub struct CurrentPolicy {
    tenant: TenantId,
    /// The parsed authoritative policy.
    pub policy: Policy,
    /// The policy index in the guarded setting.
    pub index: usize,
    /// The currently resolved data and lookup binding.
    pub binding: Binding,
    /// The exact current durable epochs.
    pub revision: Revision,
}

impl CurrentPolicy {
    /// The tenant from which both durable heads were read.
    pub fn tenant(&self) -> TenantId {
        self.tenant
    }
}

fn digest(value: &Value) -> [u8; 32] {
    let mut canonical = value.clone();
    canonical.sort_all_objects();
    Sha256::digest(canonical.to_string().as_bytes()).into()
}

// Enabling previously closed Guest read enables moderation. It does not change the already
// approved fixed intake binding. Every other change (and every read withdrawal through the
// publication epoch) fences previously reserved intents, including off/on and A→B→A.
fn intake_digest(value: &Value) -> [u8; 32] {
    let mut intake = value.clone();
    if let Some(object) = intake.as_object_mut() {
        object.remove("guestReadEnabled");
    }
    digest(&intake)
}

// No generated receipt can survive deletion/recreation of a policy. `present` is a tombstone,
// and the publication epoch separately fences a revoked read or a changed structural binding.
const ADVANCE: &str = "INSERT INTO public_media_policy_head \
    (id, tenant_id, collection_id, catalog_collection_id, catalog_reference_field_id, \
     configuration_digest, intake_digest, present, guest_read_enabled, generation, publication_generation, intake_generation) \
    VALUES ($1,$2,$3,$4,$5,$6,$7,true,$8,1,1,1) \
    ON CONFLICT (tenant_id, collection_id) DO UPDATE SET \
      generation = public_media_policy_head.generation + 1, \
      intake_generation = public_media_policy_head.intake_generation + CASE WHEN NOT public_media_policy_head.present OR public_media_policy_head.intake_digest <> EXCLUDED.intake_digest THEN 1 ELSE 0 END, \
      publication_generation = public_media_policy_head.publication_generation + CASE \
        WHEN NOT public_media_policy_head.present \
          OR public_media_policy_head.catalog_collection_id <> EXCLUDED.catalog_collection_id \
          OR public_media_policy_head.catalog_reference_field_id <> EXCLUDED.catalog_reference_field_id \
          OR (public_media_policy_head.guest_read_enabled AND NOT EXCLUDED.guest_read_enabled) THEN 1 ELSE 0 END, \
      catalog_collection_id = EXCLUDED.catalog_collection_id, \
      catalog_reference_field_id = EXCLUDED.catalog_reference_field_id, \
      configuration_digest = EXCLUDED.configuration_digest, intake_digest = EXCLUDED.intake_digest, present = true, \
      guest_read_enabled = EXCLUDED.guest_read_enabled, updated_at = now() \
    WHERE NOT public_media_policy_head.present OR public_media_policy_head.configuration_digest <> EXCLUDED.configuration_digest";

const WITHDRAW: &str = "UPDATE public_media_policy_head SET present = false, guest_read_enabled = false, \
    generation = generation + 1, publication_generation = publication_generation + 1, intake_generation = intake_generation + 1, updated_at = now() \
    WHERE tenant_id = $1 AND present AND NOT (collection_id = ANY($2))";

async fn synchronize_heads(tx: &mut Tx<'_, '_>, value: &Value) -> Result<(), WriteError> {
    let tenant = tx.tenant().ok_or_else(unavailable)?;
    if matches!(tx, Tx::Tenant(tx) if !tx.is_root()) {
        return Err(WriteError::Forbidden(
            "Media policies require root setup authority".to_owned(),
        ));
    }
    let policies =
        public_media::parse(value).map_err(|_| WriteError::Internal("stored media policy is invalid".into()))?;
    let entries = value.as_array().ok_or_else(unavailable)?;
    let ids: Vec<_> = policies.iter().map(|policy| policy.collection_id).collect();
    for (policy, entry) in policies.iter().zip(entries) {
        let query = sqlx::query(ADVANCE)
            .bind(Uuid::now_v7())
            .bind(tenant.as_uuid())
            .bind(policy.collection_id)
            .bind(policy.catalog_collection_id)
            .bind(policy.catalog_reference_field_id)
            .bind(digest(entry).to_vec())
            .bind(intake_digest(entry).to_vec())
            .bind(policy.guest_read_enabled);
        match tx {
            Tx::Tenant(tx) => {
                query.execute(tx.conn()).await?;
            }
            Tx::PlatformFor(tx, _) | Tx::Platform(tx) => {
                query.execute(tx.conn()).await?;
            }
        }
    }
    let query = sqlx::query(WITHDRAW).bind(tenant.as_uuid()).bind(ids);
    match tx {
        Tx::Tenant(tx) => {
            query.execute(tx.conn()).await?;
        }
        Tx::PlatformFor(tx, _) | Tx::Platform(tx) => {
            query.execute(tx.conn()).await?;
        }
    }
    Ok(())
}

struct PolicyHeadEffect;

fn media_setting(record: &Record) -> bool {
    record.get("key").and_then(Value::as_str) == Some(public_media::KEY)
}

impl EffectHook for PolicyHeadEffect {
    fn after_write<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        Box::pin(async move {
            if media_setting(stored) {
                synchronize_heads(tx, stored.get("value").ok_or_else(unavailable)?).await?;
            } else if previous.is_some_and(media_setting) {
                synchronize_heads(tx, &serde_json::json!([])).await?;
            }
            Ok(Vec::new())
        })
    }
}

impl DeleteEffect for PolicyHeadEffect {
    fn after_delete<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        deleted: &'a Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            if media_setting(deleted) {
                synchronize_heads(tx, &serde_json::json!([])).await?;
            }
            Ok(())
        })
    }
}

/// The current setting and both heads are selected together. A capability performing a mutating
/// operation uses `lock = true` to hold the setting, policy and authz revisions through commit.
/// A read-only operation verifies the current head again on any subsequent read transaction.
/// No old intent can choose the head, collection or catalog relation to authorize against.
pub async fn current_policy(
    tx: &mut TenantTx<'_>,
    authorization: &TenantAuthorization,
    collection_id: Uuid,
    lock: bool,
) -> Result<CurrentPolicy, BindingError> {
    if !tx.is_root() {
        return Err(invalid("collectionId", "public media requires root tenant scope"));
    }
    macro_rules! read_policy_sql {
        () => { "SELECT s.value, h.configuration_digest, h.generation, h.publication_generation, h.intake_generation, a.revision, t.status, h.catalog_collection_id, h.catalog_reference_field_id, h.guest_read_enabled, h.intake_digest \
        FROM public_media_policy_head h JOIN setting_value s ON s.tenant_id = h.tenant_id AND s.scope = 'tenant' AND s.key = $3 \
        JOIN authz_revision a ON a.tenant_id = h.tenant_id JOIN tenant t ON t.id = h.tenant_id \
        WHERE h.tenant_id = $1 AND h.collection_id = $2 AND h.present" };
    }
    // Match the setting writer's lock order, then serialize mutation/reservation by policy head.
    if lock {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM setting_value WHERE tenant_id = $1 AND scope = 'tenant' AND key = $2 FOR SHARE",
        )
        .bind(tx.tenant().as_uuid())
        .bind(public_media::KEY)
        .fetch_optional(tx.conn())
        .await
        .map_err(|_| BindingError::Unavailable)?;
        sqlx::query_scalar::<_, i64>("SELECT revision FROM authz_revision WHERE tenant_id = $1 FOR SHARE")
            .bind(tx.tenant().as_uuid())
            .fetch_one(tx.conn())
            .await
            .map_err(|_| BindingError::Unavailable)?;
    }
    // Identical literal SQL in both cases; locking is selected by native code, not request data.
    let statement = if lock {
        concat!(read_policy_sql!(), " FOR UPDATE OF h FOR SHARE OF t")
    } else {
        read_policy_sql!()
    };
    type Row = (Value, Vec<u8>, i64, i64, i64, i64, String, Uuid, Uuid, bool, Vec<u8>);
    let row: Option<Row> = sqlx::query_as(statement)
        .bind(tx.tenant().as_uuid())
        .bind(collection_id)
        .bind(public_media::KEY)
        .fetch_optional(tx.conn())
        .await
        .map_err(|_| BindingError::Unavailable)?;
    let Some((
        value,
        configuration_digest,
        generation,
        publication_generation,
        intake_generation,
        authz_head,
        status,
        catalog,
        field,
        read_enabled,
        stored_intake_digest,
    )) = row
    else {
        return Err(invalid("collectionId", "media policy is absent"));
    };
    if status != "ACTIVE" {
        return Err(invalid("collectionId", "tenant is unavailable"));
    }
    let policies = public_media::parse(&value).map_err(|_| BindingError::Unavailable)?;
    let (index, policy) = policies
        .into_iter()
        .enumerate()
        .find(|(_, policy)| policy.collection_id == collection_id)
        .ok_or(BindingError::Unavailable)?;
    let entry = value.get(index).ok_or(BindingError::Unavailable)?;
    if digest(entry).as_slice() != configuration_digest.as_slice()
        || intake_digest(entry).as_slice() != stored_intake_digest.as_slice()
        || policy.catalog_collection_id != catalog
        || policy.catalog_reference_field_id != field
        || policy.guest_read_enabled != read_enabled
    {
        return Err(BindingError::Unavailable);
    }
    let binding = authorization.public_media_binding(tx.tenant(), authz_head, &policy)?;
    let revision = Revision {
        policy: generation,
        publication: publication_generation,
        intake: intake_generation,
        authorization: u64::try_from(authz_head).map_err(|_| BindingError::Unavailable)?,
    };
    Ok(CurrentPolicy {
        tenant: tx.tenant(),
        policy,
        index,
        binding,
        revision,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use kn_db::migrate::Migrations;
    use kn_db::testing::TestDatabase;
    use kn_db::{DbOptions, NodeBinding, SchemaName, TenantScope};
    use serde_json::json;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    fn wire(kind: &str, id: Uuid) -> String {
        core_model::Prefixes::of([("fixture", kind)]).wire("fixture", &id.to_string())
    }

    async fn read_head(tx: &mut TenantTx<'_>, collection: Uuid) -> (i64, i64, i64, bool) {
        sqlx::query_as(
            "SELECT generation, publication_generation, intake_generation, present FROM public_media_policy_head WHERE collection_id = $1",
        )
        .bind(collection)
        .fetch_one(tx.conn())
        .await
        .unwrap()
    }

    /// Resolves the actual platform-owned fields with the same Guest object and field bundles
    /// used by policy validation. A new collection can use core dates without exposing a custom field.
    fn media_policy_bundle(extra_field: bool) -> (Bundle, Policy) {
        use crate::access::{CatalogEntry, CollectionAccess, Crud};
        use crate::compiler::{CollectionInput, Compiled, FieldRow, Input, ProfileInput};
        use crate::field_access;
        use crate::snapshot::Generation;
        use crate::tenant_edge::PolicyDocument;
        use std::collections::{BTreeMap, BTreeSet};

        let files: Vec<_> = core_model::package::CORE_FILES
            .iter()
            .filter(|(path, _)| !path.starts_with("platform/"))
            .copied()
            .collect();
        let package = core_model::Package::parse(
            &files,
            &core_model::kernel::collections(),
            core_model::package::CORE_VERSION,
        )
        .unwrap();
        let registry = core_model::SystemCollectionRegistry::build(
            package,
            Vec::new(),
            &[],
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap();
        let catalog_id = Uuid::now_v7();
        let media_id = Uuid::now_v7();
        let reference_id = Uuid::now_v7();
        let guest = Uuid::now_v7();
        let tenant = TenantId::generate();
        let mut media_spec: core_model::spec::CollectionSpec = serde_json::from_value(json!({
            "name": "media-items", "displayName": "Media items", "table": "media_items",
            "kind": "data", "idPrefix": "pmm", "fields": [
                {"name": "catalog", "type": "LOOKUP", "reference": {"collection": "catalog-items"}}
            ]
        }))
        .unwrap();
        if extra_field {
            media_spec
                .fields
                .push(core_model::spec::FieldSpec::new("caption", "STRING"));
        }
        let catalog_spec: core_model::spec::CollectionSpec = serde_json::from_value(json!({
            "name": "catalog-items", "displayName": "Catalog items", "table": "catalog_items",
            "kind": "data", "idPrefix": "pmc", "fields": [{"name": "title", "type": "STRING"}]
        }))
        .unwrap();
        let mut media = registry.resolve_user(&media_spec).unwrap();
        let mut catalog = registry.resolve_user(&catalog_spec).unwrap();
        media.id = Some(media_id);
        catalog.id = Some(catalog_id);
        media.identity = Some(core_model::registry::CollectionIdentity {
            id: media_id,
            track_history: false,
            fields: BTreeMap::from([("catalog".to_owned(), reference_id)]),
        });
        catalog.identity = Some(core_model::registry::CollectionIdentity {
            id: catalog_id,
            track_history: false,
            fields: BTreeMap::new(),
        });
        media
            .fields
            .iter_mut()
            .find(|field| field.name() == "catalog")
            .unwrap()
            .id = Some(reference_id);
        let served = BTreeMap::from([(media_id, media), (catalog_id, catalog)]);
        let collections = served
            .iter()
            .map(|(id, collection)| CollectionInput {
                id: *id,
                access: CollectionAccess {
                    name: collection.name().to_owned(),
                    system: false,
                    read_only: false,
                    read_permission: None,
                    write_permission: None,
                    create_permission: None,
                    writers: None,
                },
                owner: None,
                config: false,
                closed: false,
            })
            .collect();
        let mut input = Input {
            tenant,
            generation: Generation::new(1).unwrap(),
            profiles: BTreeMap::from([(
                guest,
                ProfileInput {
                    permissions: BTreeSet::from(["API_ACCESS".to_owned()]),
                    objects: BTreeMap::from([
                        (
                            catalog_id,
                            Crud {
                                read: true,
                                ..Crud::default()
                            },
                        ),
                        (
                            media_id,
                            Crud {
                                read: true,
                                create: true,
                                ..Crud::default()
                            },
                        ),
                    ]),
                    ..ProfileInput::default()
                },
            )]),
            catalog: vec![CatalogEntry {
                name: "API_ACCESS".to_owned(),
                platform_only: false,
                data_actions: BTreeSet::new(),
                copies: Vec::new(),
            }],
            collections,
            fields: BTreeMap::new(),
            field_rows: vec![FieldRow {
                id: reference_id,
                collection: media_id,
                name: "catalog".to_owned(),
                active: true,
            }],
            guest_profile: Some(guest),
            module_routes: Vec::new(),
        };
        let fields = Arc::new(field_access::compile(&mut input, &served, &BTreeMap::new()).unwrap());
        let compiled = Compiled::compile(&input).unwrap();
        let version = compiled.metadata();
        let edge = PolicyDocument::compile(&input, version).unwrap();
        let bundle = Bundle {
            compiled,
            input,
            metadata: Arc::new(core_query::MetadataSnapshot {
                version: AuthorizationVersion {
                    follower_epoch: 1,
                    generation: version.generation.value(),
                    input_hash: version.input_hash.0,
                },
                collections: BTreeMap::new(),
            }),
            edge,
            served: served
                .into_iter()
                .map(|(id, collection)| (collection.name().to_owned(), (id, collection)))
                .collect(),
            fields,
        };
        let policy = Policy {
            collection_id: media_id,
            catalog_collection_id: catalog_id,
            catalog_reference_field_id: reference_id,
            guest_read_enabled: true,
            guest_intake_enabled: true,
            publication_mode: public_media::PublicationMode::Moderated,
            allow_caption: false,
            allowed_types: vec!["image/png".to_owned()],
            max_object_bytes: 4096,
            max_pending: 4,
            max_daily_attempts: 20,
            max_daily_bytes: 65536,
            moderation_ttl_seconds: 300,
        };
        (bundle, policy)
    }

    #[test]
    fn public_media_binding_carries_the_current_record_authorization() {
        let (bundle, policy) = media_policy_bundle(false);
        let resolved = binding(&bundle, &policy).unwrap();
        assert_eq!(resolved.stamp, bundle.metadata.version);
        assert_eq!(resolved.media.authorization_version, Some(resolved.stamp));
        assert_eq!(resolved.catalog.authorization_version, Some(resolved.stamp));
    }

    #[test]
    fn guest_projection_accepts_the_reserved_core_date_but_refuses_a_custom_field() {
        let (bundle, policy) = media_policy_bundle(false);
        let guest = bundle.compiled.guest_profile().unwrap();
        let access = bundle.fields.profile(guest).unwrap().access("media-items");
        assert_ne!(access.visibility(core_model::tree::ERASED_AT_FIELD), Visibility::Hidden);
        assert_eq!(access.visibility(core_model::tree::ORG_NODE_FIELD), Visibility::Hidden);
        let resolved = binding(&bundle, &policy).unwrap();
        assert_eq!(resolved.catalog_field, "catalog");
        let (bundle, policy) = media_policy_bundle(true);
        assert_eq!(
            binding(&bundle, &policy).unwrap_err(),
            invalid(
                "collectionId",
                "Guest may see only the catalog binding and ordinary audit metadata"
            )
        );
    }

    #[sqlx::test(migrations = false)]
    async fn policy_tombstones_fence_reenable_and_binding_round_trips(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let migrations = Migrations::new("core", sqlx::migrate!("../kn-core/migrations"));
        kn_db::migrate::run(&tdb.database(), &[migrations], &[], &DbOptions::default())
            .await
            .unwrap();
        let db = tdb.db();
        let tenant = TenantId::generate();
        let other = TenantId::generate();
        let scope =
            |id: TenantId| TenantScope::new(id, SchemaName::parse(&format!("t_{}", id.as_uuid().simple())).unwrap());
        let mut platform = db.begin_platform("test: public media policy heads").await.unwrap();
        let mut ids = [tenant, other];
        ids.sort_by_key(|id| id.as_uuid());
        for id in ids {
            platform.security_metadata_exclusive(id).await.unwrap();
            sqlx::query("INSERT INTO tenant (id, slug, data_schema, name, edition, status, updated_at) VALUES ($1,$2,$3,'Test media','PROFESSIONAL','ACTIVE',now())")
                .bind(id.as_uuid()).bind(format!("t-{}", id.as_uuid().simple())).bind(format!("t_{}",id.as_uuid().simple()))
                .execute(platform.conn()).await.unwrap();
        }
        platform.commit().await.unwrap();
        let collection = Uuid::now_v7();
        let catalog = Uuid::now_v7();
        let field = Uuid::now_v7();
        let enabled = json!([{
            "collectionId": wire("col", collection), "catalogCollectionId": wire("col", catalog),
            "catalogReferenceFieldId": wire("fld", field), "guestReadEnabled": true, "guestIntakeEnabled": true,
            "publicationMode": "moderated", "allowedTypes": ["image/png"], "maxObjectBytes": 4096,
            "maxPending": 200, "maxDailyAttempts": 100, "maxDailyBytes": 409600, "moderationTtlSeconds": 1209600
        }]);
        let scope = scope(tenant);
        let mut tx = db.begin_tenant(&scope, NodeBinding::root("test")).await.unwrap();
        synchronize_heads(&mut Tx::Tenant(&mut tx), &enabled).await.unwrap();
        assert_eq!(read_head(&mut tx, collection).await, (1, 1, 1, true));
        synchronize_heads(&mut Tx::Tenant(&mut tx), &enabled).await.unwrap();
        assert_eq!(read_head(&mut tx, collection).await, (1, 1, 1, true));
        let mut intake_closed = enabled.clone();
        intake_closed[0]["guestIntakeEnabled"] = json!(false);
        synchronize_heads(&mut Tx::Tenant(&mut tx), &intake_closed)
            .await
            .unwrap();
        assert_eq!(read_head(&mut tx, collection).await, (2, 1, 2, true));
        synchronize_heads(&mut Tx::Tenant(&mut tx), &enabled).await.unwrap();
        assert_eq!(read_head(&mut tx, collection).await, (3, 1, 3, true));
        let mut changed = enabled.clone();
        changed[0]["catalogReferenceFieldId"] = json!(wire("fld", Uuid::now_v7()));
        synchronize_heads(&mut Tx::Tenant(&mut tx), &changed).await.unwrap();
        assert_eq!(read_head(&mut tx, collection).await, (4, 2, 4, true));
        synchronize_heads(&mut Tx::Tenant(&mut tx), &enabled).await.unwrap();
        assert_eq!(read_head(&mut tx, collection).await, (5, 3, 5, true));
        synchronize_heads(&mut Tx::Tenant(&mut tx), &json!([])).await.unwrap();
        assert_eq!(read_head(&mut tx, collection).await, (6, 4, 6, false));
        synchronize_heads(&mut Tx::Tenant(&mut tx), &enabled).await.unwrap();
        assert_eq!(read_head(&mut tx, collection).await, (7, 5, 7, true));
        let mut read_closed = enabled.clone();
        read_closed[0]["guestReadEnabled"] = json!(false);
        synchronize_heads(&mut Tx::Tenant(&mut tx), &read_closed).await.unwrap();
        assert_eq!(read_head(&mut tx, collection).await, (8, 6, 7, true));
        synchronize_heads(&mut Tx::Tenant(&mut tx), &enabled).await.unwrap();
        assert_eq!(read_head(&mut tx, collection).await, (9, 6, 7, true));
        tx.commit().await.unwrap();
        let other_scope = TenantScope::new(
            other,
            SchemaName::parse(&format!("t_{}", other.as_uuid().simple())).unwrap(),
        );
        let mut foreign = db
            .begin_tenant_read(&other_scope, NodeBinding::root("test"))
            .await
            .unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM public_media_policy_head WHERE collection_id = $1")
            .bind(collection)
            .fetch_one(foreign.conn())
            .await
            .unwrap();
        assert_eq!(count, 0);
        foreign.rollback().await.unwrap();
    }
}
