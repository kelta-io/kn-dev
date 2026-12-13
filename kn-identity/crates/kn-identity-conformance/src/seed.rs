//! Test only: `seed-clients <FILE>` writes the conformance suite's clients into
//! `identity.clients` (spec p1/09a Q2, blocker a).
//!
//! `identity.clients` is a platform setting of kn-identity's package. kn-core installs the
//! package's setting definitions at migrate from v0.14.0; before that, core's registry dropped
//! the value of a key it had no definition for. So in one `PlatformTx` this command inserts each
//! definition of kn-identity's package that core's `setting_definition` lacks (none on kn-core
//! v0.14.0 and later; owner `module:kn-identity`, an existing row is kept), then sets the
//! platform value of `identity.clients`. It never broadcasts a `ConfigChanged`, so it runs before `serve`, which
//! loads the settings at startup.
//!
//! The file is checked as kn-identity checks the setting (every client parses and
//! [`kn_identity::clients::problems`] is empty) before anything is written. It holds no secret:
//! the confidential clients' secrets come from `client-secret --out`.

use std::future::Future;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::Args;
use kn_config::{DatabaseBootstrap, EXIT_CONFIG, Telemetry};
use kn_db::migrate::check_schema;
use kn_db::{Db, DbOptions};
use kn_identity::clients::Client;
use kn_identity::settings::{CLIENTS, DEFINITIONS_JSON, OWNER};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::cli::{BUILD, MIGRATE_COMMAND};

/// The label of the seed's `PlatformTx`.
pub const SEED_TX: &str = "conformance seed";

/// The definition fields kn-identity's package uses, and the column each fills.
const FIELDS: [(&str, &str); 12] = [
    ("key", "key"),
    ("label", "label"),
    ("description", "description"),
    ("category", "category"),
    ("schema", "schema"),
    ("default", "default_value"),
    ("allowedScopes", "allowed_scopes"),
    ("exposure", "exposure"),
    ("writePermission", "write_permission"),
    ("protected", "protected"),
    ("guard", "guard"),
    // kn-core's migration 0142 (spec p9/09 R24): absent is NULL, the nearest value.
    ("combine", "combine"),
];

/// The arguments of `seed-clients`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct SeedArgs {
    /// A JSON file holding the identity.clients value: an array of clients.
    #[arg(value_name = "FILE")]
    pub file: PathBuf,
}

/// Why the seed failed.
#[derive(Debug, thiserror::Error)]
pub enum SeedError {
    /// The clients file or kn-identity's package is not usable.
    #[error("{0}")]
    Invalid(String),
    /// The schema is behind.
    #[error("{0}")]
    NotMigrated(String),
    /// The database failed.
    #[error("database: {0}")]
    Database(String),
}

/// One `setting_definition` row: each present field's column and its value.
#[derive(Debug, Clone, PartialEq)]
pub struct DefinitionRow {
    /// The setting key.
    pub key: String,
    /// `(column, value)` for each field the record sets, in [`FIELDS`] order.
    pub columns: Vec<(&'static str, Value)>,
}

/// `seed-clients`: reads the `DATABASE_*` values and the file, then seeds. Exits `0`, `1`, or `78`
/// for the config.
pub fn main(args: &SeedArgs) -> ExitCode {
    let config = match DatabaseBootstrap::from_env_with(&[kn_identity::config::VARS]) {
        Ok(config) => config,
        Err(errors) => {
            for line in errors.to_string().lines() {
                eprintln!("config error: {line}");
            }
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    let clients = match std::fs::read_to_string(&args.file)
        .map_err(|e| format!("{}: {e}", args.file.display()))
        .and_then(|text| read_clients(&text))
    {
        Ok(clients) => clients,
        Err(problem) => {
            eprintln!("seed-clients: {problem}");
            return ExitCode::from(1);
        }
    };
    job(&config.telemetry, async {
        let db = Db::connect(&config.database, DbOptions::default()).map_err(|e| SeedError::Database(e.to_string()))?;
        let result = seed(&db, &clients).await;
        db.close().await;
        result
    })
}

/// The clients of `text`, checked as kn-identity checks `identity.clients`: the value to store.
pub fn read_clients(text: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    let clients: Vec<Client> =
        serde_json::from_value(value.clone()).map_err(|e| format!("not a list of clients: {e}"))?;
    if clients.is_empty() {
        return Err("no clients".to_owned());
    }
    let problems = kn_identity::clients::problems(&clients);
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    Ok(value)
}

/// The `setting_definition` rows of kn-identity's package. A field this mapping does not know
/// fails, so a new package field is never dropped silently.
pub fn definition_rows() -> Result<Vec<DefinitionRow>, String> {
    let package: Value = serde_json::from_str(DEFINITIONS_JSON).map_err(|e| e.to_string())?;
    let records = package
        .get("records")
        .and_then(Value::as_array)
        .ok_or("the package's setting definitions have no records")?;
    records
        .iter()
        .map(|record| {
            let object = record.as_object().ok_or("a definition is not an object")?;
            definition_row(object)
        })
        .collect()
}

fn definition_row(record: &Map<String, Value>) -> Result<DefinitionRow, String> {
    let key = record
        .get("key")
        .and_then(Value::as_str)
        .ok_or("a definition has no key")?
        .to_owned();
    if let Some(unknown) = record.keys().find(|k| !FIELDS.iter().any(|(f, _)| f == k)) {
        return Err(format!("{key}: field {unknown} has no column here"));
    }
    let columns = FIELDS
        .iter()
        .filter_map(|(field, column)| record.get(*field).map(|v| (*column, v.clone())))
        .collect();
    Ok(DefinitionRow { key, columns })
}

/// Inserts the package's missing definitions and sets `identity.clients` to `clients`, in one
/// `PlatformTx`. Returns how many definitions were inserted.
pub async fn seed(db: &Db, clients: &Value) -> Result<u64, SeedError> {
    let rows = definition_rows().map_err(SeedError::Invalid)?;
    check_schema(db, &kn_core::schema::migrations(), MIGRATE_COMMAND)
        .await
        .map_err(|e| SeedError::NotMigrated(e.to_string()))?;
    let database = |e: sqlx::Error| SeedError::Database(e.to_string());
    let mut tx = db
        .begin_platform(SEED_TX)
        .await
        .map_err(|e| SeedError::Database(e.to_string()))?;
    let mut inserted = 0;
    for row in &rows {
        // Each column is bound as JSON text and read back with `->>` or `->`, so one statement
        // serves every row whatever fields it sets; a missing field keeps the column default.
        let fields: Map<String, Value> = row
            .columns
            .iter()
            .map(|(column, value)| ((*column).to_owned(), value.clone()))
            .collect();
        let done = sqlx::query(
            "INSERT INTO setting_definition (id, key, label, description, category, schema, default_value, \
                 allowed_scopes, exposure, write_permission, protected, guard, combine, owner, updated_at) \
             SELECT $1, f->>'key', f->>'label', COALESCE(f->>'description', ''), f->>'category', \
                 f->'schema', f->'default_value', f->'allowed_scopes', f->>'exposure', \
                 COALESCE(f->>'write_permission', 'CUSTOMIZE_APPLICATION'), \
                 COALESCE((f->>'protected')::boolean, false), \
                 COALESCE((f->>'guard')::boolean, false), f->>'combine', $3, now() \
             FROM (SELECT $2::jsonb AS f) AS fields \
             ON CONFLICT (key) DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(Value::Object(fields).to_string())
        .bind(OWNER)
        .execute(tx.conn())
        .await
        .map_err(database)?;
        inserted += done.rows_affected();
    }
    sqlx::query(
        "INSERT INTO setting_platform_value (id, scope, tier_id, key, value, updated_at) \
         VALUES ($1, 'platform', NULL, $2, $3::jsonb, now()) \
         ON CONFLICT (scope, tier_id, key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
    )
    .bind(Uuid::now_v7())
    .bind(CLIENTS)
    .bind(clients.to_string())
    .execute(tx.conn())
    .await
    .map_err(database)?;
    tx.commit().await.map_err(|e| SeedError::Database(e.to_string()))?;
    tracing::info!(
        definitions = rows.len(),
        inserted,
        "seeded kn-identity's setting definitions and identity.clients (test only)"
    );
    Ok(inserted)
}

/// Runs `work` with telemetry to stderr on a current-thread runtime, as kn-identity-admin's
/// commands do; a failure logs its message and exits `1`.
fn job<T>(telemetry: &Telemetry, work: impl Future<Output = Result<T, SeedError>>) -> ExitCode {
    let guard = match kn_telemetry::init_to(telemetry, BUILD.name, BUILD.version, kn_telemetry::LogTarget::Stderr) {
        Ok(guard) => guard,
        Err(e) => {
            eprintln!("telemetry: {e}");
            return ExitCode::from(1);
        }
    };
    let code = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => match runtime.block_on(work) {
            Ok(_) => ExitCode::SUCCESS,
            Err(e) => {
                tracing::error!(command = "seed-clients", problem = %e, "failed");
                ExitCode::from(1)
            }
        },
        Err(e) => {
            tracing::error!(error = %e, "cannot start the tokio runtime");
            ExitCode::from(1)
        }
    };
    guard.shutdown(Duration::from_secs(5));
    code
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use kn_identity::settings::IdentitySettings;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use super::*;
    use crate::testing::migrated;

    /// The suite's clients, as `conformance/run.sh` seeds them.
    const SUITE_CLIENTS: &str = include_str!("../../../conformance/clients.json");

    #[test]
    fn every_package_definition_maps_to_a_row() {
        let rows = definition_rows().unwrap();
        assert!(rows.iter().any(|r| r.key == CLIENTS), "identity.clients is defined");
        for row in &rows {
            for column in [
                "key",
                "label",
                "category",
                "schema",
                "default_value",
                "allowed_scopes",
                "exposure",
            ] {
                assert!(
                    row.columns.iter().any(|(c, _)| *c == column),
                    "{}: {column} is NOT NULL without a default",
                    row.key
                );
            }
        }
    }

    #[test]
    fn an_unknown_definition_field_fails() {
        let record = serde_json::json!({ "key": "identity.x", "userEditable": true });
        let e = definition_row(record.as_object().unwrap()).unwrap_err();
        assert!(e.contains("userEditable"), "{e}");
    }

    #[test]
    fn the_suite_clients_pass_identitys_checks_and_hold_no_secret() {
        let value = read_clients(SUITE_CLIENTS).unwrap();
        let clients: Vec<Client> = serde_json::from_value(value).unwrap();
        assert!(clients.len() >= 2, "the basic plan needs two clients");
        assert!(
            clients
                .iter()
                .all(|c| c.client_type == kn_identity::clients::ClientType::Confidential),
            "the suite authenticates at the token endpoint"
        );
        assert!(
            !SUITE_CLIENTS.to_lowercase().contains("secret\""),
            "no secret in the file"
        );
    }

    /// Spec p1/09b Q17: the basic plan's `oidcc-refresh-token` needs refresh tokens on both
    /// clients, and the RP-Initiated Logout plan returns to the suite's `post_logout_redirect`
    /// under the `exact` rule.
    #[test]
    fn the_suite_clients_refresh_and_return_after_sign_out() {
        let value = read_clients(SUITE_CLIENTS).unwrap();
        let clients: Vec<Client> = serde_json::from_value(value).unwrap();
        for c in &clients {
            assert!(c.refresh_tokens, "{}: refreshTokens", c.client_id);
            assert_eq!(
                c.post_logout_redirect_rule,
                Some(kn_identity::clients::PostLogoutRule::Exact),
                "{}",
                c.client_id
            );
            let callback = c.redirect_uris[0].strip_suffix("/callback").unwrap();
            assert_eq!(
                c.post_logout_redirect_uris,
                vec![format!("{callback}/post_logout_redirect")],
                "{}: the suite's post_logout_redirect next to its callback",
                c.client_id
            );
        }
    }

    #[test]
    fn a_bad_client_list_is_refused_before_anything_is_written() {
        for (text, expect) in [
            ("[]", "no clients"),
            ("{", "not JSON"),
            (r#"[{"clientId": "x"}]"#, "not a list of clients"),
            (
                r#"[{"clientId": "x", "name": "x", "type": "public", "redirectRule": "exact",
                     "redirectUris": ["http://evil.example/cb"], "scopes": ["openid"],
                     "accessTokenTtlSeconds": 300, "idTokenTtlSeconds": 300, "clientSecret": "s"}]"#,
                "not a list of clients",
            ),
        ] {
            let e = read_clients(text).unwrap_err();
            assert!(e.contains(expect), "{text}: {e}");
        }
    }

    /// The seeded value reaches kn-identity's reader through core's settings registry, as
    /// `client-secret` and `serve` read it.
    #[sqlx::test(migrations = false)]
    async fn seeded_clients_reach_identitys_reader_through_core(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let db = tdb.db();
        let read = || async {
            let settings = IdentitySettings::new(kn_core::settings::over(
                &db,
                &core_tenancy::TenantRegistry::new(db.clone()),
            ));
            settings.settings().load().await.unwrap();
            settings.platform().clients()
        };
        let before = read().await;
        let value = read_clients(SUITE_CLIENTS).unwrap();
        let expected: Vec<Client> = serde_json::from_value(value.clone()).unwrap();
        assert_ne!(before, expected);

        // kn-core from v0.14.0 installs kn-identity's definitions at migrate; an older core has
        // none. Either way the seed inserts only the missing ones, and every one exists after it.
        let keys: Vec<String> = definition_rows().unwrap().into_iter().map(|r| r.key).collect();
        let inserted = seed(&db, &value).await.unwrap();
        assert!(inserted <= u64::try_from(keys.len()).unwrap());
        let mut tx = db.begin_platform(SEED_TX).await.unwrap();
        let present: i64 = sqlx::query_scalar("SELECT count(*) FROM setting_definition WHERE key = ANY($1)")
            .bind(&keys)
            .fetch_one(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(present, i64::try_from(keys.len()).unwrap());
        assert_eq!(read().await, expected);

        // A rerun keeps the definitions and replaces the value.
        let one = serde_json::json!([value[0].clone()]);
        assert_eq!(seed(&db, &one).await.unwrap(), 0);
        assert_eq!(read().await, expected[..1].to_vec());
    }
}
