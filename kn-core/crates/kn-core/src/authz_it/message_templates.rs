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
        // Kn-dev spec p8/45 R27: the packaged mail is designed; HTML stands in its body's place.
        (json!({"html":"<p>x</p>"}), "body", "messageSourceRequired"),
        (json!({"text":"x"}), "text", "messageTextDerived"),
        (json!({"body":null}), "body", "messageSourceRequired"),
        (json!({"body":null,"html":"{{ absent }}"}), "html", "undeclaredVariable"),
        (
            json!({"body":null,"html":"x","text":"private-template-canary\n{% if %}"}),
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
        (json!({"body":null,"html":"é".repeat(262_145)}), "html", "maxBytes"),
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

const PREVIEWS: &str = "message-template-previews";

fn reminder() -> Value {
    json!({
        "subject": "Please return {{ item }}",
        "variables": {"type": "object", "required": ["item"], "properties": {
            "item": {"type": "string", "title": "The item"}, "late": {"type": "boolean"},
            "link": {"type": "string", "format": "uri"}}},
        "body": {"blocks": [
            {"type": "logo"},
            {"type": "paragraph", "content": [
                {"type": "text", "text": "Please return {{ it }} to "}, {"type": "variable", "name": "tenant.name"},
                {"type": "text", "text": ": "}, {"type": "variable", "name": "item"}]},
            {"type": "if", "when": {"variable": "late"}, "then": [
                {"type": "paragraph", "content": [{"type": "text", "text": "This is overdue."}]}]},
            {"type": "paragraph", "content": [
                {"type": "text", "text": "From "}, {"type": "variable", "name": "tenant.brand.name", "fallback": "us"}]},
            {"type": "button", "label": "See it", "href": {"variable": "link"}}]},
    })
}

/// Kn-dev spec p8/45 R30: a designed mail is stored as its blocks, and the internal read answers the
/// sources they make; its refusals are at their nodes.
#[sqlx::test(migrations = false)]
async fn a_designed_mail_is_answered_as_its_sources(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut item = reminder();
    item["key"] = json!("loan.reminder");
    item["locale"] = json!("en");
    item["name"] = json!("Loan reminder");
    let (status, made) = h.post(&h.a, h.a.admin, COLLECTION, item.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["data"]["attributes"]["body"], item["body"]);
    assert_eq!(made["data"]["attributes"]["html"], Value::Null);
    let internal = format!("/internal/message-templates/{}/loan.reminder?locales=en", h.a.uuid());
    let (status, found) = h.internal(Method::GET, &internal, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    let variant = &found["variants"][0];
    let sources = core_metadata::message_templates::body::compile(&item["body"], &item["variables"]).unwrap();
    assert_eq!(variant["html"], json!(sources.html));
    assert_eq!(variant["text"], json!(sources.text));
    assert!(
        variant.get("body").is_none(),
        "the contract with kn-notify is unchanged"
    );

    let id = made["data"]["id"].as_str().unwrap();
    for (blocks, at, code) in [
        (
            json!([{"type": "button", "label": "Go", "href": "http://example.com/"}]),
            "0/href",
            "messageLinkInvalid",
        ),
        (
            json!([{"type": "paragraph", "content": [{"type": "variable", "name": "nobody"}]}]),
            "0/content/0/name",
            "undeclaredVariable",
        ),
        (json!([{"type": "logo"}, {"type": "html"}]), "1", "oneOf"),
    ] {
        let (status, body) = h
            .patch(&h.a, h.a.admin, COLLECTION, id, json!({"body": {"blocks": blocks}}))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["errors"].as_array().unwrap().len(), 1, "{body}");
        assert_eq!(body["errors"][0]["code"], code, "{body}");
        assert_eq!(
            body["errors"][0]["source"]["pointer"],
            format!("/data/attributes/body/blocks/{at}"),
            "{body}"
        );
    }
    // A row an older writer or SQL left wrong is never sent.
    let mut tx = h.db.begin_platform("test-existing-malicious-body").await.unwrap();
    sqlx::query("UPDATE message_template SET body = $2::jsonb WHERE tenant_id = $1 AND key = 'loan.reminder'")
        .bind(h.a.uuid())
        .bind(r#"{"blocks":[{"type":"button","label":"private-canary","href":"javascript:alert(1)"}]}"#)
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (status, refused) = h.internal(Method::GET, &internal, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert!(!refused.to_string().contains("private-canary"));
}

/// Kn-dev spec p8/45 R36: who may preview, whose brand it wears, what it answers, and that nothing
/// is stored.
#[sqlx::test(migrations = false)]
async fn preview(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_metadata::message_templates::render;
    let h = Harness::with_settings(pool, connect, super::node_settings::IMAGES).await;
    super::node_settings::branded(&h).await;
    let ask = |attributes: Value| Some(json!({"data": {"type": PREVIEWS, "attributes": attributes}}));
    let path = |tenant: &T| format!("/{}/api/{PREVIEWS}", tenant.slug);
    let stored = async || -> Vec<i64> {
        let mut tx = h.db.begin_platform("test-preview-stores-nothing").await.unwrap();
        let counts =
            sqlx::query_scalar("SELECT count(*) FROM message_template UNION ALL SELECT count(*) FROM record_version")
                .fetch_all(tx.conn())
                .await
                .unwrap();
        tx.rollback().await.unwrap();
        counts
    };
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let before = stored().await;

    // Who may write the type, and nobody else.
    let asked = ask(json!({"template": reminder()}));
    for (user, expected) in [(None, StatusCode::UNAUTHORIZED), (Some(member), StatusCode::FORBIDDEN)] {
        let (status, body) = h.call(Method::POST, &path(&h.a), &h.a, user, asked.clone()).await;
        assert_eq!(status, expected, "{body}");
    }
    // The permission is asked before the body is read.
    let (status, _) = h
        .call(Method::POST, &path(&h.a), &h.a, Some(member), ask(json!({})))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let response = h
        .send(Method::POST, &path(&h.a), &h.a, Some(h.a.admin), asked.clone())
        .await;
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert!(response.headers().get("location").is_none());
    let (status, mine) = read(response).await;
    assert_eq!(status, StatusCode::CREATED, "{mine}");
    let shown = &mine["data"]["attributes"];
    assert_eq!(shown["subject"], "Please return [The item]");
    assert_eq!(
        shown["values"],
        json!({"item": "[The item]", "late": true, "link": "https://example.com/"})
    );
    let text = shown["text"].as_str().unwrap();
    assert!(text.starts_with("Please return {{ it }} to "), "{text}");
    assert!(
        text.ends_with(": [The item]\n\nThis is overdue.\n\nFrom Acme\n\nSee it: https://example.com/"),
        "{text}"
    );
    let html = shown["html"].as_str().unwrap();
    assert!(
        html.contains("https:&#x2f;&#x2f;cdn.example.com&#x2f;tenant.svg"),
        "{html}"
    );

    // An author may go on in HTML (R39): the source the blocks make, which makes the same mail.
    let source = &shown["source"];
    assert!(source["html"].as_str().unwrap().contains("{{ item }}"), "{source}");
    let mut written = reminder();
    written["body"] = Value::Null;
    written["html"] = source["html"].clone();
    written["text"] = source["text"].clone();
    let (status, same) = h
        .call(
            Method::POST,
            &path(&h.a),
            &h.a,
            Some(h.a.admin),
            ask(json!({"template": written})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{same}");
    let same = &same["data"]["attributes"];
    assert_eq!((&same["html"], &same["text"]), (&shown["html"], &shown["text"]));
    assert_eq!(same["source"], Value::Null);

    // Another workspace's preview wears its own brand, never this one's.
    let (status, theirs) = h
        .call(Method::POST, &path(&h.b), &h.b, Some(h.b.admin), asked.clone())
        .await;
    assert_eq!(status, StatusCode::CREATED, "{theirs}");
    let drawn = theirs["data"]["attributes"].to_string();
    assert!(!drawn.contains("cdn.example.com") && !drawn.contains("Acme"), "{drawn}");
    assert!(drawn.contains("From us"), "{drawn}");
    let (status, body) = h
        .call(Method::POST, &path(&h.b), &h.a, Some(h.a.admin), asked.clone())
        .await;
    assert!(
        matches!(
            status,
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
        ),
        "{status} {body}"
    );

    // The save's errors, at the template; a value's at the value; neither says what was given.
    let with = |member: &str, value: Value| {
        let mut template = reminder();
        template[member] = value;
        json!({"template": template})
    };
    let mut text_beside = with("text", json!("x"));
    text_beside["values"] = json!({});
    for (attributes, at, code) in [
        (json!({}), "template", "INVALID_PAYLOAD"),
        (with("key", json!("x")), "template/key", "INVALID_PAYLOAD"),
        (with("subject", json!("")), "template/subject", "minLength"),
        (with("subject", Value::Null), "template/subject", "nullable"),
        (
            with("subject", json!("{{ private-canary }")),
            "template/subject",
            "templateSyntax",
        ),
        (with("html", json!("<p>")), "template/body", "messageSourceRequired"),
        (with("body", Value::Null), "template/body", "messageSourceRequired"),
        (text_beside, "template/text", "messageTextDerived"),
        (
            with(
                "body",
                json!({"blocks": [{"type": "image", "src": "http://example.com/a.png", "alt": "a"}]}),
            ),
            "template/body/blocks/0/src",
            "messageLinkInvalid",
        ),
        (
            json!({"template": reminder(), "values": {"late": "private-canary"}}),
            "values/late",
            "type",
        ),
        (
            json!({"template": reminder(), "values": {"nobody": "private-canary"}}),
            "values/nobody",
            "undeclaredVariable",
        ),
    ] {
        let (status, body) = h
            .call(Method::POST, &path(&h.a), &h.a, Some(h.a.admin), ask(attributes))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{at}: {body}");
        assert_eq!(body["errors"][0]["code"], code, "{at}: {body}");
        assert_eq!(
            body["errors"][0]["source"]["pointer"],
            format!("/data/attributes/{at}"),
            "{body}"
        );
        assert!(!body.to_string().contains("private-canary"), "{body}");
    }
    // A part that does not render, as the send would fail.
    let (status, body) = h
        .call(
            Method::POST,
            &path(&h.a),
            &h.a,
            Some(h.a.admin),
            ask(json!({"template": reminder(), "values": {"item": "private-canary\r\nBcc: x"}})),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let error = &body["errors"][0];
    assert_eq!(error["code"], "TEMPLATE_RENDER_FAILED");
    assert_eq!(error["meta"]["part"], "subject");
    assert_eq!(error["source"]["pointer"], "/data/attributes/template/subject");
    assert!(!body.to_string().contains("private-canary"), "{body}");
    assert_eq!(stored().await, before, "nothing is stored");

    // Saved, the same template sends what the preview showed: kn-notify renders what the internal
    // read answers with the same function.
    let mut item = reminder();
    item["key"] = json!("loan.reminder");
    item["locale"] = json!("en");
    item["name"] = json!("Loan reminder");
    let (status, made) = h.post(&h.a, h.a.admin, COLLECTION, item).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let internal = format!("/internal/message-templates/{}/loan.reminder?locales=en", h.a.uuid());
    let (_, found) = h.internal(Method::GET, &internal, Some(TOKEN), None).await;
    let (_, tenant) = h
        .internal(
            Method::GET,
            &format!("/internal/tenants/{}", h.a.uuid()),
            Some(TOKEN),
            None,
        )
        .await;
    let variant = &found["variants"][0];
    let brand = &found["brand"];
    let sent = render::render(
        render::Sources {
            subject: variant["subject"].as_str().unwrap(),
            html: variant["html"].as_str().unwrap(),
            text: variant["text"].as_str(),
        },
        render::Context {
            tenant_name: tenant["name"].as_str().unwrap(),
            tenant_slug: h.a.slug,
            tenant_brand: &render::Brand::checked(brand["logoUrl"].as_str(), brand["primaryColor"].as_str())
                .named(brand["name"].as_str()),
            tenant_app_url: "",
            recipient: &kn_config::Secret::new("person@example.com".to_owned()),
            variables: &shown["values"],
        },
        kn_template::Limits {
            fuel: 100_000,
            max_bytes: 1_048_576,
        },
    )
    .unwrap();
    assert_eq!(shown["subject"], json!(sent.subject.expose()));
    assert_eq!(shown["html"], json!(sent.html.expose()));
    assert_eq!(shown["text"], json!(sent.text.unwrap().expose()));
    assert_eq!(h.running.stop().await, kn_service::Exit::Clean);
}
