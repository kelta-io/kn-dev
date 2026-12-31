//! Kn-dev spec p9/03 R13, R17: a collection's tree settings, and their change.

use core_metadata::WriteError;

use super::tree::{Tree, set};
use super::*;

/// `gadgets` (no records yet) and the tree.
async fn gadgets(h: &Harness) -> Tree {
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.tree().await
}

/// The conflict's code and meta, or a panic naming the error.
fn conflict(error: WriteError) -> (&'static str, serde_json::Map<String, Value>) {
    match error {
        WriteError::Conflict { code, meta, .. } => (code, meta),
        other => panic!("not a conflict: {other:?}"),
    }
}

/// R13: every packaged system collection is `root`, but `list-views` and `ui-hierarchies`
/// (`root-write`, kn-dev spec p9/05, p9/13 R3)
/// and `org-assignments` (`node`, kn-dev spec p9/07 R14: the loader stores the package's value).
#[sqlx::test(migrations = false)]
async fn packaged_system_collections_are_root(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut admin = h.tdb.admin().await;
    let scopes: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT name, tree_scope, tree_reads FROM collection WHERE tenant_id = $1 AND system_collection \
         ORDER BY name",
    )
    .bind(h.scope.id().as_uuid())
    .fetch_all(&mut admin)
    .await
    .unwrap();
    drop(admin);
    assert!(!scopes.is_empty());
    for packaged in ["node-quotas", "node-entitlements"] {
        assert!(
            scopes.iter().any(|(name, _, _)| name == packaged),
            "{packaged} is packaged"
        );
    }
    for (name, scope, reads) in scopes {
        // Kn-dev spec p9/05 R26: list views are read at every node and written at the root.
        // Kn-dev spec p9/07 R14: assignments are placed in the tree, reading `down`.
        // Kn-dev spec p9/06: the async work's collections are placed, reading `down`; a placed
        // system collection stores the `treeReads` its package declares.
        let expected = match name.as_str() {
            // Kn-dev spec p9/13 R3: hierarchies too.
            // Kn-dev spec p10/12 R36: LLM configuration is root-write and readable by child assignments.
            // Kn-dev spec p10/20, p10/03, p10/13: the calendar, currency and notification collections.
            "list-views"
            | "ui-hierarchies"
            | "calendar-days"
            | "calendar-rules"
            | "calendars"
            | "currencies"
            | "cutoff-rules"
            | "fx-rates"
            | "llm-models"
            | "llm-prompts"
            | "notification-destinations"
            | "notification-preferences"
            | "notifications"
            | "period-schedules"
            // Kn-dev spec p11/02 R45: a saved report has no node; below the root only its owner writes it.
            | "report-folders"
            | "report-runs"
            | "report-shares"
            | "reports" => ("root-write", None),
            // Kn-dev spec p10/17 R43: both analytics catalogs inherit the applied node scope.
            "org-assignments"
            | "analytics-columns"
            | "analytics-schema-changes"
            | "approval-assignments"
            | "approval-requests"
            | "bulk-job-results"
            | "bulk-jobs"
            | "calculation-runs"
            | "data-snapshots"
            | "defined-value-revalidation-results"
            | "field-definition-sets"
            | "field-definitions"
            | "flow-run-steps"
            | "flow-runs"
            | "flow-signals"
            | "llm-calls"
            | "org-assignment-nodes"
            | "record-transitions" => ("node", Some("down")),
            // Kn-dev spec p8/25 R1, R5: a note or task sits at its record's node, so it is read down and
            // up the tree as the record is.
            "record-entries" => ("node", Some("down-and-up")),
            // Kn-dev spec p9/11 R29: `node-quotas` and `node-entitlements` fall here.
            _ => ("root", None),
        };
        assert_eq!(
            (scope.as_deref(), reads.as_deref()),
            (Some(expected.0), expected.1),
            "{name}"
        );
    }
    h.stop().await;
}

/// R11, R17: a change swaps the table's policies in the definition's transaction: a `tenant`
/// collection is read by every node and written at the root only; back to `node`, A reads none of
/// the root's rows again.
#[sqlx::test(migrations = false)]
async fn changing_swaps_the_policies(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    h.at("gadgets", t.root, json!({"name": "r"})).await;
    h.bind(Some(t.a));
    assert_eq!(h.names("gadgets").await, set::<0>([]));

    h.retree("gadgets", json!({"treeScope": "tenant"})).await.unwrap();
    assert_eq!(h.names("gadgets").await, set(["r"]));
    let (status, body) = h
        .call(Method::POST, "gadgets", Some(document(json!({"name": "x"}))))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(code(&body), "ORG_NODE_READ_ONLY");

    h.retree("gadgets", json!({"treeScope": "node"})).await.unwrap();
    assert_eq!(h.names("gadgets").await, set::<0>([]));
    h.stop().await;
}

/// R17 (§5 Q3): `node` to `tenant` with a record off the root is `409 TREE_SCOPE_IN_USE` with
/// `meta.records`, and nothing changes.
#[sqlx::test(migrations = false)]
async fn change_to_tenant_with_records_off_the_root_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    h.at("gadgets", t.a1, json!({"name": "a1"})).await;
    let (code, meta) = conflict(h.retree("gadgets", json!({"treeScope": "tenant"})).await.unwrap_err());
    assert_eq!(code, "TREE_SCOPE_IN_USE");
    assert_eq!(meta["records"], json!(1));
    h.bind(Some(t.b));
    assert_eq!(h.names("gadgets").await, set::<0>([]), "still node-scoped");
    h.stop().await;
}

/// R17: a create at A1 that is open while the change runs cannot slip past it: the change waits
/// for the table, then `ck_<t>_root` refuses it.
#[sqlx::test(migrations = false)]
async fn concurrent_create_cannot_slip_past_the_change(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Arc::new(Harness::new(pool, connect).await);
    let t = gadgets(&h).await;
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let mut open =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let gadgets = h
        .engine
        .resolve(&mut open, "gadgets", Fresh::Registry)
        .await
        .unwrap()
        .collection;
    let body = record(json!({"name": "a1", "orgNode": t.a1.to_string()}));
    let written = h.engine.create(&mut open, &request, &gadgets, body).await.unwrap();
    let change = tokio::spawn({
        let h = h.clone();
        async move { h.retree("gadgets", json!({"treeScope": "tenant"})).await }
    });
    tokio::time::sleep(Duration::from_millis(400)).await;
    h.commit(open, written.pending, false).await;
    let (code, meta) = conflict(change.await.unwrap().unwrap_err());
    assert_eq!(code, "TREE_SCOPE_IN_USE");
    assert_eq!(meta["records"], 1, "the open create is counted");
    let Ok(h) = Arc::try_unwrap(h) else {
        panic!("the change's task is done");
    };
    h.stop().await;
}

/// R17 (reviewer B2): a change that would leave an existing reference unreadable by some reader
/// of its record is `409 TREE_SCOPE_IN_USE` with `meta.references`.
#[sqlx::test(migrations = false)]
async fn change_that_breaks_a_reference_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    h.define(
        "parts",
        None,
        json!([
            {"name": "name", "type": "STRING"},
            {"name": "gadget", "type": "LOOKUP", "reference": {"collection": "gadgets"}},
        ]),
        true,
    )
    .await;
    // A part at A names A1's gadget: every reader of the part (A and above) reads A1's gadget.
    let gadget = h.at("gadgets", t.a1, json!({"name": "g"})).await;
    h.at_linked(
        "parts",
        t.a,
        json!({"name": "p"}),
        &[("gadget", "gadgets", Some(gadget.as_str()))],
    )
    .await;
    // `down-and-up` parts are read at A1 too, and need their target at their node or above.
    let (code, meta) = conflict(
        h.retree("parts", json!({"treeReads": "down-and-up"}))
            .await
            .unwrap_err(),
    );
    assert_eq!(code, "TREE_SCOPE_IN_USE");
    assert_eq!(
        meta["references"],
        json!([{"collection": "parts", "field": "gadget", "records": 1}])
    );
    h.stop().await;
}
