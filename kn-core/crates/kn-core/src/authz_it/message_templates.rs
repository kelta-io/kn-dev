//! Notification templates through the real Core router, metadata history and tenant scope.
use super::*;
const COLLECTION: &str = "message-templates";

fn attributes(key: &str, locale: &str) -> Value {
    json!({"key":key,"locale":locale,"name":"Invoice notification","subject":"{{ tenant.name }} invoice","html":"<p>{{ firstName|default('there') }}</p>{{ actionUrl }}","text":null,"variables":{"type":"object","properties":{"firstName":{"type":"string"},"actionUrl":{"type":"string","x-kn-secret":true}},"required":["actionUrl"]}})
}

#[sqlx::test(migrations = false)]
async fn templates_are_fresh_versioned_tenant_scoped_and_validated(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let internal = format!("/internal/message-templates/{}/user.invite?locales=en", h.a.uuid());
    for query in ["", "?locales=en,en", "?locales=en,de,fr,es", "?locales=en&unknown=true"] {
        let path = format!("/internal/message-templates/{}/user.invite{query}", h.a.uuid());
        let (status, body) = h.internal(Method::GET, &path, Some(TOKEN), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body.is_null());
    }
    let (status, initial) = h.internal(Method::GET, &internal, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(initial["variants"][0]["version"], 1);
    // Kn-dev spec p5/13 C2: a template saved without `transactional` is transactional.
    assert_eq!(initial["variants"][0]["transactional"], true);
    let original = initial["variants"][0]["subject"].clone();
    for token in [None, Some("wrong")] {
        let (status, body) = h
            .internal(Method::GET, "/internal/message-templates/bad/bad-key", token, None)
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(body.is_null());
    }
    let (status, _) = h
        .internal(
            Method::GET,
            "/internal/message-templates/bad/user.invite",
            Some(TOKEN),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, list) = h
        .get(
            &format!("/{}/api/message-templates?filter[key]=user.invite", h.a.slug),
            &h.a,
            h.a.admin,
        )
        .await;
    let id = list["data"][0]["id"].as_str().unwrap();
    let (status, body) = h
        .patch(
            &h.a,
            h.a.admin,
            COLLECTION,
            id,
            json!({"subject":"Updated {{ tenant.name }} invite"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, changed) = h.internal(Method::GET, &internal, Some(TOKEN), None).await;
    assert_eq!(changed["variants"][0]["subject"], "Updated {{ tenant.name }} invite");
    assert_eq!(changed["variants"][0]["version"], 2);
    let (_, other) = h
        .internal(
            Method::GET,
            &format!("/internal/message-templates/{}/user.invite?locales=en", h.b.uuid()),
            Some(TOKEN),
            None,
        )
        .await;
    assert_eq!(other["variants"][0]["subject"], original);
    let scope = h.scope(&h.a).await;
    let mut tx = kn_db::testing::predicate_only_tx(&h.db, &scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert_eq!(
        core_metadata::message_templates::read(&mut tx, "user.invite", &["en".into()], &h.registry)
            .await
            .unwrap()
            .unwrap()["variants"][0]["subject"],
        changed["variants"][0]["subject"]
    );
    tx.rollback().await.unwrap();
    let path = format!("/{}/api/message-templates/{id}/_revert", h.a.slug);
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.a,
            Some(h.a.admin),
            Some(json!({"data":{"type":"metadata-reverts","attributes":{"version":1}}})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, reverted) = h.internal(Method::GET, &internal, Some(TOKEN), None).await;
    assert_eq!(reverted["variants"][0]["subject"], original);
    assert_eq!(reverted["variants"][0]["version"], 3);
    let resource_path = format!("/{}/api/{COLLECTION}/{id}", h.a.slug);
    let (status, before_rejections) = h.get(&resource_path, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK);
    let original_variant = reverted["variants"][0].clone();
    for (patch, field, code) in [
        (json!({"subject":"{{ actionUrl }}"}), "subject", "secretVariable"),
        (json!({"html":"{{ absent }}"}), "html", "undeclaredVariable"),
        (
            json!({"text":"private-template-canary\n{% if %}"}),
            "text",
            "templateSyntax",
        ),
        (
            json!({"variables":{"type":"object","properties":{"recipient":{"type":"string"}}}}),
            "variables",
            "reserved",
        ),
        (
            json!({"variables":{"type":"object","description":"x".repeat(262_144)}}),
            "variables",
            "maxBytes",
        ),
        (json!({"html":"é".repeat(262_145)}), "html", "maxBytes"),
    ] {
        let (status, body) = h.patch(&h.a, h.a.admin, COLLECTION, id, patch).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let error = body["errors"]
            .as_array()
            .unwrap()
            .iter()
            .find(|error| error["source"]["pointer"] == format!("/data/attributes/{field}") && error["code"] == code)
            .unwrap();
        assert_eq!(error["status"], "400");
        assert_eq!(error["title"], "Validation Error");
        match code {
            "templateSyntax" => {
                assert_eq!(error["meta"]["line"], 2);
                let detail = error["detail"].as_str().unwrap();
                assert!(detail.starts_with("Template syntax error at line 2: "));
                assert!(!detail.contains("private-template-canary"));
                assert!(!detail.contains("{% if %}"));
            }
            "undeclaredVariable" => assert_eq!(error["detail"], "Variable 'absent' is not declared"),
            "secretVariable" => assert_eq!(
                error["detail"],
                "The subject cannot use the secret variable 'actionUrl'"
            ),
            _ => {}
        }
        let (status, unchanged) = h.get(&resource_path, &h.a, h.a.admin).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(unchanged["data"], before_rejections["data"]);
        let (_, unchanged) = h.internal(Method::GET, &internal, Some(TOKEN), None).await;
        assert_eq!(unchanged["variants"][0], original_variant);
    }
    let (_, after) = h.internal(Method::GET, &internal, Some(TOKEN), None).await;
    assert_eq!(after["variants"][0]["version"], 3);
    assert_eq!(after["variants"][0]["subject"], original);
    let (status, localized) = h
        .post(&h.a, h.a.admin, COLLECTION, attributes("user.invite", "es-MX"))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{localized}");
    let localized_id = localized["data"]["id"].as_str().unwrap();
    let mut downgraded = attributes("user.invite", "es-MX")["variables"].clone();
    downgraded["properties"]["actionUrl"]["x-kn-secret"] = json!(false);
    for target in [id, localized_id] {
        let (status, refused) = h
            .patch(&h.a, h.a.admin, COLLECTION, target, json!({"variables":downgraded}))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert!(
            refused["errors"]
                .as_array()
                .unwrap()
                .iter()
                .any(|error| error["source"]["pointer"] == "/data/attributes/variables"
                    && error["code"] == "secretVariable")
        );
        let (status, refused) = h
            .patch(
                &h.a,
                h.a.admin,
                COLLECTION,
                target,
                json!({"subject":"{{ actionUrl }}"}),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert!(
            refused["errors"]
                .as_array()
                .unwrap()
                .iter()
                .any(|error| error["source"]["pointer"] == "/data/attributes/subject"
                    && error["code"] == "secretVariable")
        );
    }
    // Existing malicious data from an older writer/direct SQL cannot bypass dispatch-time
    // validation: immutable classification comes from the compiled package, not this row.
    let mut tx = h.db.begin_platform("test-existing-malicious-template").await.unwrap();
    sqlx::query("UPDATE message_template SET variables = $2::jsonb, subject = $3 WHERE tenant_id = $1 AND key = 'user.invite' AND locale = 'es-MX'")
        .bind(h.a.uuid()).bind(downgraded.to_string()).bind("{{ actionUrl }}").execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    let (status, refused) = h
        .internal(
            Method::GET,
            &format!("/internal/message-templates/{}/user.invite?locales=es-MX", h.a.uuid()),
            Some(TOKEN),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "SERVICE_UNAVAILABLE");
    assert!(!refused.to_string().contains("actionUrl"));
    let (status, safe) = h.internal(Method::GET, &internal, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{safe}");
    assert_eq!(safe["variants"][0]["subject"], original);
    assert_eq!(h.running.stop().await, kn_service::Exit::Clean);
}

#[sqlx::test(migrations = false)]
async fn locale_uniqueness_preserves_authored_case_through_storage_checks_and_reconcile(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let (status, first) = h
        .post(&h.a, h.a.admin, COLLECTION, attributes("invoice.case", "en-US"))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let (status, collision) = h
        .post(&h.a, h.a.admin, COLLECTION, attributes("invoice.case", "en-us"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{collision}");
    assert_eq!(collision["errors"][0]["code"], "UNIQUE_VIOLATION");
    assert_eq!(collision["errors"][0]["source"]["pointer"], "/data/attributes/locale");
    let (status, second) = h
        .post(&h.a, h.a.admin, COLLECTION, attributes("invoice.case", "fr-CA"))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    let (status, collision) = h
        .patch(
            &h.a,
            h.a.admin,
            COLLECTION,
            second["data"]["id"].as_str().unwrap(),
            json!({"locale":"en-uS"}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{collision}");
    let (status, other_tenant) = h
        .post(&h.b, h.b.admin, COLLECTION, attributes("invoice.case", "en-us"))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{other_tenant}");
    let (status, items) = h
        .get(
            &format!(
                "/{}/api/admin/config/types/message-templates/items?filter[key]=invoice.case:en-US",
                h.a.slug
            ),
            &h.a,
            h.a.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{items}");
    assert_eq!(items["data"][0]["attributes"]["key"], "invoice.case:en-US");
    assert_eq!(items["data"][0]["attributes"]["content"]["locale"], "en-US");
    let (status, filtered) = h
        .internal(
            Method::GET,
            &format!("/internal/message-templates/{}/invoice.case?locales=en-us", h.a.uuid()),
            Some(TOKEN),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{filtered}");
    assert_eq!(filtered["variants"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["variants"][0]["locale"], "en-US");
    let scope = h.scope(&h.b).await;
    let mut predicate_only = kn_db::testing::predicate_only_tx(&h.db, &scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let doc =
        core_metadata::message_templates::read(&mut predicate_only, "invoice.case", &["en-us".into()], &h.registry)
            .await
            .unwrap()
            .unwrap();
    assert_eq!(doc["variants"].as_array().unwrap().len(), 1);
    assert_eq!(doc["variants"][0]["locale"], "en-us");
    predicate_only.rollback().await.unwrap();
    let mut tx = h.db.begin_platform("test-template-storage-contract").await.unwrap();
    assert!(
        core_metadata::checks::schema_problems(&mut tx, &h.registry)
            .await
            .unwrap()
            .is_empty()
    );
    let before: String =
        sqlx::query_scalar("SELECT pg_get_indexdef('message_template_tenant_id_key_locale_key'::regclass)")
            .fetch_one(tx.conn())
            .await
            .unwrap();
    assert!(before.contains("lower(locale)"));
    tx.rollback().await.unwrap();
    crate::testing::migrate(&h.tdb).await;
    let mut tx =
        h.db.begin_platform("test-template-expression-index-retained")
            .await
            .unwrap();
    let after: String =
        sqlx::query_scalar("SELECT pg_get_indexdef('message_template_tenant_id_key_locale_key'::regclass)")
            .fetch_one(tx.conn())
            .await
            .unwrap();
    assert_eq!(before, after);
    tx.rollback().await.unwrap();
    let collection = h.registry.get(COLLECTION).unwrap();
    assert_eq!(
        core_query::constraint::unique_field(collection, "message_template_tenant_id_key_locale_key"),
        Some("locale")
    );
    assert_eq!(h.running.stop().await, kn_service::Exit::Clean);
}
