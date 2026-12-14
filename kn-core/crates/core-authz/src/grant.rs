//! The platform-admin grant (spec p1/06 C10, C23, C26; findings 7, 8, 9). The grant is platform
//! data in `platform_admin`; no tenant confers it. An effective grant is one that is not revoked,
//! whose user is `ACTIVE` in a routable tenant. `LAST_PLATFORM_ADMIN` refuses any write that
//! would leave none: a revoke, a tenant leaving `ACTIVE`, a holder leaving `ACTIVE`. Each such
//! writer first takes [`lock`] in its own transaction, so two of them cannot both pass.

use std::collections::{BTreeMap, BTreeSet};

use axum::http::StatusCode;
use core_events::{ConfigChange, ConfigChanged, emit_platform_config_changed};
use core_metadata::{Actor, audit};
use core_outbox::Emitter;
use core_settings::TenantScopes;
use core_tenancy::{PLATFORM_ADMINS, TenantRegistry, reads};
use kn_audit::details::{PlatformAdminGranted, PlatformAdminRevoked};
use kn_audit::{AuditEventBuilder, Client, Target as AuditTarget};
use kn_db::{Db, DbError, ExportGuardMode, ExportWriteTarget, PlatformTx, SchemaName, TenantId, TenantScope};
use kn_nats::EventContext;
use kn_outbox::{EventScope, PendingReceipt};
use serde_json::{Value, json};
use sqlx::{Executor, Postgres};
use uuid::Uuid;

use crate::error::ApiError;

/// The error code of a write that would leave no effective grant.
pub const LAST_PLATFORM_ADMIN: &str = "LAST_PLATFORM_ADMIN";
/// Its detail.
pub const LAST_PLATFORM_ADMIN_DETAIL: &str = "This would leave no platform admin";
/// The error code of a second grant in effect for one user.
pub const DUPLICATE: &str = "DUPLICATE";

/// The label of the grant writes and counts.
pub const GRANT_WRITE_TX: &str = "platform-admin-write";

/// The transaction-scoped advisory lock every `LAST_PLATFORM_ADMIN` writer takes first (the key
/// spells `kn_admin`).
pub const LOCK_KEY: i64 = 0x6b6e_5f61_646d_696e;

/// The grants not revoked whose tenant is `ACTIVE` (a read of the tenant list, X9).
/// The code of a grant to a sandbox's user (kn-dev spec p6/03 C19).
pub const SANDBOX_USER: &str = "SANDBOX_USER";

const GRANTS_OF_ACTIVE_TENANTS: &str = "SELECT pa.id, pa.grantee_tenant_id, pa.grantee_user_id \
     FROM platform_admin pa JOIN tenant t ON t.id = pa.grantee_tenant_id \
     WHERE pa.revoked_at IS NULL AND t.status = 'ACTIVE'";

/// The `ACTIVE` users among `$2` in tenant `$1`.
const ACTIVE_USERS: &str = "SELECT u.id FROM platform_user u WHERE u.tenant_id = $1 AND u.id = ANY($2) AND u.status = 'ACTIVE' AND u.user_type='INTERNAL' AND EXISTS(SELECT 1 FROM profile p JOIN profile_system_permission s ON s.tenant_id=p.tenant_id AND s.profile_id=p.id WHERE p.tenant_id=u.tenant_id AND p.id=u.profile_id AND s.permission_name='API_ACCESS' AND EXISTS(SELECT 1 FROM permission api WHERE api.tenant_id=s.tenant_id AND api.name=s.permission_name AND NOT api.platform_only) AND NOT EXISTS(SELECT 1 FROM profile_system_permission retained LEFT JOIN permission known ON known.tenant_id=retained.tenant_id AND known.name=retained.permission_name WHERE retained.tenant_id=s.tenant_id AND (known.name IS NULL OR known.platform_only OR retained.permission_name='MANAGE_TENANTS')))";

/// Every grant not revoked.
const LIST: &str = "SELECT id, grantee_tenant_id, grantee_user_id, \
     (extract(epoch FROM created_at) * 1000000)::bigint FROM platform_admin WHERE revoked_at IS NULL \
     ORDER BY created_at, id";

/// The emails of `$2` in tenant `$1`.
const EMAILS: &str = "SELECT id, email FROM platform_user WHERE tenant_id = $1 AND id = ANY($2)";

/// The grantee, share-locked until the grant commits (C23 ordering with the holder stage).
const GRANTEE: &str = "SELECT status, user_type, email FROM platform_user WHERE tenant_id = $1 AND id = $2 FOR SHARE";

const INSERT: &str = "INSERT INTO platform_admin (id, grantee_tenant_id, grantee_user_id, created_by, updated_at) \
     VALUES ($1, $2, $3, $4, now()) RETURNING (extract(epoch FROM created_at) * 1000000)::bigint";

const FIND_IN_EFFECT: &str = "SELECT id FROM platform_admin \
     WHERE grantee_tenant_id = $1 AND grantee_user_id = $2 AND revoked_at IS NULL";

const REVOKE_TARGET: &str = "SELECT g.grantee_tenant_id, g.grantee_user_id, u.email FROM platform_admin g \
     LEFT JOIN platform_user u ON u.tenant_id = g.grantee_tenant_id AND u.id = g.grantee_user_id \
     WHERE g.id = $1 AND g.revoked_at IS NULL FOR UPDATE OF g";

const REVOKE: &str = "UPDATE platform_admin SET revoked_at = now(), revoked_by = $2, updated_at = now() WHERE id = $1";

/// Takes the `LAST_PLATFORM_ADMIN` lock in the writing transaction (`conn` is its executor).
pub async fn lock<'c>(conn: impl Executor<'c, Database = Postgres>) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(LOCK_KEY)
        .execute(conn)
        .await
        .map(drop)
}

/// Declares the grant's one target before its metadata lock (spec p2/20 annex).
async fn declare_target(tx: &mut PlatformTx<'_>, scope: TenantScope) -> Result<(), DbError> {
    let target = ExportWriteTarget::existing(scope, ExportGuardMode::RowExclusive);
    tx.export_write_guards(None, &[target]).await
}

/// One grant in effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    /// The row.
    pub id: Uuid,
    /// The grantee's tenant.
    pub tenant: TenantId,
    /// The grantee.
    pub user: Uuid,
}

/// The grant's reads and writes.
#[derive(Clone)]
pub struct Grants {
    db: Db,
    tenants: TenantRegistry,
    emitter: Emitter,
}

impl std::fmt::Debug for Grants {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Grants").finish_non_exhaustive()
    }
}

fn tenant_id(id: Uuid) -> Result<TenantId, ApiError> {
    TenantId::from_uuid(id).map_err(|e| ApiError::internal(&e))
}

fn ts(micros: i64) -> String {
    jiff::Timestamp::from_microsecond(micros)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
        .to_string()
}

/// The `platform-admins` resource document.
fn grant_doc(id: Uuid, tenant: Uuid, user: Uuid, created: i64, extra: &[(&str, Value)]) -> Value {
    let mut attributes = json!({
        "granteeTenantId": tenant,
        "granteeUserId": user,
        "createdAt": ts(created),
    });
    if let Some(map) = attributes.as_object_mut() {
        for (k, v) in extra {
            map.insert((*k).to_owned(), v.clone());
        }
    }
    json!({ "type": PLATFORM_ADMINS, "id": id, "attributes": attributes })
}

impl Grants {
    /// Grants in `db`, grantee scopes from `tenants`, events through `emitter`.
    pub fn new(db: Db, tenants: TenantRegistry, emitter: Emitter) -> Self {
        Self { db, tenants, emitter }
    }

    /// Whether `user` of `tenant` holds a grant that is not revoked (a `PlatformTx` read).
    pub async fn held(&self, tenant: TenantId, user: Uuid) -> Result<bool, DbError> {
        crate::principal::grant_held(&self.db, tenant, user).await
    }

    /// The effective grants, without those `excluded` names. The caller holds [`lock`].
    pub async fn effective(&self, excluded: impl Fn(&Grant) -> bool) -> Result<usize, ApiError> {
        let mut tx = self.db.begin_platform(GRANT_WRITE_TX).await?;
        let rows: Vec<(Uuid, Uuid, Uuid)> = sqlx::query_as(GRANTS_OF_ACTIVE_TENANTS).fetch_all(tx.conn()).await?;
        tx.commit().await?;
        let mut by_tenant: BTreeMap<TenantId, Vec<Uuid>> = BTreeMap::new();
        for (id, tenant, user) in rows {
            let grant = Grant {
                id,
                tenant: tenant_id(tenant)?,
                user,
            };
            if !excluded(&grant) {
                by_tenant.entry(grant.tenant).or_default().push(grant.user);
            }
        }
        let mut count = 0;
        for (tenant, users) in by_tenant {
            let Some(scope) = self.tenants.scope(tenant).await.map_err(|e| ApiError::internal(&e))? else {
                continue;
            };
            let mut tx = self
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("core-authz:grant"))
                .await?;
            let active: Vec<Uuid> = sqlx::query_scalar(ACTIVE_USERS)
                .bind(tenant.as_uuid())
                .bind(&users)
                .fetch_all(tx.conn())
                .await?;
            tx.commit().await?;
            count += active.len();
        }
        Ok(count)
    }

    /// `409 LAST_PLATFORM_ADMIN` when no effective grant would remain without `excluded`.
    pub async fn ensure_one_remains(&self, excluded: impl Fn(&Grant) -> bool) -> Result<(), ApiError> {
        if self.effective(excluded).await? == 0 {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                LAST_PLATFORM_ADMIN,
                LAST_PLATFORM_ADMIN_DETAIL,
            ));
        }
        Ok(())
    }

    /// Whether `tenant` has a grantee with a grant not revoked.
    pub async fn tenant_holds_grants(&self, tenant: TenantId) -> Result<bool, ApiError> {
        let mut tx = self.db.begin_platform(GRANT_WRITE_TX).await?;
        let held: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM platform_admin WHERE grantee_tenant_id = $1 AND revoked_at IS NULL)",
        )
        .bind(tenant.as_uuid())
        .fetch_one(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(held)
    }

    /// `GET /api/admin/platform-admins`: every grant not revoked, with the grantee's email (read
    /// in its tenant's `TenantTx`) and the tenant's slug.
    pub async fn list(&self) -> Result<Vec<Value>, ApiError> {
        let mut tx = self.db.begin_platform(GRANT_WRITE_TX).await?;
        let rows: Vec<(Uuid, Uuid, Uuid, i64)> = sqlx::query_as(LIST).fetch_all(tx.conn()).await?;
        tx.commit().await?;
        let mut users: BTreeMap<Uuid, BTreeSet<Uuid>> = BTreeMap::new();
        for (_, tenant, user, _) in &rows {
            users.entry(*tenant).or_default().insert(*user);
        }
        let mut emails: BTreeMap<(Uuid, Uuid), String> = BTreeMap::new();
        for (tenant, ids) in users {
            let id = tenant_id(tenant)?;
            let Some(scope) = self.tenants.scope(id).await.map_err(|e| ApiError::internal(&e))? else {
                continue;
            };
            let ids: Vec<Uuid> = ids.into_iter().collect();
            let mut tx = self
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("core-authz:grant"))
                .await?;
            let found: Vec<(Uuid, String)> = sqlx::query_as(EMAILS)
                .bind(tenant)
                .bind(&ids)
                .fetch_all(tx.conn())
                .await?;
            tx.commit().await?;
            emails.extend(found.into_iter().map(|(user, email)| ((tenant, user), email)));
        }
        let mut docs = Vec::with_capacity(rows.len());
        for (id, tenant, user, created) in rows {
            let slug = self.tenants.get(tenant_id(tenant)?).map(|t| t.slug.clone());
            docs.push(grant_doc(
                id,
                tenant,
                user,
                created,
                &[("email", json!(emails.get(&(tenant, user)))), ("slug", json!(slug))],
            ));
        }
        Ok(docs)
    }

    /// `POST /api/admin/platform-admins`: grants `user` of `tenant`, which must be an `ACTIVE`
    /// `INTERNAL` user of a routable tenant (`400`); a second grant in effect is `409`
    /// `DUPLICATE`. The grantee row stays share-locked until the grant commits (C23).
    pub async fn grant(
        &self,
        actor: &Actor,
        client: Option<&Client>,
        tenant: Uuid,
        user: Uuid,
    ) -> Result<Value, ApiError> {
        let bad_tenant = || {
            ApiError::at(
                StatusCode::BAD_REQUEST,
                "VALIDATION_FAILED",
                "The grantee's tenant must be ACTIVE",
                "/data/attributes/granteeTenantId",
            )
        };
        let bad_user = || {
            ApiError::at(
                StatusCode::BAD_REQUEST,
                "VALIDATION_FAILED",
                "The grantee must be an ACTIVE INTERNAL user of its tenant",
                "/data/attributes/granteeUserId",
            )
        };
        let id = TenantId::from_uuid(tenant).map_err(|_| bad_tenant())?;
        let target = reads::tenant(&self.db, id).await?.ok_or_else(bad_tenant)?;
        if !target.is_routable() {
            return Err(bad_tenant());
        }
        // Kn-dev spec p6/03 C19: platform authority belongs in a production tenant.
        if target.parent_tenant_id().is_some() {
            return Err(ApiError::at(
                StatusCode::BAD_REQUEST,
                SANDBOX_USER,
                "A sandbox's user cannot hold a platform-admin grant",
                "/data/attributes/granteeTenantId",
            ));
        }
        let mut tx = self.db.begin_platform(GRANT_WRITE_TX).await?;
        declare_target(&mut tx, TenantScope::new(id, target.data_schema.clone())).await?;
        tx.security_metadata_exclusive(id).await?;
        lock(tx.conn()).await?;
        let live: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tenant WHERE id=$1 AND status='ACTIVE')")
            .bind(tenant)
            .fetch_one(tx.conn())
            .await?;
        if !live {
            return Err(bad_tenant());
        }
        // A `SERVICE` row has no email and is refused like any non-INTERNAL user (kn-dev spec
        // p4/02 C18).
        let row: Option<(String, String, Option<String>)> = sqlx::query_as(GRANTEE)
            .bind(tenant)
            .bind(user)
            .fetch_optional(tx.conn())
            .await?;
        let email = match row {
            Some((status, kind, Some(email))) if status == "ACTIVE" && kind == "INTERNAL" => email,
            _ => {
                tx.rollback().await?;
                return Err(bad_user());
            }
        };
        let grant_id = Uuid::now_v7();
        let by = actor_user(actor);
        let created: Result<i64, sqlx::Error> = sqlx::query_scalar(INSERT)
            .bind(grant_id)
            .bind(tenant)
            .bind(user)
            .bind(by)
            .fetch_one(tx.conn())
            .await;
        let created = match created {
            Ok(created) => created,
            Err(e) if is_unique(&e) => {
                tx.rollback().await?;
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    DUPLICATE,
                    "The user already holds the platform-admin grant",
                ));
            }
            Err(e) => return Err(e.into()),
        };
        let pending = event(&self.emitter, &mut tx, actor, grant_id, ConfigChange::Created).await?;
        let details = PlatformAdminGranted {
            grantee_tenant_id: tenant,
        };
        let audit = audit_grant(
            &self.emitter,
            &mut tx,
            audit::platform_builder("platform-admin.granted", actor, None, client).details(&details),
            user,
            Some(email),
        )
        .await?;
        self.emitter
            .outbox()
            .commit_platform(tx, vec![pending, audit])
            .await
            .map_err(|e| ApiError::internal(&e))?;
        security(actor, "platform-admin.grant", tenant, Some(user));
        Ok(grant_doc(grant_id, tenant, user, created, &[]))
    }

    /// `DELETE /api/admin/platform-admins/{id}`: sets `revoked_at` and `revoked_by` and keeps the
    /// row (C26). A grant not in effect is `404`; the last effective grant is `409`.
    pub async fn revoke(&self, actor: &Actor, client: Option<&Client>, id: Uuid) -> Result<(), ApiError> {
        // Discover immutable footprint without row locks, then release before final guarded tx.
        let mut preflight = self.db.begin_platform(GRANT_WRITE_TX).await?;
        let found: Option<Uuid> =
            sqlx::query_scalar("SELECT grantee_tenant_id FROM platform_admin WHERE id=$1 AND revoked_at IS NULL")
                .bind(id)
                .fetch_optional(preflight.conn())
                .await?;
        preflight.commit().await?;
        let tenant = found
            .and_then(|t| TenantId::from_uuid(t).ok())
            .ok_or_else(|| ApiError::not_found("Platform admin grant not found"))?;
        let target = reads::tenant(&self.db, tenant)
            .await?
            .ok_or_else(|| ApiError::not_found("Platform admin grant not found"))?;
        let mut tx = self.db.begin_platform(GRANT_WRITE_TX).await?;
        declare_target(&mut tx, TenantScope::new(tenant, target.data_schema)).await?;
        tx.security_metadata_exclusive(tenant).await?;
        lock(tx.conn()).await?;
        let target: Option<(Uuid, Uuid, Option<String>)> =
            sqlx::query_as(REVOKE_TARGET).bind(id).fetch_optional(tx.conn()).await?;
        let Some((tenant, user, email)) = target else {
            tx.rollback().await?;
            return Err(ApiError::not_found(format!("Platform admin grant '{id}' not found")));
        };
        if let Err(e) = ensure_one_remains_on(&mut tx, Some(id), None, None).await {
            tx.rollback().await?;
            return Err(e);
        }
        sqlx::query(REVOKE)
            .bind(id)
            .bind(actor_user(actor))
            .execute(tx.conn())
            .await?;
        let pending = event(&self.emitter, &mut tx, actor, id, ConfigChange::Updated).await?;
        let details = PlatformAdminRevoked {
            grantee_tenant_id: tenant,
        };
        let audit = audit_grant(
            &self.emitter,
            &mut tx,
            audit::platform_builder("platform-admin.revoked", actor, None, client).details(&details),
            user,
            email,
        )
        .await?;
        self.emitter
            .outbox()
            .commit_platform(tx, vec![pending, audit])
            .await
            .map_err(|e| ApiError::internal(&e))?;
        security(actor, "platform-admin.revoke", tenant, Some(user));
        Ok(())
    }
}

/// A grant made by [`grant_platform_admin`].
#[derive(Debug)]
pub struct BootstrapGrant {
    /// The grant in effect.
    pub id: Uuid,
    /// Its event, when this call made it; commit with it (`Outbox::commit_platform`).
    pub pending: Vec<PendingReceipt>,
}

/// The grantee in a platform transaction: its tenant's status, its status and its type,
/// share-locked until the transaction ends.
const GRANTEE_IN_PLATFORM_TX: &str = "SELECT t.status, u.status, u.user_type, u.email FROM platform_user u \
     JOIN tenant t ON t.id = u.tenant_id WHERE u.tenant_id = $1 AND u.id = $2 FOR SHARE OF u";

/// The bootstrap grant of slice p1/09a and the recovery command (finding 7), in the caller's
/// `PlatformTx`: the same transaction can have just provisioned the tenant and its first admin.
/// The grantee must be an `ACTIVE` `INTERNAL` user of an `ACTIVE` tenant. A grant already in
/// effect is answered as is, with no event; otherwise the row is written with no `grantedBy` (the
/// platform writer `bootstrap`) and the platform event is enqueued in `tx`.
pub async fn grant_platform_admin(
    emitter: &Emitter,
    tx: &mut PlatformTx<'_>,
    tenant: TenantId,
    user: Uuid,
) -> Result<BootstrapGrant, ApiError> {
    // A tenant provisioned in `tx` already holds its metadata, and no export can see it before
    // the commit; an existing one declares its guard first (spec p2/20 annex).
    if !tx.has_security_metadata_guard(tenant) {
        let schema: String = sqlx::query_scalar("SELECT data_schema FROM tenant WHERE id = $1")
            .bind(tenant.as_uuid())
            .fetch_one(tx.conn())
            .await?;
        let schema = SchemaName::parse(&schema).map_err(|e| ApiError::internal(&e))?;
        declare_target(tx, TenantScope::new(tenant, schema)).await?;
    }
    tx.security_metadata_exclusive(tenant).await?;
    lock(tx.conn()).await?;
    let row: Option<(String, String, String, Option<String>)> = sqlx::query_as(GRANTEE_IN_PLATFORM_TX)
        .bind(tenant.as_uuid())
        .bind(user)
        .fetch_optional(tx.conn())
        .await?;
    let email = match row {
        Some((tenant_status, status, kind, Some(email)))
            if tenant_status == "ACTIVE" && status == "ACTIVE" && kind == "INTERNAL" =>
        {
            email
        }
        _ => {
            return Err(ApiError::invalid(
                "The grantee must be an ACTIVE INTERNAL user of an ACTIVE tenant",
            ));
        }
    };
    let existing: Option<Uuid> = sqlx::query_scalar(FIND_IN_EFFECT)
        .bind(tenant.as_uuid())
        .bind(user)
        .fetch_optional(tx.conn())
        .await?;
    if let Some(id) = existing {
        return Ok(BootstrapGrant {
            id,
            pending: Vec::new(),
        });
    }
    let actor = Actor::Platform(core_metadata::PlatformWriter::BOOTSTRAP);
    let id = Uuid::now_v7();
    let _created: i64 = sqlx::query_scalar(INSERT)
        .bind(id)
        .bind(tenant.as_uuid())
        .bind(user)
        .bind(None::<Uuid>)
        .fetch_one(tx.conn())
        .await?;
    let pending = event(emitter, tx, &actor, id, ConfigChange::Created).await?;
    let details = PlatformAdminGranted {
        grantee_tenant_id: tenant.as_uuid(),
    };
    let audit = audit_grant(
        emitter,
        tx,
        audit::platform_builder("platform-admin.granted", &actor, None, None).details(&details),
        user,
        Some(email),
    )
    .await?;
    security(&actor, "platform-admin.grant", tenant.as_uuid(), Some(user));
    Ok(BootstrapGrant {
        id,
        pending: vec![pending, audit],
    })
}

/// The grant's audit event, in the grant's own transaction: a closed audit log fails the grant.
async fn audit_grant(
    emitter: &Emitter,
    tx: &mut PlatformTx<'_>,
    event: AuditEventBuilder,
    user: Uuid,
    email: Option<String>,
) -> Result<PendingReceipt, ApiError> {
    let queue = emitter
        .audit()
        .ok_or_else(|| ApiError::internal(&"this write needs the audit queue"))?;
    let event = event
        .target(Some(AuditTarget::new("user", user.to_string(), email)))
        .build_platform()
        .map_err(|e| ApiError::internal(&e))?;
    kn_audit::enqueue_platform(queue, tx, event)
        .await
        .map_err(|e| ApiError::from(audit::refused(e)))
}

/// The platform event `kn.config.platform-admins.changed`.
async fn event(
    emitter: &Emitter,
    tx: &mut PlatformTx<'_>,
    actor: &Actor,
    id: Uuid,
    change: ConfigChange,
) -> Result<PendingReceipt, ApiError> {
    let context = EventContext {
        correlation_id: None,
        user_id: actor_user(actor),
        org_node: None,
    };
    let changed = ConfigChanged {
        collection: PLATFORM_ADMINS.to_owned(),
        record_id: id,
        change,
        version: None,
        changed_fields: Vec::new(),
        parents: Default::default(),
    };
    emit_platform_config_changed(emitter, tx, EventScope::Platform, &context, changed)
        .await
        .map_err(|e| ApiError::internal(&e))
}

/// The user an actor names, for `created_by`, `revoked_by` and the event (never stamped into a
/// tenant row).
fn actor_user(actor: &Actor) -> Option<Uuid> {
    match actor {
        Actor::User { user_id, .. } | Actor::PlatformAdmin { user_id, .. } => Some(*user_id),
        Actor::Guest { .. } | Actor::Platform(_) => None,
    }
}

fn is_unique(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .and_then(|e| e.code())
        .is_some_and(|c| c == "23505")
}

/// One `security` line per platform action (C26): the actor, the action and the target; never an
/// email or a token.
pub fn security(actor: &Actor, action: &str, tenant: Uuid, user: Option<Uuid>) {
    let (actor_tenant, actor_user) = match actor {
        Actor::User { tenant_id, user_id, .. } => (Some(tenant_id.as_uuid()), Some(*user_id)),
        Actor::PlatformAdmin {
            user_id,
            home_tenant_id,
        } => (Some(home_tenant_id.as_uuid()), Some(*user_id)),
        Actor::Guest { tenant_id } => (Some(tenant_id.as_uuid()), None),
        Actor::Platform(_) => (None, None),
    };
    tracing::info!(
        target: "security",
        action,
        actor_tenant_id = ?actor_tenant,
        actor_user_id = ?actor_user,
        actor_label = ?match actor { Actor::Platform(label) => Some(*label), _ => None },
        tenant_id = %tenant,
        user_id = ?user,
        "platform action"
    );
}

/// Prospective effective-admin count on the already guarded privileged connection. Never
/// opens pools or tenant transactions; callers hold LAST_PLATFORM_ADMIN through commit.
pub(crate) async fn ensure_one_remains_on(
    tx: &mut PlatformTx<'_>,
    exclude_grant: Option<Uuid>,
    exclude_tenant: Option<Uuid>,
    exclude_user: Option<Uuid>,
) -> Result<(), ApiError> {
    let remains:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM platform_admin g JOIN tenant t ON t.id=g.grantee_tenant_id JOIN platform_user u ON u.tenant_id=g.grantee_tenant_id AND u.id=g.grantee_user_id WHERE g.revoked_at IS NULL AND t.status='ACTIVE' AND u.status='ACTIVE' AND u.user_type='INTERNAL' AND EXISTS(SELECT 1 FROM profile p JOIN profile_system_permission s ON s.tenant_id=p.tenant_id AND s.profile_id=p.id WHERE p.tenant_id=u.tenant_id AND p.id=u.profile_id AND s.permission_name='API_ACCESS' AND EXISTS(SELECT 1 FROM permission api WHERE api.tenant_id=s.tenant_id AND api.name=s.permission_name AND NOT api.platform_only) AND NOT EXISTS(SELECT 1 FROM profile_system_permission retained LEFT JOIN permission known ON known.tenant_id=retained.tenant_id AND known.name=retained.permission_name WHERE retained.tenant_id=s.tenant_id AND (known.name IS NULL OR known.platform_only OR retained.permission_name='MANAGE_TENANTS'))) AND ($1::uuid IS NULL OR g.id<>$1) AND ($2::uuid IS NULL OR g.grantee_tenant_id<>$2 OR ($3::uuid IS NOT NULL AND g.grantee_user_id<>$3)))")
 .bind(exclude_grant).bind(exclude_tenant).bind(exclude_user).fetch_one(tx.conn()).await?;
    if !remains {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            LAST_PLATFORM_ADMIN,
            LAST_PLATFORM_ADMIN_DETAIL,
        ));
    }
    Ok(())
}
