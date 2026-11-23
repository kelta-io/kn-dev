//! Kn-dev spec p6/06 C15 on the core process as `serve` wires it: kn-core's view checker admits a
//! `module` invoke whose operation is a direct action of an install (spec p5/16), in the package
//! apply that installs the module and in a tenant's own view afterwards. Any other operation is
//! `VIEW_ADAPTER_UNAVAILABLE`, a published view's error.

use super::*;

const MODULE: &str = "acc-assist";
const OTHER: &str = "acc-other";
const PERMISSION: &str = "ACC_ASSIST__USE";
const OTHER_PERMISSION: &str = "ACC_OTHER__USE";

fn tool_row(module: &str, key: &str) -> Value {
    json!({
        "key": format!("{module}.{key}"),
        "displayName": format!("Action {key}"),
        "description": "Summarizes a text",
        "kind": "module",
        "owner": format!("module:{module}"),
        "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}},
        "outputSchema": {"type": "object"},
        "errors": [],
        "idempotent": true,
    })
}

/// A published view whose one action invokes `operation` through the `module` adapter, with a
/// record and a parameter as kn-support's console sends them.
fn invoking(name: &str, operation: &str) -> Value {
    json!({
        "name": name, "displayName": "Assist", "area": "app", "active": true, "published": true,
        "definition": {"schemaVersion": 1, "state": {}, "sources": {}, "nodes": [], "actions": {
            "run": {"kind": "invoke", "adapter": "module", "operation": operation,
                    "input": {"collection": "users", "id": "x", "text": "a long text"}}
        }}
    })
}

/// `module`'s version `version`: a direct `summarize` and a flow-only `sync`, both needing its
/// own permission, and the package views `views`.
fn version<'a>(module: &'a str, permission: &str, version: &'a str, views: Vec<Value>) -> Version<'a> {
    let mut files = vec![
        records("permissions", json!([permission_row(permission)])),
        records(
            "flow-tools",
            json!([tool_row(module, "summarize"), tool_row(module, "sync")]),
        ),
    ];
    if !views.is_empty() {
        files.push(records("ui-views", Value::Array(views)));
    }
    Version {
        id: module,
        version,
        files,
        permissions: json!({}),
    }
}

fn actions(permission: &str) -> Value {
    json!({"actions": [
        {"key": "summarize", "direct": true, "permission": permission, "timeoutMs": 1000},
        {"key": "sync", "permission": permission, "timeoutMs": 1000},
    ]})
}

async fn direct_actions(f: &Fixture, install: Uuid) -> Vec<String> {
    let mut admin = f.h.tdb.admin().await;
    sqlx::query_scalar("SELECT direct_actions FROM tenant_module WHERE id = $1")
        .bind(install)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// The `(code, diagnostic, pointer)` of each error of a refused write.
fn refusals(body: &Value) -> Vec<(String, String, String)> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    body["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| {
            (
                text(&e["code"]),
                text(&e["meta"]["diagnostic"]),
                text(&e["source"]["pointer"]),
            )
        })
        .collect()
}

/// C15: a module's package view invokes the module's own direct action and validates in the
/// apply that installs it (the install row is written after the package's rows); the install
/// records its direct actions, and a tenant's own view may then invoke one too.
#[sqlx::test(migrations = false)]
async fn a_package_view_invokes_its_own_direct_action(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let views = vec![invoking("acc-assist.console", "acc-assist.summarize")];
    let stored = f
        .stored_with(&version(MODULE, PERMISSION, "1.0.0", views), &actions(PERMISSION))
        .await;
    let (install, _) = f.install(&stored).await;
    assert_eq!(direct_actions(&f, install).await, ["acc-assist.summarize"]);

    let (h, admin) = (&f.h, f.h.b.admin);
    let (status, body) = h
        .post(
            &h.b,
            admin,
            "ui-views",
            invoking("tenant.assist", "acc-assist.summarize"),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // A flow-only action is no direct action, whatever its first segment says.
    let (status, body) = h
        .post(&h.b, admin, "ui-views", invoking("tenant.sync", "acc-assist.sync"))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        refusals(&body),
        [(
            "VIEW_INVALID".to_owned(),
            "VIEW_ADAPTER_UNAVAILABLE".to_owned(),
            "/data/attributes/definition/actions/run/adapter".to_owned()
        )],
        "{body}"
    );
    // A draft names it with a warning, not a refusal.
    let mut draft = invoking("tenant.sync-draft", "acc-assist.sync");
    draft["published"] = json!(false);
    let (status, body) = h.post(&h.b, admin, "ui-views", draft).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// C15: a package view whose `module` invoke names a flow-only action of its own module, an action
/// another installed module does not declare, or a module no install has, refuses the apply with
/// `VIEW_ADAPTER_UNAVAILABLE`; nothing is installed.
#[sqlx::test(migrations = false)]
async fn a_package_view_naming_no_direct_action_refuses_the_apply(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let other = f
        .stored_with(
            &version(OTHER, OTHER_PERMISSION, "1.0.0", Vec::new()),
            &actions(OTHER_PERMISSION),
        )
        .await;
    let (other_install, _) = f.install(&other).await;
    assert_eq!(direct_actions(&f, other_install).await, ["acc-other.summarize"]);

    for (n, operation) in ["acc-assist.sync", "acc-other.nope", "acc-ghost.summarize"]
        .into_iter()
        .enumerate()
    {
        let number = format!("1.0.{n}");
        let views = vec![invoking("acc-assist.console", operation)];
        let stored = f
            .stored_with(&version(MODULE, PERMISSION, &number, views), &actions(PERMISSION))
            .await;
        let planned = install_of(&stored);
        let digest = f.digest(&planned).await;
        let (status, body) = f.apply(&planned, &digest, false).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{operation}: {body}");
        let diagnostics: Vec<String> = refusals(&body).into_iter().map(|(_, d, _)| d).collect();
        assert_eq!(diagnostics, ["VIEW_ADAPTER_UNAVAILABLE"], "{operation}: {body}");
        let mut admin = f.h.tdb.admin().await;
        let installed: i64 = sqlx::query_scalar("SELECT count(*) FROM tenant_module WHERE module_id = $1")
            .bind(MODULE)
            .fetch_one(&mut admin)
            .await
            .unwrap();
        assert_eq!(installed, 0, "{operation}");
    }
    // Another installed module's direct action is admitted.
    let views = vec![invoking("acc-assist.console", "acc-other.summarize")];
    let stored = f
        .stored_with(&version(MODULE, PERMISSION, "1.1.0", views), &actions(PERMISSION))
        .await;
    f.install(&stored).await;
}

/// C15: an upgrade's views are checked against the new version's direct actions, never the
/// installed one's: an action the new version no longer marks direct refuses the upgrade, and
/// the install keeps the old version's list.
#[sqlx::test(migrations = false)]
async fn an_upgrade_checks_the_new_versions_direct_actions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let views = vec![invoking("acc-assist.console", "acc-assist.summarize")];
    let first = f
        .stored_with(
            &version(MODULE, PERMISSION, "1.0.0", views.clone()),
            &actions(PERMISSION),
        )
        .await;
    let (install, _) = f.install(&first).await;
    let flow_only = json!({"actions": [
        {"key": "summarize", "permission": PERMISSION, "timeoutMs": 1000},
        {"key": "sync", "permission": PERMISSION, "timeoutMs": 1000},
    ]});
    // The view changes too, so the upgrade writes it again.
    let mut changed = views[0].clone();
    changed["displayName"] = json!("Assist 2");
    let second = f
        .stored_with(&version(MODULE, PERMISSION, "2.0.0", vec![changed]), &flow_only)
        .await;
    let planned = upgrade_of(install, &second);
    let digest = f.digest(&planned).await;
    let (status, body) = f.apply(&planned, &digest, false).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let diagnostics: Vec<String> = refusals(&body).into_iter().map(|(_, d, _)| d).collect();
    assert_eq!(diagnostics, ["VIEW_ADAPTER_UNAVAILABLE"], "{body}");
    assert_eq!(direct_actions(&f, install).await, ["acc-assist.summarize"]);
}
