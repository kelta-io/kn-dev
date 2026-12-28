//! Synthetic target-side migration vertical slice (P7.01). Uses the normal PROVISIONING path and
//! a tenant-bound transaction for the typed mapping stage. Compiled only for rehearsal tests;
//! there is no public API or ordinary service command that can reach these operations.

/// Data-only import into a configured, suspended tenant (kn-dev spec p7/03).
pub mod configured;
/// Isolated synthetic identity-stage mapper and independent reconciliation.
pub mod identity;
/// Isolated password-policy mapper and reconciliation.
pub mod password_policy;

use std::collections::{BTreeMap, BTreeSet};

use core_metadata::store::{self, Record, Tx};
use core_metadata::{Pipeline, PlatformWriter, Request, WriteError};
use core_outbox::Emitter;
use core_settings::TenantScopes;
use kn_db::{Db, DbError, NodeBinding, PlatformTx, TenantId, TenantScope, TenantTx};
use kn_service::TenantStatus;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::provision::{ProvisionError, Provisioner};
use crate::registry::{self, TenantRegistry};

const CLAIM_TX: &str = "legacy-migration-claim";
const MAPPING_REVISION: &str = "synthetic-typed-record-v3";

/// Refusal is always before committing the failed stage. The previous journal receipt remains
/// durable and can only be resumed with the identical approved plan.
#[derive(Debug, thiserror::Error)]
pub enum MigrationError {
    /// The immutable input commitment, source revision, or target schema differs.
    #[error("migration input or deployment commitment differs")]
    Commitment,
    /// Another run or an existing tenant already owns the requested target.
    #[error("migration target has another owner")]
    Conflict,
    /// The journal is absent, inconsistent, or in a stage the caller cannot execute.
    #[error("migration stage or target state is invalid")]
    Stage,
    /// A target readback did not reconcile the committed mapping and values.
    #[error("migration target readback differs")]
    Readback,
    /// Activation is explicitly outside this incomplete synthetic slice.
    #[error("migration activation is not implemented")]
    ActivationBlocked,
    /// Deletion or compensation of committed target state requires its own verified runbook.
    #[error("migration rollback is not implemented")]
    RollbackBlocked,
    /// A rule of the data-only import refused (kn-dev spec p7/03): the report's code.
    #[error("{0}")]
    Refused(&'static str),
    /// The pipeline refused one row of an import batch: its place in the batch and, for a field
    /// check, the constraint's code. Never a value.
    #[error("an imported row was refused")]
    Row {
        /// The row's place in the batch.
        index: usize,
        /// The constraint's code.
        constraint: Option<String>,
    },
    /// The normal provisioning path refused.
    #[error(transparent)]
    Provision(#[from] ProvisionError),
    /// The scoped metadata/record pipeline refused.
    #[error(transparent)]
    Write(#[from] WriteError),
    /// Database boundary rejected the operation.
    #[error(transparent)]
    Database(#[from] DbError),
    /// Database query failed.
    #[error(transparent)]
    Sql(#[from] sqlx::Error),
    /// The transaction's outbox commit failed.
    #[error("migration transaction could not commit")]
    Commit,
}

/// A stable mapped identity from the authenticated source artifact. Only a source identity's
/// digest, never its raw legacy value, enters the target journal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MappedId {
    /// The source logical identity digest, scoped by the resource kind.
    pub source_digest: [u8; 32],
    /// The new UUIDv7, allocated once by the encrypted identity map.
    pub target: Uuid,
}

/// Narrow synthetic collection field kinds supported by this first vertical slice.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum FieldKind {
    /// Text.
    String,
    /// Signed integer.
    Integer,
    /// Signed 64-bit integer.
    Long,
    /// Finite IEEE 754 double.
    Double,
    /// Exact scale-four decimal.
    Percent,
    /// Calendar date.
    Date,
    /// UTC instant, microsecond precision.
    Datetime,
    /// Optional lookup into an imported collection.
    Lookup,
    /// True/false.
    Boolean,
}

impl FieldKind {
    fn name(self) -> &'static str {
        match self {
            Self::String => "STRING",
            Self::Integer => "INTEGER",
            Self::Long => "LONG",
            Self::Double => "DOUBLE",
            Self::Percent => "PERCENT",
            Self::Date => "DATE",
            Self::Datetime => "DATETIME",
            Self::Lookup => "LOOKUP",
            Self::Boolean => "BOOLEAN",
        }
    }
    fn equivalent(self, actual: &Value, expected: &Value) -> bool {
        if actual.is_null() || expected.is_null() {
            return actual == expected;
        }
        match self {
            Self::Datetime => {
                let parse = |v: &Value| v.as_str().and_then(|s| s.parse::<jiff::Timestamp>().ok());
                parse(actual).zip(parse(expected)).is_some_and(|(a, b)| a == b)
            }
            Self::Percent => {
                let parse = |v: &Value| {
                    v.as_str()
                        .map(str::to_owned)
                        .or_else(|| v.as_number().map(ToString::to_string))
                        .and_then(|s| s.parse::<rust_decimal::Decimal>().ok())
                };
                parse(actual).zip(parse(expected)).is_some_and(|(a, b)| a == b)
            }
            Self::Double => actual
                .as_f64()
                .zip(expected.as_f64())
                .is_some_and(|(a, b)| a.to_bits() == b.to_bits()),
            _ => actual == expected,
        }
    }
    fn accepts(self, value: &Value) -> bool {
        match self {
            Self::String => value.is_string(),
            Self::Integer => value.as_i64().is_some_and(|n| i32::try_from(n).is_ok()),
            Self::Long => value.as_i64().is_some(),
            Self::Double => value.as_f64().is_some_and(f64::is_finite),
            Self::Percent => value
                .as_str()
                .and_then(|n| n.parse::<rust_decimal::Decimal>().ok())
                .is_some_and(|n| n.scale() == 4 && n.abs() < rust_decimal::Decimal::from(10_000)),
            Self::Date => value
                .as_str()
                .and_then(|v| v.parse::<jiff::civil::Date>().ok())
                .is_some(),
            Self::Datetime => value
                .as_str()
                .filter(|v| v.ends_with('Z'))
                .and_then(|v| v.parse::<jiff::Timestamp>().ok())
                .is_some_and(|v| v.as_nanosecond() % 1000 == 0),
            Self::Lookup => value
                .as_str()
                .and_then(|v| Uuid::parse_str(v).ok())
                .is_some_and(|v| v.get_version_num() == 7),
            Self::Boolean => value.is_boolean(),
        }
    }
}

/// A source field validated into the target's supported typed definition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FieldPlan {
    /// The durable mapping.
    pub identity: MappedId,
    /// The target field name.
    pub name: String,
    /// The target field type.
    pub kind: FieldKind,
    /// Whether the legacy field requires a value.
    pub required: bool,
    /// Mapped target collection for an optional typed lookup.
    pub reference_collection: Option<Uuid>,
}

/// Source audit provenance. Exact UTC microsecond timestamps and opaque actor identity
/// digests survive the rehearsal; normal KN audit stamps remain native pending the identity
/// and historical-audit mappers. Null source actors stay null.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecordProvenance {
    /// Source creation instant.
    pub created_at: String,
    /// Source last update instant.
    pub updated_at: String,
    /// Source creator identity digest (or null).
    pub created_by: Option<[u8; 32]>,
    /// Source updater identity digest (or null).
    pub updated_by: Option<[u8; 32]>,
}

/// A typed record, with exact stable mapping and target values.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RecordPlan {
    /// The durable mapping.
    pub identity: MappedId,
    /// The typed values of the imported fields, by name.
    pub values: BTreeMap<String, Value>,
    /// Historical source audit provenance.
    pub provenance: RecordProvenance,
}

/// One complete synthetic collection projection. Real module, identity, workflow and other
/// mappers remain unsupported and cannot activate a tenant.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CollectionPlan {
    /// Mapped collection.
    pub identity: MappedId,
    /// Valid target collection name.
    pub name: String,
    /// Unique target wire-id prefix.
    pub prefix: String,
    /// Non-system field definitions.
    pub fields: Vec<FieldPlan>,
    /// Source-owned projected records.
    pub records: Vec<RecordPlan>,
}

/// Exact synthetic target identity, independently read by the fixture owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TargetIdentity {
    /// PostgreSQL cluster system identifier.
    pub system_identifier: String,
    /// Database OID within the cluster.
    pub database_oid: String,
    /// Exact database name.
    pub database_name: String,
}

/// Immutable run plan. Only the reviewed synthetic source fixture can construct the current
/// rehearsal operation; the adapter from encrypted artifact to complete verified plan remains
/// blocked by the still-unimplemented mappers.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SyntheticPlan {
    /// Stable run id (UUIDv7).
    pub run: Uuid,
    /// Stable tenant UUIDv7 mapping.
    pub tenant: MappedId,
    /// Target slug and display name.
    pub slug: String,
    /// Target display name.
    pub name: String,
    /// Exact supported source commit.
    pub source_commit: String,
    /// Authenticated source manifest digest.
    pub source_manifest_digest: [u8; 32],
    /// Independently expected target SQLx schema commitment.
    pub target_schema_digest: [u8; 32],
    /// Bound target deployment identity.
    pub target: TargetIdentity,
    /// The typed collection fixtures and their stable reference targets.
    pub collections: Vec<CollectionPlan>,
}

impl SyntheticPlan {
    fn tenant_id(&self) -> Result<TenantId, MigrationError> {
        Ok(TenantId::from_uuid(self.tenant.target)?)
    }

    /// Validate all typed values and references and return the immutable plan commitment.
    pub fn validate(&self) -> Result<[u8; 32], MigrationError> {
        if self.run.get_version_num() != 7
            || self.source_commit != "8c7ea76e978892002741c76c426acbaf84186321"
            || self.tenant.source_digest == [0; 32]
            || self.source_manifest_digest == [0; 32]
            || self.target.system_identifier.is_empty()
            || self.target.database_oid.is_empty()
            || self.target.database_name.is_empty()
            || self.slug.trim() != self.slug
            || self.name.trim().is_empty()
            || self.collections.is_empty()
            || self.collections.len() > 16
            || self.collections.iter().map(|c| c.records.len()).sum::<usize>() > 1000
        {
            return Err(MigrationError::Commitment);
        }
        let names: BTreeSet<_> = self.collections.iter().map(|c| c.name.as_str()).collect();
        let prefixes: BTreeSet<_> = self.collections.iter().map(|c| c.prefix.as_str()).collect();
        let targets: BTreeMap<Uuid, BTreeSet<Uuid>> = self
            .collections
            .iter()
            .map(|c| (c.identity.target, c.records.iter().map(|r| r.identity.target).collect()))
            .collect();
        if names.len() != self.collections.len()
            || prefixes.len() != self.collections.len()
            || targets.len() != self.collections.len()
        {
            return Err(MigrationError::Commitment);
        }
        for collection in &self.collections {
            collection.validate(&targets)?;
        }
        let identities = self.identities();
        let mut target_ids = BTreeSet::new();
        let mut source_ids = BTreeSet::new();
        for (resource, identity) in identities {
            if identity.target.get_version_num() != 7
                || identity.source_digest == [0; 32]
                || !target_ids.insert(identity.target)
                || !source_ids.insert((resource, identity.source_digest))
            {
                return Err(MigrationError::Commitment);
            }
        }
        let encoded = serde_json::to_vec(&(MAPPING_REVISION, self)).map_err(|_| MigrationError::Commitment)?;
        Ok(Sha256::digest(encoded).into())
    }

    fn identities(&self) -> Vec<(&'static str, &MappedId)> {
        let mut ids = vec![("tenant", &self.tenant)];
        for collection in &self.collections {
            ids.push(("collection", &collection.identity));
            ids.extend(collection.fields.iter().map(|field| ("field", &field.identity)));
            ids.extend(collection.records.iter().map(|record| ("record", &record.identity)));
        }
        ids
    }
}

impl CollectionPlan {
    fn validate(&self, targets: &BTreeMap<Uuid, BTreeSet<Uuid>>) -> Result<(), MigrationError> {
        let fields: BTreeMap<_, _> = self.fields.iter().map(|f| (f.name.as_str(), f)).collect();
        if fields.is_empty() || fields.len() != self.fields.len() || fields.len() > 32 {
            return Err(MigrationError::Commitment);
        }
        for field in &self.fields {
            match field.kind {
                FieldKind::Lookup
                    if field.required || field.reference_collection.is_none_or(|id| !targets.contains_key(&id)) =>
                {
                    return Err(MigrationError::Commitment);
                }
                FieldKind::Lookup => {}
                _ if field.reference_collection.is_some() => return Err(MigrationError::Commitment),
                _ => {}
            }
        }
        for record in &self.records {
            let created = record
                .provenance
                .created_at
                .parse::<jiff::Timestamp>()
                .map_err(|_| MigrationError::Commitment)?;
            let updated = record
                .provenance
                .updated_at
                .parse::<jiff::Timestamp>()
                .map_err(|_| MigrationError::Commitment)?;
            if !record.provenance.created_at.ends_with('Z')
                || !record.provenance.updated_at.ends_with('Z')
                || created > updated
                || created.as_nanosecond() % 1000 != 0
                || updated.as_nanosecond() % 1000 != 0
            {
                return Err(MigrationError::Commitment);
            }
            if record.values.len() != fields.len()
                || record.values.iter().any(|(name, value)| {
                    fields.get(name.as_str()).is_none_or(|field| {
                        if value.is_null() {
                            return field.required;
                        }
                        !field.kind.accepts(value)
                            || field.reference_collection.is_some_and(|target| {
                                value
                                    .as_str()
                                    .and_then(|v| Uuid::parse_str(v).ok())
                                    .is_none_or(|id| !targets.get(&target).is_some_and(|ids| ids.contains(&id)))
                            })
                    })
                })
            {
                return Err(MigrationError::Commitment);
            }
        }
        Ok(())
    }
}

/// Journal state. Every return from `resume` verifies the existing target projection when the
/// stage promises it. No state may become ACTIVE in this slice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportStage {
    /// Tenant package and root installed, no first admin fabricated.
    Provisioned,
    /// Metadata and typed records committed with their identity receipts.
    Mapped,
    /// Independent readback matched the typed fixture.
    Verified,
}

/// Operator-only synthetic importer assembled from the normal KN database, pipeline, and
/// provisioner. The runtime product never wires it in an API route.
#[derive(Clone)]
pub struct SyntheticImporter {
    db: Db,
    pipeline: Pipeline,
    provisioner: Provisioner,
    emitter: Emitter,
}

impl SyntheticImporter {
    /// Constructs the isolated test importer from the already migrated, synthetic KN target.
    pub fn new(db: Db, pipeline: Pipeline, provisioner: Provisioner, emitter: Emitter) -> Self {
        Self {
            db,
            pipeline,
            provisioner,
            emitter,
        }
    }

    /// Reserve exactly one tenant and run, then create a normal package/root without a fabricated
    /// admin. The claim, creation, audit/outbox and PROVISIONED receipt commit together.
    pub async fn provision(&self, plan: &SyntheticPlan) -> Result<ImportStage, MigrationError> {
        let plan_digest = plan.validate()?;
        let tenant = plan.tenant_id()?;
        let mut tx = self.db.begin_platform(CLAIM_TX).await?;
        if installed_schema_digest(&mut tx).await? != plan.target_schema_digest
            || installed_target_identity(&mut tx).await? != plan.target
        {
            return Err(MigrationError::Commitment);
        }
        let inserted=sqlx::query(
            "INSERT INTO legacy_migration_run (id,tenant_id,target_slug,source_commit,source_manifest_digest,target_schema_digest,plan_digest,stage) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,'CLAIMED') ON CONFLICT DO NOTHING",
        ).bind(plan.run).bind(tenant.as_uuid()).bind(&plan.slug).bind(&plan.source_commit)
         .bind(plan.source_manifest_digest.as_slice()).bind(plan.target_schema_digest.as_slice()).bind(plan_digest.as_slice())
         .execute(tx.conn()).await?.rows_affected()==1;
        if !inserted {
            let stage = read_platform_stage(&mut tx, plan, plan_digest).await?;
            assert_provisioning(&mut tx, tenant, &plan.slug).await?;
            tx.rollback().await?;
            if stage != ImportStage::Provisioned {
                return self.map(plan).await;
            }
            return Ok(stage);
        }
        // Existing, unrelated tenant slugs must not be taken over even if no journal claim exists.
        if registry::read_by_slug(&mut tx, &plan.slug)
            .await
            .map_err(|_| MigrationError::Conflict)?
            .is_some()
        {
            return Err(MigrationError::Conflict);
        }
        let provisioned = self
            .provisioner
            .provision_import(&mut tx, tenant, plan.slug.clone(), plan.name.clone(), None)
            .await?;
        assert_provisioning(&mut tx, tenant, &plan.slug).await?;
        sqlx::query("INSERT INTO legacy_migration_identity (tenant_id,run_id,source_resource,source_identity_digest,target_id) VALUES ($1,$2,'tenant',$3,$1)")
            .bind(tenant.as_uuid()).bind(plan.run).bind(plan.tenant.source_digest.as_slice()).execute(tx.conn()).await?;
        let changed=sqlx::query("UPDATE legacy_migration_run SET stage='PROVISIONED',updated_at=now() WHERE id=$1 AND tenant_id=$2 AND stage='CLAIMED'")
            .bind(plan.run).bind(tenant.as_uuid()).execute(tx.conn()).await?.rows_affected();
        if changed != 1 {
            return Err(MigrationError::Stage);
        }
        self.emitter
            .outbox()
            .commit_platform(tx, provisioned.pending)
            .await
            .map_err(|_| MigrationError::Commit)?;
        Ok(ImportStage::Provisioned)
    }

    /// All metadata and record writes happen through the checked normal pipeline under a
    /// root-bound TenantTx with the converter actor. The stage receipt and identity map commit
    /// atomically with their effects. Retrying a committed stage only verifies its readback.
    pub async fn map(&self, plan: &SyntheticPlan) -> Result<ImportStage, MigrationError> {
        let digest = plan.validate()?;
        self.check_schema(plan).await?;
        let scope = self.scope(plan).await?;
        let mut tx = self
            .db
            .begin_tenant(&scope, NodeBinding::root("core-tenancy:legacy-migration"))
            .await?;
        assert_tenant_provisioning(&mut tx, &plan.slug).await?;
        let stage = read_tenant_stage(&mut tx, plan, digest).await?;
        if stage != ImportStage::Provisioned {
            self.readback(&mut tx, plan).await?;
            tx.rollback().await?;
            return Ok(stage);
        }
        let request = Request::platform(PlatformWriter::CONVERTER, None, None);
        let registry = self.pipeline.registry();
        let collections = registry.get("collections").ok_or(MigrationError::Stage)?;
        let fields = registry.get("fields").ok_or(MigrationError::Stage)?;
        let mut pending = Vec::new();
        // Every collection is created before any reference definitions: target DDL can resolve
        // its referenced collection even when the source field points forward or forms a cycle.
        for collection in &plan.collections {
            let id = collection.identity.target;
            let created = self
                .pipeline
                .create_identified(
                    &mut Tx::Tenant(&mut tx),
                    &request,
                    collections,
                    record(json!({"name":collection.name,"idPrefix":collection.prefix,"displayName":collection.name})),
                    Default::default(),
                    id,
                )
                .await?;
            pending.extend(created.pending);
            write_identity(&mut tx, plan.run, "collection", &collection.identity).await?;
        }
        for collection in &plan.collections {
            for field in &collection.fields {
                let mut body = record(
                    json!({"collectionId":collection.identity.target.to_string(),"name":field.name,"fieldType":field.kind.name(),"required":field.required}),
                );
                if let Some(target) = field.reference_collection {
                    body.insert("referenceCollectionId".into(), json!(target));
                }
                let written = self
                    .pipeline
                    .create_identified(
                        &mut Tx::Tenant(&mut tx),
                        &request,
                        fields,
                        body,
                        Default::default(),
                        field.identity.target,
                    )
                    .await?;
                pending.extend(written.pending);
                write_identity(&mut tx, plan.run, "field", &field.identity).await?;
            }
        }
        let mut resolved = Vec::new();
        for collection in &plan.collections {
            let definition = core_storage::definition::load_one(&mut tx, collection.identity.target)
                .await?
                .ok_or(MigrationError::Readback)?;
            let target = definition.resolve(registry).map_err(|_| MigrationError::Readback)?;
            let lookups: BTreeSet<&str> = collection
                .fields
                .iter()
                .filter(|f| f.kind == FieldKind::Lookup)
                .map(|f| f.name.as_str())
                .collect();
            resolved.push((collection, target, lookups));
        }
        // Insert every physical record without its optional references. All stable identities
        // then exist before any reference value is assigned via the ordinary checked pipeline.
        for (collection, target, lookups) in &resolved {
            for imported in &collection.records {
                let body = imported
                    .values
                    .iter()
                    .map(|(name, value)| {
                        (
                            name.clone(),
                            if lookups.contains(name.as_str()) {
                                Value::Null
                            } else {
                                value.clone()
                            },
                        )
                    })
                    .collect();
                let written = self
                    .pipeline
                    .create_identified(
                        &mut Tx::Tenant(&mut tx),
                        &request,
                        target,
                        body,
                        Default::default(),
                        imported.identity.target,
                    )
                    .await?;
                pending.extend(written.pending);
                write_identity(&mut tx, plan.run, "record", &imported.identity).await?;
                let provenance = serde_json::to_value(&imported.provenance).map_err(|_| MigrationError::Commitment)?;
                let changed = sqlx::query("UPDATE legacy_migration_identity SET source_provenance=$3 WHERE tenant_id=$1 AND run_id=$2 AND target_id=$4 AND source_resource='record'")
                    .bind(tx.tenant().as_uuid()).bind(plan.run).bind(provenance).bind(imported.identity.target)
                    .execute(tx.conn()).await?.rows_affected();
                if changed != 1 {
                    return Err(MigrationError::Stage);
                }
            }
        }
        for (collection, target, lookups) in &resolved {
            for imported in &collection.records {
                let body: Record = imported
                    .values
                    .iter()
                    .filter(|(name, value)| lookups.contains(name.as_str()) && !value.is_null())
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect();
                if !body.is_empty() {
                    let written = self
                        .pipeline
                        .update(
                            &mut Tx::Tenant(&mut tx),
                            &request,
                            target,
                            imported.identity.target,
                            body,
                        )
                        .await?;
                    pending.extend(written.pending);
                }
            }
        }
        self.readback(&mut tx, plan).await?;
        advance(&mut tx, plan.run, "PROVISIONED", "MAPPED").await?;
        self.emitter
            .outbox()
            .commit(tx, pending)
            .await
            .map_err(|_| MigrationError::Commit)?;
        Ok(ImportStage::Mapped)
    }

    /// Independent target readback on a new transaction. This verifies the exact persisted
    /// IDs and typed projection; no importer log or row-count-only success is accepted.
    pub async fn verify(&self, plan: &SyntheticPlan) -> Result<ImportStage, MigrationError> {
        let digest = plan.validate()?;
        self.check_schema(plan).await?;
        let scope = self.scope(plan).await?;
        let mut tx = self
            .db
            .begin_tenant(&scope, NodeBinding::root("core-tenancy:legacy-migration"))
            .await?;
        assert_tenant_provisioning(&mut tx, &plan.slug).await?;
        let stage = read_tenant_stage(&mut tx, plan, digest).await?;
        if stage == ImportStage::Provisioned {
            return Err(MigrationError::Stage);
        }
        self.readback(&mut tx, plan).await?;
        if stage == ImportStage::Mapped {
            advance(&mut tx, plan.run, "MAPPED", "VERIFIED").await?;
        }
        tx.commit().await?;
        Ok(ImportStage::Verified)
    }

    /// This synthetic fixture cannot activate a tenant or delete a committed source or target.
    pub fn activate(&self) -> Result<(), MigrationError> {
        Err(MigrationError::ActivationBlocked)
    }

    /// Refuse destructive rollback until a complete compensation design exists.
    pub fn rollback(&self) -> Result<(), MigrationError> {
        Err(MigrationError::RollbackBlocked)
    }

    async fn check_schema(&self, plan: &SyntheticPlan) -> Result<(), MigrationError> {
        let mut tx = self.db.begin_platform(CLAIM_TX).await?;
        if installed_schema_digest(&mut tx).await? != plan.target_schema_digest
            || installed_target_identity(&mut tx).await? != plan.target
        {
            return Err(MigrationError::Commitment);
        }
        tx.rollback().await?;
        Ok(())
    }

    async fn scope(&self, plan: &SyntheticPlan) -> Result<TenantScope, MigrationError> {
        TenantRegistry::new(self.db.clone())
            .scope(plan.tenant_id()?)
            .await
            .map_err(|_| MigrationError::Stage)?
            .ok_or(MigrationError::Stage)
    }

    async fn readback(&self, tx: &mut TenantTx<'_>, plan: &SyntheticPlan) -> Result<(), MigrationError> {
        let registry = self.pipeline.registry();
        let names: BTreeMap<_, _> = plan
            .collections
            .iter()
            .map(|c| (c.identity.target, c.name.as_str()))
            .collect();
        let custom_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM collection WHERE tenant_id=$1 AND system_collection=false")
                .bind(tx.tenant().as_uuid())
                .fetch_one(tx.conn())
                .await?;
        if custom_count != plan.collections.len() as i64 {
            return Err(MigrationError::Readback);
        }
        for collection in &plan.collections {
            let definition = core_storage::definition::load_one(tx, collection.identity.target)
                .await?
                .ok_or(MigrationError::Readback)?;
            if definition.name != collection.name
                || definition.id_prefix.as_deref() != Some(&collection.prefix)
                || !definition.active
                || definition
                    .fields
                    .iter()
                    .filter(|field| field.active && !field.is_audit())
                    .count()
                    != collection.fields.len()
            {
                return Err(MigrationError::Readback);
            }
            for field in &collection.fields {
                let actual = definition.field(&field.name).ok_or(MigrationError::Readback)?;
                if actual.id != field.identity.target
                    || !actual.active
                    || actual.type_key != field.kind.name()
                    || actual.required != field.required
                    || actual.reference_target.as_deref()
                        != field.reference_collection.and_then(|id| names.get(&id).copied())
                {
                    return Err(MigrationError::Readback);
                }
            }
            let field_ids: Vec<_> = collection.fields.iter().map(|field| field.identity.target).collect();
            let stored_references: Vec<(Uuid, Option<Uuid>)> = sqlx::query_as(
                "SELECT id,reference_collection_id FROM field WHERE tenant_id=$1 AND collection_id=$2 AND id=ANY($3)",
            )
            .bind(tx.tenant().as_uuid())
            .bind(collection.identity.target)
            .bind(&field_ids)
            .fetch_all(tx.conn())
            .await?;
            let expected_references: BTreeMap<_, _> = collection
                .fields
                .iter()
                .map(|field| (field.identity.target, field.reference_collection))
                .collect();
            if stored_references.into_iter().collect::<BTreeMap<_, _>>() != expected_references {
                return Err(MigrationError::Readback);
            }
            let target = definition.resolve(registry).map_err(|_| MigrationError::Readback)?;
            for imported in &collection.records {
                let actual = store::find(&mut Tx::Tenant(tx), &target, imported.identity.target, false)
                    .await?
                    .ok_or(MigrationError::Readback)?;
                if collection.fields.iter().any(|field| {
                    actual
                        .get(&field.name)
                        .zip(imported.values.get(&field.name))
                        .is_none_or(|(a, e)| !field.kind.equivalent(a, e))
                }) {
                    return Err(MigrationError::Readback);
                }
            }
            let count = store::count_matching(&mut Tx::Tenant(tx), &target, &[], None).await?;
            if count != collection.records.len() as i64 {
                return Err(MigrationError::Readback);
            }
        }
        let provenance: Vec<(Uuid, Option<Value>)> = sqlx::query_as("SELECT target_id,source_provenance FROM legacy_migration_identity WHERE tenant_id=$1 AND run_id=$2 AND source_resource='record'")
            .bind(tx.tenant().as_uuid()).bind(plan.run).fetch_all(tx.conn()).await?;
        let expected_provenance = plan
            .collections
            .iter()
            .flat_map(|collection| collection.records.iter())
            .map(|r| {
                let value = serde_json::to_value(&r.provenance).map_err(|_| MigrationError::Commitment)?;
                Ok((r.identity.target, value))
            })
            .collect::<Result<BTreeMap<_, _>, MigrationError>>()?;
        if provenance.into_iter().collect::<BTreeMap<_, _>>()
            != expected_provenance
                .into_iter()
                .map(|(id, value)| (id, Some(value)))
                .collect()
        {
            return Err(MigrationError::Readback);
        }
        // The durable receipts distinguish each mapped row even when two legacy classes used the
        // same identifier. An extra or missing receipt is a reconciliation failure.
        let rows: Vec<(String,Vec<u8>,Uuid)>=sqlx::query_as("SELECT source_resource,source_identity_digest,target_id FROM legacy_migration_identity WHERE tenant_id=$1 AND run_id=$2")
            .bind(tx.tenant().as_uuid()).bind(plan.run).fetch_all(tx.conn()).await?;
        let actual: BTreeSet<_> = rows.into_iter().collect();
        let expected: BTreeSet<_> = plan
            .identities()
            .into_iter()
            .map(|(resource, id)| (resource.to_owned(), id.source_digest.to_vec(), id.target))
            .collect();
        if actual != expected {
            return Err(MigrationError::Readback);
        }
        Ok(())
    }
}

fn record(value: Value) -> Record {
    match value {
        Value::Object(map) => map.into_iter().collect(),
        _ => Record::new(),
    }
}

async fn assert_provisioning(tx: &mut PlatformTx<'_>, tenant: TenantId, slug: &str) -> Result<(), MigrationError> {
    let found = registry::read_one(tx, tenant)
        .await
        .map_err(|_| MigrationError::Stage)?
        .ok_or(MigrationError::Stage)?;
    if found.status != TenantStatus::Provisioning || found.slug != slug {
        return Err(MigrationError::Stage);
    }
    Ok(())
}
async fn assert_tenant_provisioning(tx: &mut TenantTx<'_>, slug: &str) -> Result<(), MigrationError> {
    let actual: Option<(String, String)> = sqlx::query_as("SELECT slug,status FROM tenant WHERE id=$1 FOR UPDATE")
        .bind(tx.tenant().as_uuid())
        .fetch_optional(tx.conn())
        .await?;
    if actual
        .as_ref()
        .is_none_or(|(actual, status)| actual != slug || status != "PROVISIONING")
    {
        return Err(MigrationError::Stage);
    }
    Ok(())
}

type JournalRow = (Uuid, Uuid, String, String, Vec<u8>, Vec<u8>, Vec<u8>, String);
fn checked_stage(
    row: Option<JournalRow>,
    plan: &SyntheticPlan,
    digest: [u8; 32],
) -> Result<ImportStage, MigrationError> {
    let Some((id, tenant, slug, source, manifest, schema, stored, stage)) = row else {
        return Err(MigrationError::Conflict);
    };
    if (
        id,
        tenant,
        slug.as_str(),
        source.as_str(),
        manifest.as_slice(),
        schema.as_slice(),
        stored.as_slice(),
    ) != (
        plan.run,
        plan.tenant.target,
        plan.slug.as_str(),
        plan.source_commit.as_str(),
        plan.source_manifest_digest.as_slice(),
        plan.target_schema_digest.as_slice(),
        digest.as_slice(),
    ) {
        return Err(MigrationError::Commitment);
    }
    match stage.as_str() {
        "PROVISIONED" => Ok(ImportStage::Provisioned),
        "MAPPED" => Ok(ImportStage::Mapped),
        "VERIFIED" => Ok(ImportStage::Verified),
        _ => Err(MigrationError::Stage),
    }
}
const JOURNAL: &str = "SELECT id,tenant_id,target_slug,source_commit,source_manifest_digest,target_schema_digest,plan_digest,stage FROM legacy_migration_run WHERE id=$1 FOR UPDATE";
async fn read_platform_stage(
    tx: &mut PlatformTx<'_>,
    plan: &SyntheticPlan,
    digest: [u8; 32],
) -> Result<ImportStage, MigrationError> {
    checked_stage(
        sqlx::query_as(JOURNAL).bind(plan.run).fetch_optional(tx.conn()).await?,
        plan,
        digest,
    )
}
async fn read_tenant_stage(
    tx: &mut TenantTx<'_>,
    plan: &SyntheticPlan,
    digest: [u8; 32],
) -> Result<ImportStage, MigrationError> {
    checked_stage(
        sqlx::query_as(JOURNAL).bind(plan.run).fetch_optional(tx.conn()).await?,
        plan,
        digest,
    )
}
async fn write_identity(tx: &mut TenantTx<'_>, run: Uuid, resource: &str, id: &MappedId) -> Result<(), MigrationError> {
    sqlx::query("INSERT INTO legacy_migration_identity (tenant_id,run_id,source_resource,source_identity_digest,target_id) VALUES ($1,$2,$3,$4,$5)")
        .bind(tx.tenant().as_uuid()).bind(run).bind(resource).bind(id.source_digest.as_slice()).bind(id.target).execute(tx.conn()).await?;
    Ok(())
}
async fn advance(tx: &mut TenantTx<'_>, run: Uuid, from: &str, to: &str) -> Result<(), MigrationError> {
    let changed = sqlx::query(
        "UPDATE legacy_migration_run SET stage=$4,updated_at=now() WHERE tenant_id=$1 AND id=$2 AND stage=$3",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(from)
    .bind(to)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if changed != 1 {
        return Err(MigrationError::Stage);
    }
    Ok(())
}

/// Canonical digest of the installed core SQLx history, independently reproducible from the
/// exact synthetic fixture build's reviewed migration files. A dirty history is refused.
pub async fn installed_schema_digest(tx: &mut PlatformTx<'_>) -> Result<[u8; 32], MigrationError> {
    let rows: Vec<(i64, Vec<u8>, bool)> =
        sqlx::query_as("SELECT version,checksum,success FROM _kn_migrations_core ORDER BY version")
            .fetch_all(tx.conn())
            .await?;
    if rows.is_empty() || rows.iter().any(|(_, _, success)| !*success) {
        return Err(MigrationError::Commitment);
    }
    let mut digest = Sha256::new();
    for (version, checksum, _) in rows {
        digest.update(version.to_be_bytes());
        digest.update((checksum.len() as u64).to_be_bytes());
        digest.update(checksum);
    }
    Ok(digest.finalize().into())
}

async fn installed_target_identity(tx: &mut PlatformTx<'_>) -> Result<TargetIdentity, MigrationError> {
    let (system_identifier, database_oid, database_name) = sqlx::query_as(
        "SELECT (pg_control_system()).system_identifier::text, oid::text, datname::text FROM pg_database WHERE datname=current_database()",
    )
    .fetch_one(tx.conn()).await?;
    Ok(TargetIdentity {
        system_identifier,
        database_oid,
        database_name,
    })
}
