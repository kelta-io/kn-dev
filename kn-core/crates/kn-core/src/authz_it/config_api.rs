//! The config read API for a delegated caller (kn-dev spec p5/15 C6) through the real Core router
//! and a real PostgreSQL: a type's routes need its read permission on the meet, the graph leaves
//! out what the meet cannot read, and the types list serves `readable` and `writable`.

use super::delegated::{config_agent, picklist};
use super::module_installs::Fixture;
use std::collections::BTreeSet;

use super::*;

/// The grant rows: their read needs `VIEW_ALL_DATA`, `MODIFY_ALL_DATA` or `MANAGE_USERS`, none of
/// which kn-mcp's grants hold.
const GRANTS: &str = "profile-system-permissions";

fn types_path(f: &Fixture, rest: &str) -> String {
    format!("/{}/api/admin/config/types{rest}", f.h.b.slug)
}

/// The `config-types` resource of `name` in a list answer.
fn listed<'a>(body: &'a Value, name: &str) -> &'a Value {
    body["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == name)
        .unwrap_or_else(|| panic!("{name} not listed: {body}"))
}

/// C6: a delegated read of a type's items, its packaged form or its graph needs the type's read
/// permission on the meet; one it holds answers.
#[sqlx::test(migrations = false)]
async fn a_delegated_read_needs_the_types_read_permission(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    let admin = f.h.b.admin;
    for path in [
        types_path(&f, &format!("/{GRANTS}")),
        types_path(&f, &format!("/{GRANTS}/items")),
        format!("/{}/api/admin/config/graph?filter[type]={GRANTS}", f.h.b.slug),
    ] {
        let (status, body) = f.delegated(admin, via, Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {body}");
    }
    let (status, body) = f
        .delegated(
            admin,
            via,
            Method::GET,
            &types_path(&f, "/global-picklists/items"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// C6: the graph a delegated caller reads has no node of a type its meet cannot read.
#[sqlx::test(migrations = false)]
async fn the_graph_leaves_out_unreadable_types_for_a_delegated_caller(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    let path = format!("/{}/api/admin/config/graph", f.h.b.slug);
    let (status, own) = f.h.get(&path, &f.h.b, f.h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{own}");
    let kinds = |graph: &Value| -> BTreeSet<String> {
        graph["data"]["attributes"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|node| node["type"].as_str().unwrap().to_owned())
            .collect()
    };
    assert!(kinds(&own).contains(GRANTS), "the admin's graph has the grant rows");
    let (status, body) = f.delegated(f.h.b.admin, via, Method::GET, &path, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let theirs = kinds(&body);
    assert!(!theirs.contains(GRANTS), "{theirs:?}");
    assert!(theirs.contains("ui-views"), "{theirs:?}");
}

/// C6: each type serves the caller's `readable` and `writable`: kn-mcp's grants read and write
/// `global-picklists`, read `setting-values` and never write it, and neither read nor write the
/// grant rows; a read-only type is never writable.
#[sqlx::test(migrations = false)]
async fn types_serve_readable_and_writable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    let (status, body) = f
        .delegated(f.h.b.admin, via, Method::GET, &types_path(&f, ""), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let flags = |name: &str| {
        let attributes = &listed(&body, name)["attributes"];
        (attributes["readable"].clone(), attributes["writable"].clone())
    };
    assert_eq!(flags("global-picklists"), (json!(true), json!(true)));
    assert_eq!(flags("flows"), (json!(true), json!(true)));
    assert_eq!(flags("setting-values"), (json!(true), json!(false)));
    assert_eq!(flags(GRANTS), (json!(false), json!(false)));
    for t in body["data"].as_array().unwrap() {
        if t["attributes"]["readOnly"] == json!(true) {
            assert_eq!(t["attributes"]["writable"], json!(false), "{t}");
        }
    }
    let (status, one) = f
        .delegated(
            f.h.b.admin,
            via,
            Method::GET,
            &types_path(&f, "/global-picklists"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["data"]["attributes"]["writable"], json!(true), "{one}");
}

/// C6: a session caller keeps spec p2/08's `VIEW_SETUP` rule: the admin reads the grant rows,
/// every type is readable, and a picklist the admin wrote is in the items.
#[sqlx::test(migrations = false)]
async fn a_session_caller_keeps_view_setup_reads(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let admin = f.h.b.admin;
    f.session_applied(admin, json!({"items": [picklist("levels")]})).await;
    let (status, body) = f.h.get(&types_path(&f, ""), &f.h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for t in body["data"].as_array().unwrap() {
        assert_eq!(t["attributes"]["readable"], json!(true), "{t}");
    }
    assert_eq!(listed(&body, GRANTS)["attributes"]["writable"], json!(true), "{body}");
    assert_eq!(
        listed(&body, "setting-values")["attributes"]["writable"],
        json!(true),
        "{body}"
    );
    let (status, rows) =
        f.h.get(&types_path(&f, &format!("/{GRANTS}/items")), &f.h.b, admin)
            .await;
    assert_eq!(status, StatusCode::OK, "{rows}");
    let (status, items) = f.h.get(&types_path(&f, "/global-picklists/items"), &f.h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{items}");
    assert!(items.to_string().contains("levels"), "{items}");
}
