//! The `kn-core` command line: `serve` (the default), `migrate`, and the operator commands
//! `outbox dead` and `streams sync`.
//!
//! Subcommands replace profiles and toggles (spec p1/01, C19): `serve` never migrates, and
//! `migrate` is the one schema writer. kn-dev's all-in-one `kn` embeds [`OutboxCommand`] and
//! [`StreamsCommand`] in its own command line and runs them with [`outbox_with`] and
//! [`streams_with`], passing the variables and outbox schemas of the other services it runs, so
//! both binaries share one implementation of each operator command.

use std::io::Write;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use kn_config::{Bootstrap, DatabaseBootstrap, EXIT_CONFIG, NatsBootstrap, ServiceVars};
use kn_db::{Db, DbOptions};
use kn_outbox::QueueSchema;
use kn_service::BoxError;
use uuid::Uuid;

use crate::admission::operator::{self, ClearScope, Exit};
use crate::config::IssuerBase;
use crate::tenancy::CoreSegments;

/// Kelta Next core service.
#[derive(Debug, Parser)]
#[command(name = "kn-core", version)]
pub struct Cli {
    /// What to run; `serve` when omitted.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// A `kn-core` subcommand.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Serve HTTP until SIGTERM (the default).
    Serve,
    /// Apply the core's schema migrations and provision its NATS streams, then exit.
    Migrate,
    /// Inspect the transactional outbox.
    Outbox {
        /// What to do.
        #[command(subcommand)]
        command: OutboxCommand,
    },
    /// Manage the core's NATS streams.
    Streams {
        /// What to do.
        #[command(subcommand)]
        command: StreamsCommand,
    },
    /// The rate authority (kn-dev spec p2/18).
    RateAdmission {
        /// What to do.
        #[command(subcommand)]
        command: RateAdmissionCommand,
    },
    /// Messages a work consumer gave up on.
    Events {
        /// What to do.
        #[command(subcommand)]
        command: EventsCommand,
    },
    /// Field keys: status, rewrap and clear (spec p2/21 Annex C).
    Protection {
        /// What to do.
        #[command(subcommand)]
        command: crate::protection::ProtectionCommand,
    },
    /// The admin screens' recovery (spec p2/41 R22).
    Ui {
        /// What to do.
        #[command(subcommand)]
        command: UiCommand,
    },
}

pub use crate::ui_reset::UiCommand;

/// `kn-core rate-admission …`: `DATABASE_*` only (spec p2/18 §7).
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum RateAdmissionCommand {
    /// Exit `0` only when a finite path would be served, and list what stands. Writes nothing.
    Check,
    /// Create the first ledger generation, or set the installed flag back on a whole state.
    Install,
    /// Write `null` (`[]` for the rule list) to one budget, at the platform by default.
    Clear {
        /// The budget's key.
        key: String,
        /// One tenant's value.
        #[arg(long, conflicts_with = "tier")]
        tenant: Option<Uuid>,
        /// One tier's value, by code.
        #[arg(long)]
        tier: Option<String>,
    },
}

/// `kn-core events …`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum EventsCommand {
    /// The work consumers' dead letters, of every tenant and of the platform.
    Dead {
        /// What to do.
        #[command(subcommand)]
        command: DeadCommand,
    },
}

/// `kn-core outbox …`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum OutboxCommand {
    /// Messages the relay could not publish (larger than the server takes), in both queues of
    /// every outbox the binary runs.
    Dead {
        /// What to do.
        #[command(subcommand)]
        command: DeadCommand,
    },
}

/// `kn-core outbox dead …` (spec p1/05 C12; runbook `docs/runbooks/outbox.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum DeadCommand {
    /// List dead rows, oldest first.
    List {
        /// At most this many rows.
        #[arg(long, default_value_t = 100)]
        limit: i64,
    },
    /// Put a dead row back into its queue (after raising the server's `max_payload`).
    Replay {
        /// The message id (`Nats-Msg-Id`).
        id: Uuid,
    },
    /// Delete a dead row for good.
    Discard {
        /// The message id (`Nats-Msg-Id`).
        id: Uuid,
    },
}

/// `kn-core streams …`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum StreamsCommand {
    /// Create or update the core streams to their current values, as `migrate`'s
    /// `provision-streams` does, so a stream setting change applies without a deploy (Q33).
    Sync,
}

impl Cli {
    /// The subcommand to run.
    pub fn command(&self) -> Command {
        self.command.clone().unwrap_or(Command::Serve)
    }
}

/// The binary's entry point: parse arguments (exit 2 on a usage error), then run the
/// subcommand. Each reads its own config (exit 78): `serve` the whole bootstrap and the optional
/// issuer base `KELTA_AUTH_ISSUER_URI` ([`crate::config`], spec p1/10 Q7), `migrate` the
/// `DATABASE_*` and `NATS_*` values (spec p1/02, C15) and the same issuer base, `outbox dead` the
/// `DATABASE_*` values and `streams sync` the `NATS_*` and `DATABASE_*` values (it reads the
/// stream settings, spec p1/04).
pub fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let code = e.exit_code();
            let _ = e.print();
            return ExitCode::from(u8::try_from(code).unwrap_or(2));
        }
    };
    match cli.command() {
        Command::Serve => {
            let (bootstrap, issuer) = match (Bootstrap::from_env(), crate::config::issuer_from_env()) {
                (Ok(bootstrap), Ok(issuer)) => (bootstrap, issuer),
                (bootstrap, issuer) => {
                    if let Err(errors) = bootstrap {
                        config_errors(&errors);
                    }
                    if let Err(errors) = issuer {
                        config_errors(&errors);
                    }
                    return ExitCode::from(EXIT_CONFIG);
                }
            };
            let field_keys = match crate::config::field_keys_from_env(bootstrap.encryption_key.expose()) {
                Ok(keys) => std::sync::Arc::new(keys),
                Err(errors) => return config_errors(&errors),
            };
            let segments = CoreSegments::new(issuer.as_ref().map(IssuerBase::path));
            kn_service::serve(crate::BUILD, &bootstrap, |b| {
                Ok(vec![crate::service(
                    b,
                    segments,
                    field_keys,
                    crate::BUILD.name,
                    crate::schema::MIGRATE_COMMAND,
                )?])
            })
        }
        Command::Migrate => crate::migrate::main(),
        Command::Outbox { command } => outbox(command),
        Command::Streams { command } => streams(crate::BUILD.name, command),
        Command::RateAdmission { command } => rate_admission_with(command, &[]),
        Command::Events { command } => events(crate::BUILD.name, command),
        Command::Protection { command } => crate::protection::protection(command),
        Command::Ui { command } => ui(command),
    }
}

/// `ui reset …`: reads only the `DATABASE_*` values. Exit `0` when done, `1` when refused or
/// failed, `78` on a config problem.
pub fn ui(command: UiCommand) -> ExitCode {
    ui_with(command, &[])
}

/// [`ui`] in a binary that also runs other services: the config read accepts the `KN_*` names
/// `declared` lists.
pub fn ui_with(command: UiCommand, declared: &[ServiceVars]) -> ExitCode {
    let config = match database_config(declared) {
        Ok(config) => config,
        Err(code) => return code,
    };
    run_command(crate::ui_reset::main(config.database, command))
}

/// `events …`: reads the `DATABASE_*` values, and the `NATS_*` values to replay. Exit `0` when
/// done, `1` when it failed or found nothing to act on, `78` on a config problem.
pub fn events(binary: &'static str, command: EventsCommand) -> ExitCode {
    events_with(binary, command, &[])
}

/// [`events`] in a binary that also runs other services: the config read accepts the `KN_*`
/// names `declared` lists.
pub fn events_with(binary: &'static str, command: EventsCommand, declared: &[ServiceVars]) -> ExitCode {
    let EventsCommand::Dead { command } = command;
    let (nats, database) = match stream_config(declared) {
        Ok(config) => config,
        Err(code) => return code,
    };
    run_command(async move {
        let db = Db::connect(&database.database, DbOptions::default())?;
        let found =
            crate::audit_writer::dead::run(&db, &nats.nats, binary, command, &mut std::io::stdout().lock()).await;
        db.close().await;
        found
    })
}

/// `outbox …` on kn-core's own outbox: reads only the `DATABASE_*` values. Exit `0` when done,
/// `1` when it failed or found nothing to act on, `78` on a config problem.
pub fn outbox(command: OutboxCommand) -> ExitCode {
    outbox_with(command, &[], &[])
}

/// [`outbox`] in a binary that also runs other services (the all-in-one `kn`): the config read
/// accepts the `KN_*` names `declared` lists (spec p1/09a §9 item 1), and `outbox dead` works on
/// kn-core's queues and those of each schema in `modules` (a module's own outbox, spec p1/09b
/// X3: `kn` passes kn-identity's `identity`).
pub fn outbox_with(command: OutboxCommand, declared: &[ServiceVars], modules: &[QueueSchema]) -> ExitCode {
    match command {
        OutboxCommand::Dead { command } => {
            let config = match database_config(declared) {
                Ok(config) => config,
                Err(code) => return code,
            };
            let schemas = outbox_schemas(modules);
            run_command(async move {
                let db = Db::connect(&config.database, DbOptions::default())?;
                let found = dead(&db, command, &schemas, &mut std::io::stdout().lock()).await;
                db.close().await;
                found
            })
        }
    }
}

/// Runs `rate-admission`, accepting the `KN_*` names `declared` lists. Exits as spec p2/18 §7 says:
/// `0`, `1`, or `2` when `clear` wrote nothing.
pub fn rate_admission_with(command: RateAdmissionCommand, declared: &[ServiceVars]) -> ExitCode {
    let config = match database_config(declared) {
        Ok(config) => config,
        Err(code) => return code,
    };
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("cannot start the tokio runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let answer = runtime.block_on(async move {
        let db = Db::connect(&config.database, DbOptions::default())?;
        let mut out = std::io::stdout().lock();
        let answer = match command {
            RateAdmissionCommand::Check => operator::check(&db, &mut out).await,
            RateAdmissionCommand::Install => operator::install(&db, &mut out).await,
            RateAdmissionCommand::Clear { key, tenant, tier } => {
                let scope = match (tenant, tier) {
                    (Some(tenant), _) => ClearScope::Tenant(tenant),
                    (None, Some(tier)) => ClearScope::Tier(tier),
                    (None, None) => ClearScope::Platform,
                };
                let tenants = core_settings::TenantTable::new(db.clone());
                operator::clear(&db, &tenants, &key, &scope, &mut out).await
            }
        };
        db.close().await;
        answer
    });
    match answer {
        Ok(Exit::Ok) => ExitCode::SUCCESS,
        Ok(Exit::Failed) => ExitCode::FAILURE,
        Ok(Exit::Refused) => ExitCode::from(2),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// kn-core's queue schema, then each of `modules` once.
fn outbox_schemas(modules: &[QueueSchema]) -> Vec<QueueSchema> {
    let mut schemas = vec![QueueSchema::core(), crate::audit::outbox_schema()];
    for schema in modules {
        if !schemas.contains(schema) {
            schemas.push(*schema);
        }
    }
    schemas
}

/// The `DATABASE_*` values, accepting the `KN_*` names `declared` lists; exit `78` after
/// printing every problem.
fn database_config(declared: &[ServiceVars]) -> Result<DatabaseBootstrap, ExitCode> {
    DatabaseBootstrap::from_env_with(declared).map_err(|errors| config_errors(&errors))
}

/// The `NATS_*` and `DATABASE_*` values of `streams sync`, accepting the `KN_*` names `declared`
/// lists; exit `78` after printing every problem of both.
fn stream_config(declared: &[ServiceVars]) -> Result<(NatsBootstrap, DatabaseBootstrap), ExitCode> {
    match (NatsBootstrap::from_env(), DatabaseBootstrap::from_env_with(declared)) {
        (Ok(nats), Ok(database)) => Ok((nats, database)),
        (nats, database) => {
            if let Err(errors) = database {
                config_errors(&errors);
            }
            if let Err(errors) = nats {
                config_errors(&errors);
            }
            Err(ExitCode::from(EXIT_CONFIG))
        }
    }
}

/// `streams …`: reads the `NATS_*` values, and the `DATABASE_*` values for the stream settings
/// (spec p1/04). `binary` names the NATS connection (spec p1/05 C23: `kn-core`, or `kn` in the
/// all-in-one binary). Exit `0` when done, `1` when it failed, `78` on a config problem (every
/// bad value of both at once).
pub fn streams(binary: &'static str, command: StreamsCommand) -> ExitCode {
    streams_with(binary, command, &[])
}

/// [`streams`] in a binary that also runs other services: the config read accepts the `KN_*`
/// names `declared` lists (spec p1/09a §9 item 1).
pub fn streams_with(binary: &'static str, command: StreamsCommand, declared: &[ServiceVars]) -> ExitCode {
    match command {
        StreamsCommand::Sync => {
            let (nats, database) = match stream_config(declared) {
                Ok(config) => config,
                Err(code) => return code,
            };
            run_command(async move {
                let db = Db::connect(&database.database, DbOptions::default())?;
                let registry = core_settings::layers::job_registry(&db).await;
                db.close().await;
                let audit = crate::settings::audit_stream(&registry);
                let values = crate::settings::stream_values(registry);
                sync_streams(&nats.nats, binary, values, audit, &mut std::io::stdout().lock()).await?;
                Ok(true)
            })
        }
    }
}

/// Prints one `config error:` line per problem (never a value); exit `78`.
pub(crate) fn config_errors(errors: &impl std::fmt::Display) -> ExitCode {
    for line in errors.to_string().lines() {
        eprintln!("config error: {line}");
    }
    ExitCode::from(EXIT_CONFIG)
}

/// Runs an operator command on a current-thread runtime: exit `0` when it succeeded, `1` when it
/// failed or found nothing to act on.
pub(crate) fn run_command(command: impl Future<Output = Result<bool, BoxError>>) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("cannot start the tokio runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(command) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `outbox dead list|replay|discard` over the queue tables of every schema in `schemas`, in
/// one `PlatformTx` labelled `outbox-dead`, writing its report to `out`. `list` merges the
/// schemas' rows, oldest first, at most `limit` in all; `replay` and `discard` act on the one
/// schema that holds the id (ids are UUIDv7, unique across outboxes). `false` when the id names
/// no dead row.
pub async fn dead(
    db: &Db,
    command: DeadCommand,
    schemas: &[QueueSchema],
    out: &mut dyn Write,
) -> Result<bool, BoxError> {
    let mut tx = db.begin_platform("outbox-dead").await?;
    let found = match command {
        DeadCommand::List { limit } => {
            let mut rows = Vec::new();
            for schema in schemas {
                for row in kn_outbox::dead::list_in(&mut tx, *schema, limit).await? {
                    rows.push((schema.name(), row));
                }
            }
            rows.sort_by_key(|(_, row)| (row.dead_at, row.id));
            rows.truncate(usize::try_from(limit).unwrap_or(0));
            writeln!(out, "id\tschema\tqueue\ttenant\tsubject\tbytes\tdead_at\treason")?;
            for (schema, row) in &rows {
                let tenant = row.tenant.map_or_else(|| "-".to_owned(), |t| t.to_string());
                writeln!(
                    out,
                    "{}\t{schema}\t{}\t{tenant}\t{}\t{}\t{}\t{}",
                    row.id,
                    row.queue.as_str(),
                    row.subject,
                    row.payload_bytes,
                    row.dead_at,
                    row.reason
                )?;
            }
            true
        }
        DeadCommand::Replay { id } => {
            let mut found = false;
            for schema in schemas {
                if kn_outbox::dead::replay_in(&mut tx, *schema, id).await? {
                    found = true;
                    break;
                }
            }
            report(out, found, "replayed", id)?;
            found
        }
        DeadCommand::Discard { id } => {
            let mut found = false;
            for schema in schemas {
                if kn_outbox::dead::discard_in(&mut tx, *schema, id).await? {
                    found = true;
                    break;
                }
            }
            report(out, found, "discarded", id)?;
            found
        }
    };
    tx.commit().await?;
    Ok(found)
}

fn report(out: &mut dyn Write, found: bool, done: &str, id: Uuid) -> std::io::Result<()> {
    if found {
        writeln!(out, "{done} {id}")
    } else {
        writeln!(out, "no dead row {id}")
    }
}

/// `streams sync`: [`crate::migrate::provision`] as `binary` with `values`, writing one line
/// per stream to `out`.
pub async fn sync_streams(
    nats: &kn_config::Nats,
    binary: &'static str,
    values: impl Fn(&kn_nats::StreamDecl) -> kn_nats::streams::StreamValues,
    audit: crate::settings::AuditStream,
    out: &mut dyn Write,
) -> Result<(), BoxError> {
    for outcome in crate::migrate::provision(nats, binary, values, audit).await? {
        writeln!(out, "{outcome:?}")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::Duration;

    use kn_db::testing::TestDatabase;
    use kn_service::Exit;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use super::*;
    use crate::testing::{Running, bare_nats, migrate, migrated, nats};

    fn bootstrap() -> Bootstrap {
        let key = kn_service::assertion::testing::TestSigner::new().public_key_pem();
        Bootstrap::from_vars([
            ("DATABASE_URL", "postgres://kelta@db/kelta".to_owned()),
            ("NATS_URL", "nats://nats:4222".to_owned()),
            (
                "KELTA_ENCRYPTION_KEY",
                "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=".to_owned(),
            ),
            ("KN_INTERNAL_TOKEN", crate::testing::INTERNAL_TOKEN.to_owned()),
            ("KN_ASSERTION_PUBLIC_KEYS", key),
        ])
        .unwrap()
    }

    // The pool connects lazily, but needs a runtime to exist in.
    #[tokio::test]
    async fn serve_is_default_and_never_migrates() {
        assert_eq!(Cli::try_parse_from(["kn-core"]).unwrap().command(), Command::Serve);
        assert_eq!(
            Cli::try_parse_from(["kn-core", "serve"]).unwrap().command(),
            Command::Serve
        );
        assert_eq!(
            Cli::try_parse_from(["kn-core", "migrate"]).unwrap().command(),
            Command::Migrate
        );
        let service = crate::service(
            &bootstrap(),
            CoreSegments::new(None),
            crate::testing::test_field_keys(),
            crate::BUILD.name,
            crate::schema::MIGRATE_COMMAND,
        )
        .unwrap();
        let wired: Vec<&str> = service
            .startup_task_names()
            .into_iter()
            .chain(service.background_task_names())
            .collect();
        assert!(
            wired.iter().all(|name| !name.contains("migrat")),
            "serve wiring runs a migrator: {wired:?}"
        );
    }

    /// R13: on an empty database, serve waits for the schema; it never creates it.
    #[sqlx::test(migrations = false)]
    async fn serve_never_runs_the_migrator(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let (_server, nats) = nats().await;
        let running = Running::start(tdb.db(), nats).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!running.readiness.is_ready());
        assert_eq!(running.stop().await, Exit::Clean);

        let mut admin = tdb.admin().await;
        let relations: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = 'public'",
        )
        .fetch_one(&mut admin)
        .await
        .unwrap();
        assert_eq!(relations, 0, "serve created schema objects");
    }

    /// C22: serve writes nothing at start. With every new session read-only, serve still
    /// becomes ready; any write would fail its startup.
    #[sqlx::test(migrations = false)]
    async fn serve_writes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        migrate(&tdb).await;
        // P2/14 requires pending migration events to reach the stream before startup's
        // subscription/snapshot barrier. Prepare that ordinary relay work while writable;
        // the startup assertion itself still permits no writes on any fresh connection.
        let (_server, nats) = nats().await;
        let db = tdb.db();
        let outbox = kn_outbox::Outbox::connect(&db).await.unwrap();
        let relay = kn_outbox::Relay::new(
            &db,
            outbox,
            std::sync::Arc::new(nats.clone()),
            kn_outbox::RelaySettings::default(),
        );
        let barrier = relay.capture_startup().await.unwrap();
        relay.drain_startup(barrier).await.unwrap();
        let mut admin = tdb.admin().await;
        sqlx::raw_sql(
            "DO $$ BEGIN \
                 EXECUTE format('ALTER DATABASE %I SET default_transaction_read_only = on', current_database()); \
             END $$",
        )
        .execute(&mut admin)
        .await
        .unwrap();
        let mut probe = tdb.app_connection().await;
        let read_only: String = sqlx::query_scalar("SHOW default_transaction_read_only")
            .fetch_one(&mut probe)
            .await
            .unwrap();
        assert_eq!(read_only, "on");

        let running = Running::start(tdb.db(), nats).await;
        running.wait_ready().await;
        assert_eq!(running.stop().await, Exit::Clean);
    }

    #[test]
    fn operator_subcommands_parse() {
        let id = Uuid::now_v7();
        let parse = |args: &[&str]| Cli::try_parse_from(args).unwrap().command();
        assert_eq!(
            parse(&["kn-core", "outbox", "dead", "list"]),
            Command::Outbox {
                command: OutboxCommand::Dead {
                    command: DeadCommand::List { limit: 100 }
                }
            }
        );
        assert_eq!(
            parse(&["kn-core", "outbox", "dead", "replay", &id.to_string()]),
            Command::Outbox {
                command: OutboxCommand::Dead {
                    command: DeadCommand::Replay { id }
                }
            }
        );
        assert_eq!(
            parse(&["kn-core", "streams", "sync"]),
            Command::Streams {
                command: StreamsCommand::Sync
            }
        );
        let e = Cli::try_parse_from(["kn-core", "outbox", "dead", "replay", "not-a-uuid"]).unwrap_err();
        assert_eq!(e.exit_code(), 2);
    }

    /// The insert of one dead tenant row into `$table`.
    macro_rules! dead_insert {
        ($table:literal) => {
            concat!(
                "INSERT INTO ",
                $table,
                " (partition, seq, id, tenant_id, kind, headers, payload, created_at, dead_at, reason) \
                 VALUES (3, 41, $1, '00000000-0000-7000-8000-00000000000a', 'kelta.record.changed.a.orders', '{}', \
                         '\\x7b7d', now(), now(), 'MaxPayloadExceeded')"
            )
        };
    }

    async fn dead_row(tdb: &TestDatabase, id: Uuid) {
        dead_row_in(tdb, dead_insert!("outbox_dead"), id).await;
    }

    /// A dead tenant row, inserted by `insert` (a `dead_insert!` of the queue table).
    async fn dead_row_in(tdb: &TestDatabase, insert: &'static str, id: Uuid) {
        let mut admin = tdb.admin().await;
        sqlx::raw_sql(
            "INSERT INTO tenant (id, slug, data_schema, name, edition, status, updated_at) \
             VALUES ('00000000-0000-7000-8000-00000000000a', 'tenant-a', 'tenant_a', 'A', 'PROFESSIONAL', 'ACTIVE', now()) \
             ON CONFLICT DO NOTHING",
        )
        .execute(&mut admin)
        .await
        .unwrap();
        sqlx::query(insert).bind(id).execute(&mut admin).await.unwrap();
    }

    async fn queue_counts(tdb: &TestDatabase) -> (i64, i64) {
        let mut admin = tdb.admin().await;
        sqlx::query_as("SELECT (SELECT count(*) FROM outbox), (SELECT count(*) FROM outbox_dead)")
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// Spec p1/05 C12: `outbox dead list` shows a dead row; `replay` puts it back into its
    /// queue; `discard` deletes one; an unknown id finds nothing.
    #[sqlx::test(migrations = false)]
    async fn outbox_dead_replay_and_discard(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let db = tdb.db();
        let (first, second) = (Uuid::now_v7(), Uuid::now_v7());
        dead_row(&tdb, first).await;

        let mut out = Vec::new();
        assert!(
            dead(&db, DeadCommand::List { limit: 10 }, &core_only(), &mut out)
                .await
                .unwrap()
        );
        let listed = String::from_utf8(out).unwrap();
        assert!(
            listed.contains(&first.to_string()) && listed.contains("MaxPayloadExceeded"),
            "{listed}"
        );

        let mut out = Vec::new();
        assert!(
            dead(&db, DeadCommand::Replay { id: first }, &core_only(), &mut out)
                .await
                .unwrap()
        );
        assert_eq!(String::from_utf8(out).unwrap(), format!("replayed {first}\n"));
        assert_eq!(queue_counts(&tdb).await, (1, 0));

        dead_row(&tdb, second).await;
        let mut out = Vec::new();
        assert!(
            dead(&db, DeadCommand::Discard { id: second }, &core_only(), &mut out)
                .await
                .unwrap()
        );
        assert_eq!(queue_counts(&tdb).await, (1, 0));

        let mut out = Vec::new();
        assert!(
            !dead(&db, DeadCommand::Discard { id: second }, &core_only(), &mut out)
                .await
                .unwrap()
        );
        assert_eq!(String::from_utf8(out).unwrap(), format!("no dead row {second}\n"));
    }

    /// kn-core's queue schema alone, as `kn-core outbox dead` runs.
    fn core_only() -> Vec<QueueSchema> {
        outbox_schemas(&[])
    }

    /// Spec p1/09b X3: `outbox dead` in a binary that runs a module with its own outbox (`kn`
    /// passes kn-identity's `identity`) lists both outboxes' rows with their schema, and
    /// replays and discards a module row by its id alone.
    #[sqlx::test(migrations = false)]
    async fn outbox_dead_covers_module_outboxes(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let module = kn_db::SchemaName::parse("mod_a").unwrap();
        tdb.run_as_platform(&kn_outbox::testing::tables_sql_in(&module)).await;
        let db = tdb.db();
        let schemas = outbox_schemas(&[QueueSchema::named(&module), QueueSchema::core()]);
        assert_eq!(schemas.len(), 3, "core first, each schema once");
        let (core_row, module_row, other) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        dead_row(&tdb, core_row).await;
        dead_row_in(&tdb, dead_insert!("mod_a.outbox_dead"), module_row).await;

        let mut out = Vec::new();
        assert!(
            dead(&db, DeadCommand::List { limit: 10 }, &schemas, &mut out)
                .await
                .unwrap()
        );
        let listed = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = listed.lines().collect();
        assert_eq!(lines[0], "id\tschema\tqueue\ttenant\tsubject\tbytes\tdead_at\treason");
        assert_eq!(lines.len(), 3, "{listed}");
        assert!(listed.contains(&format!("{core_row}\tpublic\ttenant\t")), "{listed}");
        assert!(listed.contains(&format!("{module_row}\tmod_a\ttenant\t")), "{listed}");
        let mut out = Vec::new();
        assert!(
            dead(&db, DeadCommand::List { limit: 1 }, &schemas, &mut out)
                .await
                .unwrap()
        );
        assert_eq!(
            String::from_utf8(out).unwrap().lines().count(),
            2,
            "the limit is overall"
        );
        let mut out = Vec::new();
        assert!(
            dead(&db, DeadCommand::List { limit: 10 }, &core_only(), &mut out)
                .await
                .unwrap()
        );
        assert!(!String::from_utf8(out).unwrap().contains(&module_row.to_string()));

        let mut out = Vec::new();
        assert!(
            dead(&db, DeadCommand::Replay { id: module_row }, &schemas, &mut out)
                .await
                .unwrap()
        );
        assert_eq!(String::from_utf8(out).unwrap(), format!("replayed {module_row}\n"));
        let mut admin = tdb.admin().await;
        let module_counts: (i64, i64) =
            sqlx::query_as("SELECT (SELECT count(*) FROM mod_a.outbox), (SELECT count(*) FROM mod_a.outbox_dead)")
                .fetch_one(&mut admin)
                .await
                .unwrap();
        assert_eq!(module_counts, (1, 0));
        assert_eq!(queue_counts(&tdb).await, (0, 1), "core's row is untouched");

        dead_row_in(&tdb, dead_insert!("mod_a.outbox_dead"), other).await;
        assert!(
            dead(&db, DeadCommand::Discard { id: other }, &schemas, &mut Vec::new())
                .await
                .unwrap()
        );
        assert!(
            !dead(&db, DeadCommand::Discard { id: other }, &schemas, &mut Vec::new())
                .await
                .unwrap()
        );
        assert!(
            dead(&db, DeadCommand::Discard { id: core_row }, &schemas, &mut Vec::new())
                .await
                .unwrap()
        );
    }

    /// The `KN_*` name the child process's environment holds besides kn-config's.
    const MODULE_VARS: ServiceVars = ServiceVars {
        service: "kn-module",
        vars: &[kn_config::VarSpec {
            name: "KN_MODULE_SECRET",
            required: true,
            default: None,
            secret: true,
            format: "anything",
        }],
    };

    /// Spec p1/09a §9 item 1: the operator commands of a binary that runs another service
    /// accept that service's declared `KN_*` variables and still refuse every other unknown one.
    /// The configs read the process environment, so the checks run in a child process
    /// (`declared_variables_child`) with an environment of its own.
    #[sqlx::test(migrations = false)]
    async fn declared_variables_are_accepted(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "cli::tests::declared_variables_child",
                "--ignored",
                "--nocapture",
            ])
            .env_clear()
            .env("DATABASE_URL", tdb.database().connect_url().expose().to_string())
            .env("NATS_URL", "nats://127.0.0.1:1")
            .env("KN_MODULE_SECRET", "module-only")
            .env("KN_LOG", "warn")
            .env("KELTA_AUTH_ISSUER_URI", "https://example.test/login-base")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success(),
            "{stdout}\n{}",
            String::from_utf8_lossy(&child.stderr)
        );
        assert!(stdout.contains("1 passed"), "the child ran the check: {stdout}");
    }

    #[test]
    #[ignore = "run by declared_variables_are_accepted in a child process with its own environment"]
    fn declared_variables_child() {
        if std::env::var_os("KN_MODULE_SECRET").is_none() {
            return; // not in the child (a run of every ignored test): nothing to check
        }
        let list = OutboxCommand::Dead {
            command: DeadCommand::List { limit: 1 },
        };
        let refused = ExitCode::from(EXIT_CONFIG);
        assert_eq!(outbox(list), refused, "KN_MODULE_SECRET is unknown to kn-core alone");
        assert_eq!(outbox_with(list, &[MODULE_VARS], &[]), ExitCode::SUCCESS);
        assert!(stream_config(&[]).is_err());
        assert!(stream_config(&[MODULE_VARS]).is_ok());
        assert_eq!(streams(crate::BUILD.name, StreamsCommand::Sync), refused);
        let mut segments = None;
        let applied = crate::migrate::run_with(
            crate::BUILD,
            vec![crate::schema::migrations()],
            |_, read| {
                segments = Some(read);
                Vec::new()
            },
            &[MODULE_VARS],
        );
        assert_eq!(applied, ExitCode::SUCCESS, "migrate accepts the declared name");
        // Spec p1/10 Q7: migrate hands the steps the issuer base's segment it read.
        let issuer_segment = segments.and_then(|s| s.issuer_segment());
        assert_eq!(issuer_segment.as_deref(), Some("login-base"));
        let refused_migrate = crate::migrate::run(crate::BUILD, vec![crate::schema::migrations()], |_, _| Vec::new());
        assert_eq!(refused_migrate, refused);
    }

    /// Spec p1/05 C15, Q33: `streams sync` puts a stream back to its current values without a
    /// deploy (here the declared defaults: slice p1/04 serves the settings).
    #[tokio::test]
    async fn streams_sync_applies_changed_max_age() {
        let (server, nats) = bare_nats().await;
        let mut out = Vec::new();
        sync_streams(
            &server.config(),
            crate::BUILD.name,
            kn_nats::StreamDecl::defaults,
            crate::settings::AuditStream {
                max_bytes: 1 << 26,
                duplicate_window: Duration::from_secs(120),
            },
            &mut out,
        )
        .await
        .unwrap();
        assert!(String::from_utf8(out).unwrap().contains("Created(\"KELTA_RECORDS\")"));

        let mut stream = nats.jetstream().get_stream("KELTA_RECORDS").await.unwrap();
        let mut changed = stream.info().await.unwrap().config.clone();
        changed.max_age = Duration::from_secs(3600);
        nats.jetstream().update_stream(changed).await.unwrap();

        let mut out = Vec::new();
        sync_streams(
            &server.config(),
            crate::BUILD.name,
            kn_nats::StreamDecl::defaults,
            crate::settings::AuditStream {
                max_bytes: 1 << 26,
                duplicate_window: Duration::from_secs(120),
            },
            &mut out,
        )
        .await
        .unwrap();
        assert!(String::from_utf8(out).unwrap().contains("Updated(\"KELTA_RECORDS\")"));
        let max_age = stream.info().await.unwrap().config.max_age;
        assert_eq!(max_age, Duration::from_secs(24 * 3600));
    }

    #[test]
    fn unknown_subcommand_is_a_usage_error() {
        let e = Cli::try_parse_from(["kn-core", "bogus"]).unwrap_err();
        assert_eq!(e.exit_code(), 2);
    }
}
