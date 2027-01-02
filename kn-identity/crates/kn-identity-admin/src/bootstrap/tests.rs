#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clap::Parser;
use kn_db::testing::TestDatabase;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};

use super::*;
use crate::testing::{migrated, scratch_dir};

const SLUG: &str = "acme";
const EMAIL: &str = "admin@example.test";
const PASSWORD: &str = "correct horse battery staple 42";
const ISSUER: &str = "https://auth.example.test";
const MIGRATE: &str = "kn migrate";

#[test]
fn declared_caller_variables_are_accepted_but_unknown_values_stay_redacted() {
    const EXTRA: kn_config::ServiceVars = kn_config::ServiceVars {
        service: "test-edge",
        vars: &[kn_config::VarSpec {
            name: "KN_EDGE_UPSTREAM_POOL_MAX",
            required: false,
            default: None,
            secret: false,
            format: "integer",
        }],
    };
    let vars = [
        ("DATABASE_URL", "postgres://placeholder@localhost/placeholder"),
        ("KELTA_AUTH_ISSUER_URI", ISSUER),
        ("KN_BOOTSTRAP_TENANT_SLUG", SLUG),
        ("KN_BOOTSTRAP_TENANT_NAME", "Acme"),
        ("KN_BOOTSTRAP_ADMIN_EMAIL", EMAIL),
        ("KN_EDGE_UPSTREAM_POOL_MAX", "16"),
    ];
    assert!(Config::from_vars_with(vars, &[identity_config::VARS, EXTRA]).is_ok());
    assert!(Config::from_vars(vars).is_err());
    let mut unknown = vars.to_vec();
    unknown.push(("KN_UNDECLARED_TEST", "must-never-appear"));
    let errors = Config::from_vars_with(unknown, &[identity_config::VARS, EXTRA]).unwrap_err();
    assert!(errors.to_string().contains("KN_UNDECLARED_TEST"));
    assert!(!errors.to_string().contains("must-never-appear"));
}

#[derive(Debug, Parser)]
struct Cli {
    #[command(flatten)]
    args: BootstrapArgs,
}

fn config(tdb: &TestDatabase, slug: &str, email: &str, password: Option<&str>) -> Config {
    let mut vars = vec![
        (
            "DATABASE_URL",
            "postgres://placeholder@localhost/placeholder".to_owned(),
        ),
        ("KELTA_AUTH_ISSUER_URI", ISSUER.to_owned()),
        ("KN_BOOTSTRAP_TENANT_SLUG", slug.to_owned()),
        ("KN_BOOTSTRAP_TENANT_NAME", "Acme".to_owned()),
        ("KN_BOOTSTRAP_ADMIN_EMAIL", email.to_owned()),
    ];
    if let Some(password) = password {
        vars.push(("KELTA_BOOTSTRAP_ADMIN_PASSWORD", password.to_owned()));
    }
    let mut config = Config::from_vars(vars).unwrap();
    config.database = tdb.database();
    config
}

fn link_to(path: &Path) -> BootstrapArgs {
    BootstrapArgs {
        claim_link_out: Some(path.to_owned()),
        reset_admin_credential: false,
    }
}

async fn bootstrap(config: &Config, args: &BootstrapArgs) -> Result<Report, BootstrapError> {
    run(config, args, MIGRATE).await
}

/// The admin's credential (hash, `force_change`), read in the tenant's `TenantTx`.
async fn credential(db: &Db, tenant: TenantId, user: Uuid) -> Option<(String, bool)> {
    let mut tx = db
        .begin_tenant(&store::scope(tenant), kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let found = sql::credential(&mut tx, user).await.unwrap();
    tx.commit().await.unwrap();
    found.map(|c| (c.password_hash.expose().clone(), c.force_change))
}

/// The user's open links: id and lifetime in seconds.
async fn open_links(tdb: &TestDatabase, user: Uuid) -> Vec<(Uuid, i64)> {
    let mut admin = tdb.admin().await;
    sqlx::query_as(
        "SELECT id, extract(epoch FROM expires_at - created_at)::bigint FROM identity.claim_link \
         WHERE user_id = $1 AND redeemed_at IS NULL AND revoked_at IS NULL",
    )
    .bind(user)
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

async fn grants_in_effect(tdb: &TestDatabase) -> i64 {
    let mut admin = tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM platform_admin WHERE revoked_at IS NULL")
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

async fn tenants(tdb: &TestDatabase) -> i64 {
    let mut admin = tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM tenant")
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

async fn add_user(tdb: &TestDatabase, tenant: TenantId, email: &str, user_type: &str, status: &str) -> Uuid {
    let id = Uuid::now_v7();
    let mut admin = tdb.admin().await;
    sqlx::query(
        "INSERT INTO platform_user (id, tenant_id, email, user_type, status, updated_at) \
         VALUES ($1, $2, $3, $4, $5, now())",
    )
    .bind(id)
    .bind(tenant.as_uuid())
    .bind(email)
    .bind(user_type)
    .bind(status)
    .execute(&mut admin)
    .await
    .unwrap();
    id
}

fn read_link(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap().trim_end().to_owned()
}

#[test]
fn reset_without_claim_link_out_is_a_usage_error() {
    let e = Cli::try_parse_from(["kn", "--reset-admin-credential"]).unwrap_err();
    assert_eq!(e.exit_code(), 2);
    let ok = Cli::try_parse_from(["kn", "--reset-admin-credential", "--claim-link-out", "/tmp/x"]).unwrap();
    assert!(ok.args.reset_admin_credential);
    assert_eq!(Cli::try_parse_from(["kn"]).unwrap().args, BootstrapArgs::default());
}

#[test]
fn config_names_each_problem_and_never_a_value() {
    let errors = Config::from_vars([
        ("KELTA_AUTH_ISSUER_URI", "http://auth.example.test"),
        ("KN_BOOTSTRAP_ADMIN_EMAIL", "not-an-address"),
        ("KELTA_BOOTSTRAP_ADMIN_PASSWORD", "a-secret-password-value"),
    ])
    .unwrap_err();
    let text = errors.to_string();
    for name in [
        "DATABASE_URL",
        "KELTA_AUTH_ISSUER_URI",
        "KN_BOOTSTRAP_TENANT_SLUG",
        "KN_BOOTSTRAP_TENANT_NAME",
        "KN_BOOTSTRAP_ADMIN_EMAIL",
    ] {
        assert!(text.contains(name), "{name} missing from {text}");
    }
    for value in ["not-an-address", "a-secret-password-value", "auth.example.test"] {
        assert!(!text.contains(value), "{value} leaked: {text}");
    }
    let debug = format!(
        "{:?}",
        Config::from_vars([
            ("DATABASE_URL", "postgres://u@h/d"),
            ("KELTA_AUTH_ISSUER_URI", ISSUER),
            ("KN_BOOTSTRAP_TENANT_SLUG", SLUG),
            ("KN_BOOTSTRAP_TENANT_NAME", "Acme"),
            ("KN_BOOTSTRAP_ADMIN_EMAIL", EMAIL),
            ("KELTA_BOOTSTRAP_ADMIN_PASSWORD", PASSWORD),
        ])
        .unwrap()
    );
    assert!(!debug.contains(PASSWORD), "{debug}");
}

/// Finding 17: the core steps take C10's lock first, so a concurrent `LAST_PLATFORM_ADMIN`
/// writer and a bootstrap cannot both pass the count.
#[sqlx::test(migrations = false)]
async fn core_steps_take_the_c10_lock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let db = tdb.db();
    let mut holder = db.begin_platform("test-holder").await.unwrap();
    grant::lock(holder.conn()).await.unwrap();
    let cfg = config(&tdb, SLUG, EMAIL, None);
    let task = tokio::spawn(async move { bootstrap(&cfg, &BootstrapArgs::default()).await });
    tokio::time::sleep(Duration::from_millis(750)).await;
    assert!(!task.is_finished(), "bootstrap ran without the lock");
    assert_eq!(tenants(&tdb).await, 0);
    holder.commit().await.unwrap();
    let report = task.await.unwrap().unwrap();
    assert!(report.provisioned && report.granted);
    assert_eq!(grants_in_effect(&tdb).await, 1);
}

/// Finding 17: first access is a write of the bootstrap tenant (its `TenantTx`; the row carries
/// the tenant, which RLS checks).
#[sqlx::test(migrations = false)]
async fn first_access_runs_in_a_tenant_tx(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let report = bootstrap(&config(&tdb, SLUG, EMAIL, Some(PASSWORD)), &BootstrapArgs::default())
        .await
        .unwrap();
    assert_eq!(report.access, Access::PasswordSet);
    let db = tdb.db();
    assert!(credential(&db, report.tenant, report.admin).await.is_some());
    let other = TenantId::from_uuid(Uuid::now_v7()).unwrap();
    assert!(credential(&db, other, report.admin).await.is_none());
    let mut admin = tdb.admin().await;
    let tenant: Uuid = sqlx::query_scalar("SELECT tenant_id FROM identity.password_credential WHERE user_id = $1")
        .bind(report.admin)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(tenant, report.tenant.as_uuid());
}

#[sqlx::test(migrations = false)]
async fn missing_admin_user_exits_1(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    bootstrap(&config(&tdb, SLUG, EMAIL, None), &BootstrapArgs::default())
        .await
        .unwrap();
    let e = bootstrap(
        &config(&tdb, SLUG, "someone.else@example.test", Some(PASSWORD)),
        &BootstrapArgs::default(),
    )
    .await
    .unwrap_err();
    assert!(matches!(e, BootstrapError::NoAdmin(_)), "{e}");
    assert_eq!(e.to_string(), "no user with KN_BOOTSTRAP_ADMIN_EMAIL in tenant acme");
}

/// Spec p1/10 Q7: the issuer base's path segment is reserved, so a first tenant named after it
/// (`auth` under `…/auth`) is refused before anything is written; the same slug under an issuer
/// without a path is provisioned.
#[sqlx::test(migrations = false)]
async fn the_issuer_segment_is_not_a_tenant_slug(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let mut under_path = config(&tdb, "auth", EMAIL, None);
    under_path.issuer = IssuerBase::parse("https://example.test/auth").unwrap();
    let e = bootstrap(&under_path, &BootstrapArgs::default()).await.unwrap_err();
    assert!(matches!(e, BootstrapError::Provision(_)), "{e}");
    assert_eq!(tenants(&tdb).await, 0);
    bootstrap(&config(&tdb, "auth", EMAIL, None), &BootstrapArgs::default())
        .await
        .unwrap();
    assert_eq!(tenants(&tdb).await, 1);
}

/// Finding 17: an admin who is not `ACTIVE` or not `INTERNAL` exits `1`, and nothing changes.
#[sqlx::test(migrations = false)]
async fn inactive_or_portal_admin_exits_1(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let first = bootstrap(&config(&tdb, SLUG, EMAIL, None), &BootstrapArgs::default())
        .await
        .unwrap();
    let db = tdb.db();
    let mut admin = tdb.admin().await;
    sqlx::query("UPDATE platform_admin SET revoked_at = now()")
        .execute(&mut admin)
        .await
        .unwrap();
    for (email, user_type, status) in [
        ("portal@example.test", "PORTAL", "ACTIVE"),
        ("inactive@example.test", "INTERNAL", "INACTIVE"),
    ] {
        let user = add_user(&tdb, first.tenant, email, user_type, status).await;
        let dir = scratch_dir();
        let e = bootstrap(&config(&tdb, SLUG, email, Some(PASSWORD)), &link_to(&dir.join("link")))
            .await
            .unwrap_err();
        assert!(matches!(e, BootstrapError::AdminNotActiveInternal(_)), "{e}");
        assert_eq!(
            e.to_string(),
            "the KN_BOOTSTRAP_ADMIN_EMAIL user of tenant acme is not an ACTIVE INTERNAL user"
        );
        assert!(credential(&db, first.tenant, user).await.is_none());
        assert!(open_links(&tdb, user).await.is_empty());
        assert!(!dir.join("link").exists());
        assert_eq!(grants_in_effect(&tdb).await, 0, "no grant");
    }
}

/// Finding 17 and `AY:137-141`: the bootstrap password is stored with `force_change`; a password
/// that breaks a rule is refused, naming the rule, and stores nothing.
#[sqlx::test(migrations = false)]
async fn bootstrap_password_sets_force_change(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let db = tdb.db();
    let e = bootstrap(&config(&tdb, SLUG, EMAIL, Some("short")), &BootstrapArgs::default())
        .await
        .unwrap_err();
    assert!(e.to_string().contains("Password must be at least 15 characters"), "{e}");
    assert!(!e.to_string().contains("short\""), "{e}");
    let report = bootstrap(&config(&tdb, SLUG, EMAIL, Some(PASSWORD)), &BootstrapArgs::default())
        .await
        .unwrap();
    assert!(!report.provisioned, "the refused run provisioned already");
    assert_eq!(report.access, Access::PasswordSet);
    let (hash, force_change) = credential(&db, report.tenant, report.admin).await.unwrap();
    assert!(force_change);
    assert!(hash.starts_with("{argon2}$argon2id$"), "{hash}");
    assert!(!hash.contains(PASSWORD));
}

const LOOPBACK_ISSUER: &str = "http://localhost:8080/auth";

/// `config` of a local stack: a loopback issuer, [`PASSWORD`] and `KN_BOOTSTRAP_LOCAL_PASSWORD`.
fn local_config(tdb: &TestDatabase) -> Config {
    let mut config = config(tdb, SLUG, EMAIL, Some(PASSWORD));
    config.issuer = IssuerBase::parse(LOOPBACK_ISSUER).unwrap();
    config.local_password = true;
    config
}

/// Whether the admin's credential is loopback-only.
async fn loopback_only(db: &Db, report: &Report) -> bool {
    let mut tx = db
        .begin_tenant(&store::scope(report.tenant), kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let found = sql::credential(&mut tx, report.admin).await.unwrap().unwrap();
    tx.commit().await.unwrap();
    found.loopback_only
}

/// Kn-dev spec ops/dev-quickstart C1: the variable is refused (exit `78`, before the database is
/// opened) unless the issuer is a loopback address; without a password it does nothing.
#[test]
fn a_local_password_needs_a_loopback_issuer() {
    let read = |issuer: &str, local: &str, password: Option<&str>| {
        let mut vars = vec![
            ("DATABASE_URL", "postgres://placeholder@localhost/placeholder"),
            ("KELTA_AUTH_ISSUER_URI", issuer),
            ("KN_BOOTSTRAP_TENANT_SLUG", SLUG),
            ("KN_BOOTSTRAP_TENANT_NAME", "Acme"),
            ("KN_BOOTSTRAP_ADMIN_EMAIL", EMAIL),
            ("KN_BOOTSTRAP_LOCAL_PASSWORD", local),
        ];
        vars.extend(password.map(|p| ("KELTA_BOOTSTRAP_ADMIN_PASSWORD", p)));
        Config::from_vars(vars)
    };
    for issuer in [
        LOOPBACK_ISSUER,
        "http://127.0.0.1:8080/auth",
        "http://[::1]:8080/auth",
        "https://localhost/auth",
    ] {
        assert!(read(issuer, "true", Some(PASSWORD)).unwrap().local_password, "{issuer}");
        assert!(
            !read(issuer, "false", Some(PASSWORD)).unwrap().local_password,
            "{issuer}"
        );
    }
    for issuer in [
        ISSUER,
        "https://localhost.example.test",
        "https://192.168.1.10:8443",
        "https://10.0.0.1",
        "https://0.0.0.0",
    ] {
        let errors = read(issuer, "true", Some(PASSWORD)).unwrap_err();
        let text = errors.to_string();
        assert!(text.contains("KN_BOOTSTRAP_LOCAL_PASSWORD"), "{issuer}: {text}");
        assert!(!text.contains(PASSWORD), "{text}");
        assert!(
            !read(issuer, "false", Some(PASSWORD)).unwrap().local_password,
            "{issuer}"
        );
        for none in [None, Some("")] {
            assert!(!read(issuer, "true", none).unwrap().local_password, "{issuer}");
        }
    }
    let errors = read(LOOPBACK_ISSUER, "yes", Some(PASSWORD)).unwrap_err();
    assert!(
        errors
            .to_string()
            .contains("KN_BOOTSTRAP_LOCAL_PASSWORD: must be true or false"),
        "{errors}"
    );
}

/// Kn-dev spec ops/dev-quickstart C1: the password is stored marked and with no forced change; a
/// rerun, with or without the variable, leaves an existing credential as it is.
#[sqlx::test(migrations = false)]
async fn a_local_password_is_marked_and_not_forced(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let db = tdb.db();
    let local = local_config(&tdb);
    let report = bootstrap(&local, &BootstrapArgs::default()).await.unwrap();
    assert_eq!(report.access, Access::LocalPasswordSet);
    let first = credential(&db, report.tenant, report.admin).await.unwrap();
    assert!(!first.1, "no forced change");
    assert!(loopback_only(&db, &report).await);

    let mut plain = local.clone();
    plain.local_password = false;
    for again in [&local, &plain] {
        let report = bootstrap(again, &BootstrapArgs::default()).await.unwrap();
        assert_eq!(report.access, Access::Kept);
        assert_eq!(credential(&db, report.tenant, report.admin).await.unwrap(), first);
        assert!(loopback_only(&db, &report).await);
    }

    // The way back in from a public address: the reset deletes the credential and its mark.
    let dir = scratch_dir();
    let mut public = local.clone();
    public.issuer = IssuerBase::parse(ISSUER).unwrap();
    public.local_password = false;
    let args = BootstrapArgs {
        reset_admin_credential: true,
        ..link_to(&dir.join("link"))
    };
    let report = bootstrap(&public, &args).await.unwrap();
    assert_eq!(report.access, Access::CredentialReset);
    assert!(credential(&db, report.tenant, report.admin).await.is_none());
}

/// A credential bootstrap stores without the variable is never marked.
#[sqlx::test(migrations = false)]
async fn a_password_without_the_variable_is_not_marked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let mut config = local_config(&tdb);
    config.local_password = false;
    let report = bootstrap(&config, &BootstrapArgs::default()).await.unwrap();
    assert_eq!(report.access, Access::PasswordSet);
    assert!(credential(&tdb.db(), report.tenant, report.admin).await.unwrap().1);
    assert!(!loopback_only(&tdb.db(), &report).await);
}

/// `platform.public-base-url` as the database holds it.
async fn public_base_url(tdb: &TestDatabase) -> Option<serde_json::Value> {
    let mut admin = tdb.admin().await;
    sqlx::query_scalar::<_, String>(
        "SELECT value::text FROM setting_platform_value WHERE key = 'platform.public-base-url'",
    )
    .fetch_optional(&mut admin)
    .await
    .unwrap()
    .map(|text| serde_json::from_str(&text).unwrap())
}

async fn bootstrap_with_url(tdb: &TestDatabase, url: Option<&str>) -> AppUrl {
    let mut config = config(tdb, SLUG, EMAIL, None);
    config.app_url = url.map(|url| IssuerBase::parse(url).unwrap());
    bootstrap(&config, &BootstrapArgs::default()).await.unwrap().app_url
}

/// Kn-dev spec ops/dev-quickstart C4: a blank setting takes the address, a local stack may move
/// its port, the same address again writes nothing, and each write is broadcast by the outbox.
#[sqlx::test(migrations = false)]
async fn the_app_url_is_written_when_blank_or_loopback(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let queued = async || -> i64 {
        let mut admin = tdb.admin().await;
        sqlx::query_scalar(
            "SELECT count(*) FROM platform_outbox WHERE kind = 'kn.config.setting-platform-values.changed'",
        )
        .fetch_one(&mut admin)
        .await
        .unwrap()
    };
    assert_eq!(bootstrap_with_url(&tdb, None).await, AppUrl::NotGiven);
    assert_eq!(public_base_url(&tdb).await, None);
    let before = queued().await;
    for (url, done, events) in [
        ("http://localhost:8080", AppUrl::Written, 1),
        ("http://localhost:8080", AppUrl::Unchanged, 1),
        ("http://localhost:8090", AppUrl::Written, 2),
        ("http://127.0.0.1:8090", AppUrl::Written, 3),
    ] {
        assert_eq!(bootstrap_with_url(&tdb, Some(url)).await, done, "{url}");
        assert_eq!(public_base_url(&tdb).await, Some(serde_json::json!(url)));
        assert_eq!(queued().await - before, events, "{url}");
    }
    assert_eq!(bootstrap_with_url(&tdb, None).await, AppUrl::NotGiven);
    assert_eq!(
        public_base_url(&tdb).await,
        Some(serde_json::json!("http://127.0.0.1:8090"))
    );
}

/// Kn-dev spec ops/dev-quickstart C4: a stored public address stays, and a local one is never
/// replaced by a public one; a value that is no address is refused by name.
#[sqlx::test(migrations = false)]
async fn a_public_address_is_never_replaced(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    // A first public address is written like any other.
    assert_eq!(
        bootstrap_with_url(&tdb, Some("https://app.example.test")).await,
        AppUrl::Written
    );
    for other in ["http://localhost:8080", "https://other.example.test"] {
        assert_eq!(bootstrap_with_url(&tdb, Some(other)).await, AppUrl::Kept, "{other}");
        assert_eq!(
            public_base_url(&tdb).await,
            Some(serde_json::json!("https://app.example.test"))
        );
    }
    let mut admin = tdb.admin().await;
    sqlx::query(
        "UPDATE setting_platform_value SET value = '\"http://localhost:8080\"' WHERE key = 'platform.public-base-url'",
    )
    .execute(&mut admin)
    .await
    .unwrap();
    assert_eq!(
        bootstrap_with_url(&tdb, Some("https://app.example.test")).await,
        AppUrl::Kept
    );
    assert_eq!(
        public_base_url(&tdb).await,
        Some(serde_json::json!("http://localhost:8080"))
    );

    for refused in [
        "http://app.example.test",
        "localhost:8080",
        "https://user@app.example.test",
        "https://app.example.test/",
        "https://app.example.test?x=1",
    ] {
        let errors = Config::from_vars([
            ("DATABASE_URL", "postgres://u@h/d"),
            ("KELTA_AUTH_ISSUER_URI", ISSUER),
            ("KN_BOOTSTRAP_TENANT_SLUG", SLUG),
            ("KN_BOOTSTRAP_TENANT_NAME", "Acme"),
            ("KN_BOOTSTRAP_ADMIN_EMAIL", EMAIL),
            ("KN_BOOTSTRAP_APP_URL", refused),
        ])
        .unwrap_err();
        assert!(
            errors.to_string().contains("KN_BOOTSTRAP_APP_URL"),
            "{refused}: {errors}"
        );
    }
}

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<String>>>);

struct Fields<'a>(&'a mut Vec<String>);

impl Visit for Fields<'_> {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.push(format!("{}={value}", field.name()));
    }
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.0.push(format!("{}={value:?}", field.name()));
    }
}

impl<S: tracing::Subscriber> Layer<S> for Captured {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        let mut lines = Vec::new();
        event.record(&mut Fields(&mut lines));
        self.0.lock().unwrap().extend(lines);
    }
    fn on_new_span(&self, attrs: &tracing::span::Attributes<'_>, _: &tracing::span::Id, _: Context<'_, S>) {
        let mut lines = Vec::new();
        attrs.record(&mut Fields(&mut lines));
        self.0.lock().unwrap().extend(lines);
    }
}

/// Findings 2 and 17: the link goes only to the new `0600` file. No log line (any level), the
/// run's report or the printed guidance holds it. The command prints only [`GUIDANCE`] (by
/// `main`); the real container's stdout and stderr are checked by `identity-bootstrap.sh`.
#[sqlx::test(migrations = false)]
async fn link_never_reaches_stdout_or_stderr(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let captured = Captured::default();
    let subscriber = tracing_subscriber::registry().with(
        captured
            .clone()
            .with_filter(tracing_subscriber::filter::LevelFilter::TRACE),
    );
    // tracing caches each callsite's interest. With one registered dispatcher it asks only the
    // registering thread's default, so a callsite another test thread hits first would be
    // cached as `never`. A second (no-op) dispatcher makes every registration ask both.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let _guard = tracing::subscriber::set_default(subscriber);
    let dir = scratch_dir();
    let path = dir.join("link");
    let report = bootstrap(&config(&tdb, SLUG, EMAIL, None), &link_to(&path))
        .await
        .unwrap();
    assert_eq!(report.access, Access::LinkWritten);
    let link = read_link(&path);
    let prefix = format!("{ISSUER}/{SLUG}/claim#");
    assert!(link.starts_with(&prefix), "{link}");
    let token = &link[prefix.len()..];
    assert_eq!(kn_identity::util::b64url_decode(token).unwrap().len(), 32);
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    let lines = captured.0.lock().unwrap().clone();
    assert!(
        lines.iter().any(|l| l.contains("bootstrap.claim_link_minted")),
        "{lines:?}"
    );
    for line in &lines {
        assert!(!line.contains(token) && !line.contains("/claim#"), "leaked: {line}");
    }
    assert!(!format!("{report:?}").contains(token));
    assert!(!GUIDANCE.contains("/claim#"));
}

/// P3: without `--claim-link-out` or the password, bootstrap provisions and grants and mints
/// nothing.
#[sqlx::test(migrations = false)]
async fn a_run_without_a_flag_provisions_and_mints_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let report = bootstrap(&config(&tdb, SLUG, EMAIL, None), &BootstrapArgs::default())
        .await
        .unwrap();
    assert_eq!(
        (report.provisioned, report.granted, report.access),
        (true, true, Access::NoCredential)
    );
    assert!(open_links(&tdb, report.admin).await.is_empty());
    assert!(credential(&tdb.db(), report.tenant, report.admin).await.is_none());
}

#[sqlx::test(migrations = false)]
async fn an_existing_claim_link_out_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let dir = scratch_dir();
    let path = dir.join("taken");
    std::fs::write(&path, "keep me").unwrap();
    let e = bootstrap(&config(&tdb, SLUG, EMAIL, None), &link_to(&path))
        .await
        .unwrap_err();
    assert!(matches!(e, BootstrapError::Out(OutFileError::Exists(_))), "{e}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "keep me");
    let mut admin = tdb.admin().await;
    let links: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.claim_link")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(links, 0);
}

#[sqlx::test(migrations = false)]
async fn the_bootstrap_link_expires_within_the_bootstrap_ttl(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let dir = scratch_dir();
    let report = bootstrap(&config(&tdb, SLUG, EMAIL, None), &link_to(&dir.join("link")))
        .await
        .unwrap();
    let db = tdb.db();
    let settings = IdentitySettings::new(kn_core::settings::over(&db, &TenantRegistry::new(db.clone())));
    settings.settings().load().await.unwrap();
    let ttl = i64::try_from(settings.platform().bootstrap_link_ttl().as_secs()).unwrap();
    let links = open_links(&tdb, report.admin).await;
    assert_eq!(links.len(), 1);
    assert!(links[0].1 > 0 && links[0].1 <= ttl, "{} > {ttl}", links[0].1);
}

/// A rerun changes nothing; with no effective platform admin left, a rerun grants again
/// (finding 7: the recovery).
#[sqlx::test(migrations = false)]
async fn a_rerun_changes_nothing_and_grants_again_without_an_effective_admin(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let tdb = migrated(pool, connect).await;
    let cfg = config(&tdb, SLUG, EMAIL, Some(PASSWORD));
    let first = bootstrap(&cfg, &BootstrapArgs::default()).await.unwrap();
    assert!(first.provisioned && first.granted);
    let (hash, _) = credential(&tdb.db(), first.tenant, first.admin).await.unwrap();
    let dir = scratch_dir();
    let again = bootstrap(&cfg, &link_to(&dir.join("link"))).await.unwrap();
    assert_eq!(
        (again.provisioned, again.granted, again.access),
        (false, false, Access::Kept)
    );
    assert_eq!((again.tenant, again.admin), (first.tenant, first.admin));
    assert!(!dir.join("link").exists(), "an admin with a credential gets no link");
    assert_eq!(credential(&tdb.db(), first.tenant, first.admin).await.unwrap().0, hash);
    assert_eq!(tenants(&tdb).await, 1);
    assert_eq!(grants_in_effect(&tdb).await, 1);

    let mut admin = tdb.admin().await;
    sqlx::query("UPDATE platform_admin SET revoked_at = now()")
        .execute(&mut admin)
        .await
        .unwrap();
    let recovered = bootstrap(&cfg, &BootstrapArgs::default()).await.unwrap();
    assert!(recovered.granted && !recovered.provisioned);
    assert_eq!(grants_in_effect(&tdb).await, 1);
}

/// Spec p2/17 F07: bootstrap is offline. A first run and a rerun leave no creation receipt, no
/// invitation event and no delivery work, in password and claim-file modes alike.
#[sqlx::test(migrations = false)]
async fn bootstrap_starts_no_runtime_delivery(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let dir = scratch_dir();
    let password = config(&tdb, SLUG, EMAIL, Some(PASSWORD));
    let link = config(&tdb, "second", "second@example.test", None);
    for _ in 0..2 {
        bootstrap(&password, &BootstrapArgs::default()).await.unwrap();
    }
    bootstrap(&link, &link_to(&dir.join("link"))).await.unwrap();
    let mut admin = tdb.admin().await;
    for count in [
        "SELECT count(*) FROM identity_creation_receipt",
        "SELECT count(*) FROM identity.delivery_work",
        "SELECT count(*) FROM identity.delivery_intent",
        "SELECT count(*) FROM public.outbox WHERE kind LIKE 'kn.identity.invitation-requested.%'",
        "SELECT count(*) FROM identity.outbox WHERE kind LIKE 'kn.identity.delivery-requested.%'",
    ] {
        let rows: i64 = sqlx::query_scalar(count).fetch_one(&mut admin).await.unwrap();
        assert_eq!(rows, 0, "{count}");
    }
}

/// The audit events of `name`, from their pending records.
async fn audit_events(tdb: &TestDatabase, name: &str) -> Vec<serde_json::Value> {
    let mut admin = tdb.admin().await;
    let rows: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT payload FROM identity.audit_pending ORDER BY created_at, event_id")
            .fetch_all(&mut admin)
            .await
            .unwrap();
    rows.iter()
        .map(|row| serde_json::from_slice::<serde_json::Value>(row).unwrap())
        .filter(|event| event["eventType"] == name)
        .collect()
}

/// Spec p2/11 → R6: `kn bootstrap` with a password records the first password, by the operator.
#[sqlx::test(migrations = false)]
async fn bootstrap_password_records_the_initial_change(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let cfg = config(&tdb, SLUG, EMAIL, Some(PASSWORD));
    let report = bootstrap(&cfg, &BootstrapArgs::default()).await.unwrap();
    let changed = audit_events(&tdb, "password.changed").await;
    assert_eq!(changed.len(), 1, "{changed:?}");
    assert_eq!(changed[0]["payload"]["actor"]["type"], "operator");
    assert_eq!(changed[0]["payload"]["user"], serde_json::json!(report.admin));
    assert_eq!(changed[0]["payload"]["details"]["initial"], true);
    bootstrap(&cfg, &BootstrapArgs::default()).await.unwrap();
    assert_eq!(
        audit_events(&tdb, "password.changed").await.len(),
        1,
        "a rerun changes nothing"
    );
}

/// Spec p2/11 → C8: the first tenant and the first grant are in the platform log, by the
/// operator, and a rerun adds nothing.
#[sqlx::test(migrations = false)]
async fn first_tenant_records_tenant_created_and_the_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let cfg = config(&tdb, SLUG, EMAIL, Some(PASSWORD));
    bootstrap(&cfg, &BootstrapArgs::default()).await.unwrap();
    bootstrap(&cfg, &BootstrapArgs::default()).await.unwrap();
    let mut admin = tdb.admin().await;
    let types: Vec<String> = sqlx::query_scalar(
        "SELECT convert_from(payload, 'UTF8')::jsonb ->> 'eventType' FROM platform_audit_pending ORDER BY 1",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(types, ["platform-admin.granted", "tenant.created"]);
    let operators: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM platform_audit_pending \
         WHERE convert_from(payload, 'UTF8')::jsonb #>> '{payload,actor,type}' = 'operator'",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(operators, 2);
}

/// Spec p2/11 → R6: `--reset-admin-credential` records `credential.reset`, and the link it mints
/// records `claim-link.created`, both by the operator.
#[sqlx::test(migrations = false)]
async fn reset_admin_credential_records_credential_reset(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let cfg = config(&tdb, SLUG, EMAIL, Some(PASSWORD));
    let first = bootstrap(&cfg, &BootstrapArgs::default()).await.unwrap();
    let dir = scratch_dir();
    let args = BootstrapArgs {
        claim_link_out: Some(dir.join("link")),
        reset_admin_credential: true,
    };
    bootstrap(&cfg, &args).await.unwrap();
    let reset = audit_events(&tdb, "credential.reset").await;
    assert_eq!(reset.len(), 1, "{reset:?}");
    assert_eq!(reset[0]["payload"]["actor"]["type"], "operator");
    assert_eq!(reset[0]["payload"]["user"], serde_json::json!(first.admin));
    let created = audit_events(&tdb, "claim-link.created").await;
    assert_eq!(created.len(), 1, "{created:?}");
    assert_eq!(created[0]["payload"]["actor"]["type"], "operator");
}

/// Finding 17: `--reset-admin-credential` replaces the credential with a link; an existing file
/// refuses it before anything changes.
#[sqlx::test(migrations = false)]
async fn reset_admin_credential_replaces_the_credential_with_a_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let db = tdb.db();
    let cfg = config(&tdb, SLUG, EMAIL, Some(PASSWORD));
    let first = bootstrap(&cfg, &BootstrapArgs::default()).await.unwrap();
    assert!(credential(&db, first.tenant, first.admin).await.is_some());
    let dir = scratch_dir();
    let taken = dir.join("taken");
    std::fs::write(&taken, "keep me").unwrap();
    let reset = |path: &Path| BootstrapArgs {
        claim_link_out: Some(path.to_owned()),
        reset_admin_credential: true,
    };
    let e = bootstrap(&cfg, &reset(&taken)).await.unwrap_err();
    assert!(matches!(e, BootstrapError::Out(OutFileError::Exists(_))), "{e}");
    assert!(credential(&db, first.tenant, first.admin).await.is_some(), "kept");

    let path = dir.join("link");
    let report = bootstrap(&cfg, &reset(&path)).await.unwrap();
    assert_eq!(report.access, Access::CredentialReset);
    assert!(credential(&db, first.tenant, first.admin).await.is_none());
    assert_eq!(open_links(&tdb, first.admin).await.len(), 1);
    assert!(read_link(&path).starts_with(&format!("{ISSUER}/{SLUG}/claim#")));

    // A second reset revokes the first link.
    let second = dir.join("second");
    bootstrap(&cfg, &reset(&second)).await.unwrap();
    let open = open_links(&tdb, first.admin).await;
    assert_eq!(open.len(), 1);
    assert_ne!(read_link(&path), read_link(&second));
}

/// kn-notify's version as its migrate step registers it (kn-dev spec p4/07 C27): kn-protocol's
/// `modules/kn-notify/` files, read in place (the link `tests/fixtures/modules/kn-notify`). It is
/// outside core's compiled index.
fn kn_notify() -> core_modules::seed::SeedModule {
    core_modules::seed::check(
        "kn-notify",
        bytes::Bytes::from_static(include_bytes!("../../tests/fixtures/modules/kn-notify/kn-module.json")),
        bytes::Bytes::from_static(include_bytes!("../../tests/fixtures/modules/kn-notify/kn-package.json")),
    )
    .unwrap_or_else(|problems| panic!("kn-notify's fixture: {problems:?}"))
}

/// Kn-dev spec p4/07 C28: once a module outside core's index has registered its own version,
/// bootstrap loads the distribution set from the registry before it builds the system registry,
/// so the first tenant is provisioned against the package hash serve checks, not refused as
/// `PackageNotCurrent`.
#[sqlx::test(migrations = false)]
async fn bootstrap_works_after_a_non_core_module_registered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let module = kn_notify();
    let mut items = Vec::new();
    kn_core::module_seed::seed(&tdb.db(), &["kn-notify"], std::slice::from_ref(&module), &mut items)
        .await
        .unwrap_or_else(|problems| panic!("register kn-notify: {problems:?}"));
    let report = bootstrap(&config(&tdb, SLUG, EMAIL, None), &BootstrapArgs::default())
        .await
        .unwrap();
    assert!(report.provisioned && report.granted);
    let loaded = core_modules::seed::keys(core_modules::seed::distribution().unwrap());
    assert!(
        loaded.contains(&format!("kn-notify@{}", module.version())),
        "{loaded:?}"
    );
    let rerun = bootstrap(&config(&tdb, SLUG, EMAIL, None), &BootstrapArgs::default())
        .await
        .unwrap();
    assert_eq!(rerun.tenant, report.tenant);
}
