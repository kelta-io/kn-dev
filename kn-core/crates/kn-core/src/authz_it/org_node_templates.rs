//! Kn-dev spec p9/12 R3: a template writes no node value its author could not write, on a save
//! through the record routes and in a config plan and apply.
use super::*;

/// What a tree keeper holds: the tree, not the settings (`ui.brand.name` takes
/// `CUSTOMIZE_APPLICATION`).
const TREE_ONLY: [&str; 2] = ["API_ACCESS", "MANAGE_ORG_TREE"];

/// What a config plan and apply need besides the tree.
const TREE_SETUP: [&str; 4] = ["API_ACCESS", "MANAGE_ORG_TREE", "VIEW_SETUP", "CUSTOMIZE_APPLICATION"];

impl Harness {
    /// An `office` node type under the root.
    async fn office_type(&self, tenant: &T) {
        let kind = json!({"name": "office", "displayName": "Office", "allowedParents": ["root"]});
        let (status, body) = self.post(tenant, tenant.admin, "org-node-types", kind).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    /// `ui.brand.name` now needs `MANAGE_CONNECTED_APPS`, which the keeper does not hold (the
    /// config engine reads the definitions it freezes from the table).
    async fn rare_brand_name(&self) {
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "UPDATE setting_definition SET write_permission = 'MANAGE_CONNECTED_APPS' WHERE key = 'ui.brand.name'",
        )
        .execute(&mut admin)
        .await
        .unwrap();
    }
}

fn template(settings: Value) -> Value {
    json!({"name": "office", "displayName": "Office", "nodeType": "office", "settings": settings})
}

/// R3 on a save: a keeper without `CUSTOMIZE_APPLICATION` may write a template without node
/// values, and a create or an update that adds `ui.brand.name` is `403 FORBIDDEN` at the key;
/// an administrator writes it.
#[sqlx::test(migrations = false)]
async fn save_checks_setting_write_access(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.office_type(&h.a).await;
    let keeper = h.on_profile(&h.a, "Tree Keeper", &TREE_ONLY).await;
    let branded = json!({"ui.brand.name": "Office"});

    let (status, body) = h
        .post(&h.a, keeper, "org-node-templates", template(branded.clone()))
        .await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        json!("/data/attributes/settings/ui.brand.name"),
        "{body}"
    );

    let (status, body) = h.post(&h.a, keeper, "org-node-templates", template(json!({}))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .patch(
            &h.a,
            keeper,
            "org-node-templates",
            &id,
            json!({"settings": branded.clone()}),
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");

    let (status, body) = h
        .patch(&h.a, h.a.admin, "org-node-templates", &id, json!({"settings": branded}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// R3 in a config apply: the plan marks the keeper's template step `unwritable` with reason
/// `setting`, and the apply is `422 ITEM_NOT_WRITABLE`; nothing is written.
#[sqlx::test(migrations = false)]
async fn apply_checks_setting_write_access(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.office_type(&h.a).await;
    let keeper = h.on_profile(&h.a, "Tree Keeper", &TREE_SETUP).await;
    h.rare_brand_name().await;
    let item = json!({"configType": "org-node-templates",
        "content": template(json!({"ui.brand.name": "Office"}))});
    let request = json!({"items": [item]});

    let (status, plan) = h.plan_as(&h.a, keeper, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let expected = json!([{"type": "org-node-templates", "key": "office", "reason": "setting"}]);
    assert_eq!(plan["data"]["attributes"]["unwritable"], expected, "{plan}");
    let (status, refused) = h.apply_as(&h.a, keeper, request, &plan).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "ITEM_NOT_WRITABLE", "{refused}");

    let (status, rows) = h.get(&api_path(&h.a, "org-node-templates"), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{rows}");
    assert_eq!(rows["data"], json!([]), "{rows}");
}
