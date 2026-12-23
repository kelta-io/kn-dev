//! A user's assignments (kn-dev spec p9/02): the `org-assignments` hooks, the `users` hook that
//! makes `profileId` the root assignment (R3), the `org-nodes` delete guard (R6) and the one
//! function that writes a root assignment, [`write_root`], which R3's hook and the post-migrate
//! step `create-root-assignments` share.
//!
//! The checks of R2 run in one place ([`rules`]) for both ways in. Every write audits
//! (`org-assignment.*`, naming ids only), enqueues `kn.inval.principal.<userId>` and, through
//! migration 0130's trigger, bumps the user's `user_epoch` (R9). Suspending or removing an
//! assignment revokes its PATs in the write's transaction (R29); the cutoff is stamped by the
//! trigger (R34). The tenant-wide guards of a root row (C23, `LAST_PLATFORM_ADMIN`,
//! `AUTH_METHODS_LOCKOUT`) are core-authz's and the database's.

use std::sync::Arc;

use core_identity_data::pats::{self, MarkerTx, RevokeReason};
use core_identity_data::users::{PrincipalOwner, SERVICE, principal_inval, service_profile};
use core_metadata::hooks::{
    DeleteGuard, EffectHook, HookContext, HooksBuilder, PreStoreHook, StoredRead, Trigger, ValidatorHook,
};
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, FieldError, WriteError};
use core_model::Collection;
use core_outbox::Emitter;
use futures::FutureExt;
use futures::future::BoxFuture;
use kn_audit::{AuditQueue, Target};
use kn_nats::EventContext;
use kn_outbox::{EventScope, PendingReceipt};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::NODES;
use crate::closure::{failed, tenant_of};

macro_rules! run {
    ($tx:expr, $query:expr, $fetch:ident) => {
        match $tx {
            Tx::Tenant(t) => $query.$fetch(t.conn()).await,
            Tx::PlatformFor(t, _) | Tx::Platform(t) => $query.$fetch(t.conn()).await,
        }
    };
}

/// The collection (C4: `kind: data`).
pub const ASSIGNMENTS: &str = "org-assignments";
/// The `org-assignments` validator (R1, R2).
pub const RULES_HOOK: &str = "org-assignment-rules";
/// The `org-assignments` effect and delete guard: audits, invalidations, PAT revocations (R9, R29).
pub const EVENTS_HOOK: &str = "org-assignment-events";
/// The `users` pre-store hook that writes the root assignment (R3).
pub const ROOT_HOOK: &str = "root-assignment";
/// The `org-nodes` delete guard (R6).
pub const NODE_IN_USE_HOOK: &str = "org-node-assignments";

/// `400` at `/data/relationships/profile`: a delegation profile is held by nobody (R2).
pub const DELEGATION_NOT_ASSIGNABLE: &str = "delegationProfileNotAssignable";
/// `400`: a service profile only at its own `SERVICE` user's root, and a `SERVICE` user only there (R2).
pub const SERVICE_ASSIGNMENT: &str = "servicePrincipalAssignment";

const UNIQUE_VIOLATION: &str = core_metadata::guards::references::UNIQUE_VIOLATION;
const IN_USE: &str = core_metadata::guards::references::IN_USE;
/// How many dependants a refused delete names (spec p2/08 G2's cap).
const DEPENDANTS: i64 = 50;
const ACTIVE: &str = "ACTIVE";
const SUSPENDED: &str = "SUSPENDED";

const CREATED: &str = "org-assignment.created";
const UPDATED: &str = "org-assignment.updated";
const DELETED: &str = "org-assignment.deleted";
const TARGET: &str = "org-assignment";

/// The hooks: stateless, they read only the write's transaction.
#[derive(Debug, Default)]
pub(crate) struct AssignmentHooks;

/// Binds the assignment hooks (R1–R9, R29) and R3's `users` hook.
pub(crate) fn bind(builder: HooksBuilder) -> HooksBuilder {
    let hooks = Arc::new(AssignmentHooks);
    builder
        .validator(ASSIGNMENTS, RULES_HOOK, hooks.clone())
        .effect(ASSIGNMENTS, EVENTS_HOOK, hooks.clone())
        .delete_guard(ASSIGNMENTS, EVENTS_HOOK, hooks.clone())
        .delete_guard(NODES, NODE_IN_USE_HOOK, Arc::new(NodeInUse))
        .pre_store(core_model::kernel::USERS, ROOT_HOOK, hooks)
}

/// An assignment row as the hooks read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Row {
    id: Uuid,
    user: Uuid,
    node: Uuid,
    profile: Uuid,
    suspended: bool,
}

fn uuid_of(record: &Record, name: &str) -> Option<Uuid> {
    record.get(name)?.as_str().and_then(|s| Uuid::parse_str(s).ok())
}

fn row_of(record: &Record) -> Result<Row, WriteError> {
    let get = |name| uuid_of(record, name).ok_or_else(|| WriteError::Internal(format!("an assignment without {name}")));
    Ok(Row {
        id: get("id")?,
        user: get("user")?,
        node: get("orgNode")?,
        profile: get("profile")?,
        suspended: record.get("status").and_then(Value::as_str) == Some(SUSPENDED),
    })
}

fn reference(field: &str, message: &str) -> FieldError {
    FieldError::new(field, "reference", message)
}

/// Who writes: what [`write_root`] and the events need of a write.
pub struct Writer<'a> {
    /// The actor.
    pub actor: &'a Actor,
    /// The request id.
    pub correlation_id: Option<&'a str>,
    /// The request's client.
    pub client: Option<&'a kn_audit::Client>,
    /// The emitter (its outbox carries the invalidations and the PAT markers).
    pub emitter: &'a Emitter,
    /// The audit queue.
    pub queue: &'a AuditQueue,
}

impl<'a> Writer<'a> {
    pub(crate) fn of(context: &HookContext<'a>) -> Result<Self, WriteError> {
        Ok(Self {
            actor: context.actor,
            correlation_id: context.correlation_id,
            client: context.client,
            emitter: context.emitter,
            queue: core_metadata::audit::queue(context)?,
        })
    }

    async fn audit(
        &self,
        tx: &mut Tx<'_, '_>,
        event_type: &str,
        row: &Row,
        extra: Map<String, Value>,
    ) -> Result<PendingReceipt, WriteError> {
        let mut details = Map::from_iter([
            ("user".to_owned(), json!(row.user)),
            ("orgNode".to_owned(), json!(row.node)),
            ("profile".to_owned(), json!(row.profile)),
        ]);
        details.extend(extra);
        let event = core_metadata::audit::builder(event_type, self.actor, self.correlation_id, self.client)
            .user(Some(row.user))
            .target(Some(Target::new(TARGET, row.id.to_string(), None)))
            .details(&Value::Object(details))
            .build()
            .map_err(core_metadata::audit::refused)?;
        core_metadata::audit::record(self.queue, tx, event).await
    }

    pub(crate) async fn inval(&self, tx: &mut Tx<'_, '_>, user: Uuid) -> Result<PendingReceipt, WriteError> {
        let tenant = tx
            .tenant()
            .ok_or_else(|| WriteError::Internal("an assignment needs a tenant".into()))?;
        let event = principal_inval(user)?;
        let context = EventContext {
            correlation_id: None,
            user_id: self.actor.stamp(tenant),
            org_node: None,
        };
        Ok(match tx {
            Tx::Tenant(t) => self.emitter.emit(t, &context, event).await?,
            Tx::PlatformFor(p, _) | Tx::Platform(p) => {
                self.emitter
                    .emit_platform(p, EventScope::Tenant(tenant), &context, event)
                    .await?
            }
        })
    }

    async fn revoke(
        &self,
        tx: &mut Tx<'_, '_>,
        row: &Row,
        reason: RevokeReason,
    ) -> Result<Vec<PendingReceipt>, WriteError> {
        let tenant = tx
            .tenant()
            .ok_or_else(|| WriteError::Internal("an assignment needs a tenant".into()))?;
        let audit = pats::Audit {
            queue: self.queue,
            correlation_id: self.correlation_id,
            client: self.client,
        };
        let outbox = self.emitter.outbox();
        let mut marker = match tx {
            Tx::Tenant(t) => MarkerTx::Tenant(t),
            Tx::PlatformFor(p, _) | Tx::Platform(p) => MarkerTx::Platform(p, tenant),
        };
        pats::revoke_bound(&mut marker, outbox, &audit, row.user, row.id, self.actor, reason)
            .await
            .map_err(pat_error)
    }

    /// The events of a write that created `row` (R9).
    async fn created(&self, tx: &mut Tx<'_, '_>, row: &Row) -> Result<Vec<PendingReceipt>, WriteError> {
        Ok(vec![
            self.audit(tx, CREATED, row, Map::new()).await?,
            self.inval(tx, row.user).await?,
        ])
    }

    /// The events of a write that changed `previous` into `row` (R9, R29); none when neither the
    /// profile nor the status changed.
    async fn updated(&self, tx: &mut Tx<'_, '_>, previous: &Row, row: &Row) -> Result<Vec<PendingReceipt>, WriteError> {
        let mut fields = Vec::new();
        if previous.profile != row.profile {
            fields.push("profile");
        }
        let status_changed = previous.suspended != row.suspended;
        if status_changed {
            fields.push("status");
        }
        if fields.is_empty() {
            return Ok(Vec::new());
        }
        let mut extra = Map::from_iter([("fields".to_owned(), json!(fields))]);
        if status_changed {
            extra.insert("status".into(), json!(if row.suspended { SUSPENDED } else { ACTIVE }));
        }
        let mut pending = vec![
            self.audit(tx, UPDATED, row, extra).await?,
            self.inval(tx, row.user).await?,
        ];
        if status_changed && row.suspended {
            pending.extend(self.revoke(tx, row, RevokeReason::AssignmentSuspended).await?);
        }
        Ok(pending)
    }

    /// The events of the delete of `row`, before the row goes (R9, R29).
    async fn deleted(&self, tx: &mut Tx<'_, '_>, row: &Row) -> Result<Vec<PendingReceipt>, WriteError> {
        let mut pending = self.revoke(tx, row, RevokeReason::AssignmentRemoved).await?;
        pending.push(self.audit(tx, DELETED, row, Map::new()).await?);
        pending.push(self.inval(tx, row.user).await?);
        Ok(pending)
    }
}

fn pat_error(error: pats::PatError) -> WriteError {
    match error {
        pats::PatError::Audit(e) => core_metadata::audit::refused(e),
        other => WriteError::Internal(format!("assignment token revocation: {other}")),
    }
}

/// R2's checks of a create, or of an update that changes the profile or the status, through one
/// function for both ways in: the user, the node and the profile are the tenant's, the user is not
/// `ANONYMIZED`, one assignment per user and node (R1), no delegation profile, and a service profile
/// only at its own `SERVICE` user's root, written by that user's owner.
async fn rules(
    actor: &Actor,
    tx: &mut Tx<'_, '_>,
    before: Option<&Record>,
    after: &Record,
) -> Result<Vec<FieldError>, WriteError> {
    let tenant = tenant_of(tx)?;
    // R4: `migrate`'s step gives every existing user with a profile its root assignment, an
    // anonymized user's and a service principal's included, so the projection keeps its value.
    let migrating = *actor == Actor::MIGRATE;
    let mut errors = Vec::new();
    let user = uuid_of(after, "user");
    let node = uuid_of(after, "orgNode");
    let profile = uuid_of(after, "profile");
    let user_row: Option<(String, String)> = match user {
        Some(user) => {
            let query = sqlx::query_as("SELECT status, user_type FROM platform_user WHERE tenant_id = $1 AND id = $2")
                .bind(tenant)
                .bind(user);
            run!(tx, query, fetch_optional).map_err(failed("assignment user read"))?
        }
        None => None,
    };
    if before.is_none() {
        if user.is_some()
            && user_row
                .as_ref()
                .is_none_or(|(status, _)| status == "ANONYMIZED" && !migrating)
        {
            errors.push(reference("user", "The user is not a user of this tenant"));
        }
        if let Some(node) = node {
            let query = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM org_node WHERE tenant_id = $1 AND id = $2)",
            )
            .bind(tenant)
            .bind(node);
            if !run!(tx, query, fetch_one).map_err(failed("assignment node read"))? {
                errors.push(reference("orgNode", "The node is not a node of this tenant"));
            }
        }
        if let (Some(user), Some(node)) = (user, node) {
            let query = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $3)",
            )
            .bind(tenant)
            .bind(user)
            .bind(node);
            if run!(tx, query, fetch_one).map_err(failed("assignment probe"))? {
                return Err(WriteError::ConflictAt(Box::new(core_metadata::ConflictAt {
                    code: UNIQUE_VIOLATION,
                    detail: "The user already has an assignment at this node".into(),
                    pointer: "/data/relationships/user".into(),
                    meta: Map::from_iter([("fields".to_owned(), json!(["user", "orgNode"]))]),
                })));
            }
        }
    }
    let service_user = user_row.as_ref().is_some_and(|(_, kind)| kind == SERVICE);
    let writer = PrincipalOwner::of_actor(actor);
    let profile_changed = before.is_none_or(|before| uuid_of(before, "profile") != profile);
    if let Some(profile) = profile {
        let query =
            sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM profile WHERE tenant_id = $1 AND id = $2)")
                .bind(tenant)
                .bind(profile);
        if profile_changed && !run!(tx, query, fetch_one).map_err(failed("assignment profile read"))? {
            errors.push(reference("profile", "The profile is not a profile of this tenant"));
            return Ok(errors);
        }
        let facts = service_profile(tx, profile).await?;
        if profile_changed && facts.delegation {
            errors.push(FieldError::new(
                "profile",
                DELEGATION_NOT_ASSIGNABLE,
                "A delegation profile is held by no user",
            ));
        }
        if service_user {
            // Kn-dev spec p4/02 C14, p5/08 C14: a principal's rows are its owner's alone.
            let owner = facts.owner.unwrap_or(PrincipalOwner::Module);
            if writer != Some(owner) && !migrating {
                return Err(owner.refusal());
            }
            if profile_changed && (!facts.service || node != Some(tenant)) {
                errors.push(FieldError::new(
                    "profile",
                    SERVICE_ASSIGNMENT,
                    "A service principal holds only its own service profile, at the root",
                ));
            }
        } else if profile_changed && facts.service {
            if let Some(owner) = facts.owner
                && writer != Some(owner)
                && writer.is_some()
            {
                return Err(owner.refusal());
            }
            errors.push(FieldError::new(
                "profile",
                SERVICE_ASSIGNMENT,
                "A service profile is held only by its own service principal",
            ));
        }
    }
    Ok(errors)
}

impl ValidatorHook for AssignmentHooks {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        rules(context.actor, tx, before, after).boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::AnyUpdate, ASSIGNMENTS, &["user", "orgNode", "profile"])
    }
}

impl EffectHook for AssignmentHooks {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let writer = Writer::of(&context)?;
            let row = row_of(stored)?;
            match previous {
                None => writer.created(tx, &row).await,
                Some(previous) => writer.updated(tx, &row_of(previous)?, &row).await,
            }
        }
        .boxed()
    }
}

impl DeleteGuard for AssignmentHooks {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async { Ok(()) }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::Delete, ASSIGNMENTS, &["user", "orgNode", "profile", "status"])
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let writer = Writer::of(&context)?;
            writer.deleted(tx, &row_of(record)?).await
        }
        .boxed()
    }
}

/// R3: a `users` write of `profileId` writes the user's root assignment. A create inserts the
/// user with `profile_id` null (C2) and writes the assignment once the row exists; an update
/// writes it before the row's own update, which then writes the value the projection already set.
impl PreStoreHook for AssignmentHooks {
    fn before_store<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let Some(before) = before else {
                return Ok(Vec::new());
            };
            let Some(value) = body.get("profileId") else {
                return Ok(Vec::new());
            };
            let profile = value.as_str().and_then(|s| Uuid::parse_str(s).ok());
            if profile == uuid_of(before, "profileId") {
                return Ok(Vec::new());
            }
            let user = uuid_of(before, "id").ok_or_else(|| WriteError::Internal("a user without an id".into()))?;
            write_root(&Writer::of(&context)?, tx, user, profile).await
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        vec![StoredRead::new(
            Trigger::Field("profileId".into()),
            core_model::kernel::USERS,
            "profileId",
        )]
    }

    fn withholds(&self) -> &'static [&'static str] {
        &["profileId"]
    }

    fn after_insert<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        stored: &'a Record,
        withheld: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let Some(profile) = uuid_of(withheld, "profileId") else {
                return Ok(Vec::new());
            };
            let user = uuid_of(stored, "id").ok_or_else(|| WriteError::Internal("a user without an id".into()))?;
            write_root(&Writer::of(&context)?, tx, user, Some(profile)).await
        }
        .boxed()
    }
}

/// R3: makes `user`'s root assignment hold `profile`: creates it (`ACTIVE`), changes its profile,
/// or, for `None`, removes it (its PATs revoked). Runs R2's checks first, so a users write and an
/// `org-assignments` write refuse the same things; audits and invalidates as a pipeline write of
/// the assignment does (R9). The caller holds the users write's guards (the projection's trigger
/// asks for them).
pub async fn write_root(
    writer: &Writer<'_>,
    tx: &mut Tx<'_, '_>,
    user: Uuid,
    profile: Option<Uuid>,
) -> Result<Vec<PendingReceipt>, WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_as::<_, (Uuid, Uuid, String)>(
        "SELECT id, profile_id, status FROM org_assignment \
         WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $1 FOR UPDATE",
    )
    .bind(tenant)
    .bind(user);
    let existing = run!(tx, query, fetch_optional).map_err(failed("root assignment read"))?;
    let actor = tx.tenant().and_then(|t| writer.actor.stamp(t));
    match (existing, profile) {
        (None, None) => Ok(Vec::new()),
        (None, Some(profile)) => {
            let mut row = Row {
                id: Uuid::now_v7(),
                user,
                node: tenant,
                profile,
                suspended: false,
            };
            let after = record(&row);
            refuse(rules(writer.actor, tx, None, &after).await?)?;
            let query = sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO org_assignment (id, tenant_id, user_id, org_node_id, profile_id, created_by, updated_by) \
                 VALUES ($1, $2, $3, $2, $4, $5, $5) RETURNING id",
            )
            .bind(row.id)
            .bind(tenant)
            .bind(user)
            .bind(profile)
            .bind(actor);
            row.id = run!(tx, query, fetch_one).map_err(failed("root assignment insert"))?;
            writer.created(tx, &row).await
        }
        (Some((id, current, status)), Some(profile)) => {
            if current == profile {
                return Ok(Vec::new());
            }
            let previous = Row {
                id,
                user,
                node: tenant,
                profile: current,
                suspended: status == SUSPENDED,
            };
            let row = Row { profile, ..previous };
            refuse(rules(writer.actor, tx, Some(&record(&previous)), &record(&row)).await?)?;
            let query = sqlx::query(
                "UPDATE org_assignment SET profile_id = $3, updated_at = now(), updated_by = $4 \
                 WHERE tenant_id = $1 AND id = $2",
            )
            .bind(tenant)
            .bind(id)
            .bind(profile)
            .bind(actor);
            run!(tx, query, execute).map_err(failed("root assignment update"))?;
            writer.updated(tx, &previous, &row).await
        }
        (Some((id, current, status)), None) => {
            let row = Row {
                id,
                user,
                node: tenant,
                profile: current,
                suspended: status == SUSPENDED,
            };
            let pending = writer.deleted(tx, &row).await?;
            let query = sqlx::query("DELETE FROM org_assignment WHERE tenant_id = $1 AND id = $2")
                .bind(tenant)
                .bind(id);
            run!(tx, query, execute).map_err(failed("root assignment delete"))?;
            Ok(pending)
        }
    }
}

/// A root assignment's checks as the `users` write reports them: at `profileId`.
fn refuse(errors: Vec<FieldError>) -> Result<(), WriteError> {
    if errors.is_empty() {
        return Ok(());
    }
    Err(WriteError::Validation(
        errors
            .into_iter()
            .map(|mut error| {
                if error.field.as_deref() == Some("profile") {
                    error.field = Some("profileId".into());
                }
                error
            })
            .collect(),
    ))
}

fn record(row: &Row) -> Record {
    Record::from_iter([
        ("id".to_owned(), json!(row.id)),
        ("user".to_owned(), json!(row.user)),
        ("orgNode".to_owned(), json!(row.node)),
        ("profile".to_owned(), json!(row.profile)),
        (
            "status".to_owned(),
            json!(if row.suspended { SUSPENDED } else { ACTIVE }),
        ),
    ])
}

/// The assignments at node `id`: the first [`DEPENDANTS`] ids and the count.
/// R6: a node an assignment names is not deleted (`409 IN_USE`); a profile an assignment holds
/// at any node is core-authz's `BuiltInProfiles` guard.
#[derive(Debug)]
struct NodeInUse;

async fn holders(tx: &mut Tx<'_, '_>, id: Uuid) -> Result<(Vec<Uuid>, i64), WriteError> {
    let tenant = tenant_of(tx)?;
    let ids = "SELECT id FROM org_assignment WHERE tenant_id = $1 AND org_node_id = $2 ORDER BY id LIMIT $3";
    let count = "SELECT count(*) FROM org_assignment WHERE tenant_id = $1 AND org_node_id = $2";
    let query = sqlx::query_scalar::<_, i64>(count).bind(tenant).bind(id);
    let count = run!(tx, query, fetch_one).map_err(failed("assignment count"))?;
    if count == 0 {
        return Ok((Vec::new(), 0));
    }
    let query = sqlx::query_scalar::<_, Uuid>(ids)
        .bind(tenant)
        .bind(id)
        .bind(DEPENDANTS);
    Ok((run!(tx, query, fetch_all).map_err(failed("assignment ids"))?, count))
}

impl DeleteGuard for NodeInUse {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let Some(node) = uuid_of(record, "id") else {
                return Ok(());
            };
            let (ids, count) = holders(tx, node).await?;
            let mut dependants: Vec<Value> = ids
                .iter()
                .map(|id| json!({"type": ASSIGNMENTS, "key": context.pipeline.wire_id(ASSIGNMENTS, id), "path": "/orgNode"}))
                .collect();
            // Kn-dev spec p9/03 R30 (reviewer N4): the node's records, after its assignments, in
            // the same answer.
            let left = usize::try_from(DEPENDANTS)
                .unwrap_or(0)
                .saturating_sub(dependants.len());
            let (records, collections) = crate::records::dependants(&context, tx, node, left).await?;
            dependants.extend(records);
            // Kn-dev spec p10/10 R17: the extra-node rows that name the node, in the same answer.
            let left = usize::try_from(DEPENDANTS)
                .unwrap_or(0)
                .saturating_sub(dependants.len());
            let (rows, extras) = crate::extras::node_dependants(&context, tx, node, i64::try_from(left).unwrap_or(0)).await?;
            dependants.extend(rows);
            let count = count + extras;
            let detail = match (count, collections) {
                (0, 0) => return Ok(()),
                (_, 0) => format!("The node holds {count} assignments or extra-node rows"),
                (0, _) => format!("The node holds records of {collections} collections"),
                _ => format!(
                    "The node holds {count} assignments or extra-node rows and records of {collections} collections"
                ),
            };
            Err(WriteError::Conflict {
                code: IN_USE,
                detail,
                meta: Map::from_iter([
                    (
                        "dependantCount".to_owned(),
                        json!(count + i64::try_from(collections).unwrap_or(i64::MAX)),
                    ),
                    ("dependants".to_owned(), Value::Array(dependants)),
                ]),
            })
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}
