#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use core_metadata::loader::Loader;
use core_metadata::{Actor, Pipeline};
use core_tenancy::provision::PROVISION_TX;
use core_tenancy::{NewTenant, Provisioner, TenantRegistry};
use kn_db::DbOptions;
use kn_db::migrate::run;
use serde_json::{Value, json};
use sqlx::Row as _;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use super::*;
use crate::tenancy::CoreSegments;
use crate::testing::migrated;

fn retired(keys: &[(&str, &str)]) -> BTreeMap<String, String> {
    keys.iter().map(|(k, m)| ((*k).to_owned(), (*m).to_owned())).collect()
}

fn table() -> BTreeMap<String, String> {
    retired(&TABLE)
}

fn node(id: &str, kind: &str, props: Value) -> Value {
    json!({"kind": "component", "id": id, "type": kind, "componentVersion": "1.0.0",
           "props": props, "slots": {}, "events": {}})
}

fn definition(nodes: Value) -> Value {
    json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": nodes})
}

/// Every component type of a definition's nodes, depth first.
fn types(nodes: &Value, out: &mut Vec<String>) {
    for node in nodes.as_array().into_iter().flatten() {
        if let Some(kind) = node.get("type").and_then(Value::as_str) {
            out.push(kind.to_owned());
        }
        for children in node.get("slots").and_then(Value::as_object).into_iter().flatten() {
            types(children.1, out);
        }
    }
}

fn types_of(definition: &Value) -> Vec<String> {
    let mut out = Vec::new();
    types(&definition["nodes"], &mut out);
    out
}

fn ids(nodes: &Value, out: &mut Vec<String>) {
    for node in nodes.as_array().into_iter().flatten() {
        out.push(node["id"].as_str().unwrap().to_owned());
        for children in node.get("slots").and_then(Value::as_object).into_iter().flatten() {
            ids(children.1, out);
        }
    }
}

#[test]
fn a_view_without_a_retired_key_is_left_alone() {
    let view = definition(json!([node("heading", "kn.page-header", json!({"title": "Hi"}))]));
    assert_eq!(rewrite_definition(&view, &table()), None);
}

#[test]
fn attachments_inline_with_their_props_as_the_bindings() {
    let view = definition(json!([node(
        "files",
        "kn-files.attachments",
        json!({"collection": "cases", "record": {"$route": "id"}})
    )]));
    let out = rewrite_definition(&view, &table()).unwrap();
    assert_eq!(
        types_of(&out),
        ["kn.section", "kn.upload-button", "kn.data-table", "kn.data-table"]
    );
    assert_eq!(out["nodes"][0]["id"], "files");
    let source = &out["sources"]["filesAttachments"];
    assert_eq!(source["route"], "attachments");
    assert_eq!(source["query"]["filter[collection]"], "cases");
    assert_eq!(source["query"]["filter[record]"], json!({"$route": "id"}));
    assert_eq!(source["activation"], "control");
    let upload = &out["nodes"][0]["slots"]["children"][0];
    assert_eq!(upload["props"]["attributes"]["collection"], "cases");
    assert_eq!(
        upload["visible"],
        json!({"$source": "filesAttachments", "path": ["meta", "editable"]})
    );
}

#[test]
fn telemetry_parts_share_one_range_and_take_free_names() {
    let mut view = definition(json!([
        node("range", "kn-observability.metric-range", json!({"defaultRange": "7d"})),
        node(
            "summary",
            "kn-observability.metric-summary",
            json!({"tiles": ["requests", "p95"]})
        ),
        node("chart", "kn-observability.metric-chart", json!({"metric": "latency"})),
        node(
            "top",
            "kn-observability.endpoint-table",
            json!({"hasErrors": true, "limit": 5})
        ),
    ]));
    // A name the view already takes is not reused.
    view["state"] = json!({"rangeFrom": {"schema": {"type": "string"}, "default": ""}});
    let out = rewrite_definition(&view, &table()).unwrap();
    assert_eq!(
        types_of(&out),
        [
            "kn.date-range-input",
            "kn.grid",
            "kn.stat",
            "kn.stat",
            "kn.chart",
            "kn.data-table"
        ]
    );
    let state = out["state"].as_object().unwrap();
    assert!(
        state.contains_key("rangeFrom2") && state.contains_key("rangeTo"),
        "{state:?}"
    );
    assert_eq!(out["nodes"][0]["props"]["fromState"], "rangeFrom2");
    assert_eq!(out["nodes"][0]["props"]["defaultPreset"], "7d");
    let sources = out["sources"].as_object().unwrap();
    for source in sources.values() {
        assert_eq!(source["query"]["filter[from]"], json!({"$state": "rangeFrom2"}));
    }
    assert_eq!(out["sources"]["chartSeries"]["query"]["filter[metric]"], "latency");
    assert_eq!(out["sources"]["topEndpoints"]["pageSize"], 5);
    assert_eq!(out["sources"]["topEndpoints"]["query"]["filter[hasErrors]"], "true");
    let mut all = Vec::new();
    ids(&out["nodes"], &mut all);
    let unique: std::collections::BTreeSet<_> = all.iter().collect();
    assert_eq!(unique.len(), all.len(), "{all:?}");
}

#[test]
fn request_detail_keeps_its_trace_binding() {
    let view = definition(json!([node(
        "main",
        "kn-observability.request-detail",
        json!({"traceId": {"$route": "traceId"}})
    )]));
    let out = rewrite_definition(&view, &table()).unwrap();
    assert_eq!(out["sources"]["mainTrace"]["params"], json!([{"$route": "traceId"}]));
    assert_eq!(
        out["sources"]["mainSelectedSpan"]["params"],
        json!([{"$route": "traceId"}, {"$state": "mainSpan"}])
    );
    assert!(out["state"].get("mainSpan").is_some());
    assert!(types_of(&out).contains(&"kn.interval-tree".to_owned()));
}

#[test]
fn the_mail_body_maps_html_to_content() {
    let html = json!({"$source": "message", "path": ["data", "attributes", "bodyHtml"]});
    let view = definition(json!([node(
        "mail",
        "kn-support.mail-body",
        json!({"html": html, "blockedImages": 2, "height": 600})
    )]));
    let out = rewrite_definition(&view, &table()).unwrap();
    let part = &out["nodes"][0];
    assert_eq!(part["type"], "kn.html-document");
    assert_eq!(
        part["props"],
        json!({"content": html, "blockedImages": 2, "height": 600})
    );
}

#[test]
fn another_module_key_is_an_empty_state_and_its_children_stay() {
    let mut retired = table();
    retired.insert("acme-gone.widget".into(), "acme-gone".into());
    let mut widget = node("widget", "acme-gone.widget", json!({"x": 1}));
    widget["visible"] = json!(false);
    widget["slots"] = json!({"body": [node("inner", "kn.page-header", json!({"title": "Kept"}))]});
    let view = definition(json!([node("outer", "kn.section", json!({}))]));
    let mut view = view;
    view["nodes"][0]["slots"] = json!({"children": [widget]});
    let out = rewrite_definition(&view, &retired).unwrap();
    let children = &out["nodes"][0]["slots"]["children"];
    assert_eq!(children[0]["type"], "kn.empty-state");
    assert_eq!(
        children[0]["props"]["title"],
        "This part came from acme-gone and is no longer available"
    );
    assert_eq!(children[0]["visible"], false);
    assert_eq!(children[1]["id"], "inner");
}

// The database test (C7, C8).

const PROVISIONING: Actor = Actor::Platform(core_metadata::PlatformWriter::TESTING);

/// The module rows: (key, package key).
const MODULE_ROWS: [(&str, &str); 4] = [
    ("kn-files.attachments", "kn-files"),
    ("kn-observability.metric-chart", "kn-observability"),
    ("kn-support.mail-body", "kn-support"),
    ("acme-gone.widget", "acme-gone"),
];

/// A distribution module of kn-protocol's `modules/` (`kn-core/modules`), as its own seeder
/// registers it.
fn module(id: &str, manifest: &'static [u8], package: &'static [u8]) -> core_modules::seed::SeedModule {
    core_modules::seed::check(
        id,
        bytes::Bytes::from_static(manifest),
        bytes::Bytes::from_static(package),
    )
    .unwrap_or_else(|problems| panic!("{id}: {problems:?}"))
}

fn files() -> core_modules::seed::SeedModule {
    module(
        "kn-files",
        include_bytes!("../../../../../modules/kn-files/kn-module.json"),
        include_bytes!("../../../../../modules/kn-files/kn-package.json"),
    )
}

fn observability() -> core_modules::seed::SeedModule {
    module(
        "kn-observability",
        include_bytes!("../../../../../modules/kn-observability/kn-module.json"),
        include_bytes!("../../../../../modules/kn-observability/kn-package.json"),
    )
}

/// The stack the step runs last in: kn-notify, kn-observability and kn-files registered, and
/// this process's distribution set loaded as serve loads it.
async fn with_modules(db: &Db) {
    let set = [crate::testing::kn_notify(), observability(), files()];
    if let Err(problems) = core_modules::seed::load(&set) {
        panic!("load the distribution set: {problems:?}");
    }
    for module in &set {
        let mut items = Vec::new();
        if let Err(problems) =
            crate::module_seed::seed(db, &[module.id.as_str()], std::slice::from_ref(module), &mut items).await
        {
            panic!("register {}: {problems:?}", module.id);
        }
    }
}

async fn provision(db: &Db, slug: &str) -> kn_db::TenantId {
    let settings = crate::settings::over(db, &TenantRegistry::new(db.clone()));
    settings.load().await.unwrap();
    let registry = Arc::new(crate::wiring::registry().unwrap());
    let hooks = crate::wiring::hooks(&registry, &settings, &crate::testing::grants_on(db)).unwrap();
    let emitter = crate::testing::emitter_on(db).await;
    let pipeline = Pipeline::new(registry.clone(), Arc::new(hooks), emitter.clone());
    let loader = Loader::new(registry, emitter.clone());
    let provisioner = Provisioner::new(pipeline, loader, settings, Arc::new(CoreSegments::new(None)));
    let new = NewTenant {
        slug: slug.to_owned(),
        name: format!("Tenant {slug}"),
        edition: None,
        admin_email: format!("admin@{slug}.example.com"),
        admin_first_name: Some("Ada".into()),
        admin_last_name: None,
    };
    let mut tx = db.begin_platform(PROVISION_TX).await.unwrap();
    let done = provisioner.provision(&mut tx, &PROVISIONING, None, new).await.unwrap();
    let id = crate::testing::parse_any(done.tenant["id"].as_str().unwrap()).unwrap();
    emitter.outbox().commit_platform(tx, done.pending).await.unwrap();
    kn_db::TenantId::from_uuid(id).unwrap()
}

/// A tenant as a module's UI left it: the module rows with their provenance, a view that places
/// each, and two slot rows. Bound statements on the admin connection (no raw SQL text).
async fn seed(admin: &mut sqlx::PgConnection, tenant: Uuid) {
    for (key, package) in MODULE_ROWS {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO component (id, tenant_id, key, display_name, category, version, placements, \
             props_schema, events, slots, test_ids, a11y, updated_at) VALUES ($1, $2, $3, $3, 'data', '1.0.0', \
             '[\"view\"]', '{\"type\":\"object\"}', '[]', '[]', '{\"root\":\"x\",\"parts\":[]}', \
             '{\"pattern\":\"none\",\"keyboard\":[]}', now())",
        )
        .bind(id)
        .bind(tenant)
        .bind(key)
        .execute(&mut *admin)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO package_resource (id, tenant_id, package_key, resource_type, natural_key, \
             resource_id, ownership, content_hash, package_version, updated_at) VALUES ($1, $2, $3, \
             'components', $4, $5, 'CREATED', 'x', '1.0.0', now())",
        )
        .bind(Uuid::now_v7())
        .bind(tenant)
        .bind(package)
        .bind(key)
        .bind(id)
        .execute(&mut *admin)
        .await
        .unwrap();
    }
    let view = definition(json!([
        {"kind": "component", "id": "page", "type": "kn.section", "componentVersion": "1.1.0",
         "props": {"title": "Case"}, "events": {},
         "slots": {"children": [
            node("files", "kn-files.attachments", json!({"collection": "users", "record": {"$route": "id"}})),
            node("range", "kn-observability.metric-range", json!({})),
            node("chart", "kn-observability.metric-chart", json!({"metric": "requests"})),
            node("mail", "kn-support.mail-body", json!({"html": "<p>Hi</p>", "blockedImages": 0})),
            node("gone", "acme-gone.widget", json!({})),
         ]}},
    ]));
    sqlx::query(
        "INSERT INTO ui_view (id, tenant_id, name, display_name, active, published, area, definition, updated_at) \
         VALUES ($1, $2, 'acme.case-page', 'Case page', true, true, 'app', $3, now())",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(&view)
    .execute(&mut *admin)
    .await
    .unwrap();
    for (name, slot, key) in [
        ("acme.files", "detail.rail", "kn-files.attachments"),
        ("acme.gone", "detail.actions", "acme-gone.widget"),
    ] {
        sqlx::query(
            "INSERT INTO ui_slot_assignment (id, tenant_id, name, slot, area, collection, target, sort_order, \
             active, updated_at) VALUES ($1, $2, $3, $4, 'app', 'users', $5, 0, true, now())",
        )
        .bind(Uuid::now_v7())
        .bind(tenant)
        .bind(name)
        .bind(slot)
        .bind(json!({"kind": "component", "ref": key}))
        .execute(&mut *admin)
        .await
        .unwrap();
    }
}

async fn migrate_step(tdb: &kn_db::testing::TestDatabase) -> Vec<String> {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let step = step(Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_owned())));
    if let Err(e) = run(
        &tdb.database(),
        &[crate::schema::migrations()],
        &[step],
        &DbOptions::default(),
    )
    .await
    {
        panic!("migrate: {}", e.lines().join("\n"));
    }
    std::mem::take(&mut *lines.lock().unwrap())
}

#[sqlx::test(migrations = false)]
async fn module_placements_rewrite_then_components_delete(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let db = tdb.db();
    with_modules(&db).await;
    let tenant = provision(&db, "acme").await.as_uuid();
    let mut admin = tdb.admin().await;
    seed(&mut admin, tenant).await;

    let lines = migrate_step(&tdb).await;
    let actions: Vec<(String, String, String)> = lines
        .iter()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .map(|l| {
            (
                l["collection"].as_str().unwrap().to_owned(),
                l["naturalKey"].as_str().unwrap().to_owned(),
                l["action"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let expected: Vec<(String, String, String)> = [
        ("ui-views", "acme.case-page", "updated"),
        ("ui-slot-assignments", "acme.files", "updated"),
        ("ui-slot-assignments", "acme.gone", "deleted"),
        ("components", "acme-gone.widget", "deleted"),
        ("components", "kn-files.attachments", "deleted"),
        ("components", "kn-observability.metric-chart", "deleted"),
        ("components", "kn-support.mail-body", "deleted"),
    ]
    .iter()
    .map(|(c, k, a)| ((*c).to_owned(), (*k).to_owned(), (*a).to_owned()))
    .collect();
    assert_eq!(actions, expected);

    // C8: the view names catalog parts only, the table's mapped and the fallback.
    let definition: Value = sqlx::query_scalar("SELECT definition FROM ui_view WHERE tenant_id = $1 AND name = $2")
        .bind(tenant)
        .bind("acme.case-page")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let kinds = types_of(&definition);
    assert!(kinds.iter().all(|k| k.starts_with("kn.")), "{kinds:?}");
    let page = &definition["nodes"][0]["slots"]["children"];
    assert_eq!(page[0]["type"], "kn.section");
    assert_eq!(page[1]["type"], "kn.date-range-input");
    assert_eq!(page[2]["type"], "kn.chart");
    assert_eq!(page[3]["type"], "kn.html-document");
    assert_eq!(page[3]["props"]["content"], "<p>Hi</p>");
    assert_eq!(page[4]["type"], "kn.empty-state");
    assert_eq!(
        page[4]["props"]["title"],
        "This part came from acme-gone and is no longer available"
    );
    assert!(definition["sources"]["filesAttachments"].is_object());
    assert!(definition["sources"]["chartSeries"].is_object());

    // C8: the kn-files slot targets the view; the other is gone.
    let slots = sqlx::query("SELECT name, target FROM ui_slot_assignment WHERE tenant_id = $1 ORDER BY name")
        .bind(tenant)
        .fetch_all(&mut admin)
        .await
        .unwrap();
    let slots: Vec<(String, Value)> = slots.iter().map(|r| (r.get(0), r.get(1))).collect();
    assert_eq!(
        slots,
        [(
            "acme.files".to_owned(),
            json!({"kind": "view", "ref": "kn-files.attachments"})
        )]
    );

    // C7: the module rows and their provenance are gone; the catalog's own stay.
    let keys: Vec<String> = MODULE_ROWS.iter().map(|(k, _)| (*k).to_owned()).collect();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM component WHERE tenant_id = $1 AND key = ANY($2)")
        .bind(tenant)
        .bind(&keys)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(left, 0);
    let recorded: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM package_resource WHERE tenant_id = $1 AND resource_type = 'components' \
         AND natural_key = ANY($2)",
    )
    .bind(tenant)
    .bind(&keys)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(recorded, 0);

    // The rewrite is the migration's write, in History.
    let sources: Vec<String> = sqlx::query_scalar(
        "SELECT v.change_source FROM record_version v JOIN ui_view u ON u.id = v.record_id \
         WHERE u.tenant_id = $1 AND u.name = 'acme.case-page' AND v.change_type = 'UPDATED'",
    )
    .bind(tenant)
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(sources, ["SYSTEM"]);

    // Rerun, it writes nothing.
    assert_eq!(migrate_step(&tdb).await, Vec::<String>::new());
}
