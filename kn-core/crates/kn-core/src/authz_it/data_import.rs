//! The configured target of `acceptance/migration/tests/data-import.spec.mjs` (kn-dev spec
//! p7/03): the core process as `serve` wires it, on a database of its own whose name the
//! converter's synthetic gate accepts, with kn-identity's schema beside core's. The suite starts
//! this test, sends one JSON command per line and reads one answer per line; the converter
//! itself runs as the real binary against the same database.

use std::collections::BTreeSet;
use std::io::{BufRead as _, Write as _};

use core_metadata::ImportedAudit;
use core_tenancy::migration::configured::{ImportPlan, ImportRow, Phase, Target};
use core_tenancy::migration::{MappedId, MigrationError, SyntheticImporter};
use futures::StreamExt as _;
use sha2::{Digest as _, Sha256};
use sqlx::{ConnectOptions as _, Connection as _, QueryBuilder};

use super::*;

/// What starts each answer: the test runner prints lines of its own.
const MARK: &str = "@@kn-target ";

fn answer(value: &Value) {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{MARK}{value}").unwrap();
    out.flush().unwrap();
}

/// The subject of every record event a tenant has had.
async fn record_events(h: &Harness, tenant: Uuid) -> Vec<String> {
    let mut stream = h.nats.jetstream().get_stream("KELTA_RECORDS").await.unwrap();
    let filter = format!("kelta.record.*.{tenant}.>");
    let mut subjects = stream.info_with_subjects(filter).await.unwrap();
    let mut found = Vec::new();
    while let Some(subject) = subjects.next().await {
        let (subject, count) = subject.unwrap();
        found.extend(std::iter::repeat_n(subject, count));
    }
    let _ = stream.info().await;
    found
}

async fn run(h: &Harness, tenants: &mut std::collections::BTreeMap<String, T>, command: &Value) -> Value {
    let text = |name: &str| command[name].as_str().unwrap_or_default().to_owned();
    match text("op").as_str() {
        // C1: made through the platform's own API, as an operator does.
        "tenant" => {
            let slug = text("slug");
            let body = json!({"data": {"type": "tenants", "attributes": {"slug": slug, "name": "Import target",
                "adminEmail": format!("admin@{slug}.example.com"), "adminFirstName": "Ada"}}});
            let path = format!("/{}/api/admin/tenants", h.a.slug);
            let (status, body) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body)).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            let id = Uuid::parse_str(body["data"]["id"].as_str().unwrap()).unwrap();
            let admin = Uuid::parse_str(body["meta"]["adminUserId"].as_str().unwrap()).unwrap();
            let tenant = T {
                id: TenantId::from_uuid(id).unwrap(),
                slug: Box::leak(slug.clone().into_boxed_str()),
                admin,
            };
            tenants.insert(slug, tenant);
            json!({"id": id, "admin": admin})
        }
        "status" => {
            let tenant = &tenants[&text("slug")];
            let path = format!("/{}/api/admin/tenants/{}", h.a.slug, tenant.uuid());
            let body = json!({"data": {"type": "tenants", "id": tenant.uuid(),
                "attributes": {"status": command["to"]}}});
            let (status, body) = h.call(Method::PATCH, &path, &h.a, Some(h.a.admin), Some(body)).await;
            json!({"status": status.as_u16(), "body": body})
        }
        // As the edge calls core for a signed-in user: a signed assertion naming the user.
        "call" => {
            let tenant = &tenants[&text("slug")];
            let user = command["user"]
                .as_str()
                .map_or(tenant.admin, |id| Uuid::parse_str(id).unwrap());
            let method = Method::from_bytes(text("method").as_bytes()).unwrap();
            let path = format!("/{}/api/{}", tenant.slug, text("path"));
            let body = command.get("body").filter(|body| !body.is_null()).cloned();
            let (status, body) = h.call(method, &path, tenant, Some(user), body).await;
            json!({"status": status.as_u16(), "body": body})
        }
        // The lookup the edge makes for a personal access token.
        "token" => {
            let tenant = &tenants[&text("slug")];
            let digest = kn_revocation::sha256_hex(&Sha256::digest(text("token").as_bytes()).into());
            let path = format!("/internal/pats/{}/{digest}", tenant.uuid());
            let (status, body) = h.internal(Method::GET, &path, Some(TOKEN), None).await;
            json!({"status": status.as_u16(), "body": body})
        }
        // kn-identity's sign-in: the login lookup, then the stored hash against the password.
        "password" => {
            let mut admin = h.tdb.admin().await;
            let stored: Option<String> = sqlx::query_scalar(
                "SELECT c.password_hash FROM identity.password_credential c JOIN platform_user u ON u.id = c.user_id \
                 WHERE u.tenant_id = $1 AND lower(u.email) = lower($2) AND u.status = 'ACTIVE'",
            )
            .bind(tenants[&text("slug")].uuid())
            .bind(text("email"))
            .fetch_optional(&mut admin)
            .await
            .unwrap();
            json!(stored.is_some_and(|hash| bcrypt::verify(text("password"), &hash).unwrap()))
        }
        "sql" => {
            let mut admin = h.tdb.admin().await;
            let sql = format!("SELECT coalesce(jsonb_agg(q), '[]'::jsonb) FROM ({}) q", text("sql"));
            QueryBuilder::<sqlx::Postgres>::new(sql)
                .build_query_scalar()
                .fetch_one(&mut admin)
                .await
                .unwrap()
        }
        "execute" => {
            let mut admin = h.tdb.admin().await;
            let done = QueryBuilder::<sqlx::Postgres>::new(text("sql"))
                .build()
                .execute(&mut admin)
                .await
                .unwrap();
            json!(done.rows_affected())
        }
        "events" => json!(record_events(h, tenants[&text("slug")].uuid()).await),
        other => panic!("unknown command {other}"),
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "the target of acceptance/migration/tests/data-import.spec.mjs, which drives it"]
async fn phase7_data_import_target(pool: PgPoolOptions, connect: PgConnectOptions) {
    // The suite keeps this log and shows it when the target fails.
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init();
    let name = format!("kn_migration_target_{}", Uuid::new_v4().simple());
    let connect = connect.database(&name);
    let tdb = provisioned(pool, connect.clone(), &[]).await;
    let identity = sqlx::migrate!("../../../kn-identity/crates/kn-identity/migrations");
    kn_db::migrate::run(
        &tdb.database(),
        &[kn_db::migrate::Migrations::new("identity", identity)],
        &[],
        &DbOptions::default(),
    )
    .await
    .unwrap();
    // One reindex job runs per poll, and a tenant is quiet only when its jobs are done.
    sqlx::query(
        "INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
         VALUES (gen_random_uuid(), 'platform', 'search.reindex.poll-seconds', '1', now())",
    )
    .execute(&mut tdb.admin().await)
    .await
    .unwrap();
    let database = tdb.database();
    let db = tdb.db();
    let outbound = crate::testing::outbound(core_modules::native::NativeAddresses::none());
    let h = Harness::on(tdb, db, false, outbound, None).await;
    // kn-identity's stream, which takes the first admin's invitation. Without it that event stays
    // in the outbox, and the tenant never goes quiet.
    h.nats
        .jetstream()
        .get_or_create_stream(async_nats::jetstream::stream::Config {
            name: "KN_IDENTITY_WORK".to_owned(),
            subjects: vec![
                "kn.identity.invitation-requested.*".to_owned(),
                "kn.identity.delivery-requested.*".to_owned(),
            ],
            ..Default::default()
        })
        .await
        .unwrap();
    answer(&json!({"ready": true, "dsn": database.connect_url().expose().as_str()}));
    let (commands, mut next) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            if commands.send(line.unwrap()).is_err() {
                return;
            }
        }
    });
    let mut tenants = std::collections::BTreeMap::new();
    // The end of the input ends the target.
    while let Some(line) = next.recv().await {
        let command: Value = serde_json::from_str(&line).unwrap();
        answer(&run(&h, &mut tenants, &command).await);
    }
    h.running.stop().await;
    drop(h.tdb);
    // `#[sqlx::test]` drops only the database it made.
    let mut admin = std::env::var("DATABASE_URL")
        .unwrap()
        .parse::<PgConnectOptions>()
        .unwrap()
        .connect()
        .await
        .unwrap();
    QueryBuilder::<sqlx::Postgres>::new(format!("DROP DATABASE \"{name}\" WITH (FORCE)"))
        .build()
        .execute(&mut admin)
        .await
        .unwrap();
    admin.close().await.unwrap();
}

// --- kn-core's own half of spec p7/03's test map ---

/// A claimed import into tenant `b` of a harness, at its first batch of rows.
struct Import<'h> {
    h: &'h Harness,
    importer: SyntheticImporter,
    target: Target,
    plan: ImportPlan,
}

/// The status change an operator asks for: the answer's status and error code.
async fn status_of_b(h: &Harness, to: &str) -> (StatusCode, String) {
    let path = format!("/{}/api/admin/tenants/{}", h.a.slug, h.b.uuid());
    let body = json!({"data": {"type": "tenants", "id": h.b.uuid(), "attributes": {"status": to}}});
    let (status, body) = h.call(Method::PATCH, &path, &h.a, Some(h.a.admin), Some(body)).await;
    let code = body["errors"][0]["code"].as_str().unwrap_or_default().to_owned();
    (status, code)
}

async fn quiet(h: &Harness) {
    let mut admin = h.tdb.admin().await;
    for _ in 0..600 {
        let busy: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM outbox WHERE tenant_id = $1) \
             OR EXISTS (SELECT 1 FROM job_queue WHERE tenant_id = $1)",
        )
        .bind(h.b.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
        if !busy {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the tenant never went quiet");
}

impl<'h> Import<'h> {
    /// Suspends `b` and claims it for an import into `names`.
    async fn claimed(h: &'h Harness, names: &[&str]) -> Self {
        // The stage before the rows needs kn-identity's schema; these tests start after it.
        let identity = sqlx::migrate!("../../../kn-identity/crates/kn-identity/migrations");
        let sets = [kn_db::migrate::Migrations::new("identity", identity)];
        kn_db::migrate::run(&h.tdb.database(), &sets, &[], &DbOptions::default())
            .await
            .unwrap();
        quiet(h).await;
        assert_eq!(status_of_b(h, "SUSPENDED").await.0, StatusCode::OK);
        quiet(h).await;
        let (_, emitter, _, pipeline, provisioner) = Parts::on(&h.db).await;
        let importer = SyntheticImporter::new(h.db.clone(), pipeline, provisioner, emitter);
        let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        let target = importer.configured_target(h.b.slug, &names).await.unwrap();
        let plan = ImportPlan {
            run: Uuid::now_v7(),
            tenant: h.b.uuid(),
            slug: h.b.slug.to_owned(),
            source_commit: "0".repeat(40),
            source_manifest_digest: [1; 32],
            target_schema_digest: target.schema_digest,
            plan_digest: [2; 32],
            configuration_digest: target.configuration_digest,
            created: names.iter().map(|name| (name.clone(), BTreeSet::new())).collect(),
            collections: names,
            logins: Vec::new(),
        };
        importer.claim_import(&plan).await.unwrap();
        let mut admin = h.tdb.admin().await;
        sqlx::query("UPDATE legacy_migration_run SET import_phase = 'ROWS' WHERE tenant_id = $1")
            .bind(h.b.uuid())
            .execute(&mut admin)
            .await
            .unwrap();
        Self {
            h,
            importer,
            target,
            plan,
        }
    }

    fn row(&self, collection: &str, body: Value, audit: ImportedAudit) -> ImportRow<'_> {
        let target = Uuid::now_v7();
        ImportRow {
            collection: &self.target.collections[collection],
            identity: MappedId {
                source_digest: Sha256::digest(target.as_bytes()).into(),
                target,
            },
            body: record(body),
            audit,
            anonymous: false,
        }
    }

    async fn batch(&self, from: i64, to: i64, rows: Vec<ImportRow<'_>>) -> Result<(), Box<MigrationError>> {
        self.importer
            .import_batch(&self.plan, Phase::Rows, from, to, rows, false)
            .await
            .map_err(Box::new)
    }

    async fn cursor(&self) -> i64 {
        self.importer.import_progress(&self.plan).await.unwrap().unwrap().cursor
    }

    async fn stored(&self, collection: &str) -> Vec<Record> {
        let scope = self.h.scope(&self.h.b).await;
        let mut tx = self
            .h
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let collection = &self.target.collections[collection];
        let mut admin = self.h.tdb.admin().await;
        let ids: Vec<Uuid> = sqlx::query_scalar("SELECT target_id FROM legacy_migration_identity ORDER BY target_id")
            .fetch_all(&mut admin)
            .await
            .unwrap();
        let rows = core_metadata::store::find_ids(&mut Tx::Tenant(&mut tx), collection, &ids)
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        rows
    }
}

fn audit(author: Option<Uuid>) -> ImportedAudit {
    ImportedAudit {
        created_by: author,
        updated_by: None,
        created_at: "2020-02-29T01:02:03.123456Z".parse().unwrap(),
        updated_at: "2021-03-04T05:06:07.654321Z".parse().unwrap(),
    }
}

async fn define(h: &Harness, name: &str, fields: Value) {
    let body = Some(definition(name, fields));
    let path = definitions_path(&h.b, None);
    let (status, body) = h.call(Method::POST, &path, &h.b, Some(h.b.admin), body).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// R2: a batch and a reactivation cannot interleave. The batch holds the tenant row; the status
/// change waits for it, then meets the unverified run (R20).
#[sqlx::test(migrations = false)]
async fn a_reactivation_waits_for_the_batch(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    define(&h, "orders", json!([{"name": "title", "type": "STRING"}])).await;
    let import = Import::claimed(&h, &["orders"]).await;
    let mut admin = h.tdb.admin().await;
    // Holds the batch at its first receipt, after it took the tenant row.
    let mut hold = admin.begin().await.unwrap();
    sqlx::query("LOCK TABLE legacy_migration_identity IN SHARE MODE")
        .execute(&mut *hold)
        .await
        .unwrap();
    let rows = vec![import.row("orders", json!({"title": "one"}), audit(None))];
    let mut batch = std::pin::pin!(import.batch(0, 1, rows));
    assert!(
        tokio::time::timeout(Duration::from_millis(500), &mut batch)
            .await
            .is_err()
    );
    let mut change = std::pin::pin!(status_of_b(&h, "ACTIVE"));
    assert!(
        tokio::time::timeout(Duration::from_secs(1), &mut change).await.is_err(),
        "the status change waits"
    );
    hold.rollback().await.unwrap();
    let (batch, change) = tokio::join!(batch, change);
    batch.unwrap();
    assert_eq!(change, (StatusCode::CONFLICT, "IMPORT_IN_PROGRESS".to_owned()));
    assert_eq!(import.cursor().await, 1);

    // The other way round: once the status has changed, no batch is written.
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE tenant SET status = 'ACTIVE' WHERE id = $1")
        .bind(h.b.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    let rows = vec![import.row("orders", json!({"title": "two"}), audit(None))];
    let refused = import.batch(1, 2, rows).await;
    assert!(
        matches!(
            refused.as_ref().map_err(Box::as_ref),
            Err(MigrationError::Refused("TARGET_NOT_SUSPENDED"))
        ),
        "{refused:?}"
    );
    assert_eq!(import.stored("orders").await.len(), 1);
}

/// R11, R12: the source's author and dates are stored, nothing is published, and the row's own
/// checks still run.
#[sqlx::test(migrations = false)]
async fn import_keeps_author_and_dates(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let fields = json!([{"name": "title", "type": "STRING", "required": true}, {"name": "code", "type": "STRING", "unique": true},
        {"name": "previous", "type": "LOOKUP", "reference": {"collection": "orders"}}]);
    define(&h, "orders", fields).await;
    let import = Import::claimed(&h, &["orders"]).await;
    let events = record_events(&h, h.b.uuid()).await.len();
    let row = |body: Value, author| import.row("orders", body, audit(author));
    let rows = vec![
        row(json!({"title": "one", "code": "a"}), Some(member)),
        row(json!({"title": "two", "code": "b"}), None),
    ];
    import.batch(0, 2, rows).await.unwrap();
    let stored = import.stored("orders").await;
    assert_eq!(stored.len(), 2);
    for row in &stored {
        let instant = |field: &str| row[field].as_str().unwrap().parse::<jiff::Timestamp>().unwrap();
        assert_eq!(instant("createdAt"), audit(None).created_at);
        assert_eq!(instant("updatedAt"), audit(None).updated_at);
        let author = if row["title"] == "one" {
            json!(member)
        } else {
            Value::Null
        };
        assert_eq!((&row["createdBy"], &row["updatedBy"]), (&author, &Value::Null));
    }
    let mut admin = h.tdb.admin().await;
    let queued: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!((queued, record_events(&h, h.b.uuid()).await.len()), (0, events));

    // Required, unique, type and reference checks are the engine's own; a refused batch leaves nothing.
    for body in [
        json!({"code": "c"}),
        json!({"title": "three", "code": "a"}),
        json!({"title": 3}),
        json!({"title": "three", "previous": Uuid::now_v7()}),
    ] {
        let rows = vec![row(json!({"title": "good"}), None), row(body.clone(), None)];
        let refused = import.batch(2, 4, rows).await;
        assert!(
            matches!(
                refused.as_ref().map_err(Box::as_ref),
                Err(MigrationError::Row { index: 1, .. })
            ),
            "{body}: {refused:?}"
        );
    }
    assert_eq!((import.stored("orders").await.len(), import.cursor().await), (2, 2));
}

/// R11: a row whose collection gives each member their own rows never loses its owner. A guest's
/// row has none to lose.
#[sqlx::test(migrations = false)]
async fn an_ownerless_row_blocks(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    define(&h, "orders", json!([{"name": "title", "type": "STRING"}])).await;
    let id = h.collection_id(&h.b, "orders").await;
    let path = api_path(&h.b, &format!("collections/{id}"));
    let body = json!({"data": {"type": "collections", "id": id,
        "attributes": {"ownerField": "createdBy", "ownerScope": "ALL"}}});
    let (status, body) = h.call(Method::PATCH, &path, &h.b, Some(h.b.admin), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let import = Import::claimed(&h, &["orders"]).await;
    let rows = vec![
        import.row("orders", json!({"title": "owned"}), audit(Some(h.b.admin))),
        import.row("orders", json!({"title": "lost"}), audit(None)),
    ];
    let refused = import.batch(0, 2, rows).await;
    assert!(
        matches!(
            refused.as_ref().map_err(Box::as_ref),
            Err(MigrationError::Refused("OWNER_MISSING"))
        ),
        "{refused:?}"
    );
    assert_eq!((import.stored("orders").await.len(), import.cursor().await), (0, 0));
    let mut guest = import.row("orders", json!({"title": "a guest's"}), audit(None));
    guest.anonymous = true;
    import.batch(0, 1, vec![guest]).await.unwrap();
    assert_eq!(import.stored("orders").await[0]["createdBy"], Value::Null);
}

/// R13: `verify` waits for the reindex of a parent whose rollup was rebuilt, not only for the
/// imported collection's own.
#[sqlx::test(migrations = false)]
async fn verify_waits_for_the_parents_reindex(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    define(&h, "invoices", json!([{"name": "title", "type": "STRING"}])).await;
    let lines = json!([
        {"name": "invoice", "type": "MASTER_DETAIL", "required": true, "reference": {"collection": "invoices"}},
        {"name": "title", "type": "STRING"}, {"name": "amount", "type": "INTEGER"}]);
    define(&h, "invoice_lines", lines).await;
    let parent = h.collection_id(&h.b, "invoices").await;
    let field = json!({"data": {"type": "fields",
        "attributes": {"name": "total", "fieldType": "ROLLUP_SUMMARY", "rollup": {
            "childCollection": "invoice_lines", "relationshipField": "invoice", "function": "SUM", "field": "amount"}},
        "relationships": {"collectionId": {"data": {"type": "collections", "id": parent}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "fields"),
            &h.b,
            Some(h.b.admin),
            Some(field),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let import = Import::claimed(&h, &["invoice_lines"]).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE legacy_migration_run SET import_phase = 'DERIVED' WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    import.importer.finish_import(&import.plan).await.unwrap();
    for (done, pending) in [("invoice_lines", true), ("invoices", false)] {
        let changed = sqlx::query(
            "UPDATE search_reindex SET state = 'DONE' WHERE tenant_id = $1 AND collection_id = \
             (SELECT id FROM collection WHERE tenant_id = $1 AND name = $2)",
        )
        .bind(h.b.uuid())
        .bind(done)
        .execute(&mut admin)
        .await
        .unwrap();
        assert!(changed.rows_affected() > 0, "{done} is reindexed");
        assert_eq!(
            import.importer.derived_pending(&import.plan).await.unwrap(),
            pending,
            "{done}"
        );
    }
}

/// R14: a `writableBy: module` collection refuses everyone but its module; the converter writes
/// it, and only while the target has the module version the plan was made for.
#[sqlx::test(migrations = false)]
async fn a_module_collection_takes_converter_rows_only_at_the_planned_version(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let f = module_installs::Fixture::new(pool, connect, &[]).await;
    f.installed_mirror().await;
    let import = Import::claimed(&f.h, &["acc_mirror_items"]).await;
    let row = || import.row("acc_mirror_items", json!({}), audit(None));
    import.batch(0, 1, vec![row()]).await.unwrap();
    let mut admin = f.h.tdb.admin().await;
    let version = "UPDATE tenant_module SET version = $2 WHERE tenant_id = $1";
    for (installed, accepted) in [("1.0.1", false), ("1.0.0", true)] {
        sqlx::query(version)
            .bind(f.h.b.uuid())
            .bind(installed)
            .execute(&mut admin)
            .await
            .unwrap();
        let written = import.batch(1, 2, vec![row()]).await;
        match written.as_ref().map_err(Box::as_ref) {
            Ok(()) => assert!(accepted, "{installed}"),
            Err(MigrationError::Refused("TARGET_CHANGED")) => assert!(!accepted, "{installed}"),
            Err(error) => panic!("{installed}: {error:?}"),
        }
    }
    assert_eq!(import.stored("acc_mirror_items").await.len(), 2);
}
