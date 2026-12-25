//! Audit integration tests (spec p2/11 → Test map): the fixture every audit test shares, and the
//! rules of the write path.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::Duration;

use axum::http::{HeaderMap, HeaderValue, StatusCode, header::AUTHORIZATION};
use core_authz::Grants;
use core_identity_data::pats::{self, Audit, Limits, PatError};
use core_metadata::loader::Loader;
use core_metadata::{Actor as WriteActor, Pipeline};
use core_outbox::Emitter;
use core_settings::authz::{Level, Principal, may_write};
use core_tenancy::{NewTenant, Provisioner, TenantRegistry};
use kn_audit::details::{PatCreated, PatRevoked, UserStatusChanged};
use kn_audit::{Actor, AuditEvent, AuditQueue, CapacitySettings, Lane, Levels, PlatformActor, StorageState, Target};
use kn_config::Secret;
use kn_db::testing::TestDatabase;
use kn_db::{Db, TenantId, TenantScope};
use kn_nats::headers::TENANT_ID;
use kn_nats::work::WorkMessage;
use kn_settings::Settings;
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use super::{AuditMetrics, AuditState, DetailsSchemas};
use crate::audit_writer::AuditWriter;
use crate::tenancy::CoreSegments;
use crate::testing::{emitter_on, migrated_with, tenant_and_user};

pub(crate) const TOKEN: &str = "audit-test-token";

type PendingRow = (Uuid, String, String, Vec<u8>, Option<String>);

/// A provisioned tenant.
#[derive(Clone)]
pub(crate) struct T {
    pub(crate) id: TenantId,
    pub(crate) admin: Uuid,
    pub(crate) scope: TenantScope,
}

impl T {
    pub(crate) fn uuid(&self) -> Uuid {
        self.id.as_uuid()
    }
}

/// A database with two tenants, core's pipeline and writer, and no process around them.
pub(crate) struct Fixture {
    pub(crate) tdb: TestDatabase,
    pub(crate) db: Db,
    pub(crate) settings: Settings,
    pub(crate) tenants: TenantRegistry,
    pub(crate) emitter: Emitter,
    pub(crate) queue: AuditQueue,
    pub(crate) writer: AuditWriter,
    pub(crate) state: AuditState,
    pub(crate) a: T,
    pub(crate) b: T,
}

/// What a process builds over `db`. The registry reads tenants once, so the fixture builds this
/// again after provisioning, as a process that starts then would.
struct Stack {
    tenants: TenantRegistry,
    settings: Settings,
    registry: Arc<core_model::SystemCollectionRegistry>,
    emitter: Emitter,
    pipeline: Pipeline,
}

impl Stack {
    async fn on(db: &Db) -> Self {
        let tenants = TenantRegistry::new(db.clone());
        tenants.load().await.unwrap();
        let settings = crate::settings::over(db, &tenants);
        settings.load().await.unwrap();
        let registry = Arc::new(crate::wiring::registry().unwrap());
        let emitter = emitter_on(db).await;
        let grants = Grants::new(db.clone(), tenants.clone(), emitter.clone());
        let hooks = crate::wiring::hooks(&registry, &settings, &grants).unwrap();
        let pipeline = Pipeline::new(registry.clone(), Arc::new(hooks), emitter.clone());
        Self {
            tenants,
            settings,
            registry,
            emitter,
            pipeline,
        }
    }
}

async fn provision(db: &Db, provisioner: &Provisioner, emitter: &Emitter, slug: &str) {
    let mut tx = db.begin_platform("audit-test-provision").await.unwrap();
    let new = NewTenant {
        slug: slug.to_owned(),
        name: format!("Tenant {slug}"),
        edition: None,
        admin_email: format!("admin@{slug}.example.com"),
        admin_first_name: None,
        admin_last_name: None,
    };
    let done = provisioner
        .provision(
            &mut tx,
            &WriteActor::Platform(core_metadata::PlatformWriter::TESTING),
            None,
            new,
        )
        .await
        .unwrap();
    emitter.outbox().commit_platform(tx, done.pending).await.unwrap();
}

/// The name of the template [`provision_both`] builds.
const TEMPLATE: &str = "audit::it two tenants";

/// `tenant-a` and `tenant-b` provisioned on `tdb`, with none of the audit events that leaves.
async fn provision_both(tdb: &TestDatabase) {
    let db = tdb.db();
    let stack = Stack::on(&db).await;
    let loader = Loader::new(stack.registry.clone(), stack.emitter.clone());
    let provisioner = Provisioner::new(
        stack.pipeline.clone(),
        loader,
        stack.settings.clone(),
        Arc::new(CoreSegments::new(None)),
    );
    provision(&db, &provisioner, &stack.emitter, "tenant-a").await;
    provision(&db, &provisioner, &stack.emitter, "tenant-b").await;
    // Each root's `org-node.created` (spec p9/01 R7) and each admin's root assignment's
    // `org-assignment.created` (spec p9/02 R9): the cases count their own events.
    assert_eq!(crate::testing::drop_root_audits(tdb).await, 4);
}

impl Fixture {
    pub(crate) async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::on(pool, connect, None).await
    }

    /// A fixture whose pool holds at most `max` connections.
    pub(crate) async fn with_pool(pool: PgPoolOptions, connect: PgConnectOptions, max: u32) -> Self {
        Self::on(pool, connect, Some(max)).await
    }

    async fn on(pool: PgPoolOptions, connect: PgConnectOptions, max: Option<u32>) -> Self {
        let tdb = migrated_with(pool, connect, TEMPLATE, provision_both).await;
        let setup = tdb.db();
        let a = tenant_and_user(&tdb, "tenant-a", "admin@tenant-a.example.com").await;
        let b = tenant_and_user(&tdb, "tenant-b", "admin@tenant-b.example.com").await;
        let Stack {
            tenants,
            settings,
            emitter,
            ..
        } = Stack::on(&setup).await;
        let queue = emitter.audit().unwrap().clone();
        let tenant = |(id, admin): (TenantId, Uuid)| T {
            id,
            admin,
            scope: tenants.get(id).unwrap().scope(),
        };
        let (a, b) = (tenant(a), tenant(b));
        let db = match max {
            Some(max) => {
                let mut configuration = tdb.database();
                configuration.pool_max = max;
                tdb.db_for(&configuration)
            }
            None => setup,
        };
        let metrics = AuditMetrics::new();
        let details = DetailsSchemas::load().unwrap();
        let writer = AuditWriter::new(
            db.clone(),
            tenants.clone(),
            metrics.clone(),
            details.clone(),
            emitter.outbox().clone(),
        );
        let state = AuditState {
            db: db.clone(),
            token: Secret::new(TOKEN.to_owned()),
            settings: settings.clone(),
            tenants: tenants.clone(),
            queue: queue.clone(),
            metrics,
            details,
        };
        Self {
            tdb,
            db,
            settings,
            tenants,
            emitter,
            queue,
            writer,
            state,
            a,
            b,
        }
    }

    /// Commits `event` on the tenant's audit queue.
    pub(crate) async fn enqueue(&self, tenant: &T, event: AuditEvent) {
        let mut tx = self
            .db
            .begin_tenant(&tenant.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let pending = kn_audit::enqueue(&self.queue, &mut tx, event).await.unwrap();
        self.queue.outbox().commit(tx, vec![pending]).await.unwrap();
    }

    /// What the relay would deliver for each of the tenant's pending records.
    pub(crate) async fn messages(&self, tenant: &T) -> Vec<WorkMessage> {
        let mut tx = self
            .db
            .begin_tenant(&tenant.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let rows: Vec<PendingRow> = sqlx::query_as(
            "SELECT event_id, producer, schema_version, payload, platform_actor FROM audit_pending ORDER BY event_id",
        )
        .fetch_all(tx.conn())
        .await
        .unwrap();
        tx.rollback().await.unwrap();
        rows.into_iter()
            .enumerate()
            .map(|(seq, (id, producer, schema, payload, actor))| {
                let mut headers = vec![
                    (kn_audit::headers::PRODUCER.to_owned(), producer),
                    (kn_audit::headers::SCHEMA_VERSION.to_owned(), schema),
                    (TENANT_ID.to_owned(), tenant.uuid().to_string()),
                ];
                if let Some(actor) = actor {
                    headers.push((kn_audit::headers::PLATFORM_ACTOR.to_owned(), actor));
                }
                message(Some(tenant.uuid()), id, headers, payload, seq)
            })
            .collect()
    }

    /// What the relay would deliver for each platform record.
    pub(crate) async fn platform_messages(&self) -> Vec<WorkMessage> {
        let mut tx = self.db.begin_platform("audit-test").await.unwrap();
        let rows: Vec<(Uuid, String, String, Vec<u8>)> = sqlx::query_as(
            "SELECT event_id, producer, schema_version, payload FROM platform_audit_pending ORDER BY event_id",
        )
        .fetch_all(tx.conn())
        .await
        .unwrap();
        tx.rollback().await.unwrap();
        rows.into_iter()
            .enumerate()
            .map(|(seq, (id, producer, schema, payload))| {
                let headers = vec![
                    (kn_audit::headers::PRODUCER.to_owned(), producer),
                    (kn_audit::headers::SCHEMA_VERSION.to_owned(), schema),
                ];
                message(None, id, headers, payload, seq)
            })
            .collect()
    }

    /// A count from the superuser's connection, past RLS.
    pub(crate) async fn count(&self, sql: &'static str) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(sql).fetch_one(&mut admin).await.unwrap()
    }

    /// Runs `sql` as the superuser.
    pub(crate) async fn admin(&self, sql: &'static str) {
        let mut admin = self.tdb.admin().await;
        sqlx::query(sql).execute(&mut admin).await.unwrap();
    }

    /// The internal token's headers.
    pub(crate) fn internal() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {TOKEN}")).unwrap(),
        );
        headers
    }
}

fn message(
    tenant: Option<Uuid>,
    id: Uuid,
    headers: Vec<(String, String)>,
    payload: Vec<u8>,
    seq: usize,
) -> WorkMessage {
    let body: Value = serde_json::from_slice(&payload).unwrap();
    let scope = tenant.map_or_else(|| "platform".to_owned(), |t| t.to_string());
    WorkMessage {
        subject: format!("kn.audit.{scope}.{}", body["eventType"].as_str().unwrap()),
        headers,
        payload: payload.into(),
        message_id: Some(id),
        stream_seq: seq as u64 + 1,
        deliveries: 1,
    }
}

/// A member's own `pat.created`.
pub(crate) fn pat_created(user: Uuid) -> AuditEvent {
    AuditEvent::builder("pat.created")
        .actor(Actor::user(user))
        .user(Some(user))
        .target(Some(Target::new("pat", Uuid::now_v7().to_string(), None)))
        .details(&PatCreated {
            expires_at: "2027-01-01T00:00:00Z".to_owned(),
        })
        .build()
        .unwrap()
}

/// An admin's `pat.revoked` of `owner`'s token: `containment`.
pub(crate) fn admin_revoke(admin: Uuid, owner: Uuid) -> AuditEvent {
    AuditEvent::builder("pat.revoked")
        .actor(Actor::user(admin))
        .user(Some(owner))
        .target(Some(Target::new("pat", Uuid::now_v7().to_string(), None)))
        .details(&PatRevoked {
            reason: "admin".to_owned(),
        })
        .build()
        .unwrap()
}

/// A platform admin's `user.status-changed` in a tenant: the paired-row case.
pub(crate) fn platform_admin_event(home: Uuid, admin: Uuid, user: Uuid) -> AuditEvent {
    AuditEvent::builder("user.status-changed")
        .actor(Actor::platform_admin())
        .platform_actor(PlatformActor {
            home_tenant: home,
            user: admin,
        })
        .user(Some(user))
        .target(Some(Target::new("user", user.to_string(), None)))
        .details(&UserStatusChanged {
            from: "ACTIVE".to_owned(),
            to: "INACTIVE".to_owned(),
        })
        .build()
        .unwrap()
}

fn closed_ordinary(view: &kn_audit::CapacityView, tenant: Uuid) {
    let seeded = CapacitySettings::default();
    view.record_levels(
        tenant,
        Levels {
            ordinary: seeded.ordinary_bytes,
            ..Levels::default()
        },
        seeded,
    );
}

fn audit_of<'a>(f: &'a Fixture) -> Audit<'a> {
    Audit {
        queue: &f.queue,
        correlation_id: None,
        client: None,
    }
}

/// The status an audit refusal answers.
fn status_of(error: PatError) -> StatusCode {
    match error {
        PatError::Audit(error) => core_authz::ApiError::from(core_metadata::audit::refused(error)).status(),
        other => panic!("not an audit refusal: {other}"),
    }
}

fn attributes(name: &str) -> serde_json::Map<String, Value> {
    let expires = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24);
    match json!({"name": name, "expiresAt": expires.to_string()}) {
        Value::Object(map) => map,
        _ => unreachable!(),
    }
}

/// C1: every entry kn-core produces has a typed details struct that matches the catalog.
#[test]
fn details_schemas_match_catalog() {
    assert_eq!(kn_audit::details::problems_for("kn-core"), Vec::<String>::new());
}
/// Builds this fixture's template database. CI's core shards run every `builds_the_template` side
/// by side before the suite (`warm_filter` in `monorepo/affects.toml`), so no other test waits for
/// one.
#[sqlx::test(migrations = false)]
async fn builds_the_template(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated_with(pool, connect, TEMPLATE, provision_both).await;
    for slug in ["tenant-a", "tenant-b"] {
        tenant_and_user(&tdb, slug, &format!("admin@{slug}.example.com")).await;
    }
}

/// C4: a rolled-back action leaves no event, no pending record and no queue row.
#[sqlx::test(migrations = false)]
async fn rolled_back_action_leaves_no_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut tx =
        f.db.begin_tenant(&f.a.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let _pending = kn_audit::enqueue(&f.queue, &mut tx, pat_created(f.a.admin))
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(f.count("SELECT count(*) FROM audit_pending").await, 0);
    assert_eq!(f.count("SELECT count(*) FROM audit_queue.outbox").await, 0);
}

/// C13, Q5: a closed lane fails an audited write the same way, before anything commits.
#[sqlx::test(migrations = false)]
async fn capacity_unavailable_before_lookup_has_uniform_503(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    closed_ordinary(f.queue.capacity(), f.a.uuid());
    let mut tx =
        f.db.begin_tenant(&f.a.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let refused = pats::mint(
        &mut tx,
        &audit_of(&f),
        f.a.admin,
        &WriteActor::User {
            tenant_id: f.a.id,
            user_id: f.a.admin,
            via: None,
            credential: Default::default(),
        },
        &attributes("closed"),
        Limits::default(),
        core_identity_data::pats::MintBinding::Root,
    )
    .await;
    tx.rollback().await.unwrap();
    assert_eq!(status_of(refused.err().unwrap()), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(f.count("SELECT count(*) FROM audit_pending").await, 0);
}

/// C13: when the event cannot be written, the action it belongs to does not commit.
#[sqlx::test(migrations = false)]
async fn audit_persistence_failure_rolls_back_action(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.admin("ALTER TABLE audit_pending RENAME TO audit_pending_gone").await;
    let mut tx =
        f.db.begin_tenant(&f.a.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let refused = pats::mint(
        &mut tx,
        &audit_of(&f),
        f.a.admin,
        &WriteActor::User {
            tenant_id: f.a.id,
            user_id: f.a.admin,
            via: None,
            credential: Default::default(),
        },
        &attributes("gone"),
        Limits::default(),
        core_identity_data::pats::MintBinding::Root,
    )
    .await;
    assert!(refused.is_err());
    tx.rollback().await.unwrap();
    assert_eq!(f.count("SELECT count(*) FROM personal_access_token").await, 0);
}

/// C15: an admin's revoke of another account draws on `containment`, so it passes with `ordinary`
/// closed, and so does a deactivation through the write pipeline.
#[sqlx::test(migrations = false)]
async fn admin_revoke_and_deactivation_pass_while_ordinary_is_closed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let member = Uuid::now_v7();
    closed_ordinary(f.queue.capacity(), f.a.uuid());
    f.enqueue(&f.a, admin_revoke(f.a.admin, member)).await;
    let deactivated = AuditEvent::builder("user.status-changed")
        .actor(Actor::user(f.a.admin))
        .user(Some(member))
        .target(Some(Target::new("user", member.to_string(), None)))
        .details(&UserStatusChanged {
            from: "ACTIVE".to_owned(),
            to: "INACTIVE".to_owned(),
        })
        .build()
        .unwrap();
    f.enqueue(&f.a, deactivated).await;
    assert_eq!(
        f.count("SELECT count(*) FROM audit_pending WHERE lane = 'containment'")
            .await,
        2
    );
}

/// C15: a member revoking their own token draws on `ordinary`, so a stolen credential cannot use
/// the lane an admin needs.
#[sqlx::test(migrations = false)]
async fn self_revoke_loop_cannot_reach_containment(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    closed_ordinary(f.queue.capacity(), f.a.uuid());
    let own = admin_revoke(f.a.admin, f.a.admin);
    let mut tx =
        f.db.begin_tenant(&f.a.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let refused = kn_audit::enqueue(&f.queue, &mut tx, own).await;
    tx.rollback().await.unwrap();
    assert!(
        matches!(refused, Err(kn_audit::AuditError::LaneClosed(_))),
        "{refused:?}"
    );
}

/// C15: a platform admin's action on someone else is `containment`, open with `ordinary` closed.
#[sqlx::test(migrations = false)]
async fn platform_admin_acts_with_ordinary_closed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    closed_ordinary(f.queue.capacity(), f.a.uuid());
    f.enqueue(&f.a, platform_admin_event(f.b.uuid(), f.b.admin, f.a.admin))
        .await;
    assert_eq!(f.count("SELECT count(*) FROM audit_pending").await, 1);
}

/// Settings: a tenant admin holding the write permission cannot write a protected key, at any
/// level; a platform admin can.
#[sqlx::test(migrations = false)]
async fn a_tenant_admin_cannot_write_the_capacity_settings(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let file: Value = serde_json::from_str(include_str!(
        "../../../../metadata/system/platform/setting-definitions.json"
    ))
    .unwrap();
    let records = file["records"]
        .as_array()
        .or(file["definitions"].as_array())
        .or(file.as_array())
        .unwrap();
    for key in [
        "audit.storage.max-bytes",
        "audit.storage.intake-close-percent",
        "audit.member.max-per-minute",
    ] {
        let record = records.iter().find(|record| record["key"] == key).unwrap();
        let definition = core_settings::definitions::parse(record.as_object().unwrap(), "core").unwrap();
        let principal = |platform_admin| Principal {
            tenant: f.a.scope.clone(),
            user_id: f.a.admin,
            profile_id: None,
            permissions: [definition.write_permission.clone()].into(),
            platform_admin,
            portal: false,
            org_node: None,
        };
        for level in [Level::Tenant, Level::Tier, Level::Platform] {
            assert!(!may_write(&principal(false), &definition, level), "{key}");
            assert!(may_write(&principal(true), &definition, level), "{key}");
        }
    }
}

fn limited(member_per_minute: u64) -> CapacitySettings {
    CapacitySettings {
        member_per_minute,
        ..CapacitySettings::default()
    }
}

/// C18: past the member limit a mint answers `429` with `Retry-After` and commits nothing.
#[sqlx::test(migrations = false)]
async fn pat_churn_past_the_limit_answers_429_and_commits_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.queue
        .capacity()
        .record_levels(f.a.uuid(), Levels::default(), limited(1));
    let actor = WriteActor::User {
        tenant_id: f.a.id,
        user_id: f.a.admin,
        via: None,
        credential: Default::default(),
    };
    let mut tx =
        f.db.begin_tenant(&f.a.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let first = pats::mint(
        &mut tx,
        &audit_of(&f),
        f.a.admin,
        &actor,
        &attributes("first"),
        Limits::default(),
        core_identity_data::pats::MintBinding::Root,
    )
    .await
    .unwrap();
    f.queue.outbox().commit(tx, first.pending).await.unwrap();
    let mut tx =
        f.db.begin_tenant(&f.a.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let refused = pats::mint(
        &mut tx,
        &audit_of(&f),
        f.a.admin,
        &actor,
        &attributes("second"),
        Limits::default(),
        core_identity_data::pats::MintBinding::Root,
    )
    .await;
    tx.rollback().await.unwrap();
    assert_eq!(status_of(refused.err().unwrap()), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(f.count("SELECT count(*) FROM personal_access_token").await, 1);
}

/// C18: an admin's writes on other accounts never count, whatever their number.
#[sqlx::test(migrations = false)]
async fn bulk_user_writes_by_an_admin_are_not_limited(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.queue
        .capacity()
        .record_levels(f.a.uuid(), Levels::default(), limited(1));
    for _ in 0..5 {
        f.enqueue(&f.a, admin_revoke(f.a.admin, Uuid::now_v7())).await;
    }
    assert_eq!(f.count("SELECT count(*) FROM audit_pending").await, 5);
}

/// C18: a refusal writes no event: that row is what the limit bounds.
#[sqlx::test(migrations = false)]
async fn refusal_writes_no_event_and_counts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.queue
        .capacity()
        .record_levels(f.a.uuid(), Levels::default(), limited(1));
    f.enqueue(&f.a, pat_created(f.a.admin)).await;
    let mut tx =
        f.db.begin_tenant(&f.a.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let refused = kn_audit::enqueue(&f.queue, &mut tx, pat_created(f.a.admin)).await;
    tx.rollback().await.unwrap();
    assert!(
        matches!(refused, Err(kn_audit::AuditError::MemberLimited { .. })),
        "{refused:?}"
    );
    assert_eq!(f.count("SELECT count(*) FROM audit_pending").await, 1);
}

/// C15 (storage): `ordinary` closes at the watermark and reopens when the state clears.
#[sqlx::test(migrations = false)]
async fn watermark_closes_ordinary_then_raising_it_reopens(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let view = f.queue.capacity();
    view.record_storage(
        f.a.uuid(),
        StorageState {
            at_watermark: true,
            ..StorageState::default()
        },
    );
    assert!(!view.is_open(f.a.uuid(), Lane::Ordinary));
    assert!(view.is_open(f.b.uuid(), Lane::Ordinary));
    view.record_storage(f.a.uuid(), StorageState::default());
    assert!(view.is_open(f.a.uuid(), Lane::Ordinary));
}

/// C15 (storage): `intake` closes at its percent, with `ordinary` still open.
#[sqlx::test(migrations = false)]
async fn intake_closes_at_its_percent_and_ordinary_stays_open(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let view = f.queue.capacity();
    view.record_storage(
        f.a.uuid(),
        StorageState {
            intake_closed: true,
            ..StorageState::default()
        },
    );
    assert!(!view.is_open(f.a.uuid(), Lane::Intake));
    assert!(view.is_open(f.a.uuid(), Lane::Ordinary));
}

/// C15 (storage): at the watermark `containment` stays open; past its margin it closes.
#[sqlx::test(migrations = false)]
async fn containment_passes_the_watermark_by_its_margin(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let view = f.queue.capacity();
    view.record_storage(
        f.a.uuid(),
        StorageState {
            at_watermark: true,
            ..StorageState::default()
        },
    );
    assert!(view.is_open(f.a.uuid(), Lane::Containment));
    view.record_storage(
        f.a.uuid(),
        StorageState {
            at_watermark: true,
            past_margin: true,
            ..StorageState::default()
        },
    );
    assert!(!view.is_open(f.a.uuid(), Lane::Containment));
}

/// B2: an audit row goes to `audit_queue`, never the ordinary outbox.
#[sqlx::test(migrations = false)]
async fn no_audit_row_reaches_the_ordinary_outbox(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.enqueue(&f.a, pat_created(f.a.admin)).await;
    assert_eq!(
        f.count("SELECT count(*) FROM public.outbox WHERE kind LIKE 'kn.audit.%'")
            .await,
        0
    );
    assert_eq!(f.count("SELECT count(*) FROM audit_queue.outbox").await, 1);
}

/// B2: a full `KN_AUDIT` stalls only the audit relay: a config event still publishes.
#[sqlx::test(migrations = false)]
async fn config_and_inval_are_published_with_kn_audit_full(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (_server, nats) = crate::testing::nats().await;
    kn_nats::streams::audit::provision(&nats, 1024, Duration::from_secs(120))
        .await
        .unwrap();
    let js = nats.jetstream();
    let filler = vec![b'x'; 900];
    let _stored = js
        .publish("kn.audit.platform.fill", filler.clone().into())
        .await
        .unwrap()
        .await
        .unwrap();
    let refused = js.publish("kn.audit.platform.fill", filler.into()).await.unwrap().await;
    assert!(refused.is_err(), "the stream is full");

    f.enqueue(&f.a, pat_created(f.a.admin)).await;
    let before = stream_messages(&nats, "KN_CONFIG").await;
    let settings = kn_outbox::RelaySettings::default();
    let audit_relay = kn_outbox::Relay::new(
        &f.db,
        f.queue.outbox().clone(),
        Arc::new(nats.clone()),
        settings.clone(),
    );
    let relay = kn_outbox::Relay::new(&f.db, f.emitter.outbox().clone(), Arc::new(nats.clone()), settings);
    let cancel = tokio_util::sync::CancellationToken::new();
    let tasks = (
        tokio::spawn({
            let cancel = cancel.clone();
            async move { audit_relay.run(cancel).await }
        }),
        tokio::spawn({
            let cancel = cancel.clone();
            async move { relay.run(cancel).await }
        }),
    );
    // Provisioning queued config events on the ordinary outbox; they must leave.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while f.count("SELECT count(*) FROM public.outbox").await > 0 {
        assert!(tokio::time::Instant::now() < deadline, "the ordinary relay stalled");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(stream_messages(&nats, "KN_CONFIG").await > before);
    assert_eq!(f.count("SELECT count(*) FROM audit_queue.outbox").await, 1);
    cancel.cancel();
    let _ = tasks.0.await;
    let _ = tasks.1.await;
}

async fn stream_messages(nats: &kn_nats::Nats, name: &str) -> u64 {
    let mut stream = nats.jetstream().get_stream(name).await.unwrap();
    stream.info().await.unwrap().state.messages
}
