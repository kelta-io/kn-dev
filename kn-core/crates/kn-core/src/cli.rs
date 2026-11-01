//! The `kn-core` command line: `serve` (the default) and `migrate`.
//!
//! Subcommands replace profiles and toggles (spec p1/01, C19): `serve` never migrates, and
//! `migrate` is the one schema writer.

use std::process::ExitCode;

use clap::{Parser, Subcommand};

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
    /// Apply the core's schema migrations, then exit.
    Migrate,
}

impl Cli {
    /// The subcommand to run.
    pub fn command(&self) -> Command {
        self.command.unwrap_or(Command::Serve)
    }
}

/// The binary's entry point: parse arguments (exit 2 on a usage error), then run the
/// subcommand. Each reads its own config (exit 78): `serve` the whole bootstrap, `migrate` only
/// the `DATABASE_*` values (spec p1/02, C15).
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
                Ok(vec![crate::service(b, crate::schema::MIGRATE_COMMAND)?])
            })
        }
        Command::Migrate => crate::migrate::main(),
    }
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
    use crate::testing::{Running, migrate};

    fn bootstrap() -> Bootstrap {
        Bootstrap::from_vars([
            ("DATABASE_URL", "postgres://kelta@db/kelta"),
            ("NATS_URL", "nats://nats:4222"),
            ("KELTA_ENCRYPTION_KEY", "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="),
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
        let service = crate::service(&bootstrap(), crate::schema::MIGRATE_COMMAND).unwrap();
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
        let running = Running::start(tdb.db()).await;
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

        let running = Running::start(tdb.db()).await;
        running.wait_ready().await;
        assert_eq!(running.stop().await, Exit::Clean);
    }

    #[test]
    fn unknown_subcommand_is_a_usage_error() {
        let e = Cli::try_parse_from(["kn-core", "bogus"]).unwrap_err();
        assert_eq!(e.exit_code(), 2);
    }
}
