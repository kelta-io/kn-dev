//! What creating a tenant costs the database (kn-dev spec ops/tenant-provisioning): every statement
//! sqlx runs, counted by shape.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};

use super::{Fixture, new_tenant};

/// Shape → (runs, seconds).
type Counts = BTreeMap<String, (usize, f64)>;

/// Counts the statements of the thread it is the default of, by shape.
#[derive(Clone, Default)]
struct Statements(Arc<Mutex<Counts>>);

#[derive(Default)]
struct Statement {
    summary: String,
    sql: String,
    seconds: f64,
}

impl Visit for Statement {
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "summary" => self.summary = value.to_owned(),
            "db.statement" => self.sql = value.to_owned(),
            _ => {}
        }
    }
    fn record_f64(&mut self, field: &Field, value: f64) {
        if field.name() == "elapsed_secs" {
            self.seconds = value;
        }
    }
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.record_str(field, &format!("{value:?}"));
    }
}

impl<S: tracing::Subscriber> Layer<S> for Statements {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        if event.metadata().target() != "sqlx::query" {
            return;
        }
        let mut statement = Statement::default();
        event.record(&mut statement);
        let sql = if statement.sql.trim().is_empty() {
            statement.summary
        } else {
            statement.sql
        };
        // The first words name the statement and its table; the rest is columns.
        let shape: String = sql
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(90)
            .collect();
        let mut counts = self.0.lock().unwrap();
        let entry = counts.entry(shape).or_default();
        entry.0 += 1;
        entry.1 += statement.seconds;
    }
}

impl Statements {
    fn total(&self) -> usize {
        self.0.lock().unwrap().values().map(|(runs, _)| runs).sum()
    }

    /// The shapes, most run first.
    fn report(&self) -> String {
        let mut shapes: Vec<_> = self.0.lock().unwrap().clone().into_iter().collect();
        shapes.sort_by_key(|(_, (runs, _))| std::cmp::Reverse(*runs));
        shapes
            .iter()
            .map(|(shape, (runs, seconds))| format!("{runs:>6} {:>9.1} ms  {shape}\n", seconds * 1000.0))
            .collect()
    }
}

/// The most statements one new tenant may take. It takes about 200: a few per collection type and
/// package, none per row. A write added per row passes this by far.
const MAX_STATEMENTS: usize = 300;

/// B1-B4: a provision's statements do not grow with the rows it installs.
#[sqlx::test(migrations = false)]
async fn a_new_tenant_takes_a_bounded_number_of_statements(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    // The first provision also loads what a process reads once.
    f.provision(new_tenant("warm")).await.unwrap();
    let statements = Statements::default();
    {
        let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(statements.clone()));
        f.provision(new_tenant("counted")).await.unwrap();
    }
    let (total, report) = (statements.total(), statements.report());
    assert!(total > 0, "sqlx's statement events were counted");
    assert!(total <= MAX_STATEMENTS, "{total} statements:\n{report}");
}

/// R7: every package record a tenant holds has its provenance and exactly one version, `CREATED`
/// by the platform, with each field's id; only the shared records (Part A) are left out.
#[sqlx::test(migrations = false)]
async fn installed_rows_history_and_provenance_are_unchanged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (tenant, _) = f.provision(new_tenant("counted")).await.unwrap();
    let mut admin = f.tdb.admin().await;
    let mut expected = BTreeMap::new();
    for package in f.registry.content_packages() {
        for file in &package.records {
            let collection = f.registry.get(&file.collection).unwrap();
            if !collection.shares_package_rows() && !file.records.is_empty() {
                let held = expected
                    .entry((package.key().to_owned(), file.collection.clone()))
                    .or_insert(0);
                *held += i64::try_from(file.records.len()).unwrap();
            }
        }
    }
    let recorded: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT package_key, resource_type, count(*) FROM package_resource \
         WHERE tenant_id = $1 AND ownership = 'CREATED' AND content_hash IS NOT NULL GROUP BY 1, 2",
    )
    .bind(tenant.as_uuid())
    .fetch_all(&mut admin)
    .await
    .unwrap();
    let recorded: BTreeMap<_, _> = recorded.into_iter().map(|(p, c, n)| ((p, c), n)).collect();
    assert_eq!(recorded, expected);

    // Each tracked record, and each definition row, has the one version a single write gives it.
    let versions: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT c.name, count(*), count(*) FILTER (WHERE v.version_number = 1 AND v.change_type = 'CREATED' \
             AND v.change_source = 'SYSTEM' AND v.changed_by IS NULL AND v.snapshot <> '{}'::jsonb \
             AND jsonb_array_length(v.changed_fields) > 0 \
             AND v.field_ids = (SELECT jsonb_object_agg(f.name, f.id) FROM field f \
                                WHERE f.tenant_id = v.tenant_id AND f.collection_id = v.collection_id)) \
         FROM record_version v JOIN collection c ON c.tenant_id = v.tenant_id AND c.id = v.collection_id \
         WHERE v.tenant_id = $1 GROUP BY 1",
    )
    .bind(tenant.as_uuid())
    .fetch_all(&mut admin)
    .await
    .unwrap();
    let versions: BTreeMap<String, (i64, i64)> =
        versions.into_iter().map(|(c, all, sound)| (c, (all, sound))).collect();
    for ((_, name), records) in &expected {
        if core_metadata::history::tracked(f.registry.get(name).unwrap()) {
            let (all, sound) = versions.get(name).copied().unwrap_or_default();
            assert_eq!(all, sound, "{name}");
            assert!(all >= *records, "{name}: {all} versions of {records} records");
        }
    }
    let definitions: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM collection WHERE tenant_id = $1), (SELECT count(*) FROM field WHERE tenant_id = $1)",
    )
    .bind(tenant.as_uuid())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(versions["collections"], (definitions.0, definitions.0));
    assert_eq!(versions["fields"], (definitions.1, definitions.1));
}

/// C1-C3: a new tenant's outbox holds the events that announce it and none per installed row; the
/// quiet install refuses a tenant that already has a package.
#[sqlx::test(migrations = false)]
async fn a_new_tenant_emits_no_event_per_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (tenant, _) = f.provision(new_tenant("quiet")).await.unwrap();
    let mut admin = f.tdb.admin().await;
    let kinds: Vec<(String, i64)> =
        sqlx::query_as("SELECT kind, count(*) FROM outbox WHERE tenant_id = $1 GROUP BY 1 ORDER BY 1")
            .bind(tenant.as_uuid())
            .fetch_all(&mut admin)
            .await
            .unwrap();
    let of = |name: &str| {
        let prefix = format!("kn.config.{name}.changed.");
        kinds
            .iter()
            .filter(|(kind, _)| kind.starts_with(&prefix))
            .map(|(_, n)| n)
            .sum::<i64>()
    };
    assert_eq!(of("tenants"), 1, "{kinds:?}");
    assert_eq!(of("authz-generations"), 1, "{kinds:?}");
    for installed in ["collections", "fields", "profiles", "permissions", "ui-routes"] {
        assert_eq!(of(installed), 0, "{installed}: {kinds:?}");
    }

    let loader = core_metadata::loader::Loader::new(f.registry.clone(), f.emitter.clone());
    let mut tx = f.db.begin_platform("test: installed already").await.unwrap();
    let refused = loader.install_into_new(&mut tx, tenant).await.unwrap_err();
    assert!(refused.to_string().contains("already has a package"), "{refused}");
}
