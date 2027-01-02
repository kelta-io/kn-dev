//! Kn-dev spec p6/18 R12 to R20: a form designed as a layout. Its save draws it once and keeps the
//! drawing; a start copies what was kept. The renderer is the fake, whose PDF holds what it was asked.

use super::*;

const ASSETS: &str = "document-assets";

fn words(text: &str) -> Value {
    json!({"type": "paragraph", "content": [{"type": "text", "text": text}]})
}

fn layout(heading: &str) -> Value {
    json!({"body": [
        words(heading),
        {"type": "image", "asset": "logo", "width": {"mm": 20}},
        {"type": "answer", "field": "status", "height": 7},
        {"type": "answer", "field": "taxNumber", "height": 7},
        {"type": "paragraph", "content": [{"type": "statement"}]},
        {"type": "signature", "height": 12}]})
}

/// The base form, designed.
fn designed(more: Value) -> Value {
    let mut item = template(json!({"source": null, "layout": layout("Version one")}));
    for field in item["fields"].as_array_mut().unwrap() {
        field.as_object_mut().unwrap().remove("place");
    }
    item["signature"].as_object_mut().unwrap().remove("place");
    for (name, value) in more.as_object().into_iter().flatten() {
        item[name] = value.clone();
    }
    item
}

fn png(width: u32) -> String {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13];
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&16_u32.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    STANDARD.encode(bytes)
}

impl Fixture {
    /// The fixture with an image a layout shows: its row's id.
    async fn with_logo(pool: PgPoolOptions, connect: PgConnectOptions) -> (Self, String) {
        let f = Self::new(pool, connect, &[]).await;
        let logo = json!({"key": "logo", "label": "Logo", "mediaType": "image/png", "content": png(16)});
        let (status, body) = f.h.post(&f.h.b, f.h.b.admin, ASSETS, logo).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let id = body["data"]["id"].as_str().unwrap().to_owned();
        (f, id)
    }

    async fn change(&self, collection: &str, id: &str, attributes: Value) -> (StatusCode, Value) {
        self.h
            .patch(&self.h.b, self.h.b.admin, collection, id, attributes)
            .await
    }

    async fn changed(&self, collection: &str, id: &str, attributes: Value) {
        let (status, body) = self.change(collection, id, attributes).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// The kept drawing, when there is one.
    async fn drawing(&self) -> Option<Vec<u8>> {
        sqlx::query_scalar("SELECT source FROM form_template_drawing WHERE tenant_id = $1")
            .bind(self.h.b.uuid())
            .fetch_optional(&mut self.admin().await)
            .await
            .unwrap()
    }

    /// Every revision's `(version, source, definition)`.
    async fn revisions(&self) -> Vec<(i32, Vec<u8>, Value)> {
        sqlx::query_as(
            "SELECT version, source, definition FROM form_template_revision WHERE tenant_id = $1 ORDER BY version",
        )
        .bind(self.h.b.uuid())
        .fetch_all(&mut self.admin().await)
        .await
        .unwrap()
    }

    async fn versions(&self) -> i64 {
        self.count(
            "SELECT count(*) FROM record_version v JOIN form_template t ON t.id = v.record_id WHERE t.tenant_id = $1",
        )
        .await
    }

    async fn preview(&self, body: Value) -> (StatusCode, Value) {
        let mut attributes = json!({"record": self.record});
        for (name, value) in body.as_object().unwrap() {
            attributes[name] = value.clone();
        }
        let kind = "form-template-previews";
        self.call(self.h.b.admin, Method::POST, kind, Some(resource(kind, attributes)))
            .await
    }
}

fn holds(bytes: &[u8], text: &str) -> bool {
    String::from_utf8_lossy(bytes).contains(text)
}

/// R17, R27: the revision's source, digest, pages and places are the kept drawing's, whatever
/// happened to an image since; the whole path to a signed document follows from it.
#[sqlx::test(migrations = false)]
async fn a_revision_copies_the_kept_drawing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, logo) = Fixture::with_logo(pool, connect).await;
    f.template(designed(json!({}))).await;
    let kept = f.drawing().await.unwrap();
    assert!(holds(&kept, "Version one") && holds(&kept, "I declare that this is true."));
    assert_eq!(render::fake::laid_out(), 1);
    // An edited image stops no start, and nobody draws the layout again.
    f.changed(ASSETS, &logo, json!({"content": png(32)})).await;
    let form = f.started().await;
    assert_eq!(render::fake::laid_out(), 0);
    let revisions = f.revisions().await;
    assert_eq!(revisions.len(), 1);
    let (_, source, definition) = &revisions[0];
    assert_eq!(source, &kept);
    assert_eq!(definition["layout"], layout("Version one"), "kept for history");
    let top = |place: &Value| place["y"].as_f64().unwrap();
    assert_eq!(top(&definition["fields"][0]["place"]), 30.0);
    assert_eq!(top(&definition["fields"][1]["place"]), 60.0);
    assert_eq!(top(&definition["signature"]["place"]), 90.0);
    assert_eq!(
        definition["fields"][1]["protected"], true,
        "R27: the marks are pinned too"
    );
    // R19: the app is told nothing of the layout.
    let path = format!("{FORMS}/{form}?include=form");
    let (status, body) = f.call(f.signer, Method::GET, &path, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains("layout"), "{body}");
    let (review, signature) = f.reviewed(&form).await;
    let (status, body) = f.sign_as(f.signer, &review, &signature).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!((f.documents().await, f.elections().await), (1, 1));
}

/// R17, R20: exactly a change of what is drawn draws, and it always comes with a version.
#[sqlx::test(migrations = false)]
async fn redraw_makes_a_version_and_an_unchanged_save_does_not(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, logo) = Fixture::with_logo(pool, connect).await;
    let id = f.template(designed(json!({}))).await;
    let first = f.drawing().await.unwrap();
    render::fake::laid_out();
    let versions = f.versions().await;
    f.changed(ASSETS, &logo, json!({"content": png(32)})).await;
    f.changed(TEMPLATES, &id, json!({"layout": layout("Version one")}))
        .await;
    assert_eq!((f.versions().await, render::fake::laid_out()), (versions, 0));
    assert_eq!(f.drawing().await.unwrap(), first);
    // A preview says that people still get the drawing of the last save (R20), and stores nothing.
    let (status, body) = f.preview(json!({"template": "election"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["drawingCurrent"], false, "{body}");
    assert_eq!(f.drawing().await.unwrap(), first);
    render::fake::laid_out();

    let mut again = layout("Version one");
    again["redraw"] = json!(1);
    f.changed(TEMPLATES, &id, json!({"layout": again})).await;
    assert_eq!((f.versions().await, render::fake::laid_out()), (versions + 1, 1));
    assert_ne!(f.drawing().await.unwrap(), first, "the new image");
    let (_, body) = f.preview(json!({"template": "election"})).await;
    assert_eq!(body["data"]["attributes"]["drawingCurrent"], true, "{body}");
    render::fake::laid_out();

    // A locale draws; a label does not, and neither can the renderer stop it.
    let german = json!({"locale": {"source": "fixed", "value": "de_DE"}});
    f.changed(TEMPLATES, &id, german).await;
    assert_eq!((f.versions().await, render::fake::laid_out()), (versions + 2, 1));
    f.changed(TEMPLATES, &id, json!({"label": "Another"})).await;
    assert_eq!((f.versions().await, render::fake::laid_out()), (versions + 3, 0));
}

/// R17: a template can be switched off while no renderer answers; a layout cannot be saved then.
#[sqlx::test(migrations = false)]
async fn switching_off_never_renders(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, _) = Fixture::with_logo(pool, connect).await;
    let id = f.template(designed(json!({}))).await;
    render::fake::uninstall();
    f.changed(TEMPLATES, &id, json!({"active": false})).await;
    let (status, body) = f.change(TEMPLATES, &id, json!({"layout": layout("Version two")})).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(code(&body), "DOCUMENT_RENDER_BUSY");
    assert!(holds(&f.drawing().await.unwrap(), "Version one"));
    render::fake::install();
}

/// R16: the drawing has the template's fixed locale or one for everyone, never a record's or a
/// person's, and it is refused where a signer could not see all of it. A refusal stores nothing.
#[sqlx::test(migrations = false)]
async fn a_refused_drawing_rolls_the_save_back(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, _) = Fixture::with_logo(pool, connect).await;
    let (h, admin) = (&f.h, f.h.b.admin);
    let refused = designed(json!({"layout": layout(render::fake::TOO_WIDE)}));
    let (status, body) = h.post(&h.b, admin, TEMPLATES, refused).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let error = &body["errors"][0];
    assert_eq!(error["code"], "formLayoutOverflow", "{body}");
    assert_eq!(error["source"]["pointer"], "/data/attributes/layout/body/0/content/0");
    assert_eq!(error["meta"]["reason"], "cell");
    assert_eq!(
        f.count("SELECT count(*) FROM form_template WHERE tenant_id = $1").await,
        0
    );

    let id = f.template(designed(json!({"locale": {"source": "generator"}}))).await;
    let first = f.drawing().await.unwrap();
    // The working copy is refused under its own pointer, and stores nothing.
    let (status, body) = f
        .preview(json!({"definition": designed(json!({"layout": layout(render::fake::TOO_WIDE)}))}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        "/data/attributes/definition/layout/body/0/content/0"
    );
    let (status, body) = f
        .change(TEMPLATES, &id, json!({"layout": layout(render::fake::TOO_WIDE)}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(f.drawing().await.unwrap(), first);
    let (_, body) = h.get(&api_path(&h.b, &format!("{TEMPLATES}/{id}")), &h.b, admin).await;
    assert_eq!(body["data"]["attributes"]["layout"], layout("Version one"), "{body}");

    // R12: one of the two, never both.
    let (status, body) = f
        .change(TEMPLATES, &id, json!({"source": STANDARD.encode(b"%PDF-1.7 b")}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "formSourceRequired", "{body}");
}

/// R12, R17: the drawing goes with the layout, and a started form keeps what it was started with.
#[sqlx::test(migrations = false)]
async fn turning_to_a_source_drops_the_drawing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, logo) = Fixture::with_logo(pool, connect).await;
    let id = f.template(designed(json!({}))).await;
    f.started().await;
    // R20: an image in a layout is a reference.
    let (status, body) = f.h.delete(&f.h.b, f.h.b.admin, ASSETS, &logo).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let uploaded = template(json!({}));
    let change = json!({"layout": null, "source": uploaded["source"], "fields": uploaded["fields"],
        "signature": uploaded["signature"]});
    f.changed(TEMPLATES, &id, change).await;
    assert!(f.drawing().await.is_none());
    let (status, body) = f.h.delete(&f.h.b, f.h.b.admin, ASSETS, &logo).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let revisions = f.revisions().await;
    assert!(holds(&revisions[0].1, "Version one"));

    f.changed(
        TEMPLATES,
        &id,
        json!({"source": null, "layout": {"body": layout("x")["body"].as_array().unwrap().iter()
            .filter(|b| b["type"] != "image").collect::<Vec<_>>()},
            "fields": designed(json!({}))["fields"], "signature": designed(json!({}))["signature"]}),
    )
    .await;
    assert!(f.drawing().await.is_some());
    let (status, body) = f.h.delete(&f.h.b, f.h.b.admin, TEMPLATES, &id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(f.drawing().await.is_none());
}

/// R17: a configuration apply draws as any save does, and a template without its drawing is the
/// platform's fault, not a form without its boxes.
#[sqlx::test(migrations = false)]
async fn a_config_apply_keeps_a_drawing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, _) = Fixture::with_logo(pool, connect).await;
    let mut content = designed(json!({}));
    content.as_object_mut().unwrap().remove("source");
    // A template names who writes its records, so an apply of one asks for consent.
    let items = json!({"allowDestructive": true, "items": [{"configType": TEMPLATES, "content": content}]});
    f.h.items_applied(&f.h.b, items).await;
    assert!(holds(&f.drawing().await.unwrap(), "Version one"));
    f.execute("DELETE FROM form_template_drawing WHERE tenant_id = $1")
        .await;
    let (status, body) = f.start_of("election", &f.record).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(code(&body), "FORM_TEMPLATE_UNAVAILABLE");
}

/// R17: the template, its version and its drawing are read in one snapshot, so a start that races a
/// save has the page of the version it says.
#[sqlx::test(migrations = false)]
async fn a_start_races_a_save(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, _) = Fixture::with_logo(pool, connect).await;
    let id = f.template(designed(json!({}))).await;
    for round in 0..6 {
        let record = f.person(&format!("Person {round}"), f.signer, None).await;
        let (started, ()) = futures::join!(
            f.start_of("election", &record),
            f.changed(TEMPLATES, &id, json!({"layout": layout(&format!("Round {round}"))}))
        );
        assert_eq!(started.0, StatusCode::CREATED, "{}", started.1);
    }
    let revisions = f.revisions().await;
    assert!(!revisions.is_empty());
    for (version, source, definition) in revisions {
        let heading = definition["layout"]["body"][0]["content"][0]["text"].as_str().unwrap();
        assert!(holds(&source, heading), "version {version}: {heading}");
    }
}
