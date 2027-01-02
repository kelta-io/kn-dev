//! `kn-core migrate`: the one schema and stream writer (spec p1/02, migrate contract; spec
//! p1/05, C15). It reads only the `DATABASE_*` and `NATS_*` values, and the optional issuer base
//! `KELTA_AUTH_ISSUER_URI` for the reserved slugs (spec p1/10 Q7), checks the role contract,
//! applies `migrations/` as `kn_platform` and runs the post-migrate steps: `provision-streams`
//! (the core streams and KV buckets), then the database steps. It never binds a listener. Compose runs it as a one-shot service that
//! `serve` waits for; Kubernetes runs it as the PreSync Job.

use std::fmt::Display;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use kn_config::{DatabaseBootstrap, EXIT_CONFIG, NatsBootstrap, ServiceVars};
use kn_db::migrate::{Failures, Migrations, Step};
use kn_nats::buckets::CORE_BUCKETS;
use kn_nats::streams::{Provisioned, StreamValues};

use crate::streams::STREAMS;
use kn_nats::{Nats, NatsError, NatsOptions, StreamDecl};
use kn_service::BuildInfo;

use crate::tenancy::CoreSegments;
use crate::{BUILD, schema};

pub(crate) mod org_tree;
mod retired_module_ui;
mod unknown_icons;
mod value_formats;

pub use retired_module_ui::{STEP as RETIRE_MODULE_UI, step as retire_module_ui_step};
pub use unknown_icons::{STEP as CLEAR_UNKNOWN_ICONS, step as clear_unknown_icons_step};
pub use value_formats::{STEP as DOCUMENT_VALUE_FORMATS, step as document_value_formats_step};

/// Name of the step that creates or updates the core streams.
pub const PROVISION_STREAMS: &str = "provision-streams";

/// How long `provision-streams` waits for NATS before it fails the job.
const NATS_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// How long the job's NATS connection may take to close.
const NATS_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

/// The post-migrate steps, in order, on the NATS servers of `nats` with a connection named
/// `binary`: [`PROVISION_STREAMS`], then [`database_steps`] with `segments`. Spec p1/03's
/// `load-core-metadata-package` runs after the streams exist.
pub fn steps(nats: kn_config::Nats, binary: &'static str, segments: CoreSegments) -> Vec<Step> {
    let mut steps = vec![provision_streams(nats, binary)];
    steps.extend(database_steps(segments));
    steps
}

/// The steps that need only the database, each in its own transactions: kn-dev spec p8/09 R1a's
/// [`crate::collections::SYSTEM_NAMES_STEP`] (no tenant's user collection takes a system
/// collection's name), then slice p1/03's
/// [`core_metadata::loader::STEP`], which installs the core package into every tenant, then
/// spec p2/18's [`crate::quota::REMOVE_API_CALL_TIER_SEEDS`], then kn-dev spec p4/16's
/// [`crate::settings::REMOVE_MODULE_UI_SETTINGS`] (C4), then kn-dev spec ops/ui-ledger's
/// [`crate::settings::REMOVE_THEME_APPEARANCE`] (C3, one `TenantTx` per tenant), then
/// spec p4/01's [`crate::module_seed::SEED_STEP`] (the seeded module versions, then their packages'
/// platform content),
/// [`crate::edge::ROUTES_STEP`] and [`crate::edge::POLICIES_STEP`] (one `PlatformTx` each), then
/// slice p1/07's [`core_storage::reconcile::STEP`] (one `TenantTx` per tenant), then kn-dev spec
/// p9/11's [`crate::node_usage::BUILD_QUOTA_METERS`] (R34: a quota's counter never built), then slice
/// p1/08's [`crate::collections::RESERVED_NAMES_STEP`], then kn-dev spec p8/14's
/// [`CLEAR_UNKNOWN_ICONS`] (C2: every stored icon member outside the set removed, one `PlatformTx`
/// per tenant), then kn-dev spec p8/45's [`DOCUMENT_VALUE_FORMATS`] (R20: every stored format of a
/// document or form template as `value-format.v1`, one `PlatformTx` per tenant), then slice
/// p1/06's [`crate::tenancy::WARN_EDGE_SEGMENTS`] over `segments` (with the issuer base `migrate`
/// read, spec p1/10 Q7), then spec p4/06's [`crate::tenancy::WARN_UI_ROUTE_SEGMENTS`] (a
/// `ui-routes` row under a reserved first segment, C9), kn-dev spec p4/16's
/// [`crate::edge::RETIRE_ISOLATED_UI_STEP`] (C13: the stored edge settings without isolated
/// module UI) and
/// [`crate::edge::WARN_MODULE_PROFILE_STEP`] (a stored `edge.response-headers` without the
/// `module` profile, C11) and kn-dev spec p6/04's [`crate::edge::WARN_SHELL_CONNECT_ORIGINS_STEP`] (a stored
/// `shell` profile without `{connectOrigins}`, C16), which only warn, then spec p2/32's [`crate::collections::ENQUEUE_SEARCH_REINDEX`].
/// Later slices append theirs here.
pub fn database_steps(segments: CoreSegments) -> Vec<Step> {
    vec![
        // Kn-dev spec p8/09 R1a: before the package load, so it never installs over a collision.
        crate::collections::system_names_step(Arc::new(print_line)),
        load_core_metadata_package(),
        // Kn-dev spec p9/01 R8, C6: after the package load, which brings the `root` type.
        org_tree::create_roots_step(Arc::new(print_line)),
        // Kn-dev spec p9/02 R4: after the roots.
        org_tree::create_root_assignments_step(Arc::new(print_line)),
        org_tree::rewrite_isolation_step(Arc::new(print_line)),
        crate::quota::remove_api_call_tier_seeds_step(),
        crate::settings::remove_module_ui_settings_step(),
        crate::settings::remove_theme_appearance_step(),
        crate::module_seed::seed_step(Arc::new(print_line)),
        crate::edge::routes_step(Arc::new(print_line)),
        crate::edge::policies_step(Arc::new(print_line)),
        crate::collections::codec_columns_step(Arc::new(print_line)),
        crate::collections::reconcile_step(Arc::new(print_line)),
        // Kn-dev spec p9/11 R34: after reconcile, so every counted table exists.
        crate::node_usage::build_quota_meters_step(Arc::new(print_line)),
        crate::collections::reserved_names_step(Arc::new(print_line)),
        // Kn-dev spec p8/14 C2: after the package load, so built-in rows hold set names.
        clear_unknown_icons_step(Arc::new(print_line)),
        // Kn-dev spec p8/45 R20: after the package load, which brings the packaged rows' new formats.
        document_value_formats_step(Arc::new(print_line)),
        crate::tenancy::warn_edge_segments(segments),
        crate::tenancy::warn_ui_route_segments(),
        crate::edge::retire_isolated_ui_step(),
        crate::edge::warn_module_profile_step(),
        crate::edge::warn_shell_connect_origins_step(),
        crate::collections::enqueue_search_reindex_step(Arc::new(print_line)),
    ]
}

/// The step that applies the core package (spec p1/03 → Loader contract). Its report goes to
/// stdout as JSON lines; logs go to stderr. An embedded package that fails its checks fails the
/// step with every problem.
pub fn load_core_metadata_package() -> Step {
    match crate::wiring::registry() {
        Ok(registry) => core_metadata::loader::step(Arc::new(registry), Arc::new(print_line)),
        Err(problems) => Step::new(core_metadata::loader::STEP, move |_db| {
            let problems = problems.clone();
            Box::pin(async move {
                let mut failures = Failures::new();
                for problem in problems {
                    failures.push(problem);
                }
                failures.into_result()
            })
        }),
    }
}

/// One report line on stdout.
fn print_line(line: &str) {
    use std::io::Write as _;
    let mut out = std::io::stdout().lock();
    if let Err(error) = writeln!(out, "{line}") {
        tracing::error!(%error, "write the migrate report");
    }
}

/// Creates the missing core streams and KV buckets and updates the mutable fields of the others;
/// an immutable mismatch (storage, retention) fails the job, naming the stream or bucket and both
/// values (C15; spec p1/10 → Revocation view: the bucket `KN_REVOCATIONS`).
pub fn provision_streams(nats: kn_config::Nats, binary: &'static str) -> Step {
    Step::new(PROVISION_STREAMS, move |db| {
        let nats = nats.clone();
        Box::pin(async move {
            let registry = core_settings::layers::job_registry(db).await;
            let audit = crate::settings::audit_stream(&registry);
            let values = crate::settings::stream_values(registry);
            provision(&nats, binary, values, audit)
                .await
                .map(drop)
                .map_err(|e| failure(&e))
        })
    })
}

/// Connects as `binary`, provisions `STREAMS` (spec p3/09 C4 adds `KELTA_EVENTS`) with `values`, then `CORE_BUCKETS` (their
/// values are fixed in code), and closes the connection. The outcomes name each stream, then each
/// bucket. `migrate` and `kn-core streams sync` run it with the platform values of
/// `events.stream.<slug>.*` (spec p1/04, Q33: [`crate::settings::stream_values`]). A failed
/// stream still lets the buckets be provisioned; every failure is reported.
pub async fn provision(
    nats: &kn_config::Nats,
    binary: &'static str,
    values: impl Fn(&StreamDecl) -> StreamValues,
    audit: crate::settings::AuditStream,
) -> Result<Vec<Provisioned>, NatsError> {
    let connection = Nats::connect(nats, binary, NatsOptions::default())?;
    connection.wait_connected(NATS_CONNECT_TIMEOUT).await?;
    let streams = kn_nats::streams::provision(&connection, &STREAMS, &values).await;
    // Spec p2/11: `KN_AUDIT` is a no-expiry WorkQueue stream with its own declaration.
    let audited = kn_nats::streams::audit::provision(&connection, audit.max_bytes, audit.duplicate_window).await;
    // Kn-dev spec p4/05 C9: `KN_MODULE_DELIVERIES` is a WorkQueue stream with its own declaration.
    let delivering =
        kn_nats::streams::deliveries::provision(&connection, values(&kn_nats::streams::KN_MODULE_DELIVERIES)).await;
    let streams = match (streams, audited, delivering) {
        (Ok(mut done), Ok(audit), Ok(deliveries)) => {
            done.push(audit);
            done.push(deliveries);
            Ok(done)
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
    };
    // Spec p2/32 §9.5: the search consumer's durable starts at "new", so it exists before
    // `enqueue-search-reindex` runs and no record write falls between them.
    let streams = match streams {
        Ok(done) => match search_durable(&connection).await {
            // Spec p3/09 C4, p3/07 C3: the flow consumers' durables start at "new" too.
            Ok(()) => match flow_events_durable(&connection).await {
                Ok(()) => match flow_records_durable(&connection).await {
                    // Kn-dev spec p4/05 C6: the module fan-out's durables start at "new" too.
                    Ok(()) => match record_entries_durable(&connection).await {
                        Ok(()) => fanout_durables(&connection).await.map(|()| done),
                        Err(error) => Err(error),
                    },
                    Err(error) => Err(error),
                },
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    };
    let buckets = kn_nats::buckets::provision(&connection, &CORE_BUCKETS).await;
    if let Err(error) = connection.drain(NATS_DRAIN_TIMEOUT).await {
        tracing::warn!(%error, "NATS drain failed");
    }
    let (streams, buckets) = match (streams, buckets) {
        (Ok(streams), Ok(buckets)) => (streams, buckets),
        (Err(error), Ok(_)) | (Ok(_), Err(error)) => return Err(error),
        (Err(streams), Err(buckets)) => return Err(NatsError::Stream(format!("{streams}; {buckets}"))),
    };
    for outcome in &streams {
        tracing::info!(?outcome, "stream provisioned");
    }
    for outcome in &buckets {
        tracing::info!(?outcome, "bucket provisioned");
    }
    let mut done = streams;
    done.extend(buckets);
    Ok(done)
}

/// The handler of a durable `migrate` only creates: it never runs.
struct Unused;

impl kn_nats::work::WorkHandler for Unused {
    fn handle<'a>(
        &'a self,
        _message: &'a kn_nats::work::WorkMessage,
    ) -> futures::future::BoxFuture<'a, Result<(), kn_nats::work::WorkFailure>> {
        Box::pin(async {
            Err(kn_nats::work::WorkFailure::Transient(
                "migrate does not consume".to_owned(),
            ))
        })
    }

    fn dead_letter<'a>(
        &'a self,
        _letter: &'a kn_nats::work::DeadLetter,
    ) -> futures::future::BoxFuture<'a, Result<(), String>> {
        Box::pin(async { Err("migrate does not consume".to_owned()) })
    }
}

/// Creates the search consumer's durable on `KELTA_RECORDS`, or updates it in place.
async fn search_durable(connection: &Nats) -> Result<(), NatsError> {
    let work = kn_nats::work::Work::new(
        connection,
        core_search::consumer::SUBSCRIPTION,
        Arc::new(Unused),
        kn_nats::work::WorkSettings::default(),
    );
    work.durable().await.map(drop)
}

/// Creates the module fan-out's durables on `KELTA_RECORDS` and `KELTA_EVENTS`, or updates them in
/// place (kn-dev spec p4/05 C6).
async fn fanout_durables(connection: &Nats) -> Result<(), NatsError> {
    for subscription in [crate::module_fanout::RECORDS, crate::module_fanout::EVENTS] {
        kn_nats::work::Work::new(
            connection,
            subscription,
            Arc::new(Unused),
            kn_nats::work::WorkSettings::default(),
        )
        .durable()
        .await?;
    }
    Ok(())
}

/// Creates the flow events consumer's durable on `KELTA_EVENTS`, or updates it in place.
async fn flow_events_durable(connection: &Nats) -> Result<(), NatsError> {
    let work = kn_nats::work::Work::new(
        connection,
        crate::flow_events::SUBSCRIPTION,
        Arc::new(Unused),
        kn_nats::work::WorkSettings::default(),
    );
    work.durable().await.map(drop)
}

/// Creates the flow record consumer's durable on `KELTA_RECORDS`, or updates it in place.
async fn flow_records_durable(connection: &Nats) -> Result<(), NatsError> {
    let work = kn_nats::work::Work::new(
        connection,
        crate::flow_records::SUBSCRIPTION,
        Arc::new(Unused),
        kn_nats::work::WorkSettings::default(),
    );
    work.durable().await.map(drop)
}

/// Creates the record entry cleanup's durable on `KELTA_RECORDS` (kn-dev spec p8/25 R6).
async fn record_entries_durable(connection: &Nats) -> Result<(), NatsError> {
    let work = kn_nats::work::Work::new(
        connection,
        crate::record_entries::SUBSCRIPTION,
        Arc::new(Unused),
        kn_nats::work::WorkSettings::default(),
    );
    work.durable().await.map(drop)
}

fn failure(error: &impl Display) -> Failures {
    let mut failures = Failures::new();
    failures.push(error.to_string());
    failures
}

/// The `migrate` subcommand: exit `0` when everything succeeded, `1` otherwise, `78` on a
/// config problem (every bad `DATABASE_*`, `NATS_*` and `KELTA_AUTH_ISSUER_URI` value at once).
pub fn main() -> ExitCode {
    run(BUILD, vec![schema::migrations()], |nats, segments| {
        steps(nats, BUILD.name, segments)
    })
}

/// A migrate job that reads the `DATABASE_*` and `NATS_*` values and the optional issuer base
/// `KELTA_AUTH_ISSUER_URI` ([`crate::config`], for the reserved slugs only: spec p1/10 Q7),
/// applies `migrations` and runs the steps `steps` builds on the NATS servers read and the
/// [`CoreSegments`] of that issuer base. `kn-core migrate` runs it; a binary that also runs other
/// services (the all-in-one `kn migrate`) calls [`run_with`].
pub fn run(
    binary: BuildInfo,
    migrations: Vec<Migrations>,
    steps: impl FnOnce(kn_config::Nats, CoreSegments) -> Vec<Step>,
) -> ExitCode {
    run_with(binary, migrations, steps, &[crate::config::VARS])
}

/// [`run`] in a binary whose other services read `KN_*` variables of their own (spec p1/09a
/// §9 item 1): the config read accepts the names `declared` lists, so `kn migrate` starts in a
/// container that holds kn-identity's (`[kn_identity::config::VARS]`). Every other unknown `KN_*`
/// name is still refused.
pub fn run_with(
    binary: BuildInfo,
    migrations: Vec<Migrations>,
    steps: impl FnOnce(kn_config::Nats, CoreSegments) -> Vec<Step>,
    declared: &[ServiceVars],
) -> ExitCode {
    let (nats, issuer) = match (NatsBootstrap::from_env(), crate::config::issuer_from_env()) {
        (Ok(bootstrap), Ok(issuer)) => (bootstrap.nats, issuer),
        (nats, issuer) => {
            if let Err(database_errors) = DatabaseBootstrap::from_env_with(declared) {
                crate::cli::config_errors(&database_errors);
            }
            if let Err(nats_errors) = nats {
                crate::cli::config_errors(&nats_errors);
            }
            if let Err(issuer_errors) = issuer {
                crate::cli::config_errors(&issuer_errors);
            }
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    let segments = CoreSegments::new(issuer.as_ref().map(crate::config::IssuerBase::path));
    // Kn-dev spec p4/07 C28: the steps build the registry from the registry's distribution set, as
    // serve does; a database without the schema yet leaves core's index.
    if let Ok(database) = DatabaseBootstrap::from_env_with(declared)
        && let Err(code) = crate::cli::load_distribution(&database.database)
    {
        return code;
    }
    kn_db::migrate::main_with_declared(
        binary.name,
        binary.version,
        migrations,
        steps(nats, segments),
        Box::new(|database| Box::pin(core_settings::timeouts::migrate_options(database))),
        declared,
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use kn_config::{Bootstrap, DatabaseBootstrap};
    use kn_db::DbOptions;
    use kn_db::migrate::{Failures, MigrateError, Report, check_schema, run};
    use kn_db::testing::TestDatabase;
    use sqlx::migrate::MigrateError as SqlxMigrateError;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use super::*;
    use crate::schema::MIGRATE_COMMAND;
    use crate::testing::{bare_nats, migrated};

    async fn migrate(database: &kn_config::Database, steps: &[Step]) -> Result<Report, MigrateError> {
        run(database, &[schema::migrations()], steps, &DbOptions::default()).await
    }

    fn embedded_versions() -> Vec<i64> {
        schema::migrations().versions().map(|(v, _)| v).collect()
    }

    #[sqlx::test(migrations = false)]
    async fn empty_database_migrates_to_head(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let report = migrate(&tdb.database(), &database_steps(CoreSegments::new(None)))
            .await
            .unwrap();
        let applied: Vec<i64> = report.applied.iter().map(|(_, v, _)| *v).collect();
        assert_eq!(applied, embedded_versions());
        assert!(report.applied.iter().all(|(repo, _, _)| *repo == "core"));
        check_schema(&tdb.db(), &schema::migrations(), MIGRATE_COMMAND)
            .await
            .unwrap();

        let again = migrate(&tdb.database(), &database_steps(CoreSegments::new(None)))
            .await
            .unwrap();
        assert!(
            again.applied.is_empty(),
            "a second run applies nothing (R16): {again:?}"
        );
    }

    /// C18: a superuser or BYPASSRLS app role would void RLS, so migrate refuses it before it
    /// touches the schema.
    #[sqlx::test(migrations = false)]
    async fn refuses_superuser_and_bypassrls_app_role(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let error = migrate(&tdb.superuser_database(), &[]).await.unwrap_err();
        assert!(matches!(error, MigrateError::RoleContract(_)), "{error:?}");
        assert!(error.lines().iter().any(|l| l.contains("is a superuser")), "{error}");

        let mut admin = tdb.admin().await;
        sqlx::raw_sql(
            "DROP ROLE IF EXISTS kn_core_test_bypassrls; \
             CREATE ROLE kn_core_test_bypassrls LOGIN NOINHERIT BYPASSRLS PASSWORD 'kn-core-test'; \
             GRANT kn_platform TO kn_core_test_bypassrls; \
             GRANT kn_org_root TO kn_core_test_bypassrls",
        )
        .execute(&mut admin)
        .await
        .unwrap();
        let bypass = tdb.database_as("kn_core_test_bypassrls", "kn-core-test");
        let error = migrate(&bypass, &[]).await.unwrap_err();
        assert_eq!(
            error.lines(),
            ["role contract: the app role kn_core_test_bypassrls has BYPASSRLS; it must be NOBYPASSRLS"]
        );
        sqlx::raw_sql("DROP ROLE kn_core_test_bypassrls")
            .execute(&mut admin)
            .await
            .unwrap();

        let tables: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = 'public' AND c.relkind = 'r'",
        )
        .fetch_one(&mut admin)
        .await
        .unwrap();
        assert_eq!(tables, 0, "nothing is migrated");
    }

    /// R15: a step that checks many items reports every failure, then fails; migrate exits 1.
    #[sqlx::test(migrations = false)]
    async fn step_collects_all_failures_then_fails(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let check = Step::new("check every tenant", |_db| {
            Box::pin(async move {
                let mut failures = Failures::new();
                for tenant in ["acme", "globex", "initech"] {
                    if tenant != "globex" {
                        failures.push(format!("{tenant}: package missing"));
                    }
                }
                failures.into_result()
            })
        });
        let error = migrate(&tdb.database(), &[check]).await.unwrap_err();
        assert_eq!(
            error.lines(),
            [
                "step check every tenant: acme: package missing",
                "step check every tenant: initech: package missing",
            ]
        );
    }

    /// R17: a migration file changed after it was applied fails the job.
    #[sqlx::test(migrations = false)]
    async fn tampered_checksum_fails(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        sqlx::query("UPDATE _kn_migrations_core SET checksum = '\\x00'::bytea WHERE version = 1")
            .execute(&mut admin)
            .await
            .unwrap();
        let error = migrate(&tdb.database(), &database_steps(CoreSegments::new(None)))
            .await
            .unwrap_err();
        assert!(
            matches!(
                &error,
                MigrateError::Migrate {
                    repo: "core",
                    source: SqlxMigrateError::VersionMismatch(1)
                }
            ),
            "{error:?}"
        );
        let behind = check_schema(&tdb.db(), &schema::migrations(), MIGRATE_COMMAND)
            .await
            .unwrap_err();
        assert_eq!(
            behind.to_string(),
            "schema behind: run `kn-core migrate` (checksum differs for 0001)"
        );
    }

    /// R19: an older release's migrate against a schema a newer release migrated changes
    /// nothing and succeeds; its serve is ready.
    #[sqlx::test(migrations = false)]
    async fn unknown_applied_version_is_accepted(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        sqlx::query(
            "INSERT INTO _kn_migrations_core (version, description, success, checksum, execution_time) \
             VALUES (9999, 'from a newer release', true, '\\x00'::bytea, 0)",
        )
        .execute(&mut admin)
        .await
        .unwrap();
        let report = migrate(&tdb.database(), &database_steps(CoreSegments::new(None)))
            .await
            .unwrap();
        assert!(report.applied.is_empty(), "{report:?}");
        check_schema(&tdb.db(), &schema::migrations(), MIGRATE_COMMAND)
            .await
            .unwrap();
    }

    /// C20: a partially applied migration leaves the history dirty; every later run refuses.
    #[sqlx::test(migrations = false)]
    async fn dirty_history_refuses(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        sqlx::query("UPDATE _kn_migrations_core SET success = false WHERE version = 1")
            .execute(&mut admin)
            .await
            .unwrap();
        for _ in 0..2 {
            let error = migrate(&tdb.database(), &database_steps(CoreSegments::new(None)))
                .await
                .unwrap_err();
            assert!(
                matches!(
                    &error,
                    MigrateError::Migrate {
                        source: SqlxMigrateError::Dirty(1),
                        ..
                    }
                ),
                "{error:?}"
            );
        }
    }

    /// Spec p1/02 C15, revised by spec p1/05: migrate needs only the `DATABASE_*` and `NATS_*`
    /// values; serve's config would refuse them.
    #[sqlx::test(migrations = false)]
    async fn needs_only_database_and_nats_values(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let (server, _nats) = bare_nats().await;
        let url = tdb.database().connect_url().expose().to_string();
        let vars = [("DATABASE_URL", url), ("NATS_URL", server.url())];
        assert!(
            Bootstrap::from_vars(vars.clone()).is_err(),
            "serve needs more than DATABASE_URL and NATS_URL"
        );
        let database = DatabaseBootstrap::from_vars(vars.clone()).unwrap().database;
        let nats = NatsBootstrap::from_vars(vars).unwrap().nats;
        let report = migrate(&database, &steps(nats, BUILD.name, CoreSegments::new(None)))
            .await
            .unwrap();
        assert_eq!(
            report.steps,
            [
                PROVISION_STREAMS,
                crate::collections::SYSTEM_NAMES_STEP,
                core_metadata::loader::STEP,
                org_tree::CREATE_ROOTS,
                org_tree::CREATE_ROOT_ASSIGNMENTS,
                org_tree::REWRITE_ISOLATION,
                crate::quota::REMOVE_API_CALL_TIER_SEEDS,
                crate::settings::REMOVE_MODULE_UI_SETTINGS,
                crate::settings::REMOVE_THEME_APPEARANCE,
                crate::module_seed::SEED_STEP,
                crate::edge::ROUTES_STEP,
                crate::edge::POLICIES_STEP,
                core_storage::codec_columns::STEP,
                core_storage::reconcile::STEP,
                crate::node_usage::BUILD_QUOTA_METERS,
                crate::collections::RESERVED_NAMES_STEP,
                CLEAR_UNKNOWN_ICONS,
                DOCUMENT_VALUE_FORMATS,
                crate::tenancy::WARN_EDGE_SEGMENTS,
                crate::tenancy::WARN_UI_ROUTE_SEGMENTS,
                crate::edge::RETIRE_ISOLATED_UI_STEP,
                crate::edge::WARN_MODULE_PROFILE_STEP,
                crate::edge::WARN_SHELL_CONNECT_ORIGINS_STEP,
                crate::collections::ENQUEUE_SEARCH_REINDEX
            ]
        );
    }

    const WARN_TENANT: &str = "00000000-0000-7000-8000-0000000004a6";

    /// Spec p4/06 C9: the step finds each `ui-routes` row whose first segment is reserved
    /// (`modules` now is), in every tenant, and migrate still succeeds: it only warns.
    #[sqlx::test(migrations = false)]
    async fn warns_on_ui_routes_under_a_reserved_segment(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        let tenant = uuid::Uuid::parse_str(WARN_TENANT).unwrap();
        sqlx::query(
            "INSERT INTO tenant (id, slug, data_schema, name, edition, status, updated_at) VALUES \
             ($1, 'tenant-a', 't_a', 'A', 'PROFESSIONAL', 'ACTIVE', now())",
        )
        .bind(tenant)
        .execute(&mut admin)
        .await
        .unwrap();
        for (name, path) in [
            ("acc.modules", "/modules/acc-billing"),
            ("acc.orders", "/orders"),
            ("acc.setup-modules", "/setup/modules"),
        ] {
            sqlx::query(
                "INSERT INTO ui_route (id, tenant_id, name, path, area, chrome, target, updated_at) \
                 VALUES (gen_random_uuid(), $1, $2, $3, 'app', 'app', '{\"kind\":\"view\",\"ref\":\"core.views\"}', now())",
            )
            .bind(tenant)
            .bind(name)
            .bind(path)
            .execute(&mut admin)
            .await
            .unwrap();
        }
        let found = crate::tenancy::ui_routes_on_reserved_segments(&tdb.db()).await.unwrap();
        let found: Vec<(&str, &str)> = found.iter().map(|r| (r.name.as_str(), r.path.as_str())).collect();
        assert_eq!(found, [("acc.modules", "/modules/acc-billing")]);
        let report = migrate(&tdb.database(), &[crate::tenancy::warn_ui_route_segments()])
            .await
            .unwrap();
        assert_eq!(report.steps, [crate::tenancy::WARN_UI_ROUTE_SEGMENTS]);
    }

    /// Spec p4/06 C11: a stored `edge.response-headers` value replaces the seeded profiles whole,
    /// so one without `module` is counted (and warned about); a platform with no stored value, or
    /// one that added the profile, is not.
    #[sqlx::test(migrations = false)]
    async fn warns_when_stored_response_headers_lack_the_module_profile(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
    ) {
        let tdb = migrated(pool, connect).await;
        let db = tdb.db();
        let lacking = || crate::edge::stored_response_headers_without_module_profile(&db);
        assert_eq!(
            lacking().await.unwrap(),
            0,
            "no stored value: the seeded default has the profile"
        );
        let mut admin = tdb.admin().await;
        sqlx::query(
            "INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
             VALUES (gen_random_uuid(), 'platform', 'edge.response-headers', $1::jsonb, now())",
        )
        .bind(r#"{"api":{"X-Frame-Options":"DENY"},"shell":{}}"#)
        .execute(&mut admin)
        .await
        .unwrap();
        assert_eq!(lacking().await.unwrap(), 1);
        let report = migrate(&tdb.database(), &[crate::edge::warn_module_profile_step()])
            .await
            .unwrap();
        assert_eq!(report.steps, [crate::edge::WARN_MODULE_PROFILE_STEP]);
        sqlx::query("UPDATE setting_platform_value SET value = value || $1::jsonb WHERE key = 'edge.response-headers'")
            .bind(r#"{"module":{"X-Content-Type-Options":"nosniff"}}"#)
            .execute(&mut admin)
            .await
            .unwrap();
        assert_eq!(lacking().await.unwrap(), 0);
    }

    /// Kn-dev spec p4/16 C4: the step deletes every stored platform and tier value of the four
    /// retired `modules.ui.*` settings, broadcasting each delete, and keeps every other value; a
    /// second run deletes nothing.
    #[sqlx::test(migrations = false)]
    async fn module_ui_settings_are_removed(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        let tier: uuid::Uuid = sqlx::query_scalar("SELECT id FROM tier ORDER BY code LIMIT 1")
            .fetch_one(&mut admin)
            .await
            .unwrap();
        for key in crate::settings::RETIRED_MODULE_UI_SETTINGS {
            sqlx::query(
                "INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
                 VALUES (gen_random_uuid(), 'platform', $1, '1024'::jsonb, now())",
            )
            .bind(key)
            .execute(&mut admin)
            .await
            .unwrap();
        }
        sqlx::query(
            "INSERT INTO setting_platform_value (id, scope, tier_id, key, value, updated_at) \
             VALUES (gen_random_uuid(), 'tier', $1, 'modules.ui.max-files', '10'::jsonb, now())",
        )
        .bind(tier)
        .execute(&mut admin)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
             VALUES (gen_random_uuid(), 'platform', 'modules.routes.max-response-bytes', '2048'::jsonb, now()) \
             ON CONFLICT DO NOTHING",
        )
        .execute(&mut admin)
        .await
        .unwrap();
        async fn count(admin: &mut sqlx::PgConnection, key: &str) -> i64 {
            sqlx::query_scalar("SELECT count(*) FROM setting_platform_value WHERE key LIKE $1")
                .bind(key)
                .fetch_one(admin)
                .await
                .unwrap()
        }
        assert_eq!(count(&mut admin, "modules.ui.%").await, 5);
        let kept = count(&mut admin, "modules.routes.max-response-bytes").await;
        let outbox_before: i64 = sqlx::query_scalar("SELECT count(*) FROM platform_outbox")
            .fetch_one(&mut admin)
            .await
            .unwrap();

        let report = migrate(&tdb.database(), &[crate::settings::remove_module_ui_settings_step()])
            .await
            .unwrap();
        assert_eq!(report.steps, [crate::settings::REMOVE_MODULE_UI_SETTINGS]);
        assert_eq!(count(&mut admin, "modules.ui.%").await, 0);
        assert_eq!(count(&mut admin, "modules.routes.max-response-bytes").await, kept);
        let outbox_after: i64 = sqlx::query_scalar("SELECT count(*) FROM platform_outbox")
            .fetch_one(&mut admin)
            .await
            .unwrap();
        assert_eq!(outbox_after - outbox_before, 5, "one ConfigChanged per deleted value");
        assert_eq!(crate::settings::remove_module_ui_settings(&tdb.db()).await.unwrap(), 0);
    }

    /// Kn-dev spec ops/ui-ledger C3: the step deletes a tenant's stored `ui.theme.appearance`,
    /// broadcasting the delete, and keeps the tenant's other values; a second run deletes nothing.
    #[sqlx::test(migrations = false)]
    async fn theme_appearance_is_removed(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        let tenant = uuid::Uuid::parse_str(WARN_TENANT).unwrap();
        sqlx::query(
            "INSERT INTO tenant (id, slug, data_schema, name, edition, status, updated_at) VALUES \
             ($1, 'tenant-a', 't_a', 'A', 'PROFESSIONAL', 'ACTIVE', now())",
        )
        .bind(tenant)
        .execute(&mut admin)
        .await
        .unwrap();
        for (key, value) in [
            ("ui.theme.appearance", r#""slate""#),
            ("ui.realtime.min-refetch-ms", "20000"),
        ] {
            sqlx::query(
                "INSERT INTO setting_value (id, tenant_id, scope, key, value, updated_at) \
                 VALUES (gen_random_uuid(), $1, 'tenant', $2, $3::jsonb, now())",
            )
            .bind(tenant)
            .bind(key)
            .bind(value)
            .execute(&mut admin)
            .await
            .unwrap();
        }
        async fn count(admin: &mut sqlx::PgConnection, key: &str) -> i64 {
            sqlx::query_scalar("SELECT count(*) FROM setting_value WHERE key = $1")
                .bind(key)
                .fetch_one(admin)
                .await
                .unwrap()
        }
        async fn outbox(admin: &mut sqlx::PgConnection, tenant: uuid::Uuid) -> i64 {
            sqlx::query_scalar("SELECT count(*) FROM outbox WHERE tenant_id = $1")
                .bind(tenant)
                .fetch_one(admin)
                .await
                .unwrap()
        }
        let before = outbox(&mut admin, tenant).await;

        let report = migrate(&tdb.database(), &[crate::settings::remove_theme_appearance_step()])
            .await
            .unwrap();
        assert_eq!(report.steps, [crate::settings::REMOVE_THEME_APPEARANCE]);
        assert_eq!(count(&mut admin, crate::settings::RETIRED_THEME_APPEARANCE).await, 0);
        assert_eq!(
            count(&mut admin, "ui.realtime.min-refetch-ms").await,
            1,
            "other values stay"
        );
        assert_eq!(outbox(&mut admin, tenant).await - before, 1, "the delete is broadcast");

        let report = migrate(&tdb.database(), &[crate::settings::remove_theme_appearance_step()])
            .await
            .unwrap();
        assert_eq!(report.steps, [crate::settings::REMOVE_THEME_APPEARANCE]);
        assert_eq!(
            outbox(&mut admin, tenant).await - before,
            1,
            "a second run deletes nothing"
        );
    }

    /// Kn-dev spec p4/16 C13: the step deletes the stored `edge.isolated-ui.origin` and rewrites
    /// a stored `edge.response-headers` without isolated module UI, broadcasting both; a second
    /// run changes nothing.
    #[sqlx::test(migrations = false)]
    async fn isolated_ui_settings_are_retired(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        sqlx::query(
            "INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
             VALUES (gen_random_uuid(), 'platform', 'edge.isolated-ui.origin', '\"https://ui.example.test\"'::jsonb, now())",
        )
        .execute(&mut admin)
        .await
        .unwrap();
        store_response_headers(
            &mut admin,
            r#"{"api":{},"isolated-ui":{"X-Content-Type-Options":"nosniff"},"shell":{"Content-Security-Policy":"default-src 'self'; frame-src {isolatedUiOrigin}"}}"#,
        )
        .await;
        let report = migrate(&tdb.database(), &[crate::edge::retire_isolated_ui_step()])
            .await
            .unwrap();
        assert_eq!(report.steps, [crate::edge::RETIRE_ISOLATED_UI_STEP]);
        let origins: i64 = sqlx::query_scalar("SELECT count(*) FROM setting_platform_value WHERE key = $1")
            .bind(crate::edge::ISOLATED_UI_ORIGIN)
            .fetch_one(&mut admin)
            .await
            .unwrap();
        assert_eq!(origins, 0);
        let headers: serde_json::Value = sqlx::query_scalar("SELECT value FROM setting_platform_value WHERE key = $1")
            .bind(crate::edge::RESPONSE_HEADERS)
            .fetch_one(&mut admin)
            .await
            .unwrap();
        assert_eq!(
            headers,
            serde_json::json!({"api": {}, "shell": {"Content-Security-Policy": "default-src 'self'; frame-src 'none'"}})
        );
        assert_eq!(crate::edge::retire_isolated_ui(&tdb.db()).await.unwrap(), 0);
    }

    async fn store_response_headers(admin: &mut sqlx::PgConnection, value: &str) {
        sqlx::query("DELETE FROM setting_platform_value WHERE key = 'edge.response-headers'")
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
             VALUES (gen_random_uuid(), 'platform', 'edge.response-headers', $1::jsonb, now())",
        )
        .bind(value)
        .execute(&mut *admin)
        .await
        .unwrap();
    }

    /// Kn-dev spec p6/04 C16: while a stored `edge.connect-origins` lists an origin, a stored
    /// `shell` profile with no `{connectOrigins}` is counted (and warned about); one with it, a
    /// value without a `shell` profile, none stored, or an empty origin list, is not.
    #[sqlx::test(migrations = false)]
    async fn warns_when_shell_profile_has_no_connect_origins(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let db = tdb.db();
        let lacking = || crate::edge::stored_shell_profiles_without_connect_origins(&db);
        let mut admin = tdb.admin().await;
        assert_eq!(lacking().await.unwrap(), 0, "no stored value: the seeded shell has it");
        store_response_headers(
            &mut admin,
            r#"{"shell":{"Content-Security-Policy":"default-src 'self'; connect-src 'self' {issuerOrigin}"}}"#,
        )
        .await;
        assert_eq!(
            lacking().await.unwrap(),
            0,
            "edge.connect-origins unset: nothing to warn about"
        );
        set_connect_origins(&mut admin, "[]").await;
        assert_eq!(lacking().await.unwrap(), 0, "an empty list: nothing to warn about");
        set_connect_origins(&mut admin, r#"["https://files.example.test"]"#).await;
        assert_eq!(lacking().await.unwrap(), 1);
        let report = migrate(&tdb.database(), &[crate::edge::warn_shell_connect_origins_step()])
            .await
            .unwrap();
        assert_eq!(report.steps, [crate::edge::WARN_SHELL_CONNECT_ORIGINS_STEP]);
        store_response_headers(
            &mut admin,
            r#"{"shell":{"Content-Security-Policy":"connect-src 'self' {issuerOrigin} {connectOrigins}"}}"#,
        )
        .await;
        assert_eq!(lacking().await.unwrap(), 0);
        store_response_headers(&mut admin, r#"{"api":{}}"#).await;
        assert_eq!(lacking().await.unwrap(), 0);
    }

    async fn set_connect_origins(admin: &mut sqlx::PgConnection, value: &str) {
        sqlx::query("DELETE FROM setting_platform_value WHERE key = 'edge.connect-origins'")
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
             VALUES (gen_random_uuid(), 'platform', 'edge.connect-origins', $1::jsonb, now())",
        )
        .bind(value)
        .execute(&mut *admin)
        .await
        .unwrap();
    }

    async fn stream_max_age(nats: &Nats, name: &str) -> Duration {
        let mut stream = nats.jetstream().get_stream(name).await.unwrap();
        stream.info().await.unwrap().config.max_age
    }

    /// Spec p1/05 C15: `provision-streams` creates the core streams and the KV bucket
    /// `KN_REVOCATIONS` (spec p1/10 → Revocation view), and a second run puts a stream changed by
    /// hand back to its declared values and names the bucket unchanged.
    #[sqlx::test(migrations = false)]
    async fn provision_streams_creates_and_updates(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let (server, nats) = bare_nats().await;
        let report = migrate(
            &tdb.database(),
            &steps(server.config(), BUILD.name, CoreSegments::new(None)),
        )
        .await
        .unwrap();
        assert_eq!(
            report.steps,
            [
                PROVISION_STREAMS,
                crate::collections::SYSTEM_NAMES_STEP,
                core_metadata::loader::STEP,
                org_tree::CREATE_ROOTS,
                org_tree::CREATE_ROOT_ASSIGNMENTS,
                org_tree::REWRITE_ISOLATION,
                crate::quota::REMOVE_API_CALL_TIER_SEEDS,
                crate::settings::REMOVE_MODULE_UI_SETTINGS,
                crate::settings::REMOVE_THEME_APPEARANCE,
                crate::module_seed::SEED_STEP,
                crate::edge::ROUTES_STEP,
                crate::edge::POLICIES_STEP,
                core_storage::codec_columns::STEP,
                core_storage::reconcile::STEP,
                crate::node_usage::BUILD_QUOTA_METERS,
                crate::collections::RESERVED_NAMES_STEP,
                CLEAR_UNKNOWN_ICONS,
                DOCUMENT_VALUE_FORMATS,
                crate::tenancy::WARN_EDGE_SEGMENTS,
                crate::tenancy::WARN_UI_ROUTE_SEGMENTS,
                crate::edge::RETIRE_ISOLATED_UI_STEP,
                crate::edge::WARN_MODULE_PROFILE_STEP,
                crate::edge::WARN_SHELL_CONNECT_ORIGINS_STEP,
                crate::collections::ENQUEUE_SEARCH_REINDEX
            ]
        );
        kn_nats::streams::check(&nats, &STREAMS, MIGRATE_COMMAND).await.unwrap();
        kn_nats::buckets::check(&nats, &CORE_BUCKETS, MIGRATE_COMMAND)
            .await
            .unwrap();
        assert!(nats.jetstream().get_key_value("KN_REVOCATIONS").await.is_ok());

        let mut stream = nats.jetstream().get_stream("KN_INVAL").await.unwrap();
        let mut changed = stream.info().await.unwrap().config.clone();
        changed.max_age = Duration::from_secs(3600);
        nats.jetstream().update_stream(changed).await.unwrap();
        assert_eq!(stream_max_age(&nats, "KN_INVAL").await, Duration::from_secs(3600));

        let outcome = provision(
            &server.config(),
            BUILD.name,
            StreamDecl::defaults,
            crate::settings::AuditStream {
                max_bytes: 1 << 26,
                duplicate_window: Duration::from_secs(120),
            },
        )
        .await
        .unwrap();
        assert!(
            outcome.contains(&Provisioned::Updated("KN_INVAL".into())),
            "{outcome:?}"
        );
        assert!(
            outcome.contains(&Provisioned::Unchanged("KN_CONFIG".into())),
            "{outcome:?}"
        );
        assert_eq!(
            outcome.last(),
            Some(&Provisioned::Unchanged("KN_REVOCATIONS".into())),
            "the bucket comes after the streams"
        );
        assert_eq!(stream_max_age(&nats, "KN_INVAL").await, Duration::from_secs(300));
    }

    /// Spec p3/09 C4: `provision-streams` creates `KELTA_EVENTS` (24 h, a 2 min duplicate window)
    /// and the flow events consumer's durable at "new", and never `KELTA_TRIGGERS`.
    #[sqlx::test(migrations = false)]
    async fn provision_streams_creates_kelta_events_and_the_flow_events_durable(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
    ) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let (server, nats) = bare_nats().await;
        migrate(
            &tdb.database(),
            &steps(server.config(), BUILD.name, CoreSegments::new(None)),
        )
        .await
        .unwrap();
        let mut stream = nats.jetstream().get_stream("KELTA_EVENTS").await.unwrap();
        let config = stream.info().await.unwrap().config.clone();
        assert_eq!(config.subjects, ["kelta.event.>"]);
        assert_eq!(config.max_age, Duration::from_secs(24 * 3600));
        assert_eq!(config.duplicate_window, Duration::from_secs(120));
        let consumer = stream.consumer_info(crate::flow_events::CONSUMER).await.unwrap();
        assert_eq!(
            consumer.config.deliver_policy,
            async_nats::jetstream::consumer::DeliverPolicy::New
        );
        assert!(nats.jetstream().get_stream("KELTA_TRIGGERS").await.is_err());
    }

    /// Spec p3/07 C3: `provision-streams` creates the flow record consumer's durable on
    /// `KELTA_RECORDS` at "new" (no backlog replay), filtered to the record events.
    #[sqlx::test(migrations = false)]
    async fn provision_streams_creates_the_flow_records_durable(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let (server, nats) = bare_nats().await;
        migrate(
            &tdb.database(),
            &steps(server.config(), BUILD.name, CoreSegments::new(None)),
        )
        .await
        .unwrap();
        let stream = nats.jetstream().get_stream("KELTA_RECORDS").await.unwrap();
        let consumer = stream.consumer_info(crate::flow_records::CONSUMER).await.unwrap();
        assert_eq!(
            consumer.config.deliver_policy,
            async_nats::jetstream::consumer::DeliverPolicy::New
        );
        assert_eq!(consumer.config.filter_subjects, ["kelta.record.changed.>"]);
        assert!(
            stream.consumer_info(core_search::consumer::CONSUMER).await.is_ok(),
            "beside the search indexer's"
        );
    }

    /// Kn-dev spec p4/05 C6, C9: `provision-streams` creates `KN_MODULE_DELIVERIES` as a work
    /// queue with its settings' max age and duplicate window, and the fan-out's durables at "new".
    #[sqlx::test(migrations = false)]
    async fn provision_streams_creates_the_delivery_stream_and_the_fanout_durables(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
    ) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let (server, nats) = bare_nats().await;
        migrate(
            &tdb.database(),
            &steps(server.config(), BUILD.name, CoreSegments::new(None)),
        )
        .await
        .unwrap();
        let mut stream = nats.jetstream().get_stream("KN_MODULE_DELIVERIES").await.unwrap();
        let info = stream.info().await.unwrap().config.clone();
        assert_eq!(
            info.retention,
            async_nats::jetstream::stream::RetentionPolicy::WorkQueue
        );
        assert_eq!(info.subjects, ["kn.module.delivery.>"]);
        assert_eq!(info.max_age, std::time::Duration::from_millis(604_800_000));
        assert_eq!(info.duplicate_window, std::time::Duration::from_secs(120));
        let records = nats.jetstream().get_stream("KELTA_RECORDS").await.unwrap();
        let fanout = records
            .consumer_info(crate::module_fanout::RECORDS_CONSUMER)
            .await
            .unwrap();
        assert_eq!(
            fanout.config.deliver_policy,
            async_nats::jetstream::consumer::DeliverPolicy::New
        );
        assert_eq!(fanout.config.filter_subjects, ["kelta.record.changed.>"]);
        let events = nats.jetstream().get_stream("KELTA_EVENTS").await.unwrap();
        let fanout = events
            .consumer_info(crate::module_fanout::EVENTS_CONSUMER)
            .await
            .unwrap();
        assert_eq!(
            fanout.config.deliver_policy,
            async_nats::jetstream::consumer::DeliverPolicy::New
        );
    }

    /// Spec p1/05 C15: an immutable mismatch fails the job, naming the stream and both values;
    /// the other streams are still provisioned.
    #[sqlx::test(migrations = false)]
    async fn provision_streams_fails_on_immutable_mismatch(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let (server, nats) = bare_nats().await;
        nats.jetstream()
            .create_stream(async_nats::jetstream::stream::Config {
                name: "KN_CONFIG".into(),
                subjects: vec!["kn.config.>".into()],
                storage: async_nats::jetstream::stream::StorageType::Memory,
                ..Default::default()
            })
            .await
            .unwrap();
        let error = migrate(
            &tdb.database(),
            &steps(server.config(), BUILD.name, CoreSegments::new(None)),
        )
        .await
        .unwrap_err();
        let lines = error.lines().join("\n");
        assert!(matches!(error, MigrateError::Step { .. }), "{lines}");
        assert!(
            lines.contains(PROVISION_STREAMS) && lines.contains("KN_CONFIG"),
            "{lines}"
        );
        assert!(lines.contains("Memory") && lines.contains("File"), "{lines}");
        for name in ["KELTA_RECORDS", "KN_INVAL"] {
            assert!(nats.jetstream().get_stream(name).await.is_ok(), "{name} missing");
        }
    }

    /// Kn-dev spec p8/09 R1a: the system-name check is the first database step, right before
    /// the package load, so the package is never installed over a collision.
    #[test]
    fn collision_check_runs_before_the_package_load() {
        let names: Vec<&'static str> = database_steps(CoreSegments::new(None)).iter().map(Step::name).collect();
        assert_eq!(
            names[..2],
            [crate::collections::SYSTEM_NAMES_STEP, core_metadata::loader::STEP]
        );
        assert_eq!(crate::collections::SYSTEM_NAMES_STEP, "check-system-name-collisions");
    }
}
