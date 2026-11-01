//! The `kn-core` command line: `serve` (the default), `migrate`, and the operator commands
//! `outbox dead` and `streams sync`.
//!
//! Subcommands replace profiles and toggles (spec p1/01, C19): `serve` never migrates, and
//! `migrate` is the one schema writer. kn-dev's all-in-one `kn` embeds [`OutboxCommand`] and
//! [`StreamsCommand`] in its own command line and runs them with [`outbox`] and [`streams`], so
//! both binaries share one implementation of each operator command.

use std::io::Write;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use kn_config::{DatabaseBootstrap, EXIT_CONFIG, NatsBootstrap};
use kn_db::{Db, DbOptions};
use kn_service::BoxError;
use uuid::Uuid;

/// Kelta Next core service.
#[derive(Debug, Parser)]
#[command(name = "kn-core", version)]
pub struct Cli {
    /// What to run; `serve` when omitted.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// A `kn-core` subcommand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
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
}

/// `kn-core outbox …`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum OutboxCommand {
    /// Messages the relay could not publish (larger than the server takes), in both queues.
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
        self.command.unwrap_or(Command::Serve)
    }
}

/// The binary's entry point: parse arguments (exit 2 on a usage error), then run the
/// subcommand. Each reads its own config (exit 78): `serve` the whole bootstrap, `migrate` the
/// `DATABASE_*` and `NATS_*` values (spec p1/02, C15), `outbox dead` the `DATABASE_*` values and
/// `streams sync` the `NATS_*` and `DATABASE_*` values (it reads the stream settings, spec p1/04).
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
            let bootstrap = match kn_service::read_bootstrap() {
                Ok(bootstrap) => bootstrap,
                Err(code) => return code,
            };
            kn_service::serve(crate::BUILD, &bootstrap, |b| {
                Ok(vec![crate::service(
                    b,
                    crate::BUILD.name,
                    crate::schema::MIGRATE_COMMAND,
                )?])
            })
        }
        Command::Migrate => crate::migrate::main(),
        Command::Outbox { command } => outbox(command),
        Command::Streams { command } => streams(crate::BUILD.name, command),
    }
}

/// `outbox …`: reads only the `DATABASE_*` values. Exit `0` when done, `1` when it failed or
/// found nothing to act on, `78` on a config problem.
pub fn outbox(command: OutboxCommand) -> ExitCode {
    match command {
        OutboxCommand::Dead { command } => {
            let config = match DatabaseBootstrap::from_env() {
                Ok(config) => config,
                Err(errors) => return config_errors(&errors),
            };
            run_command(async move {
                let db = Db::connect(&config.database, DbOptions::default())?;
                let found = dead(&db, command, &mut std::io::stdout().lock()).await;
                db.close().await;
                found
            })
        }
    }
}

/// `streams …`: reads the `NATS_*` values, and the `DATABASE_*` values for the stream settings
/// (spec p1/04). `binary` names the NATS connection (spec p1/05 C23: `kn-core`, or `kn` in the
/// all-in-one binary). Exit `0` when done, `1` when it failed, `78` on a config problem (every
/// bad value of both at once).
pub fn streams(binary: &'static str, command: StreamsCommand) -> ExitCode {
    match command {
        StreamsCommand::Sync => {
            let (nats, database) = match (NatsBootstrap::from_env(), DatabaseBootstrap::from_env()) {
                (Ok(nats), Ok(database)) => (nats, database),
                (nats, database) => {
                    if let Err(errors) = database {
                        config_errors(&errors);
                    }
                    if let Err(errors) = nats {
                        config_errors(&errors);
                    }
                    return ExitCode::from(EXIT_CONFIG);
                }
            };
            run_command(async move {
                let db = Db::connect(&database.database, DbOptions::default())?;
                let registry = core_settings::layers::job_registry(&db).await;
                db.close().await;
                let values = crate::settings::stream_values(registry);
                sync_streams(&nats.nats, binary, values, &mut std::io::stdout().lock()).await?;
                Ok(true)
            })
        }
    }
}

fn config_errors(errors: &impl std::fmt::Display) -> ExitCode {
    for line in errors.to_string().lines() {
        eprintln!("config error: {line}");
    }
    ExitCode::from(EXIT_CONFIG)
}

/// Runs an operator command on a current-thread runtime: exit `0` when it succeeded, `1` when it
/// failed or found nothing to act on.
fn run_command(command: impl Future<Output = Result<bool, BoxError>>) -> ExitCode {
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

/// `outbox dead list|replay|discard` in one `PlatformTx` labelled `outbox-dead`, writing its
/// report to `out`. `false` when the id names no dead row.
pub async fn dead(db: &Db, command: DeadCommand, out: &mut dyn Write) -> Result<bool, BoxError> {
    let mut tx = db.begin_platform("outbox-dead").await?;
    let found = match command {
        DeadCommand::List { limit } => {
            let rows = kn_outbox::dead::list(&mut tx, limit).await?;
            writeln!(out, "id\tqueue\ttenant\tsubject\tbytes\tdead_at\treason")?;
            for row in &rows {
                let tenant = row.tenant.map_or_else(|| "-".to_owned(), |t| t.to_string());
                writeln!(
                    out,
                    "{}\t{}\t{tenant}\t{}\t{}\t{}\t{}",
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
            let found = kn_outbox::dead::replay(&mut tx, id).await?;
            report(out, found, "replayed", id)?;
            found
        }
        DeadCommand::Discard { id } => {
            let found = kn_outbox::dead::discard(&mut tx, id).await?;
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
    out: &mut dyn Write,
) -> Result<(), BoxError> {
    for outcome in crate::migrate::provision(nats, binary, values).await? {
        writeln!(out, "{outcome:?}")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::Duration;

    use kn_config::Bootstrap;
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
        let service = crate::service(&bootstrap(), crate::BUILD.name, crate::schema::MIGRATE_COMMAND).unwrap();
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

        let (_server, nats) = nats().await;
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

    async fn dead_row(tdb: &TestDatabase, id: Uuid) {
        let mut admin = tdb.admin().await;
        sqlx::raw_sql(
            "INSERT INTO tenant (id, slug, data_schema, name, edition, status, updated_at) \
             VALUES ('00000000-0000-7000-8000-00000000000a', 'tenant-a', 'tenant_a', 'A', 'PROFESSIONAL', 'ACTIVE', now()) \
             ON CONFLICT DO NOTHING",
        )
        .execute(&mut admin)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO outbox_dead (partition, seq, id, tenant_id, kind, headers, payload, created_at, dead_at, reason) \
             VALUES (3, 41, $1, '00000000-0000-7000-8000-00000000000a', 'kelta.record.changed.a.orders', '{}', \
                     '\\x7b7d', now(), now(), 'MaxPayloadExceeded')",
        )
        .bind(id)
        .execute(&mut admin)
        .await
        .unwrap();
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
        assert!(dead(&db, DeadCommand::List { limit: 10 }, &mut out).await.unwrap());
        let listed = String::from_utf8(out).unwrap();
        assert!(
            listed.contains(&first.to_string()) && listed.contains("MaxPayloadExceeded"),
            "{listed}"
        );

        let mut out = Vec::new();
        assert!(dead(&db, DeadCommand::Replay { id: first }, &mut out).await.unwrap());
        assert_eq!(String::from_utf8(out).unwrap(), format!("replayed {first}\n"));
        assert_eq!(queue_counts(&tdb).await, (1, 0));

        dead_row(&tdb, second).await;
        let mut out = Vec::new();
        assert!(dead(&db, DeadCommand::Discard { id: second }, &mut out).await.unwrap());
        assert_eq!(queue_counts(&tdb).await, (1, 0));

        let mut out = Vec::new();
        assert!(!dead(&db, DeadCommand::Discard { id: second }, &mut out).await.unwrap());
        assert_eq!(String::from_utf8(out).unwrap(), format!("no dead row {second}\n"));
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
