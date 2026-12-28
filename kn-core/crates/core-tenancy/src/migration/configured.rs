//! The data-only import (kn-dev spec p7/03): rows into a tenant that already has its
//! configuration and is suspended. It shares the journal, the identity stage and the write
//! pipeline with the new-tenant import. Every transaction locks the tenant row in the mode a
//! status change also takes and re-reads the status under it (R2), then checks the run's
//! commitments, so no batch meets a reactivated tenant or a changed configuration.

use std::collections::{BTreeMap, BTreeSet};

use core_metadata::store::{self, Record, Tx};
use core_metadata::{ImportedAudit, Request, WriteError};
use core_model::Collection;
use kn_db::{NodeBinding, TenantId, TenantScope, TenantTx};
use kn_service::TenantStatus;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::identity::{self, Plan as IdentityPlan};
use super::{CLAIM_TX, MappedId, MigrationError, SyntheticImporter, advance, installed_schema_digest, write_identity};
use crate::registry::{self, TenantRegistry};
use core_settings::TenantScopes;

/// The creator field whose collection gives each member their own rows (R11).
const AUTHOR: &str = "createdBy";

fn refused(code: &'static str) -> MigrationError {
    MigrationError::Refused(code)
}

/// The configured tenant as a plan sees it.
pub struct Target {
    /// Its id.
    pub tenant: Uuid,
    /// The collections asked for that it has, by name.
    pub collections: BTreeMap<String, Collection>,
    /// Its assignable profiles, by name.
    pub profiles: BTreeMap<String, Uuid>,
    /// The digest of those collections' definitions and of its modules (R5).
    pub configuration_digest: [u8; 32],
    /// The installed core migrations.
    pub schema_digest: [u8; 32],
    /// The installed identity migrations.
    pub identity_schema_digest: [u8; 32],
}

/// What an import was approved for. Every transaction compares it with the journal.
#[derive(Clone, Debug)]
pub struct ImportPlan {
    /// The run: the artifact's.
    pub run: Uuid,
    /// The configured tenant.
    pub tenant: Uuid,
    /// Its slug.
    pub slug: String,
    /// The source release.
    pub source_commit: String,
    /// The authenticated artifact.
    pub source_manifest_digest: [u8; 32],
    /// The installed core migrations.
    pub target_schema_digest: [u8; 32],
    /// Kind, artifact, mapping and bindings (R1).
    pub plan_digest: [u8; 32],
    /// The configuration the plan was made for (R5).
    pub configuration_digest: [u8; 32],
    /// Every collection the mapping uses: what the configuration digest covers.
    pub collections: Vec<String>,
    /// Each collection that takes new rows, with the ids of the existing rows source rows bind to.
    pub created: BTreeMap<String, BTreeSet<Uuid>>,
    /// The imported users' emails and usernames, in lower case.
    pub logins: Vec<String>,
}

/// How far the batches have come. Each phase starts at cursor zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Users, passwords and access tokens.
    Identity,
    /// The rows.
    Rows,
    /// References to rows that came later.
    Links,
    /// Rollups and the search index.
    Derived,
    /// Everything is written.
    Done,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Self::Identity => "IDENTITY",
            Self::Rows => "ROWS",
            Self::Links => "LINKS",
            Self::Derived => "DERIVED",
            Self::Done => "DONE",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        [Self::Identity, Self::Rows, Self::Links, Self::Derived, Self::Done]
            .into_iter()
            .find(|phase| phase.name() == name)
    }
}

/// The journal's place of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// The phase the next batch belongs to.
    pub phase: Phase,
    /// The ordinal it starts at.
    pub cursor: i64,
    /// `verify` has passed.
    pub verified: bool,
}

/// One row of a batch.
pub struct ImportRow<'a> {
    /// Its target collection.
    pub collection: &'a Collection,
    /// Its receipt and new id.
    pub identity: MappedId,
    /// Its fields; in [`Phase::Links`] only the references that had to wait.
    pub body: Record,
    /// Its source author and dates.
    pub audit: ImportedAudit,
    /// The source names no author: a guest's row, which has no owner to lose (R11).
    pub anonymous: bool,
}

/// Columns of a definition row that change without the definition changing.
const VOLATILE: &[&str] = &[
    "created_at",
    "created_by",
    "updated_at",
    "updated_by",
    "current_version",
    "definition_xact",
];

const CONFIGURATION: &str = "SELECT jsonb_build_object( \
     'collections', (SELECT jsonb_agg(to_jsonb(c) - $3::text[] ORDER BY c.name) FROM collection c \
         WHERE c.tenant_id = $1 AND c.name = ANY($2)), \
     'fields', (SELECT jsonb_agg(to_jsonb(f) - $3::text[] ORDER BY c.name, f.name) FROM field f \
         JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
         WHERE f.tenant_id = $1 AND c.name = ANY($2)), \
     'modules', (SELECT jsonb_agg(jsonb_build_array(m.module_id, m.version, m.enabled) ORDER BY m.module_id) \
         FROM tenant_module m WHERE m.tenant_id = $1))::text";

/// The digest of the definitions of `names`, field rows and unique constraints included, and of
/// every installed module's version (R5, R14).
async fn configuration_digest(tx: &mut TenantTx<'_>, names: &[String]) -> Result<[u8; 32], MigrationError> {
    let text: String = sqlx::query_scalar(CONFIGURATION)
        .bind(tx.tenant().as_uuid())
        .bind(names)
        .bind(VOLATILE)
        .fetch_one(tx.conn())
        .await?;
    Ok(Sha256::digest(text).into())
}

/// Locks the tenant row in the mode a status change takes (`core_authz::api::update_tenant`) and
/// reads its status: a reactivation waits for the batch, and a batch for a reactivation (R2).
/// `FOR NO KEY UPDATE`, so rows that only reference the tenant do not wait.
async fn lock_suspended(tx: &mut TenantTx<'_>, slug: &str) -> Result<(), MigrationError> {
    let found: Option<(String, String)> =
        sqlx::query_as("SELECT slug, status FROM tenant WHERE id = $1 FOR NO KEY UPDATE")
            .bind(tx.tenant().as_uuid())
            .fetch_optional(tx.conn())
            .await?;
    match found {
        Some((found, status)) if found == slug && status == "SUSPENDED" => Ok(()),
        _ => Err(refused("TARGET_NOT_SUSPENDED")),
    }
}

/// Work queued before the suspension, which would run on imported rows (R3). An event a module
/// has not been sent is first an outbox row, then the worker's own; a module's lifecycle notice
/// and its open tasks have rows too. A flow's step jobs are judged by their run: a finished run's
/// deadline job stays queued until it is due, and then does nothing.
const BUSY: &str = "SELECT EXISTS (SELECT 1 FROM job_queue WHERE tenant_id = $1 AND kind <> 'core.flow-step') \
     OR EXISTS (SELECT 1 FROM job_run WHERE tenant_id = $1 AND status IN ('QUEUED', 'RUNNING')) \
     OR EXISTS (SELECT 1 FROM bulk_job WHERE tenant_id = $1 AND status IN ('QUEUED', 'RUNNING')) \
     OR EXISTS (SELECT 1 FROM flow_run WHERE tenant_id = $1 AND status IN ('QUEUED', 'RUNNING', 'WAITING')) \
     OR EXISTS (SELECT 1 FROM module_task WHERE tenant_id = $1 AND status = 'PENDING') \
     OR EXISTS (SELECT 1 FROM tenant_module_notice WHERE tenant_id = $1 AND state = 'pending') \
     OR EXISTS (SELECT 1 FROM outbox WHERE tenant_id = $1)";

type RunRow = (Uuid, String, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>, String, String, i64);

impl SyntheticImporter {
    /// Reads the configured tenant `slug` for a plan: it must be suspended (R2). `names` are the
    /// collections the mapping uses; one the tenant lacks is absent from the answer.
    pub async fn configured_target(&self, slug: &str, names: &[String]) -> Result<Target, MigrationError> {
        let mut platform = self.db.begin_platform(CLAIM_TX).await?;
        let schema_digest = installed_schema_digest(&mut platform).await?;
        let identity_schema_digest = identity::installed_identity_schema_digest(&mut platform).await?;
        let tenant = registry::read_by_slug(&mut platform, slug)
            .await
            .map_err(|_| refused("TARGET_INVALID"))?
            .filter(|tenant| tenant.status == TenantStatus::Suspended)
            .ok_or(refused("TARGET_NOT_SUSPENDED"))?;
        platform.rollback().await?;
        let mut tx = self.begin_import(tenant.id).await?;
        lock_suspended(&mut tx, slug).await?;
        let registry = self.pipeline.registry();
        let mut collections = BTreeMap::new();
        for name in names {
            let found = match registry.get(name) {
                Some(system) => Some(system.clone()),
                None => match core_storage::definition::load_by_name(&mut tx, name, false).await? {
                    Some(definition) if definition.active => {
                        Some(definition.resolve(registry).map_err(|_| refused("TARGET_INVALID"))?)
                    }
                    _ => None,
                },
            };
            if let Some(found) = found {
                collections.insert(name.clone(), found);
            }
        }
        // A service profile is a principal's own; no user may hold one.
        let profiles: Vec<(String, Uuid)> = sqlx::query_as(
            "SELECT name, id FROM profile WHERE tenant_id = $1 AND NOT service_principal AND NOT delegation",
        )
        .bind(tx.tenant().as_uuid())
        .fetch_all(tx.conn())
        .await?;
        let configuration_digest = configuration_digest(&mut tx, names).await?;
        tx.rollback().await?;
        Ok(Target {
            tenant: tenant.id.as_uuid(),
            collections,
            profiles: profiles.into_iter().collect(),
            configuration_digest,
            schema_digest,
            identity_schema_digest,
        })
    }

    /// The ids of the rows of `collection` equal to `key` in every field, for one or two rows:
    /// more than one is no binding (R9). `own` are ids this run created, which never count.
    pub async fn bind_candidates(
        &self,
        tenant: Uuid,
        collection: &Collection,
        keys: &[Map<String, Value>],
        own: &BTreeSet<Uuid>,
    ) -> Result<Vec<Vec<Uuid>>, MigrationError> {
        let mut tx = self.begin_import(TenantId::from_uuid(tenant)?).await?;
        let mut answers = Vec::new();
        for key in keys {
            let Some((field, value)) = key.iter().next() else {
                answers.push(Vec::new());
                continue;
            };
            let rows = store::find_by(&mut Tx::Tenant(&mut tx), collection, field, value).await?;
            answers.push(
                rows.iter()
                    .filter(|row| key.iter().all(|(field, value)| row.get(field) == Some(value)))
                    .filter_map(row_id)
                    .filter(|id| !own.contains(id))
                    .take(2)
                    .collect(),
            );
        }
        tx.rollback().await?;
        Ok(answers)
    }

    /// Whether any of `logins` is already an email or username of the tenant, outside the `own`
    /// users this run created (R9).
    pub async fn login_exists(&self, tenant: Uuid, logins: &[String], own: &[Uuid]) -> Result<bool, MigrationError> {
        let mut tx = self.begin_import(TenantId::from_uuid(tenant)?).await?;
        let taken = login_taken(&mut tx, logins, own).await?;
        tx.rollback().await?;
        Ok(taken)
    }

    /// Refuses a tenant that already has another run than `run` (R1): every later check would
    /// find that run's rows instead of the reason.
    pub async fn check_run(&self, tenant: Uuid, run: Uuid) -> Result<(), MigrationError> {
        let mut tx = self.begin_import(TenantId::from_uuid(tenant)?).await?;
        let found: Option<(Uuid, String)> =
            sqlx::query_as("SELECT id, stage FROM legacy_migration_run WHERE tenant_id = $1")
                .bind(tenant)
                .fetch_optional(tx.conn())
                .await?;
        tx.rollback().await?;
        match found {
            Some((_, stage)) if stage == "ABANDONED" => Err(refused("RUN_ABANDONED")),
            Some((id, _)) if id != run => Err(refused("PLAN_CHANGED")),
            _ => Ok(()),
        }
    }

    /// The state of `plan`'s run, if the tenant has one.
    pub async fn import_progress(&self, plan: &ImportPlan) -> Result<Option<Progress>, MigrationError> {
        let mut tx = self.begin_import(TenantId::from_uuid(plan.tenant)?).await?;
        lock_suspended(&mut tx, &plan.slug).await?;
        let progress = read_run(&mut tx, plan).await?;
        tx.rollback().await?;
        Ok(progress)
    }

    /// Claims the tenant for the run, or finds the run it already has. The first claim checks
    /// that the tenant is quiet (R3) and its collections empty (R4) in the claiming transaction.
    pub async fn claim_import(&self, plan: &ImportPlan) -> Result<Progress, MigrationError> {
        let mut tx = self.begin_import(TenantId::from_uuid(plan.tenant)?).await?;
        lock_suspended(&mut tx, &plan.slug).await?;
        if let Some(progress) = read_run(&mut tx, plan).await? {
            check_configuration(&mut tx, plan).await?;
            tx.rollback().await?;
            return Ok(progress);
        }
        check_configuration(&mut tx, plan).await?;
        let busy: bool = sqlx::query_scalar(BUSY).bind(plan.tenant).fetch_one(tx.conn()).await?;
        if busy {
            return Err(refused("TARGET_NOT_QUIET"));
        }
        for (name, bound) in &plan.created {
            let collection = self.import_collection(&mut tx, name).await?;
            let rows = store::count_matching(&mut Tx::Tenant(&mut tx), &collection, &[], None).await?;
            let ids: Vec<Uuid> = bound.iter().copied().collect();
            let found = store::find_ids(&mut Tx::Tenant(&mut tx), &collection, &ids).await?;
            if found.len() != ids.len() || rows != ids.len() as i64 {
                return Err(refused("TARGET_NOT_EMPTY"));
            }
        }
        if login_taken(&mut tx, &plan.logins, &[]).await? {
            return Err(refused("EXISTING_USER"));
        }
        let claimed = sqlx::query(
            "INSERT INTO legacy_migration_run (id, tenant_id, target_slug, source_commit, source_manifest_digest, \
             target_schema_digest, plan_digest, stage, target_kind, configuration_digest, import_phase, import_cursor) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, 'CLAIMED', 'configured', $8, 'IDENTITY', 0) ON CONFLICT DO NOTHING",
        )
        .bind(plan.run)
        .bind(plan.tenant)
        .bind(&plan.slug)
        .bind(&plan.source_commit)
        .bind(plan.source_manifest_digest.as_slice())
        .bind(plan.target_schema_digest.as_slice())
        .bind(plan.plan_digest.as_slice())
        .bind(plan.configuration_digest.as_slice())
        .execute(tx.conn())
        .await?
        .rows_affected();
        if claimed != 1 {
            return Err(MigrationError::Conflict);
        }
        tx.commit().await?;
        Ok(Progress {
            phase: Phase::Identity,
            cursor: 0,
            verified: false,
        })
    }

    /// The identity stage (R15): every user, password, history row and access token, in one
    /// transaction with its receipts.
    pub async fn import_identity(&self, plan: &ImportPlan, identity: &IdentityPlan) -> Result<(), MigrationError> {
        let digest = identity_digest(plan, identity)?;
        let mut tx = self.begin_batch(plan, Phase::Identity, 0).await?;
        let pending = self.write_identities(&mut tx, identity, true).await?;
        let receipts = identity::identity_readback(&mut tx, identity, self.provisioner.migration_settings()).await?;
        for user in &identity.users {
            write_identity(&mut tx, plan.run, "user", &user.identity).await?;
        }
        sqlx::query(
            "UPDATE legacy_migration_run SET identity_plan_digest = $3, identity_stage = 'MAPPED', \
             identity_receipts = $4 WHERE tenant_id = $1 AND id = $2",
        )
        .bind(plan.tenant)
        .bind(plan.run)
        .bind(digest.as_slice())
        .bind(receipts)
        .execute(tx.conn())
        .await?;
        checkpoint(&mut tx, plan, Phase::Rows, 0).await?;
        self.commit(tx, pending).await
    }

    /// One batch (R18): the rows from ordinal `from` up to `to`, their receipts and the new
    /// checkpoint commit together. `last` moves the run to the next phase.
    pub async fn import_batch(
        &self,
        plan: &ImportPlan,
        phase: Phase,
        from: i64,
        to: i64,
        rows: Vec<ImportRow<'_>>,
        last: bool,
    ) -> Result<(), MigrationError> {
        let mut tx = self.begin_batch(plan, phase, from).await?;
        let mut pending = Vec::new();
        for (index, row) in rows.into_iter().enumerate() {
            let owned = row
                .collection
                .spec
                .owner
                .as_ref()
                .is_some_and(|owner| owner.field == AUTHOR);
            if owned && row.audit.created_by.is_none() && !row.anonymous {
                return Err(refused("OWNER_MISSING"));
            }
            let request = Request::import(&row.audit);
            let written = if phase == Phase::Links {
                self.pipeline
                    .update(
                        &mut Tx::Tenant(&mut tx),
                        &request,
                        row.collection,
                        row.identity.target,
                        row.body,
                    )
                    .await
            } else {
                write_identity(&mut tx, plan.run, "record", &row.identity).await?;
                self.pipeline
                    .create_identified(
                        &mut Tx::Tenant(&mut tx),
                        &request,
                        row.collection,
                        row.body,
                        Default::default(),
                        row.identity.target,
                    )
                    .await
            };
            pending.extend(written.map_err(|error| row_refused(index, error))?.pending);
        }
        let (phase, cursor) = match (last, phase) {
            (false, phase) => (phase, to),
            (true, Phase::Rows) => (Phase::Links, 0),
            (true, _) => (Phase::Derived, 0),
        };
        checkpoint(&mut tx, plan, phase, cursor).await?;
        self.commit(tx, pending).await
    }

    /// After the last batch (R13): rebuilds every rollup over an imported collection, then asks
    /// for the ordinary reindex of each. The run is then `MAPPED`.
    pub async fn finish_import(&self, plan: &ImportPlan) -> Result<(), MigrationError> {
        let mut tx = self.begin_batch(plan, Phase::Derived, 0).await?;
        let parents = rollup_parents(&mut tx, plan).await?;
        tx.rollback().await?;
        // A rebuild repeats without harm, so each parent has its own transaction.
        for name in &parents {
            let mut tx = self.begin_batch(plan, Phase::Derived, 0).await?;
            let parent = self.import_collection(&mut tx, name).await?;
            self.pipeline.rebuild_rollups(&mut Tx::Tenant(&mut tx), &parent).await?;
            tx.commit().await?;
        }
        let mut tx = self.begin_batch(plan, Phase::Derived, 0).await?;
        for name in plan.created.keys().chain(&parents).collect::<BTreeSet<_>>() {
            if let Some(id) = self.import_collection(&mut tx, name).await?.id {
                core_storage::search::enqueue(&mut tx, Some(id), None).await?;
            }
        }
        checkpoint(&mut tx, plan, Phase::Done, 0).await?;
        advance(&mut tx, plan.run, "CLAIMED", "MAPPED").await?;
        tx.commit().await?;
        Ok(())
    }

    /// Whether the reindexes of [`Self::finish_import`] are still running (`verify` waits for
    /// them). A failed one is refused.
    pub async fn derived_pending(&self, plan: &ImportPlan) -> Result<bool, MigrationError> {
        let mut tx = self.begin_verify(plan).await?;
        let parents = rollup_parents(&mut tx, plan).await?;
        let derived: BTreeSet<&String> = plan.created.keys().chain(&parents).collect();
        let states: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT ON (collection_id) state FROM search_reindex \
             WHERE tenant_id = $1 AND collection_id IN \
                 (SELECT id FROM collection WHERE tenant_id = $1 AND name = ANY($2)) \
             ORDER BY collection_id, created_at DESC, id DESC",
        )
        .bind(plan.tenant)
        .bind(derived.into_iter().collect::<Vec<_>>())
        .fetch_all(tx.conn())
        .await?;
        tx.rollback().await?;
        if states.iter().any(|state| state == "FAILED") {
            return Err(refused("REINDEX_FAILED"));
        }
        Ok(states.iter().any(|state| state != "DONE"))
    }

    /// Reads `rows` of one collection back in a new transaction and compares each with what its
    /// source row maps to, author and dates included, and its receipt with its source identity
    /// (R19). `same` compares two values of a field. Answers how many rows differ.
    pub async fn differing_rows(
        &self,
        plan: &ImportPlan,
        collection: &Collection,
        rows: &[ImportRow<'_>],
        same: &(dyn Fn(&str, &Value, &Value) -> bool + Sync),
    ) -> Result<u64, MigrationError> {
        let mut tx = self.begin_verify(plan).await?;
        let ids: Vec<Uuid> = rows.iter().map(|row| row.identity.target).collect();
        let stored: BTreeMap<Uuid, Record> = store::find_ids(&mut Tx::Tenant(&mut tx), collection, &ids)
            .await?
            .into_iter()
            .filter_map(|row| Some((row_id(&row)?, row)))
            .collect();
        let receipts: BTreeMap<Uuid, Vec<u8>> = sqlx::query_as::<_, (Uuid, Vec<u8>)>(
            "SELECT target_id, source_identity_digest FROM legacy_migration_identity \
             WHERE tenant_id = $1 AND run_id = $2 AND source_resource = 'record' AND target_id = ANY($3)",
        )
        .bind(plan.tenant)
        .bind(plan.run)
        .bind(&ids)
        .fetch_all(tx.conn())
        .await?
        .into_iter()
        .collect();
        tx.rollback().await?;
        let instant = |row: &Record, field: &str| {
            row.get(field)
                .and_then(Value::as_str)
                .and_then(|text| text.parse::<jiff::Timestamp>().ok())
        };
        let author = |row: &Record, field: &str| match row.get(field) {
            Some(Value::String(id)) => Uuid::parse_str(id).ok().map(Some),
            Some(Value::Null) => Some(None),
            _ => None,
        };
        let matches = |expected: &ImportRow<'_>| {
            let Some(row) = stored.get(&expected.identity.target) else {
                return false;
            };
            receipts
                .get(&expected.identity.target)
                .is_some_and(|digest| digest.as_slice() == expected.identity.source_digest)
                && instant(row, "createdAt") == Some(expected.audit.created_at)
                && instant(row, "updatedAt") == Some(expected.audit.updated_at)
                && author(row, "createdBy") == Some(expected.audit.created_by)
                && author(row, "updatedBy") == Some(expected.audit.updated_by)
                && expected
                    .body
                    .iter()
                    .all(|(field, value)| row.get(field).is_some_and(|stored| same(field, stored, value)))
        };
        Ok(rows.iter().filter(|row| !matches(row)).count() as u64)
    }

    /// The last part of `verify`: the identity rows, the row count of each collection that took
    /// rows (`expected`, bound rows not included) and the receipts. The run is then `VERIFIED`,
    /// and only then may the tenant be reactivated (R20).
    pub async fn verify_import(
        &self,
        plan: &ImportPlan,
        identity: &IdentityPlan,
        expected: &BTreeMap<String, u64>,
    ) -> Result<(), MigrationError> {
        let digest = identity_digest(plan, identity)?;
        let mut tx = self.begin_verify(plan).await?;
        let (stored, receipts): (Option<Vec<u8>>, Option<Value>) = sqlx::query_as(
            "SELECT identity_plan_digest, identity_receipts FROM legacy_migration_run WHERE tenant_id = $1 AND id = $2",
        )
        .bind(plan.tenant)
        .bind(plan.run)
        .fetch_one(tx.conn())
        .await?;
        let actual = identity::identity_readback(&mut tx, identity, self.provisioner.migration_settings()).await?;
        if stored.as_deref() != Some(digest.as_slice()) || receipts != Some(actual) {
            return Err(MigrationError::Readback);
        }
        let mut total = 0;
        for (name, bound) in &plan.created {
            let imported = expected.get(name).copied().unwrap_or_default();
            let collection = self.import_collection(&mut tx, name).await?;
            let rows = store::count_matching(&mut Tx::Tenant(&mut tx), &collection, &[], None).await?;
            if u64::try_from(rows).ok() != Some(imported + bound.len() as u64) {
                return Err(MigrationError::Readback);
            }
            total += imported;
        }
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM legacy_migration_identity \
             WHERE tenant_id = $1 AND run_id = $2 AND source_resource = 'record'",
        )
        .bind(plan.tenant)
        .bind(plan.run)
        .fetch_one(tx.conn())
        .await?;
        if u64::try_from(receipts).ok() != Some(total) {
            return Err(MigrationError::Readback);
        }
        sqlx::query(
            "UPDATE legacy_migration_run SET stage = 'VERIFIED', identity_stage = 'VERIFIED', updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(plan.tenant)
        .bind(plan.run)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Ends the unverified run of `slug` without success (R21). The tenant stays suspended: its
    /// reactivation is refused from now on, and it can only be decommissioned.
    pub async fn abandon_import(&self, slug: &str) -> Result<(), MigrationError> {
        let mut platform = self.db.begin_platform(CLAIM_TX).await?;
        let tenant = registry::read_by_slug(&mut platform, slug)
            .await
            .map_err(|_| refused("TARGET_INVALID"))?
            .ok_or(refused("TARGET_NOT_SUSPENDED"))?;
        platform.rollback().await?;
        let mut tx = self.begin_import(tenant.id).await?;
        lock_suspended(&mut tx, slug).await?;
        let ended = sqlx::query(
            "UPDATE legacy_migration_run SET stage = 'ABANDONED', updated_at = now() \
             WHERE tenant_id = $1 AND target_kind = 'configured' AND stage IN ('CLAIMED', 'MAPPED', 'ABANDONED')",
        )
        .bind(tenant.id.as_uuid())
        .execute(tx.conn())
        .await?
        .rows_affected();
        if ended != 1 {
            return Err(refused("RUN_NOT_ABANDONABLE"));
        }
        // A token's hash is unique across tenants: the next tenant takes the same source's tokens.
        sqlx::query(
            "DELETE FROM personal_access_token WHERE tenant_id = $1 AND user_id IN \
             (SELECT target_id FROM legacy_migration_identity WHERE tenant_id = $1 AND source_resource = 'user')",
        )
        .bind(tenant.id.as_uuid())
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn begin_import(&self, tenant: TenantId) -> Result<TenantTx<'_>, MigrationError> {
        let scope: TenantScope = TenantRegistry::new(self.db.clone())
            .scope(tenant)
            .await
            .map_err(|_| MigrationError::Stage)?
            .ok_or(MigrationError::Stage)?;
        Ok(self
            .db
            .begin_tenant(&scope, NodeBinding::root("core-tenancy:legacy-migration-import"))
            .await?)
    }

    /// A write transaction at exactly `phase` and `cursor` of the plan's run: a second process
    /// that writes the same batch finds the cursor moved.
    async fn begin_batch(&self, plan: &ImportPlan, phase: Phase, cursor: i64) -> Result<TenantTx<'_>, MigrationError> {
        let mut tx = self.begin_import(TenantId::from_uuid(plan.tenant)?).await?;
        lock_suspended(&mut tx, &plan.slug).await?;
        let progress = read_run(&mut tx, plan).await?.ok_or(MigrationError::Stage)?;
        check_configuration(&mut tx, plan).await?;
        if (progress.phase, progress.cursor) != (phase, cursor) {
            return Err(MigrationError::Stage);
        }
        Ok(tx)
    }

    async fn begin_verify(&self, plan: &ImportPlan) -> Result<TenantTx<'_>, MigrationError> {
        let mut tx = self.begin_import(TenantId::from_uuid(plan.tenant)?).await?;
        lock_suspended(&mut tx, &plan.slug).await?;
        let progress = read_run(&mut tx, plan).await?.ok_or(MigrationError::Stage)?;
        check_configuration(&mut tx, plan).await?;
        if progress.phase != Phase::Done {
            return Err(refused("IMPORT_NOT_FINISHED"));
        }
        Ok(tx)
    }

    async fn import_collection(&self, tx: &mut TenantTx<'_>, name: &str) -> Result<Collection, MigrationError> {
        let registry = self.pipeline.registry();
        if let Some(system) = registry.get(name) {
            return Ok(system.clone());
        }
        core_storage::definition::load_by_name(tx, name, false)
            .await?
            .ok_or(refused("TARGET_CHANGED"))?
            .resolve(registry)
            .map_err(|_| refused("TARGET_INVALID"))
    }

    async fn commit(&self, tx: TenantTx<'_>, pending: Vec<kn_outbox::PendingReceipt>) -> Result<(), MigrationError> {
        self.emitter
            .outbox()
            .commit(tx, pending)
            .await
            .map_err(|_| MigrationError::Commit)?;
        Ok(())
    }
}

/// The collections with a rollup over an imported one: rebuilt and reindexed with it (R13).
async fn rollup_parents(tx: &mut TenantTx<'_>, plan: &ImportPlan) -> Result<BTreeSet<String>, MigrationError> {
    let mut parents = BTreeSet::new();
    for name in plan.created.keys() {
        for rollup in core_storage::definition::rollups_reading(tx, name).await? {
            parents.insert(rollup.parent);
        }
    }
    Ok(parents)
}

/// A refusal that is about the row, or the failure itself.
fn row_refused(index: usize, error: WriteError) -> MigrationError {
    let constraint = match &error {
        WriteError::Validation(errors) => errors.first().and_then(|first| first.code.clone()),
        WriteError::Conflict { code, .. } | WriteError::Refused { code, .. } => Some(code.to_string()),
        _ => return MigrationError::Write(error),
    };
    MigrationError::Row { index, constraint }
}

fn row_id(row: &Record) -> Option<Uuid> {
    row.get("id")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
}

fn identity_digest(plan: &ImportPlan, identity: &IdentityPlan) -> Result<[u8; 32], MigrationError> {
    if (identity.run, identity.tenant, identity.manifest_digest) != (plan.run, plan.tenant, plan.source_manifest_digest)
        || identity.password_policy.is_some()
        || !identity.profiles.is_empty()
        || !identity.grants.is_empty()
    {
        return Err(MigrationError::Commitment);
    }
    identity.commitment(BTreeSet::from([plan.tenant]))
}

async fn login_taken(tx: &mut TenantTx<'_>, logins: &[String], own: &[Uuid]) -> Result<bool, MigrationError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM platform_user WHERE tenant_id = $1 AND NOT (id = ANY($3)) \
         AND (lower(email) = ANY($2) OR lower(username) = ANY($2)))",
    )
    .bind(tx.tenant().as_uuid())
    .bind(logins)
    .bind(own)
    .fetch_one(tx.conn())
    .await?)
}

async fn check_configuration(tx: &mut TenantTx<'_>, plan: &ImportPlan) -> Result<(), MigrationError> {
    if configuration_digest(tx, &plan.collections).await? != plan.configuration_digest {
        return Err(refused("TARGET_CHANGED"));
    }
    Ok(())
}

/// The tenant's run, locked, when it is `plan`'s. Another run's, or this run with another plan,
/// is refused (R1).
async fn read_run(tx: &mut TenantTx<'_>, plan: &ImportPlan) -> Result<Option<Progress>, MigrationError> {
    let row: Option<RunRow> = sqlx::query_as(
        "SELECT id, source_commit, source_manifest_digest, target_schema_digest, plan_digest, configuration_digest, \
         stage, import_phase, import_cursor FROM legacy_migration_run \
         WHERE tenant_id = $1 AND target_kind = 'configured' FOR UPDATE",
    )
    .bind(plan.tenant)
    .fetch_optional(tx.conn())
    .await?;
    let Some((run, commit, manifest, schema, digest, configuration, stage, phase, cursor)) = row else {
        return Ok(None);
    };
    if stage == "ABANDONED" {
        return Err(refused("RUN_ABANDONED"));
    }
    if configuration != plan.configuration_digest || schema != plan.target_schema_digest {
        return Err(refused("TARGET_CHANGED"));
    }
    if (run, commit.as_str(), manifest.as_slice(), digest.as_slice())
        != (
            plan.run,
            plan.source_commit.as_str(),
            plan.source_manifest_digest.as_slice(),
            plan.plan_digest.as_slice(),
        )
    {
        return Err(refused("PLAN_CHANGED"));
    }
    Ok(Some(Progress {
        phase: Phase::parse(&phase).ok_or(MigrationError::Stage)?,
        cursor,
        verified: stage == "VERIFIED",
    }))
}

async fn checkpoint(tx: &mut TenantTx<'_>, plan: &ImportPlan, phase: Phase, cursor: i64) -> Result<(), MigrationError> {
    let changed = sqlx::query(
        "UPDATE legacy_migration_run SET import_phase = $3, import_cursor = $4, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND stage = 'CLAIMED'",
    )
    .bind(plan.tenant)
    .bind(plan.run)
    .bind(phase.name())
    .bind(cursor)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if changed != 1 {
        return Err(MigrationError::Stage);
    }
    Ok(())
}
