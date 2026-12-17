//! `kn config export` as an installed client: the binary, the edge and core, with no database or
//! NATS value in its environment (spec p2/20 R11, R12, C5).

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Output;

use common::{Client, Serve, database_url, free_port, kn, migrate};
use kn_db::testing::TestDatabase;
use kn_nats::testing::NatsServer;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

fn export(port: u16, token: &str, output: &Path) -> Output {
    let base = format!("{}/{}", common::origin(port), common::SLUG);
    kn().env_clear()
        .env("KN_API_TOKEN", token)
        .args(["config", "export", "--base-url", &base, "--output"])
        .arg(output)
        .output()
        .unwrap()
}

/// Every file of a tree, by its path below the root.
fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut pending = vec![root.to_owned()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let bytes = std::fs::read(&path).unwrap();
                found.insert(path.strip_prefix(root).unwrap().to_owned(), bytes);
            }
        }
    }
    found
}

#[sqlx::test(migrations = false)]
async fn the_cli_exports_through_the_edge(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    let port = free_port();
    let claim = common::bootstrap_with_claim_link(&url, port);
    let serve = Serve::ready(&url, &nats, port);
    let client = Client::new(port);
    client.claim(&claim).await;
    let (access, _) = client.sign_in().await;
    let created = reqwest::Client::new()
        .post(format!("{}/{}/api/collections", common::origin(port), common::SLUG))
        .bearer_auth(&access)
        .header("content-type", "application/vnd.api+json")
        .body(r#"{"data":{"type":"collections","attributes":{"name":"exported","idPrefix":"exp","displayName":"Exported"}}}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 201, "{}", created.text().await.unwrap());

    let root = std::env::temp_dir().join(format!("kn-export-{}", Uuid::new_v4().simple()));
    std::fs::create_dir(&root).unwrap();
    let (first, second) = (root.join("first"), root.join("second"));

    let done = export(port, &access, &first);
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    );
    assert!(done.status.success(), "{said}");
    assert!(!said.contains(&access), "the token never reaches the output");
    let tree = files(&first);
    for path in ["config-tree.json", "collections/k~exported.json"] {
        assert!(tree.contains_key(Path::new(path)), "{path}: {:?}", tree.keys());
    }

    // A repeat is byte for byte the same tree.
    assert!(export(port, &access, &second).status.success());
    assert_eq!(files(&second), tree);

    // A destination that exists stays as it was.
    let taken = export(port, &access, &first);
    assert!(!taken.status.success());
    assert_eq!(files(&first), tree);

    // A refused token publishes nothing.
    let refused = root.join("refused");
    assert!(!export(port, "not-a-token", &refused).status.success());
    assert!(!refused.exists());

    std::fs::remove_dir_all(&root).unwrap();
    serve.stop();
}
