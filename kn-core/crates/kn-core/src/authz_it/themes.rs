//! `ui-themes`, `ui.theme.active` and the manifest's theme against a real Postgres and the core
//! process (spec p2/23).

use super::*;

fn tokens() -> Value {
    core_model::protocol::schema(core_metadata::theme::TOKENS_SCHEMA_ID)
        .unwrap()
        .document["examples"][0]
        .clone()
}

fn theme(name: &str, tokens: Value) -> Value {
    json!({"data": {"type": "ui-themes", "attributes": {"name": name, "displayName": "Brand", "tokens": tokens}}})
}

fn pointers(body: &Value) -> Vec<String> {
    body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|error| error["source"]["pointer"].as_str().map(str::to_owned))
        .collect()
}

impl Harness {
    async fn api(
        &self,
        tenant: &T,
        method: Method,
        rest: &str,
        user: Uuid,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let path = format!("/{}/api/{rest}", tenant.slug);
        self.call(method, &path, tenant, Some(user), body).await
    }

    async fn activate(&self, tenant: &T, name: &str) -> String {
        let body = json!({"data": {"type": "setting-values", "attributes": {
            "scope": "tenant", "key": "ui.theme.active", "value": name}}});
        let (status, answer) = self
            .api(tenant, Method::POST, "admin/setting-values", tenant.admin, Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        answer["data"]["id"].as_str().unwrap().to_owned()
    }
}

/// R3, C9: a pair below its minimum is refused, one error per pair, at the foreground token.
#[sqlx::test(migrations = false)]
async fn a_pair_below_its_contrast_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut low = tokens();
    low["light"]["fg"] = json!("#eeeeee");
    let (status, body) = h
        .api(&h.a, Method::POST, "ui-themes", h.a.admin, Some(theme("low", low)))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        pointers(&body).contains(&"/data/attributes/tokens/light/fg".to_owned()),
        "{body}"
    );
    let error = &body["errors"][0];
    assert_eq!(error["code"], json!("contrast"), "{body}");
    assert_eq!(error["meta"]["minimum"], json!(4.5), "{body}");

    let mut css = tokens();
    css["dark"]["fg"] = json!("#ffffff;background:url(x)");
    let (status, body) = h
        .api(&h.a, Method::POST, "ui-themes", h.a.admin, Some(theme("css", css)))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        pointers(&body).contains(&"/data/attributes/tokens/dark/fg".to_owned()),
        "{body}"
    );
}

/// C7, C8, the delete guard: the active theme reaches the manifest, a value naming no theme is
/// refused, and the theme a value names cannot be deleted.
#[sqlx::test(migrations = false)]
async fn the_active_theme_is_served_and_kept(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let seen = h.get(&format!("/{}/api/ui/manifest", h.a.slug), &h.a, member).await.1;
    assert_eq!(seen["data"]["relationships"]["theme"], json!({"data": null}), "{seen}");

    let (status, made) = h
        .api(
            &h.a,
            Method::POST,
            "ui-themes",
            h.a.admin,
            Some(theme("brand", tokens())),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    // Kn-dev spec ops/ui-ledger R20: the built-in density.
    assert_eq!(made["data"]["attributes"]["density"], json!("normal"));
    assert_eq!(made["data"]["attributes"]["defaultMode"], json!("system"));
    let id = made["data"]["id"].as_str().unwrap().to_owned();

    let body = json!({"data": {"type": "setting-values", "attributes": {
        "scope": "tenant", "key": "ui.theme.active", "value": "no-such-theme"}}});
    let (status, answer) = h
        .api(&h.a, Method::POST, "admin/setting-values", h.a.admin, Some(body))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");

    h.activate(&h.a, "brand").await;
    let (status, seen) = h.get(&format!("/{}/api/ui/manifest", h.a.slug), &h.a, member).await;
    assert_eq!(status, StatusCode::OK, "{seen}");
    assert_eq!(
        seen["data"]["relationships"]["theme"]["data"]["id"],
        json!(id),
        "{seen}"
    );
    let served = seen["included"]
        .as_array()
        .unwrap()
        .iter()
        .find(|resource| resource["type"] == "ui-themes")
        .unwrap();
    assert_eq!(served["attributes"]["tokens"], tokens());
    assert!(served["attributes"].get("displayName").is_none(), "{served}");

    let (status, answer) = h
        .api(&h.a, Method::DELETE, &format!("ui-themes/{id}"), h.a.admin, None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(code(&answer), "IN_USE");

    let other = h
        .get(&format!("/{}/api/ui/manifest", h.b.slug), &h.b, h.b.admin)
        .await
        .1;
    assert_eq!(
        other["data"]["relationships"]["theme"],
        json!({"data": null}),
        "another tenant keeps its own"
    );
}
