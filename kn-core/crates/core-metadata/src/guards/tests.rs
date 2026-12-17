//! Spec p2/08's reference guards over fixture collections: `links` (a required and an optional
//! by-key reference to itself), `labels` (a two-part key, a restrict lookup to `tools`) and
//! `parts` (a cascade master-detail to `tools`).

#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use futures::future::BoxFuture;
use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use super::SystemDefinitionGuard;
use super::references::{IN_USE, ReferenceGuard, UNIQUE_VIOLATION};
use crate::Written;
use crate::config::{self, ConfigTypes, NoPlatformRows};
use crate::error::{FieldError, WriteError};
use crate::graph::NodeId;
use crate::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::store::{Record, Tx};
use crate::testing::{Fixture, TEST_FILES, begin, count, registry_of};

const LINKS: &str = r#"{"name": "links", "displayName": "Links", "table": "link", "idPrefix": "xlk", "naturalKey": ["name"],
  "fields": [{"name": "name", "type": "STRING", "required": true},
             {"name": "next", "type": "STRING", "required": true, "reference": {"collection": "links"}},
             {"name": "back", "type": "STRING", "reference": {"collection": "links"}}]}"#;
const LABELS: &str = r#"{"name": "labels", "displayName": "Labels", "table": "label", "idPrefix": "xlb", "naturalKey": ["scope", "name"],
  "fields": [{"name": "scope", "type": "STRING", "required": true},
             {"name": "name", "type": "STRING", "required": true},
             {"name": "toolId", "type": "LOOKUP", "reference": {"collection": "tools"}}]}"#;
const PARTS: &str = r#"{"name": "parts", "displayName": "Parts", "table": "part", "idPrefix": "xpt", "naturalKey": ["toolId", "name"],
  "fields": [{"name": "toolId", "type": "MASTER_DETAIL", "required": true, "reference": {"collection": "tools"}},
             {"name": "name", "type": "STRING", "required": true}]}"#;

/// Reports `enum` at `next` when it is `"bad"`: a validator bound before the guard.
struct NextEnum;

impl ValidatorHook for NextEnum {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        Box::pin(async move {
            Ok(if after.get("next") == Some(&json!("bad")) {
                vec![FieldError::new("next", "enum", "Value must be one of: a")]
            } else {
                Vec::new()
            })
        })
    }

    fn reads(&self, _collection: &core_model::Collection) -> Vec<StoredRead> {
        // A test hook: it checks the merged `next`, and no test closes on it.
        Vec::new()
    }
}

async fn fixture(pool: PgPoolOptions, connect: PgConnectOptions) -> Fixture {
    let mut files: Vec<(&str, &str)> = TEST_FILES.to_vec();
    files.extend([
        ("collections/links.json", LINKS),
        ("collections/labels.json", LABELS),
        ("collections/parts.json", PARTS),
    ]);
    let registry = registry_of(&files, Vec::new());
    Fixture::with(pool, connect, registry, |registry| {
        let guard = ReferenceGuard::new(Arc::new(NoPlatformRows));
        let builder: HooksBuilder =
            guard.bind_delete_guards(SystemDefinitionGuard::bind(crate::Hooks::builder()), registry);
        let builder = builder.validator("links", "next-enum", Arc::new(NextEnum));
        guard.bind_validators(builder, registry)
    })
    .await
}

fn id(written: &Written) -> Uuid {
    Uuid::parse_str(written.record["id"].as_str().unwrap()).unwrap()
}

fn errors(error: &WriteError) -> Vec<(String, String, String)> {
    match error {
        WriteError::Validation(errors) => errors
            .iter()
            .map(|e| (e.pointer(), e.code().to_owned(), e.message.clone()))
            .collect(),
        other => panic!("not a validation error: {other:?}"),
    }
}

/// A `links` row written around the guards.
async fn raw_link(f: &Fixture, name: &str, next: &str) {
    let mut admin = f.tdb.admin().await;
    sqlx::query("INSERT INTO link (id, tenant_id, name, next, updated_at) VALUES ($1, $2, $3, $4, now())")
        .bind(Uuid::now_v7())
        .bind(f.tenant.as_uuid())
        .bind(name)
        .bind(next)
        .execute(&mut admin)
        .await
        .unwrap();
}

/// G1: a by-key reference to an item that does not exist is refused at its pointer.
#[sqlx::test(migrations = false)]
async fn missing_by_key_target_is_refused_at_its_pointer(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fixture(pool, connect).await;
    raw_link(&f, "root", "root").await;
    let refused = f
        .create(&f.user(), "links", json!({"name": "a", "next": "root", "back": "nope"}))
        .await
        .unwrap_err();
    let errors = errors(&refused);
    assert_eq!(
        errors,
        [(
            "/data/attributes/back".to_owned(),
            "reference".to_owned(),
            "links 'nope' does not exist".to_owned()
        )]
    );
    match &refused {
        WriteError::Validation(e) => assert_eq!(e[0].meta["field"], json!("back")),
        _ => unreachable!(),
    }
    f.create(&f.user(), "links", json!({"name": "a", "next": "root", "back": "root"}))
        .await
        .unwrap();
}

/// G1: a pointer another validator reported keeps that validator's code.
#[sqlx::test(migrations = false)]
async fn already_reported_pointer_is_skipped(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fixture(pool, connect).await;
    let refused = f
        .create(&f.user(), "links", json!({"name": "a", "next": "bad"}))
        .await
        .unwrap_err();
    let codes: Vec<String> = errors(&refused)
        .into_iter()
        .map(|(p, c, _)| format!("{p} {c}"))
        .collect();
    assert_eq!(codes, ["/data/attributes/next enum"]);
}

/// K1: two items whose parts differ but whose composed keys are equal.
#[sqlx::test(migrations = false)]
async fn composed_key_collision_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fixture(pool, connect).await;
    f.create(&f.user(), "labels", json!({"scope": "a:b", "name": "c"}))
        .await
        .unwrap();
    match f
        .create(&f.user(), "labels", json!({"scope": "a", "name": "b:c"}))
        .await
        .unwrap_err()
    {
        WriteError::Conflict { code, detail, meta } => {
            assert_eq!(code, UNIQUE_VIOLATION);
            assert_eq!(detail, "labels 'a:b:c' already exists");
            assert_eq!(meta["fields"], json!(["scope", "name"]));
        }
        other => panic!("{other:?}"),
    }
    f.create(&f.user(), "labels", json!({"scope": "a", "name": "b:d"}))
        .await
        .unwrap();
}

/// G2, G3: a delete takes its cascade set with it, each item through the pipeline (its own
/// history version and events); a restrict reference from outside the set refuses it, even
/// confirmed.
#[sqlx::test(migrations = false)]
async fn cascade_deletes_write_history_per_item(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fixture(pool, connect).await;
    let tool = id(&f.create(&f.user(), "tools", json!({"name": "drill"})).await.unwrap());
    for name in ["bit", "chuck"] {
        f.create(&f.user(), "parts", json!({"toolId": tool, "name": name}))
            .await
            .unwrap();
    }
    let label = id(&f
        .create(&f.user(), "labels", json!({"scope": "s", "name": "n", "toolId": tool}))
        .await
        .unwrap());
    match f.delete(&f.user(), "tools", tool, true).await.unwrap_err() {
        WriteError::Conflict { code, detail, meta } => {
            assert_eq!(code, IN_USE);
            assert_eq!(
                detail,
                "tools 'drill' is used by labels 's:n'; change or delete them first"
            );
            assert_eq!(
                meta["dependants"],
                json!([{"type": "labels", "key": "s:n", "path": "/toolId"}])
            );
            assert_eq!(meta["dependantCount"], json!(1));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(count(&f.tdb, "SELECT count(*) FROM part").await, 2, "nothing deleted");
    f.delete(&f.user(), "labels", label, false).await.unwrap();
    f.delete(&f.user(), "tools", tool, false).await.unwrap();
    assert_eq!(count(&f.tdb, "SELECT count(*) FROM part").await, 0);
    assert_eq!(count(&f.tdb, "SELECT count(*) FROM tool").await, 0);
    assert_eq!(
        count(
            &f.tdb,
            "SELECT count(*) FROM record_version WHERE change_type = 'DELETED'"
        )
        .await,
        4,
        "the label, both parts and the tool"
    );
    let events = crate::testing::events(&f.tdb).await;
    let deleted = events
        .iter()
        .filter(|(s, e)| s.starts_with("kelta.record.changed.") && e["payload"]["changeType"] == json!("DELETED"))
        .count();
    assert_eq!(deleted, 4, "{events:?}");
}

/// G4: renaming an item a by-key reference names is refused; once the reference moves, it
/// passes.
#[sqlx::test(migrations = false)]
async fn rename_of_a_by_key_target_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fixture(pool, connect).await;
    raw_link(&f, "root", "root").await;
    let a = id(&f
        .create(&f.user(), "links", json!({"name": "a", "next": "root"}))
        .await
        .unwrap());
    let b = id(&f
        .create(&f.user(), "links", json!({"name": "b", "next": "root", "back": "a"}))
        .await
        .unwrap());
    match f
        .update(&f.user(), "links", a, json!({"name": "a2"}))
        .await
        .unwrap_err()
    {
        WriteError::Conflict { code, detail, meta } => {
            assert_eq!(code, IN_USE);
            assert_eq!(detail, "links 'a' is used by links 'b' by key; change them first");
            assert_eq!(
                meta["dependants"],
                json!([{"type": "links", "key": "b", "path": "/back"}])
            );
        }
        other => panic!("{other:?}"),
    }
    f.update(&f.user(), "links", b, json!({"back": "root"})).await.unwrap();
    f.update(&f.user(), "links", a, json!({"name": "a2"})).await.unwrap();
}

/// Spec p2/24 §1: G5 reads the required references of the types on a cycle. No type of the core
/// package is on one, so its snapshot does not show this.
#[test]
fn a_required_cycle_declares_its_reads() {
    let mut files: Vec<(&str, &str)> = TEST_FILES.to_vec();
    files.push(("collections/links.json", LINKS));
    let registry = registry_of(&files, Vec::new());
    let guard = ReferenceGuard::new(Arc::new(NoPlatformRows));
    let hooks = guard
        .bind_validators(crate::Hooks::builder(), &registry)
        .build(&|_| true)
        .unwrap();
    let reads = hooks.reads(registry.get("links").unwrap());
    let next = Trigger::Field("next".into());
    assert!(
        reads.contains(&StoredRead::new(next.clone(), "links", "next")),
        "{reads:?}"
    );
    assert!(reads.contains(&StoredRead::new(next, "links", "name")), "{reads:?}");
}

/// G5: a write that closes a cycle of required references is refused at the property that
/// closes it.
#[sqlx::test(migrations = false)]
async fn required_cycle_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fixture(pool, connect).await;
    raw_link(&f, "a", "b").await;
    let refused = f
        .create(&f.user(), "links", json!({"name": "b", "next": "a"}))
        .await
        .unwrap_err();
    assert_eq!(
        errors(&refused),
        [(
            "/data/attributes/next".to_owned(),
            "reference".to_owned(),
            "Reference cycle: links 'b' → links 'a' → links 'b'".to_owned()
        )]
    );
}

/// G5 for a batch (spec p2/41 R21): the graph the batch leaves refuses a written item on a cycle
/// of required references, at that reference, as the per-write guard does; an optional edge
/// closes none, and an item the batch does not write is not judged.
#[test]
fn a_batch_judges_required_cycles_once() {
    use std::collections::BTreeSet;

    use crate::graph::{Edge, Graph};

    let edge = |from: &str, to: &str, path: &str, required: bool| Edge {
        from: NodeId::new("links", from),
        to: NodeId::new("links", to),
        platform: false,
        path: path.to_owned(),
        on_delete: core_model::OnDelete::Restrict,
        required,
        missing: false,
        by_key: true,
        replace_on_change: false,
    };
    let nodes = ["a", "b", "c"].map(|key| NodeId::new("links", key));
    let graph = Graph::new(
        nodes.clone(),
        [
            edge("a", "b", "/next", true),
            edge("b", "a", "/next", true),
            edge("c", "a", "/next", true),
            edge("a", "c", "/back", false),
        ],
        &|_| true,
    );
    let written = |keys: &[&str]| {
        keys.iter()
            .map(|key| NodeId::new("links", key))
            .collect::<BTreeSet<_>>()
    };
    let (row, error) = super::references::required_cycle(&graph, &written(&["c", "b"])).unwrap();
    assert_eq!(row, NodeId::new("links", "b"));
    assert_eq!(error.pointer(), "/data/attributes/next");
    assert_eq!(error.message, "Reference cycle: links 'b' → links 'a' → links 'b'");
    assert!(super::references::required_cycle(&graph, &written(&["c"])).is_none());
    assert!(super::references::required_cycle(&graph, &BTreeSet::new()).is_none());
}

/// G5: a self-reference is a cycle.
#[sqlx::test(migrations = false)]
async fn self_reference_is_a_cycle(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fixture(pool, connect).await;
    let refused = f
        .create(&f.user(), "links", json!({"name": "c", "next": "c"}))
        .await
        .unwrap_err();
    assert_eq!(
        errors(&refused),
        [(
            "/data/attributes/next".to_owned(),
            "reference".to_owned(),
            "Reference cycle: links 'c' → links 'c'".to_owned()
        )]
    );
}

/// G5: optional references may form a cycle; the graph defers them.
#[sqlx::test(migrations = false)]
async fn optional_cycle_is_deferred(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fixture(pool, connect).await;
    raw_link(&f, "root", "root").await;
    let p = id(&f
        .create(&f.user(), "links", json!({"name": "p", "next": "root"}))
        .await
        .unwrap());
    f.create(&f.user(), "links", json!({"name": "q", "next": "root", "back": "p"}))
        .await
        .unwrap();
    f.update(&f.user(), "links", p, json!({"back": "q"})).await.unwrap();
    let types = ConfigTypes::new(f.registry.clone());
    let db = f.tdb.db();
    let mut tx = begin(&db, f.tenant).await;
    let snapshot = config::load(&mut Tx::Tenant(&mut tx), &types, f.pipeline.hooks(), &NoPlatformRows)
        .await
        .unwrap();
    let deferred: Vec<String> = snapshot
        .graph
        .deferred()
        .iter()
        .map(|e| format!("{} {}", e.from, e.path))
        .collect();
    assert_eq!(deferred, ["links 'p' /back", "links 'q' /back"]);
    assert_eq!(
        snapshot.graph.cycles(),
        [vec![NodeId::new("links", "root")]],
        "root was written around G5"
    );
    let order: Vec<String> = snapshot
        .graph
        .order()
        .into_iter()
        .filter(|n| n.kind == "links")
        .map(|n| n.key)
        .collect();
    // `root` is on a cycle, and `p` and `q` depend on it: all three end the order, by key.
    assert_eq!(order, ["p", "q", "root"]);
}

/// Kn-dev spec p3/05 C12: a config type that names a `github-token` credential by key.
const DEPLOY_KEYS: &str = r#"{"name": "deploy-keys", "displayName": "Deploy keys", "table": "deploy_key", "idPrefix": "dpk",
  "naturalKey": ["name"],
  "fields": [{"name": "name", "type": "STRING", "required": true},
             {"name": "credential", "type": "STRING",
              "reference": {"collection": "credentials", "credentialTypes": ["github-token"]}}]}"#;

async fn credential_fixture(pool: PgPoolOptions, connect: PgConnectOptions) -> Fixture {
    let mut files: Vec<(&str, &str)> = TEST_FILES.to_vec();
    files.push(("collections/deploy-keys.json", DEPLOY_KEYS));
    let registry = registry_of(&files, Vec::new());
    Fixture::with(pool, connect, registry, |registry| {
        let guard = ReferenceGuard::new(Arc::new(NoPlatformRows));
        let builder = guard.bind_delete_guards(SystemDefinitionGuard::bind(crate::Hooks::builder()), registry);
        guard.bind_validators(builder, registry)
    })
    .await
}

/// A credential row of `credential_type`, written around the pipeline (the vault's hooks are
/// kn-core's).
async fn raw_credential(f: &Fixture, name: &str, credential_type: &str) -> Uuid {
    let id = Uuid::now_v7();
    let mut admin = f.tdb.admin().await;
    sqlx::query(
        "INSERT INTO credential (id, tenant_id, name, credential_type, properties, updated_at) \
         VALUES ($1, $2, $3, $4, '{}', now())",
    )
    .bind(id)
    .bind(f.tenant.as_uuid())
    .bind(name)
    .bind(credential_type)
    .execute(&mut admin)
    .await
    .unwrap();
    id
}

/// Kn-dev spec p3/05 C12 (G2): a credential an item names cannot be deleted.
#[sqlx::test(migrations = false)]
async fn a_referenced_credential_cannot_be_deleted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = credential_fixture(pool, connect).await;
    let named = raw_credential(&f, "deploy", "github-token").await;
    let free = raw_credential(&f, "spare", "github-token").await;
    f.create(
        &f.user(),
        "deploy-keys",
        json!({"name": "site", "credential": "deploy"}),
    )
    .await
    .unwrap();
    match f.delete(&f.user(), "credentials", named, true).await.unwrap_err() {
        WriteError::Conflict { code, detail, meta } => {
            assert_eq!(code, IN_USE);
            assert_eq!(
                detail,
                "credentials 'deploy' is used by deploy-keys 'site'; change or delete them first"
            );
            assert_eq!(
                meta["dependants"],
                json!([{"type": "deploy-keys", "key": "site", "path": "/credential"}])
            );
        }
        other => panic!("not 409: {other:?}"),
    }
    f.delete(&f.user(), "credentials", free, false).await.unwrap();
}

/// Kn-dev spec p3/05 C12 (G1): a credential of a type the reference does not accept is
/// `400 reference` at the referencing pointer, and the detail names the accepted types.
#[sqlx::test(migrations = false)]
async fn a_reference_to_another_type_is_400_reference(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = credential_fixture(pool, connect).await;
    raw_credential(&f, "relay", "smtp-login").await;
    raw_credential(&f, "deploy", "github-token").await;
    let refused = f
        .create(&f.user(), "deploy-keys", json!({"name": "site", "credential": "relay"}))
        .await
        .unwrap_err();
    assert_eq!(
        errors(&refused),
        [(
            "/data/attributes/credential".to_owned(),
            "reference".to_owned(),
            "credentials 'relay' has type smtp-login; this reference accepts github-token".to_owned()
        )]
    );
    let missing = f
        .create(&f.user(), "deploy-keys", json!({"name": "site", "credential": "nope"}))
        .await
        .unwrap_err();
    assert_eq!(errors(&missing)[0].2, "credentials 'nope' does not exist");
    f.create(
        &f.user(),
        "deploy-keys",
        json!({"name": "site", "credential": "deploy"}),
    )
    .await
    .unwrap();
}
