#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use core_metadata::loader::Loader;
use core_metadata::{Actor, Pipeline};
use core_tenancy::provision::PROVISION_TX;
use core_tenancy::{NewTenant, Provisioner, TenantRegistry};
use kn_db::DbOptions;
use kn_db::migrate::run as migrate_run;
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use super::*;
use crate::tenancy::CoreSegments;
use crate::testing::migrated;

fn found(path: &str, name: &str) -> Found {
    Found {
        path: path.to_owned(),
        annotation: Annotation::Icon(name.to_owned()),
    }
}

/// C2: a top-level member becomes null, a nested one leaves its object, a set name stays.
#[test]
fn cleaned_removes_only_unknown_names() {
    let row = json!({
        "icon": "Bogus",
        "items": [
            {"key": "a", "icon": "house"},
            {"key": "b", "icon": "not-an-icon", "children": [{"key": "c", "icon": "flag:zz"}]}
        ]
    });
    let row = row.as_object().unwrap().clone();
    let walk = [
        found("/icon", "Bogus"),
        found("/items/0/icon", "house"),
        found("/items/1/icon", "not-an-icon"),
        found("/items/1/children/0/icon", "flag:zz"),
    ];
    let body = cleaned(&row, &walk).unwrap();
    assert_eq!(
        Value::Object(body),
        json!({
            "icon": null,
            "items": [{"key": "a", "icon": "house"}, {"key": "b", "children": [{"key": "c"}]}]
        })
    );
    assert!(cleaned(&row, &[found("/items/0/icon", "house")]).is_none());
}

const PROVISIONING: Actor = Actor::Platform(core_metadata::PlatformWriter::TESTING);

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

async fn migrate_step(tdb: &kn_db::testing::TestDatabase) -> Vec<String> {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let step = step(Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_owned())));
    if let Err(e) = migrate_run(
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

/// C2: every stored icon member R3 does not accept is removed, in a package row, a menu and its
/// items and a global picklist's values; a set name, an alias and
/// a listed flag stay. Rerun, it writes nothing.
#[sqlx::test(migrations = false)]
async fn clear_unknown_icons(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let db = tdb.db();
    let tenant = provision(&db, "acme").await.as_uuid();
    let mut admin = tdb.admin().await;
    // As SQL left them before the write check: bound statements on the admin connection.
    sqlx::query("UPDATE ui_setup_category SET icon = 'refresh' WHERE tenant_id = $1 AND name = 'automation'")
        .bind(tenant)
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO global_picklist (id, tenant_id, name, \"values\", updated_at) VALUES ($1, $2, 'countries', $3, now())",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(json!([
        {"value": "DE", "icon": "flag:de"},
        {"value": "ZZ", "icon": "flag:zz"},
        {"value": "HQ", "icon": "home"}
    ]))
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO ui_menu (id, tenant_id, name, display_name, icon, region, items, updated_at) \
         VALUES ($1, $2, 'ops', 'Ops', 'Briefcase', 'app', $3, now())",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(json!([
        {"key": "home", "route": "core.app.home", "icon": "house"},
        {"key": "more", "label": "More", "icon": "chart", "children": [
            {"key": "inner", "route": "core.app.home", "icon": "not-an-icon"}
        ]}
    ]))
    .execute(&mut admin)
    .await
    .unwrap();

    let lines = migrate_step(&tdb).await;
    let mut written: Vec<String> = lines
        .iter()
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["collection"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    written.sort();
    assert_eq!(written, ["global-picklists", "ui-menus", "ui-setup-categories"]);

    let category: Option<String> =
        sqlx::query_scalar("SELECT icon FROM ui_setup_category WHERE tenant_id = $1 AND name = 'automation'")
            .bind(tenant)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(category, None);
    let values: Value =
        sqlx::query_scalar("SELECT \"values\" FROM global_picklist WHERE tenant_id = $1 AND name = 'countries'")
            .bind(tenant)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(
        values,
        json!([{"value": "DE", "icon": "flag:de"}, {"value": "ZZ"}, {"value": "HQ", "icon": "home"}])
    );
    let (icon, items): (Option<String>, Value) =
        sqlx::query_as("SELECT icon, items FROM ui_menu WHERE tenant_id = $1 AND name = 'ops'")
            .bind(tenant)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(icon, None);
    assert_eq!(items[0]["icon"], "house");
    assert!(items[1].get("icon").is_none());
    assert!(items[1]["children"][0].get("icon").is_none());

    // Rerun, it writes nothing.
    assert_eq!(migrate_step(&tdb).await, Vec::<String>::new());
}
