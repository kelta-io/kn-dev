//! Test-only P7.01 identity stage. The source artifact contains only the synthetic tenant.
//! The normal provisioner and metadata pipeline create users, profiles, grants and assignments.
//! Historical authentication rows are inserted in a PROVISIONING tenant under its root-bound
//! transaction. No runtime route or production CLI can reach this stage.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use kn_config::Secret;
use serde::Serialize;
use zeroize::Zeroizing;

use super::{
    MappedId, MigrationError, SyntheticImporter, SyntheticPlan, assert_tenant_provisioning, read_tenant_stage, record,
};
use core_metadata::store::Tx;
use core_metadata::{ImportedAudit, PlatformWriter, Request};
use kn_db::{NodeBinding, PlatformTx, TenantTx};
use kn_outbox::PendingReceipt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const REVISION: &str = "synthetic-identity-v2";

/// Custom profile, never an implicit adoption of a privileged package seed.
#[derive(Serialize)]
pub struct ProfilePlan {
    /// Stable artifact row identity.
    pub identity: MappedId,
    /// Source name.
    pub name: String,
    /// Preserved profile description.
    pub description: Option<String>,
}

/// One explicit source system grant or a documented source-only discarded row.
#[derive(Serialize)]
pub struct GrantPlan {
    /// Stable artifact row identity.
    pub identity: MappedId,
    /// Resolved mapped profile ID.
    pub profile: Uuid,
    /// Source name.
    pub name: String,
    /// Whether the supported source grant is held.
    pub held: bool,
}

/// Original user identity and historical fields. Source profile identity resolves before assignment.
#[derive(Serialize)]
pub struct UserPlan {
    /// Stable artifact row identity.
    pub identity: MappedId,
    /// Normalized stored email.
    pub email: String,
    /// Normalized optional username.
    pub username: Option<String>,
    /// Supported source account type.
    pub user_type: String,
    /// Preserved source account status.
    pub status: String,
    /// Resolved mapped profile ID.
    pub profile: Option<Uuid>,
    /// Resolved manager ID, when present.
    pub manager: Option<Uuid>,
    /// Source given name.
    pub first_name: Option<String>,
    /// Source family name.
    pub last_name: Option<String>,
    /// Source locale setting.
    pub locale: Option<String>,
    /// Source time zone.
    pub timezone: Option<String>,
    /// Source successful login count.
    pub login_count: Option<i64>,
    /// Source last login timestamp.
    pub last_login_at: Option<String>,
    /// Original creation instant.
    pub created_at: String,
    /// Original update instant.
    pub updated_at: String,
    /// Resolved creation actor.
    pub created_by: Option<Uuid>,
    /// Resolved update actor.
    pub updated_by: Option<Uuid>,
}

/// Stored password verifier, never serialized or logged.
pub struct PasswordPlan {
    /// Stable artifact row identity.
    pub identity: MappedId,
    /// Resolved owner user ID.
    pub user: Uuid,
    /// Protected exact password verifier.
    pub hash: Secret<Zeroizing<String>>,
    /// Original password change clock.
    pub password_set_at: String,
    /// Whether the next successful login requires a password change.
    pub force_change: bool,
    /// Original failed attempt count.
    pub failed_attempts: i64,
    /// Original account lock deadline.
    pub locked_until: Option<String>,
    /// Original creation instant.
    pub created_at: String,
    /// Original update instant.
    pub updated_at: String,
}

/// A historical verifier and the original replacement time.
pub struct HistoryPlan {
    /// Stable artifact row identity.
    pub identity: MappedId,
    /// Resolved owner user ID.
    pub user: Uuid,
    /// Protected exact password verifier.
    pub hash: Secret<Zeroizing<String>>,
    /// Original history replacement clock.
    pub replaced_at: String,
}

/// The existing bearer digest (32 bytes), never hashed again for storage.
pub struct PatPlan {
    /// Stable artifact row identity.
    pub identity: MappedId,
    /// Resolved owner user ID.
    pub user: Uuid,
    /// Source name.
    pub name: String,
    /// Original display prefix.
    pub prefix: String,
    /// Protected decoded source PAT digest.
    pub digest: Secret<Zeroizing<[u8; 32]>>,
    /// Original creation instant.
    pub created_at: String,
    /// Original expiry instant.
    pub expires_at: String,
    /// Original last usage instant.
    pub last_used_at: Option<String>,
    /// Preserved revocation instant, if revoked.
    pub revoked_at: Option<String>,
}

/// Private synthetic identity stage input, bound to the same source run and independently
/// approved identity schema. It intentionally has no Debug or Serialize implementation.
pub struct Plan {
    /// Base source artifact run ID.
    pub run: Uuid,
    /// Base mapped target tenant ID.
    pub tenant: Uuid,
    /// Authenticated artifact commitment.
    pub manifest_digest: [u8; 32],
    /// Independently approved identity migration history digest.
    pub identity_schema_digest: [u8; 32],
    /// Supported custom profile rows.
    pub profiles: Vec<ProfilePlan>,
    /// Explicit supported or discarded source system grants.
    pub grants: Vec<GrantPlan>,
    /// Mapped source users.
    pub users: Vec<UserPlan>,
    /// Password credential projection.
    pub passwords: Vec<PasswordPlan>,
    /// Password history projection.
    pub histories: Vec<HistoryPlan>,
    /// Supported personal access tokens.
    pub pats: Vec<PatPlan>,
    /// Explicitly skipped expired or revoked malformed source token identities.
    pub skipped_pats: Vec<MappedId>,
    /// Authenticated password-policy projection; `None` for a configured target, whose own policy
    /// stays (kn-dev spec p7/03).
    pub password_policy: Option<super::password_policy::Plan>,
    /// The target's own profiles that source profiles bind to (kn-dev spec p7/03 R15): existing
    /// rows, never written. Empty for a new tenant.
    pub bound_profiles: BTreeSet<Uuid>,
}

/// The private stage progress, independent from the record mapper's journal status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Identity data and stage receipt committed.
    Mapped,
    /// Independent fresh readback matched the commitment.
    Verified,
}

fn invalid() -> MigrationError {
    MigrationError::Commitment
}
fn readback_error() -> MigrationError {
    MigrationError::Readback
}
fn stage_error() -> MigrationError {
    MigrationError::Stage
}

fn micros(value: &str) -> Result<i64, MigrationError> {
    value
        .parse::<Timestamp>()
        .map(|time| time.as_microsecond())
        .map_err(|_| invalid())
}
fn optional_micros(value: &Option<String>) -> Result<Option<i64>, MigrationError> {
    value.as_deref().map(micros).transpose()
}

impl Plan {
    fn logical_receipts(&self) -> Vec<Value> {
        let mut rows = Vec::new();
        let mut add = |kind: &str, identity: &MappedId, disposition: &str| {
            rows.push(json!({"resource":kind,"identity":identity,"disposition":disposition}));
        };
        for row in &self.profiles {
            add("profile", &row.identity, "mapped");
        }
        for row in &self.grants {
            add(
                "system-grant",
                &row.identity,
                if row.held { "mapped" } else { "skipped" },
            );
        }
        for row in &self.users {
            add("user", &row.identity, "mapped");
        }
        for row in &self.passwords {
            add("password", &row.identity, "mapped");
        }
        for row in &self.histories {
            add("password-history", &row.identity, "mapped");
        }
        for row in &self.pats {
            add("pat", &row.identity, "mapped");
        }
        for row in &self.skipped_pats {
            add("pat", row, "skipped");
        }
        if let Some(policy) = &self.password_policy {
            rows.extend(policy.receipts());
        }
        rows
    }

    /// Whether the plan owns every identity row of its tenant: a new tenant's does, a configured
    /// target has users of its own.
    fn whole_tenant(&self) -> bool {
        self.password_policy.is_some()
    }

    fn validate(&self, base: &SyntheticPlan) -> Result<[u8; 32], MigrationError> {
        if self.run != base.run
            || self.tenant != base.tenant.target
            || self.manifest_digest != base.source_manifest_digest
            || !self.bound_profiles.is_empty()
            || self.logical_receipts().len() > 10_000
        {
            return Err(invalid());
        }
        self.password_policy
            .as_ref()
            .ok_or_else(invalid)?
            .validate(self.run, self.tenant)?;
        self.commitment(base.identities().into_iter().map(|(_, id)| id.target).collect())
    }

    /// Checks every row and answers the plan's digest. `ids` are target ids already taken.
    pub(super) fn commitment(&self, mut ids: BTreeSet<Uuid>) -> Result<[u8; 32], MigrationError> {
        if self.identity_schema_digest == [0; 32] {
            return Err(invalid());
        }
        let receipts = self.logical_receipts();
        let mut digests = BTreeSet::new();
        for receipt in &receipts {
            let id: Uuid = serde_json::from_value(receipt["identity"]["target"].clone()).map_err(|_| invalid())?;
            let source: [u8; 32] =
                serde_json::from_value(receipt["identity"]["source_digest"].clone()).map_err(|_| invalid())?;
            if id.get_version_num() != 7 || source == [0; 32] || !ids.insert(id) || !digests.insert(source) {
                return Err(invalid());
            }
        }
        let profiles = self
            .profiles
            .iter()
            .map(|p| p.identity.target)
            .chain(self.bound_profiles.iter().copied())
            .collect::<BTreeSet<_>>();
        let users = self.users.iter().map(|u| u.identity.target).collect::<BTreeSet<_>>();
        let mut grant_names = BTreeSet::new();
        for grant in &self.grants {
            if !profiles.contains(&grant.profile)
                || (grant.held && grant.name != "API_ACCESS")
                || !grant_names.insert((grant.profile, &grant.name))
            {
                return Err(invalid());
            }
        }
        for user in &self.users {
            if user.profile.is_some_and(|id| !profiles.contains(&id))
                || [user.manager, user.created_by, user.updated_by]
                    .into_iter()
                    .flatten()
                    .any(|id| !users.contains(&id))
                || user.email != user.email.trim().to_lowercase()
                || !matches!(user.user_type.as_str(), "INTERNAL" | "PORTAL")
                || user.login_count.is_some_and(|n| n < 0 || n > i64::from(i32::MAX))
                || !matches!(
                    user.status.as_str(),
                    "ACTIVE" | "INACTIVE" | "LOCKED" | "PENDING_ACTIVATION"
                )
            {
                return Err(invalid());
            }
            micros(&user.created_at)?;
            micros(&user.updated_at)?;
            optional_micros(&user.last_login_at)?;
        }
        let mut password_owners = BTreeSet::new();
        for p in &self.passwords {
            if !users.contains(&p.user)
                || !password_owners.insert(p.user)
                || p.failed_attempts < 0
                || p.failed_attempts > i64::from(i32::MAX)
                || !supported_bcrypt(p.hash.expose())
            {
                return Err(invalid());
            }
            micros(&p.created_at)?;
            micros(&p.updated_at)?;
            micros(&p.password_set_at)?;
            optional_micros(&p.locked_until)?;
        }
        for h in &self.histories {
            if !users.contains(&h.user) || !supported_bcrypt(h.hash.expose()) {
                return Err(invalid());
            }
            micros(&h.replaced_at)?;
        }
        let mut pat_digests = BTreeSet::new();
        let mut pat_names = BTreeSet::new();
        for pat in &self.pats {
            if !users.contains(&pat.user)
                || !pat
                    .prefix
                    .strip_prefix("klt_")
                    .is_some_and(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
                || pat.name.is_empty()
                || pat.name.chars().count() > 200
                || pat.name.chars().any(char::is_control)
                || !pat_digests.insert(Sha256::digest(pat.digest.expose().as_slice()).to_vec())
                || (pat.revoked_at.is_none() && !pat_names.insert((pat.user, &pat.name)))
            {
                return Err(invalid());
            }
            micros(&pat.created_at)?;
            micros(&pat.expires_at)?;
            optional_micros(&pat.last_used_at)?;
            optional_micros(&pat.revoked_at)?;
        }
        // Hash verifier bytes only for the private stage commitment. The source manifest already
        // authenticates the full fields; raw hashes and PAT digests never enter receipt JSON.
        let credentials = self
            .passwords
            .iter()
            .map(|p| {
                json!({
                    "id":p.identity.target,"user":p.user,"hash":Sha256::digest(p.hash.expose().as_bytes()).to_vec(),
                    "set":p.password_set_at,"force":p.force_change,"failed":p.failed_attempts,"locked":p.locked_until,
                    "created":p.created_at,"updated":p.updated_at
                })
            })
            .collect::<Vec<_>>();
        let histories = self
            .histories
            .iter()
            .map(|h| {
                json!({"id":h.identity.target,"user":h.user,
            "hash":Sha256::digest(h.hash.expose().as_bytes()).to_vec(),"replaced":h.replaced_at})
            })
            .collect::<Vec<_>>();
        let pats = self
            .pats
            .iter()
            .map(|p| {
                json!({"id":p.identity.target,"user":p.user,"name":p.name,
            "prefix":p.prefix,"digest":Sha256::digest(p.digest.expose().as_slice()).to_vec(),"created":p.created_at,
            "expires":p.expires_at,"used":p.last_used_at,"revoked":p.revoked_at})
            })
            .collect::<Vec<_>>();
        let encoded = serde_json::to_vec(&json!({"revision":REVISION,"run":self.run,"tenant":self.tenant,
            "manifest":self.manifest_digest,"schema":self.identity_schema_digest,"receipts":receipts,
            "profiles":self.profiles,"boundProfiles":self.bound_profiles,"grants":self.grants,"users":self.users,
            "credentials":credentials,"histories":histories,"pats":pats,"passwordPolicy":self.password_policy}))
        .map_err(|_| invalid())?;
        Ok(Sha256::digest(encoded).into())
    }
}

fn supported_bcrypt(value: &str) -> bool {
    let hash = value.strip_prefix("{bcrypt}").unwrap_or(value);
    hash.len() == 60
        && matches!(hash.get(..4), Some("$2a$" | "$2b$" | "$2y$"))
        && hash
            .parse::<bcrypt::HashParts>()
            .is_ok_and(|parts| (4..=14).contains(&parts.get_cost()))
        && hash != "$2a$10$zAQaSHX1XSR1bwUL3pz9EOzecplsxInVizZc9HwLf7xPluSiE1EP6"
}

/// Digest of the actual installed identity module's SQLx migration history.
pub async fn installed_identity_schema_digest(tx: &mut PlatformTx<'_>) -> Result<[u8; 32], MigrationError> {
    let rows: Vec<(i64, Vec<u8>, bool)> =
        sqlx::query_as("SELECT version,checksum,success FROM _kn_migrations_identity ORDER BY version")
            .fetch_all(tx.conn())
            .await
            .map_err(|_| invalid())?;
    if rows.is_empty() || rows.iter().any(|(_, _, ok)| !*ok) {
        return Err(invalid());
    }
    let mut digest = Sha256::new();
    for (version, checksum, _) in rows {
        digest.update(version.to_be_bytes());
        digest.update((checksum.len() as u64).to_be_bytes());
        digest.update(checksum);
    }
    Ok(digest.finalize().into())
}

impl SyntheticImporter {
    /// Map identity into a PROVISIONING test tenant. Both the base journal and this separate
    /// stage's receipts are scoped and locked; a retry only verifies committed target rows.
    pub async fn map_identity(&self, base: &SyntheticPlan, plan: &Plan) -> Result<Stage, MigrationError> {
        self.identity_stage(base, plan, false).await
    }

    /// Independently reconcile the committed identity projection in a fresh scoped transaction.
    pub async fn verify_identity(&self, base: &SyntheticPlan, plan: &Plan) -> Result<Stage, MigrationError> {
        self.identity_stage(base, plan, true).await
    }

    async fn identity_stage(&self, base: &SyntheticPlan, plan: &Plan, verify: bool) -> Result<Stage, MigrationError> {
        let digest = plan.validate(base)?;
        let base_digest = base.validate()?;
        self.check_schema(base).await?;
        let mut platform = self
            .db
            .begin_platform("legacy-migration-identity-schema")
            .await
            .map_err(|_| invalid())?;
        if installed_identity_schema_digest(&mut platform).await? != plan.identity_schema_digest {
            return Err(invalid());
        }
        let settings = self.provisioner.migration_settings();
        let policy = plan.password_policy.as_ref().ok_or_else(invalid)?;
        policy.check_definitions(&mut platform, settings).await?;
        platform.rollback().await.map_err(|_| invalid())?;
        let scope = self.scope(base).await?;
        let mut tx = self
            .db
            .begin_tenant(&scope, NodeBinding::root("core-tenancy:legacy-migration-identity"))
            .await
            .map_err(|_| stage_error())?;
        assert_tenant_provisioning(&mut tx, &base.slug).await?;
        read_tenant_stage(&mut tx, base, base_digest).await?;
        let existing: (Option<String>,Option<Vec<u8>>,Option<Value>) = sqlx::query_as(
            "SELECT identity_stage,identity_plan_digest,identity_receipts FROM legacy_migration_run WHERE tenant_id=$1 AND id=$2"
        ).bind(plan.tenant).bind(plan.run).fetch_one(tx.conn()).await.map_err(|_|stage_error())?;
        match existing {
            (Some(stage), Some(stored), Some(receipts)) if stored == digest => {
                let actual = identity_readback(&mut tx, plan, settings).await?;
                if receipts != actual {
                    return Err(readback_error());
                }
                if verify && stage == "MAPPED" {
                    let changed = sqlx::query("UPDATE legacy_migration_run SET identity_stage='VERIFIED',updated_at=now() WHERE tenant_id=$1 AND id=$2 AND identity_stage='MAPPED'")
                        .bind(plan.tenant).bind(plan.run).execute(tx.conn()).await.map_err(|_|stage_error())?.rows_affected();
                    if changed != 1 {
                        return Err(stage_error());
                    }
                    tx.commit().await.map_err(|_| stage_error())?;
                    return Ok(Stage::Verified);
                }
                tx.rollback().await.map_err(|_| stage_error())?;
                return if stage == "VERIFIED" {
                    Ok(Stage::Verified)
                } else if stage == "MAPPED" {
                    Ok(Stage::Mapped)
                } else {
                    Err(stage_error())
                };
            }
            (None, None, None) if !verify => {}
            (None, None, None) => return Err(stage_error()),
            _ => return Err(invalid()),
        }
        let pending = self.write_identities(&mut tx, plan, false).await?;
        let receipts = identity_readback(&mut tx, plan, settings).await?;
        let changed = sqlx::query("UPDATE legacy_migration_run SET identity_plan_digest=$3,identity_stage='MAPPED',identity_receipts=$4,updated_at=now() WHERE tenant_id=$1 AND id=$2 AND identity_stage IS NULL")
            .bind(plan.tenant).bind(plan.run).bind(digest.as_slice()).bind(receipts).execute(tx.conn()).await.map_err(|_|stage_error())?.rows_affected();
        if changed != 1 {
            return Err(stage_error());
        }
        self.emitter
            .outbox()
            .commit(tx, pending)
            .await
            .map_err(|_| MigrationError::Commit)?;
        Ok(Stage::Mapped)
    }

    /// Writes every identity row of `plan` in `tx`. With `quiet` (a configured target) no record
    /// event is published (kn-dev spec p7/03 R12).
    pub(super) async fn write_identities(
        &self,
        tx: &mut TenantTx<'_>,
        plan: &Plan,
        quiet: bool,
    ) -> Result<Vec<PendingReceipt>, MigrationError> {
        // The clocks and authors are restored below, once every user exists.
        let clocks = ImportedAudit {
            created_by: None,
            updated_by: None,
            created_at: Timestamp::UNIX_EPOCH,
            updated_at: Timestamp::UNIX_EPOCH,
        };
        let request = if quiet {
            Request::import(&clocks)
        } else {
            Request::platform(PlatformWriter::CONVERTER, None, None)
        };
        let registry = self.pipeline.registry();
        let profile_kind = registry.get("profiles").ok_or_else(stage_error)?;
        let grant_kind = registry.get("profile-system-permissions").ok_or_else(stage_error)?;
        let user_kind = registry.get("users").ok_or_else(stage_error)?;
        let mut pending = Vec::new();
        if let Some(policy) = &plan.password_policy {
            policy
                .map(tx, plan.tenant, &self.pipeline, &request, &mut pending)
                .await?;
        }
        for row in &plan.profiles {
            let saved = self
                .pipeline
                .create_identified(
                    &mut Tx::Tenant(tx),
                    &request,
                    profile_kind,
                    record(json!({"name":row.name,"description":row.description})),
                    Default::default(),
                    row.identity.target,
                )
                .await
                .map_err(|_| stage_error())?;
            pending.extend(saved.pending);
        }
        for row in plan.grants.iter().filter(|grant| grant.held) {
            let saved = self
                .pipeline
                .create_identified(
                    &mut Tx::Tenant(tx),
                    &request,
                    grant_kind,
                    record(json!({"profileId":row.profile,"permissionName":row.name})),
                    Default::default(),
                    row.identity.target,
                )
                .await
                .map_err(|_| stage_error())?;
            pending.extend(saved.pending);
        }
        for row in &plan.users {
            let saved = self.pipeline.create_identified(&mut Tx::Tenant(tx),&request,user_kind,
                record(json!({"email":row.email,"username":row.username,"userType":row.user_type,"status":row.status,
                    "profileId":row.profile,"firstName":row.first_name,"lastName":row.last_name,"locale":row.locale,"timezone":row.timezone})),
                Default::default(),row.identity.target).await.map_err(|_|stage_error())?;
            pending.extend(saved.pending);
        }
        for row in &plan.users {
            if let Some(manager) = row.manager {
                let saved = self
                    .pipeline
                    .update(
                        &mut Tx::Tenant(tx),
                        &request,
                        user_kind,
                        row.identity.target,
                        record(json!({"managerId":manager})),
                    )
                    .await
                    .map_err(|_| stage_error())?;
                pending.extend(saved.pending);
            }
            // The normal user pipeline created and validated the row and root profile assignment.
            // Only source-projected system-maintained history/audit fields are restored here.
            let changed = sqlx::query("UPDATE platform_user SET login_count=$3,last_login_at=$4::timestamptz,created_at=$5::timestamptz,updated_at=$6::timestamptz,created_by=$7,updated_by=$8 WHERE tenant_id=$1 AND id=$2")
                .bind(plan.tenant).bind(row.identity.target).bind(row.login_count.map(|n|n as i32))
                .bind(&row.last_login_at).bind(&row.created_at).bind(&row.updated_at).bind(row.created_by).bind(row.updated_by)
                .execute(tx.conn()).await.map_err(|_|stage_error())?.rows_affected();
            if changed != 1 {
                return Err(stage_error());
            }
        }
        for p in &plan.passwords {
            sqlx::query("INSERT INTO identity.password_credential (id,tenant_id,user_id,password_hash,failed_attempts,locked_until,password_set_at,force_change,created_at,updated_at) VALUES ($1,$2,$3,$4,$5,$6::timestamptz,$7::timestamptz,$8,$9::timestamptz,$10::timestamptz)")
                .bind(p.identity.target).bind(plan.tenant).bind(p.user).bind(p.hash.expose().as_str()).bind(p.failed_attempts as i32)
                .bind(&p.locked_until).bind(&p.password_set_at).bind(p.force_change).bind(&p.created_at).bind(&p.updated_at)
                .execute(tx.conn()).await.map_err(|_|stage_error())?;
        }
        for h in &plan.histories {
            sqlx::query("INSERT INTO identity.password_history (id,tenant_id,user_id,password_hash,replaced_at,created_at) VALUES ($1,$2,$3,$4,$5::timestamptz,$5::timestamptz)")
                .bind(h.identity.target).bind(plan.tenant).bind(h.user).bind(h.hash.expose().as_str()).bind(&h.replaced_at)
                .execute(tx.conn()).await.map_err(|_|stage_error())?;
        }
        let assignments = root_assignments(tx, plan).await?;
        for p in &plan.pats {
            // An old PAT must bind its owner's root assignment. Even a revoked token retains
            // that identity; a user without a supported root assignment blocks the stage.
            let assignment = assignments.get(&p.user).ok_or_else(stage_error)?;
            sqlx::query("INSERT INTO personal_access_token (id,tenant_id,user_id,name,token_prefix,token_hash,expires_at,last_used_at,created_at,revoked_at,org_assignment_id,org_node_id) VALUES ($1,$2,$3,$4,$5,$6,$7::timestamptz,$8::timestamptz,$9::timestamptz,$10::timestamptz,$11,$2)")
                .bind(p.identity.target).bind(plan.tenant).bind(p.user).bind(&p.name).bind(&p.prefix).bind(p.digest.expose().as_slice())
                .bind(&p.expires_at).bind(&p.last_used_at).bind(&p.created_at).bind(&p.revoked_at).bind(assignment)
                .execute(tx.conn()).await.map_err(|error| match error.as_database_error().and_then(|e| e.constraint()) {
                    // A token's hash is unique across tenants: a tenant that took this source before holds it.
                    Some("personal_access_token_token_hash_key") => MigrationError::Refused("ACCESS_TOKEN_EXISTS"),
                    _ => stage_error(),
                })?;
        }
        Ok(pending)
    }
}

async fn root_assignments(tx: &mut TenantTx<'_>, plan: &Plan) -> Result<BTreeMap<Uuid, Uuid>, MigrationError> {
    let rows: Vec<(Uuid, Uuid, Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT user_id,id,org_node_id,profile_id,status FROM org_assignment WHERE tenant_id=$1 ORDER BY user_id",
    )
    .bind(plan.tenant)
    .fetch_all(tx.conn())
    .await
    .map_err(|_| readback_error())?;
    let expected = plan
        .users
        .iter()
        .filter_map(|u| u.profile.map(|p| (u.identity.target, p)))
        .collect::<BTreeMap<_, _>>();
    let users = plan.users.iter().map(|u| u.identity.target).collect::<BTreeSet<_>>();
    let mut assignments = BTreeMap::new();
    for (user, id, node, profile, status) in rows {
        if !users.contains(&user) {
            continue;
        }
        if node != plan.tenant
            || expected.get(&user) != Some(&profile)
            || status != "ACTIVE"
            || assignments.insert(user, id).is_some()
        {
            return Err(readback_error());
        }
    }
    if assignments.len() != expected.len() {
        return Err(readback_error());
    }
    Ok(assignments)
}

pub(super) async fn identity_readback(
    tx: &mut TenantTx<'_>,
    plan: &Plan,
    settings: &kn_settings::Settings,
) -> Result<Value, MigrationError> {
    let profile_ids: Vec<Uuid> = plan.profiles.iter().map(|p| p.identity.target).collect();
    type ProfileRow = (Uuid, String, Option<String>, Option<bool>, bool, bool);
    let profiles: Vec<ProfileRow> = sqlx::query_as(
        "SELECT id,name,description,is_system,service_principal,delegation FROM profile WHERE tenant_id=$1 AND id=ANY($2) ORDER BY id"
    ).bind(plan.tenant).bind(&profile_ids).fetch_all(tx.conn()).await.map_err(|_|readback_error())?;
    if profiles.len() != plan.profiles.len()
        || plan.profiles.iter().any(|p| {
            !profiles
                .iter()
                .any(|(id, name, description, system, service, delegation)| {
                    *id == p.identity.target
                        && name == &p.name
                        && description == &p.description
                        && *system == Some(false)
                        && !service
                        && !delegation
                })
        })
    {
        return Err(readback_error());
    }
    let grants: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT id,profile_id,permission_name FROM profile_system_permission WHERE tenant_id=$1 AND profile_id=ANY($2)",
    )
    .bind(plan.tenant)
    .bind(&profile_ids)
    .fetch_all(tx.conn())
    .await
    .map_err(|_| readback_error())?;
    let expected_grants = plan
        .grants
        .iter()
        .filter(|g| g.held)
        .map(|g| (g.identity.target, g.profile, g.name.clone()))
        .collect::<BTreeSet<_>>();
    if grants.into_iter().collect::<BTreeSet<_>>() != expected_grants {
        return Err(readback_error());
    }
    let other_grants: i64 = sqlx::query_scalar("SELECT (SELECT count(*) FROM profile_object_permission WHERE tenant_id=$1 AND profile_id=ANY($2)) + (SELECT count(*) FROM profile_field_permission WHERE tenant_id=$1 AND profile_id=ANY($2))")
        .bind(plan.tenant).bind(&profile_ids).fetch_one(tx.conn()).await.map_err(|_|readback_error())?;
    if other_grants != 0 {
        return Err(readback_error());
    }

    // A configured target has users of its own: only the imported ones are read back.
    let whole = plan.whole_tenant();
    let user_ids: Vec<Uuid> = plan.users.iter().map(|u| u.identity.target).collect();
    let rows: Vec<(Uuid,Value)> = sqlx::query_as("SELECT id,jsonb_build_object('email',email,'username',username,'userType',user_type,'status',status,'profile',profile_id,'manager',manager_id,'firstName',first_name,'lastName',last_name,'locale',locale,'timezone',timezone,'loginCount',login_count,'lastLogin',(extract(epoch FROM last_login_at)*1000000)::bigint,'created',(extract(epoch FROM created_at)*1000000)::bigint,'updated',(extract(epoch FROM updated_at)*1000000)::bigint,'createdBy',created_by,'updatedBy',updated_by,'mfa',mfa_enabled) FROM platform_user WHERE tenant_id=$1 AND user_type<>'SERVICE' AND ($2 OR id=ANY($3))")
        .bind(plan.tenant).bind(whole).bind(&user_ids).fetch_all(tx.conn()).await.map_err(|_|readback_error())?;
    let actual = rows.into_iter().collect::<BTreeMap<_, _>>();
    if actual.len() != plan.users.len() {
        return Err(readback_error());
    }
    for row in &plan.users {
        let expected = json!({"email":row.email,"username":row.username,"userType":row.user_type,"status":row.status,"profile":row.profile,"manager":row.manager,
            "firstName":row.first_name,"lastName":row.last_name,"locale":row.locale,"timezone":row.timezone,
            "loginCount":row.login_count,"lastLogin":optional_micros(&row.last_login_at)?,
            "created":micros(&row.created_at)?,"updated":micros(&row.updated_at)?,"createdBy":row.created_by,"updatedBy":row.updated_by,"mfa":false});
        if actual.get(&row.identity.target) != Some(&expected) {
            return Err(readback_error());
        }
    }
    let assignments = root_assignments(tx, plan).await?;
    let passwords: Vec<(Uuid,Value,String)> = sqlx::query_as("SELECT id,jsonb_build_object('user',user_id,'set',(extract(epoch FROM password_set_at)*1000000)::bigint,'force',force_change,'failed',failed_attempts,'locked',(extract(epoch FROM locked_until)*1000000)::bigint,'created',(extract(epoch FROM created_at)*1000000)::bigint,'updated',(extract(epoch FROM updated_at)*1000000)::bigint),password_hash FROM identity.password_credential WHERE tenant_id=$1 AND ($2 OR user_id=ANY($3))")
        .bind(plan.tenant).bind(whole).bind(&user_ids).fetch_all(tx.conn()).await.map_err(|_|readback_error())?;
    let passwords = passwords
        .into_iter()
        .map(|(id, fields, hash)| (id, (fields, Zeroizing::new(hash))))
        .collect::<BTreeMap<_, _>>();
    if passwords.len() != plan.passwords.len() {
        return Err(readback_error());
    }
    for row in &plan.passwords {
        let data = json!({"user":row.user,"set":micros(&row.password_set_at)?,"force":row.force_change,"failed":row.failed_attempts,"locked":optional_micros(&row.locked_until)?,"created":micros(&row.created_at)?,"updated":micros(&row.updated_at)?});
        if !passwords
            .get(&row.identity.target)
            .is_some_and(|(actual, hash)| actual == &data && hash.as_str() == row.hash.expose().as_str())
        {
            return Err(readback_error());
        }
    }
    let histories: Vec<(Uuid,Value,String)> = sqlx::query_as("SELECT id,jsonb_build_object('user',user_id,'replaced',(extract(epoch FROM replaced_at)*1000000)::bigint,'created',(extract(epoch FROM created_at)*1000000)::bigint),password_hash FROM identity.password_history WHERE tenant_id=$1 AND ($2 OR user_id=ANY($3))")
        .bind(plan.tenant).bind(whole).bind(&user_ids).fetch_all(tx.conn()).await.map_err(|_|readback_error())?;
    let histories = histories
        .into_iter()
        .map(|(id, fields, hash)| (id, (fields, Zeroizing::new(hash))))
        .collect::<BTreeMap<_, _>>();
    if histories.len() != plan.histories.len() {
        return Err(readback_error());
    }
    for row in &plan.histories {
        let replaced = micros(&row.replaced_at)?;
        let data = json!({"user":row.user,"replaced":replaced,"created":replaced});
        if !histories
            .get(&row.identity.target)
            .is_some_and(|(actual, hash)| actual == &data && hash.as_str() == row.hash.expose().as_str())
        {
            return Err(readback_error());
        }
    }
    let pats: Vec<(Uuid,Value,Vec<u8>)> = sqlx::query_as("SELECT id,jsonb_build_object('user',user_id,'name',name,'prefix',token_prefix,'created',(extract(epoch FROM created_at)*1000000)::bigint,'expires',(extract(epoch FROM expires_at)*1000000)::bigint,'used',(extract(epoch FROM last_used_at)*1000000)::bigint,'revoked',(extract(epoch FROM revoked_at)*1000000)::bigint,'createdBy',created_by,'revokedBy',revoked_by,'assignment',org_assignment_id,'node',org_node_id),token_hash FROM personal_access_token WHERE tenant_id=$1 AND ($2 OR user_id=ANY($3))")
        .bind(plan.tenant).bind(whole).bind(&user_ids).fetch_all(tx.conn()).await.map_err(|_|readback_error())?;
    let pats = pats
        .into_iter()
        .map(|(id, fields, hash)| (id, (fields, Zeroizing::new(hash))))
        .collect::<BTreeMap<_, _>>();
    if pats.len() != plan.pats.len() {
        return Err(readback_error());
    }
    for row in &plan.pats {
        let assignment = assignments.get(&row.user).ok_or_else(readback_error)?;
        let data = json!({"user":row.user,"name":row.name,"prefix":row.prefix,"created":micros(&row.created_at)?,"expires":micros(&row.expires_at)?,
            "used":optional_micros(&row.last_used_at)?,"revoked":optional_micros(&row.revoked_at)?,"createdBy":null,"revokedBy":null,"assignment":assignment,"node":plan.tenant});
        if !pats
            .get(&row.identity.target)
            .is_some_and(|(actual, hash)| actual == &data && hash.as_slice() == row.digest.expose().as_slice())
        {
            return Err(readback_error());
        }
    }
    let mut receipts = plan.logical_receipts();
    receipts.extend(
        assignments
            .into_iter()
            .map(|(user, id)| json!({"resource":"root-assignment","user":user,"target":id})),
    );
    if let Some(policy) = &plan.password_policy {
        receipts.push(policy.readback(tx, plan.tenant, settings).await?);
    }
    Ok(Value::Array(receipts))
}
