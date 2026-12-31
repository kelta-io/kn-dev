//! The conformance kit against the module in process (kn-dev spec p6/04 → Test map, C15; spec
//! p5/17 C9): every check that applies to a native module with routes, a port and a job passes,
//! and none fails.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::it::Stack;
use futures::future::BoxFuture;
use kn_conformance::checks::Selection;
use kn_conformance::kit::{Listen, RunOptions, run};
use kn_conformance::report::Outcome;
use kn_module::installs::{KeyRefresh, TenantCheck, TenantCheckError};
use kn_module::{Module, ModuleConfig};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::path::PathBuf;
use std::time::Duration;

struct Active;

impl TenantCheck for Active {
    fn active(&self, _tenant_id: uuid::Uuid) -> BoxFuture<'_, Result<bool, TenantCheckError>> {
        Box::pin(std::future::ready(Ok(true)))
    }
}

#[sqlx::test(migrations = false)]
async fn the_kit_passes_against_the_module(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = Stack::new(pool, connect).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}/api/modules", listener.local_addr().unwrap());
    let api = issuer.trim_end_matches("/api/modules").to_owned();
    let dir = std::env::temp_dir().join(format!("kn-files-kit-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let token_file = dir.join("internal-token");
    std::fs::write(
        &token_file,
        format!("kn-test-internal.{}\n", uuid::Uuid::now_v7().simple()),
    )
    .unwrap();
    let version = dir.join("version");
    kn_module::pack::pack(&crate::package::version_files(), None)
        .unwrap()
        .write_to(&version)
        .unwrap();
    let config = ModuleConfig::from_vars([
        (kn_module::config::ISSUER_VAR.to_owned(), issuer.clone()),
        (
            kn_module::config::NATIVE_ID_VAR.to_owned(),
            crate::config::MODULE_ID.to_owned(),
        ),
        (
            kn_module::config::JWKS_URL_VAR.to_owned(),
            format!("{api}/internal/modules/module-call-jwks"),
        ),
        (
            kn_module::config::JWKS_TOKEN_FILE_VAR.to_owned(),
            token_file.display().to_string(),
        ),
    ])
    .unwrap();
    let (_keys, refresh) = KeyRefresh::channel();
    let builder = Module::builder(config, crate::package::version_files());
    let builder = crate::api::Api::new(s.files.clone()).register(builder);
    let builder = crate::public_media_api::Api::new(s.files.clone()).register(builder);
    let builder = crate::public_media_state::register_proof(s.files.clone(), builder);
    let builder = crate::ports::register(s.files.clone(), builder);
    let builder = crate::sweep::register(s.files.clone(), builder);
    let router = builder
        .tenant_check(Active)
        .key_refresh(refresh)
        .build()
        .unwrap()
        .router();
    let target_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = format!("http://{}", target_listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(target_listener, router).await;
    });
    let options = RunOptions {
        manifest: version.display().to_string(),
        target: Some(target),
        native: Some(crate::config::MODULE_ID.to_owned()),
        issuer,
        listen: Listen::Bound(listener),
        internal_token_file: Some(token_file),
        fixtures: Some(PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/kn-conformance.json"
        ))),
        selection: Selection::default(),
        report: None,
        wait: Duration::from_secs(10),
    };
    let mut out = Vec::new();
    let report = run(options, &mut out).await.unwrap();
    let out = String::from_utf8(out).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(report.module.native);
    let expectations: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../acceptance/modules/conformance/kn-files.json"
    ))
    .unwrap();
    let expected = expectations["checks"].as_object().unwrap();
    assert_eq!(report.checks.len(), expected.len(), "{out}");
    for check in &report.checks {
        let actual = match check.outcome {
            Outcome::Passed => "passed",
            Outcome::Skipped => "skipped",
            Outcome::Failed => "failed",
            Outcome::Error => "error",
        };
        assert_eq!(
            expected[&check.id].as_str(),
            Some(actual),
            "{}: {out}",
            check.id
        );
    }
}
