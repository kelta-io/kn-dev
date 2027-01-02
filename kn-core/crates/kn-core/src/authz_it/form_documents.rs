//! Kn-dev spec p6/17 through the real router: who may sign, the signature's one transaction and
//! its races, the node its records are written at, the read matrix, what is kept and for how long.
//! The forms are drawn by [`render::fake`]; the drawing itself is `documents_render::tests`' and
//! the acceptance suite's (`acceptance/automation/tests/form-documents.spec.ts`).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use super::apply_prereqs::with_amr;
use super::*;
use crate::form_documents::render;

mod layouts;

pub(crate) const TEMPLATES: &str = "form-templates";
pub(crate) const FORMS: &str = "form-documents";
const REVIEWS: &str = "form-reviews";
pub(crate) const NUMBER: &str = "912-44-7718";

fn place(y: i64) -> Value {
    json!({"page": 1, "x": 40, "y": y, "width": 200, "height": 16})
}

/// The base form: a status everyone reads, the person's number only as a hint, one write.
pub(crate) fn template(more: Value) -> Value {
    let mut item = json!({
        "key": "election", "label": "Election", "collection": "people", "signer": "user", "active": true,
        "source": STANDARD.encode(b"%PDF-1.7 a small form"),
        "fields": [
            {"name": "status", "label": "Status", "type": "text", "required": true, "place": place(40)},
            {"name": "taxNumber", "label": "Number", "type": "text", "prefill": "taxNumber", "required": true,
             "hintLength": 4, "place": place(80)}],
        "signature": {"statement": "I declare that this is true.", "place": place(120)},
        "runAs": "admin@tenant-b.example.com",
        "writes": [{"collection": "elections", "set": {"title": {"value": "Election"}, "person": {"path": "id"},
            "status": {"answer": "status"}, "taxNumber": {"answer": "taxNumber"}, "form": {"formDocument": true}}}],
    });
    for (name, value) in more.as_object().into_iter().flatten() {
        if value.is_null() {
            item.as_object_mut().unwrap().remove(name);
        } else {
            item[name] = value.clone();
        }
    }
    item
}

pub(crate) struct Fixture {
    pub(crate) h: Harness,
    /// The `people` record the forms are about.
    pub(crate) record: String,
    /// The person it names: reads the record, holds no form permission.
    pub(crate) signer: Uuid,
}

fn resource(kind: &str, attributes: Value) -> Value {
    json!({"data": {"type": kind, "attributes": attributes}})
}

impl Fixture {
    pub(crate) async fn new(pool: PgPoolOptions, connect: PgConnectOptions, settings: &[(&str, &str)]) -> Self {
        render::fake::install();
        let h = Harness::with_settings(pool, connect, settings).await;
        let admin = h.b.admin;
        let people = json!([{"name": "title", "type": "STRING"},
            {"name": "taxNumber", "type": "STRING", "encrypted": true},
            {"name": "user", "type": "LOOKUP", "reference": {"collection": "users"}}]);
        let elections = json!([{"name": "title", "type": "STRING"}, {"name": "status", "type": "STRING"},
            {"name": "taxNumber", "type": "STRING", "encrypted": true}, {"name": "form", "type": "STRING"},
            {"name": "person", "type": "LOOKUP", "reference": {"collection": "people"}}]);
        for (name, fields) in [("people", people), ("elections", elections)] {
            let body = definition(name, fields);
            let (status, body) = h
                .call(
                    Method::POST,
                    &definitions_path(&h.b, None),
                    &h.b,
                    Some(admin),
                    Some(body),
                )
                .await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            let id = h.collection_id(&h.b, name).await.to_string();
            let open = json!({"flowAccess": "write"});
            let (status, body) = h.patch(&h.b, admin, "collections", &id, open).await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        let fixture = Self {
            h,
            record: String::new(),
            signer: Uuid::nil(),
        };
        fixture.profile("Signer", &["API_ACCESS"], &["people"]).await;
        let signer = fixture
            .h
            .user(&fixture.h.b, "signer@tenant-b.example.com", "Signer")
            .await;
        fixture.reads(signer, "people").await;
        let record = fixture.person("Ada", signer, None).await;
        Self {
            record,
            signer,
            ..fixture
        }
    }

    /// Profile `name` with `permissions`, reading each of `collections`.
    pub(crate) async fn profile(&self, name: &str, permissions: &[&str], collections: &[&str]) -> String {
        let (h, admin) = (&self.h, self.h.b.admin);
        let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": name})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let profile = body["data"]["id"].as_str().unwrap().to_owned();
        for permission in permissions {
            let grant = json!({"profileId": profile, "permissionName": permission});
            let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
        for collection in collections {
            let object = json!({"profileId": profile, "canRead": true,
                "collectionId": h.collection_id(&h.b, collection).await});
            let (status, body) = h.post(&h.b, admin, "profile-object-permissions", object).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
        profile
    }

    pub(crate) async fn reads(&self, user: Uuid, collection: &str) {
        super::record_tools::converged(&self.h, user, |access| {
            access["objectPermissions"][collection]["canRead"] == true
        })
        .await;
    }

    /// A `people` record of `user`, at `node`.
    pub(crate) async fn person(&self, title: &str, user: Uuid, node: Option<Uuid>) -> String {
        let h = &self.h;
        let mut relationships = json!({"user": {"data": {"type": "users", "id": user}}});
        if let Some(node) = node {
            relationships["orgNode"] = json!({"data": {"type": "org-nodes", "id": node}});
        }
        let body = json!({"data": {"type": "people", "attributes": {"title": title, "taxNumber": NUMBER},
            "relationships": relationships}});
        let (status, body) = h
            .call(
                Method::POST,
                &api_path(&h.b, "people"),
                &h.b,
                Some(h.b.admin),
                Some(body),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["data"]["id"].as_str().unwrap().to_owned()
    }

    /// Saves `item`; its row's id.
    pub(crate) async fn template(&self, item: Value) -> String {
        let (status, body) = self.h.post(&self.h.b, self.h.b.admin, TEMPLATES, item).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["data"]["id"].as_str().unwrap().to_owned()
    }

    pub(crate) fn path(&self, rest: &str) -> String {
        format!("/{}/api/{rest}", self.h.b.slug)
    }

    /// One request in a signed-in session of `user`.
    pub(crate) async fn call(
        &self,
        user: Uuid,
        method: Method,
        rest: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        with_amr(&self.h, "oidc", method, &self.path(rest), &self.h.b, user, body).await
    }

    /// `POST /form-documents` for `record` as the administrator.
    pub(crate) async fn start_of(&self, template: &str, record: &str) -> (StatusCode, Value) {
        let body = resource(
            FORMS,
            json!({"template": template, "collection": "people", "record": record}),
        );
        self.call(self.h.b.admin, Method::POST, FORMS, Some(body)).await
    }

    /// A started form of the fixture's record: its id.
    pub(crate) async fn started(&self) -> String {
        let (status, body) = self.start_of("election", &self.record).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["data"]["attributes"]["record"], json!(self.record), "{body}");
        body["data"]["id"].as_str().unwrap().to_owned()
    }

    /// Answers `form` as the signer, at whatever revision it is.
    pub(crate) async fn answer(&self, form: &str, answers: Value) -> (StatusCode, Value) {
        let form = crate::testing::rewire(form);
        let path = self.path(&format!("{FORMS}/{form}"));
        let now = jiff::Timestamp::now().as_second();
        let assertion = self.h.running.sign_bound(&json!({
            "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now, "exp": now + 30,
            "tid": self.h.b.uuid(), "sub": self.signer, "amr": "oidc", "htm": "PATCH", "htu": path,
        }));
        let mut body = resource(FORMS, json!({"answers": answers}));
        body["data"]["id"] = json!(form);
        let request = self
            .h
            .http
            .request(Method::PATCH, self.h.running.url(&path))
            .header(kn_service::assertion::HEADER, assertion)
            .header("content-type", "application/vnd.api+json")
            .header("if-match", "*")
            .body(body.to_string());
        read(request.send().await.unwrap()).await
    }

    /// Reviews `form` as `user`.
    pub(crate) async fn review_as(&self, user: Uuid, form: &str) -> (StatusCode, Value) {
        self.call(user, Method::POST, REVIEWS, Some(review_body(form))).await
    }

    /// A review of the filled form: `(review, the signature's body)`.
    pub(crate) async fn reviewed(&self, form: &str) -> (String, Value) {
        let (status, body) = self.answer(form, json!({"status": "single"})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = self.review_as(self.signer, form).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        signature_of(&body)
    }

    pub(crate) async fn sign_as(&self, user: Uuid, review: &str, body: &Value) -> (StatusCode, Value) {
        let path = format!("{REVIEWS}/{review}/signature");
        self.call(user, Method::POST, &path, Some(body.clone())).await
    }

    /// Starts, fills, reviews and signs the fixture's form: `(form, document)`.
    pub(crate) async fn signed(&self) -> (String, String) {
        let form = self.started().await;
        let (review, signature) = self.reviewed(&form).await;
        let (status, body) = self.sign_as(self.signer, &review, &signature).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let document = self.document_of(&form).await;
        (form, document)
    }

    async fn document_of(&self, form: &str) -> String {
        let (status, body) = self
            .call(self.signer, Method::GET, &format!("{FORMS}/{form}"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["attributes"]["status"], "signed", "{body}");
        body["data"]["relationships"]["document"]["data"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    pub(crate) fn catalog(&self) -> &core_catalogs::FieldTypeCatalog {
        self.h.registry.catalog()
    }

    /// Drops the service's cached data keys.
    pub(crate) fn forget_keys(&self) {
        self.h.running.field_keys.cache().clear();
    }

    pub(crate) async fn count(&self, sql: &'static str) -> i64 {
        self.h.count(sql, &self.h.b).await
    }

    async fn documents(&self) -> i64 {
        self.count("SELECT count(*) FROM document WHERE tenant_id = $1").await
    }

    /// How many `elections` a form has written.
    async fn elections(&self) -> usize {
        let (status, body) = self.call(self.h.b.admin, Method::GET, "elections", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"].as_array().unwrap().len()
    }

    async fn execute(&self, sql: &'static str) {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query(sql)
            .bind(self.h.b.uuid())
            .execute(&mut admin)
            .await
            .unwrap();
    }

    /// Plans, confirms and executes an erasure of the fixture's record: the request's attributes.
    async fn erase(&self, mode: &str) -> Value {
        let admin = self.h.b.admin;
        let request = json!({"subjectCollection": "people",
            "subjectId": crate::testing::parse_any(&self.record).unwrap(), "mode": mode,
            "reasonKey": "subject-request"});
        let body = create_body("erasure-requests", request);
        // Exactly: the subject is a stored id, which the harness would make a wire one.
        let (h, path) = (&self.h, self.path("erasure-requests"));
        let (status, body) = read(h.send_exact(Method::POST, &path, &h.b, Some(admin), Some(body)).await).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let path = format!("erasure-requests/{}", body["data"]["id"].as_str().unwrap());
        self.job("erasure-plan").await;
        let (_, planned) = self.call(admin, Method::GET, &path, None).await;
        let counts = &planned["data"]["attributes"]["counts"];
        let mut confirm = create_body(
            "erasure-requests",
            json!({"status": "CONFIRMED", "confirmCounts": counts["total"]}),
        );
        confirm["data"]["id"] = planned["data"]["id"].clone();
        let (status, body) = self.call(admin, Method::PATCH, &path, Some(confirm)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        self.execute("UPDATE erasure_request SET not_before = now() WHERE tenant_id = $1 AND not_before IS NOT NULL")
            .await;
        self.job("erasure-execute").await;
        let (status, body) = self.call(admin, Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"]["attributes"].clone()
    }

    /// Runs the scheduled job `name` to its end: its output.
    async fn job(&self, name: &str) -> Value {
        let h = &self.h;
        let (status, body) = h
            .get(
                &self.path(&format!("scheduled-jobs?filter[name][eq]={name}")),
                &h.b,
                h.b.admin,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let run = json!({"data": {"type": "job-runs", "relationships": {
            "scheduledJob": {"data": {"type": "scheduled-jobs", "id": body["data"][0]["id"]}}}}});
        let (status, created) = h
            .call(Method::POST, &self.path("job-runs"), &h.b, Some(h.b.admin), Some(run))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let run = crate::testing::parse_any(created["data"]["id"].as_str().unwrap()).unwrap();
        for _ in 0..600 {
            let mut admin = h.tdb.admin().await;
            let row: (String, Option<Value>) = sqlx::query_as("SELECT status, output FROM job_run WHERE id = $1")
                .bind(run)
                .fetch_one(&mut admin)
                .await
                .unwrap();
            if matches!(row.0.as_str(), "SUCCEEDED" | "FAILED") {
                assert_eq!(row.0, "SUCCEEDED");
                return row.1.unwrap_or(Value::Null);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the job {name} did not end");
    }
}

fn review_body(form: &str) -> Value {
    json!({"data": {"type": REVIEWS, "relationships": {"formDocument": {"data": {"type": FORMS, "id": form}}}}})
}

/// The review in `body` and the signature that accepts it.
fn signature_of(body: &Value) -> (String, Value) {
    let attributes = &body["data"]["attributes"];
    let signature = resource(
        "form-signatures",
        json!({"challenge": attributes["challenge"], "contentDigest": attributes["contentDigest"],
            "statementAccepted": true, "name": "Ada Example", "method": "typed"}),
    );
    (body["data"]["id"].as_str().unwrap().to_owned(), signature)
}

fn code(body: &Value) -> &str {
    body["errors"][0]["code"].as_str().unwrap_or_default()
}

/// The details of each `event` once there are `expected`.
async fn audited(h: &Harness, event: &str, expected: usize) -> Vec<Value> {
    let mut last = Vec::new();
    for _ in 0..100 {
        let mut admin = h.tdb.admin().await;
        last = sqlx::query_scalar(
            "SELECT details FROM audit_event WHERE tenant_id = $1 AND event_type = $2 ORDER BY occurred_at, id",
        )
        .bind(h.b.uuid())
        .bind(event)
        .fetch_all(&mut admin)
        .await
        .unwrap();
        if last.len() >= expected {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{event}: {} of {expected}: {last:?}", last.len());
}

/// R7: the first form of a version pins it, a second shares it, and it goes with its last form.
#[sqlx::test(migrations = false)]
async fn revision_goes_with_its_last_form(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let template_id = f.template(template(json!({}))).await;
    let revisions = "SELECT count(*) FROM form_template_revision WHERE tenant_id = $1";
    assert_eq!(f.count(revisions).await, 0);
    let one = f.started().await;
    let other = f.person("Grace", f.signer, None).await;
    let (status, body) = f.start_of("election", &other).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let two = body["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(f.count(revisions).await, 1);

    let (status, body) =
        f.h.patch(
            &f.h.b,
            f.h.b.admin,
            TEMPLATES,
            &template_id,
            json!({"label": "Election 2"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let third = f.person("Mary", f.signer, None).await;
    let (status, body) = f.start_of("election", &third).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["templateVersion"], 2, "{body}");
    assert_eq!(f.count(revisions).await, 2);

    for (form, left) in [(one, 2), (two, 1)] {
        let (status, body) = f
            .call(f.h.b.admin, Method::DELETE, &format!("{FORMS}/{form}"), None)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        assert_eq!(f.count(revisions).await, left);
    }
}

/// R18: the signer in a session, or in a first-party app that may sign; no other credential, and
/// nobody else.
#[sqlx::test(migrations = false)]
async fn who_may_sign(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f.template(template(json!({}))).await;
    let form = f.started().await;
    let (review, signature) = f.reviewed(&form).await;
    let h = &f.h;

    let reviews = f.path(REVIEWS);
    let signing = f.path(&format!("{REVIEWS}/{review}/signature"));
    let as_claims = async |extra: Value, path: &str, body: Value| {
        // The harness read these ids as UUIDs; the API takes wire ids only.
        let path = &crate::testing::rewire(path);
        let body = crate::testing::rewire(&body.to_string());
        let now = jiff::Timestamp::now().as_second();
        let mut claims = json!({
            "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now, "exp": now + 30,
            "tid": h.b.uuid(), "sub": f.signer, "htm": "POST", "htu": path,
        });
        for (name, value) in extra.as_object().unwrap() {
            claims[name] = value.clone();
        }
        let request = h
            .http
            .request(Method::POST, h.running.url(path))
            .header(kn_service::assertion::HEADER, h.running.sign_bound(&claims))
            .header("content-type", "application/vnd.api+json")
            .body(body);
        read(request.send().await.unwrap()).await
    };
    for amr in [
        json!({"amr": "pat"}),
        json!({"amr": "service"}),
        json!({"amr": "impersonation", "act": h.b.admin}),
    ] {
        for (path, body) in [(&reviews, review_body(&form)), (&signing, signature.clone())] {
            let (status, body) = as_claims(amr.clone(), path, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{amr}: {body}");
            assert_eq!(code(&body), "SIGNATURE_NOT_ALLOWED", "{amr}: {body}");
        }
    }
    let app = |name: &str, signs: bool| {
        json!({"name": name, "clientType": "public", "grantTypes": ["authorization_code"], "scopes": ["api"],
            "firstParty": true, "signsDocuments": signs, "redirectUris": ["https://app.example.com/callback"]})
    };
    let mut clients = Vec::new();
    for (name, signs) in [("listed", true), ("unlisted", false)] {
        let body = create_body("connected-apps", app(name, signs));
        let (status, body) = f.call(h.b.admin, Method::POST, "connected-apps", Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        clients.push(body["data"]["attributes"]["clientId"].as_str().unwrap().to_owned());
    }
    let as_app = async |client: &str, path: &str, body: Value| {
        as_claims(json!({"amr": "app", "capp": client}), path, body).await
    };
    for (path, body) in [(&reviews, review_body(&form)), (&signing, signature.clone())] {
        let (status, body) = as_app(&clients[1], path, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(code(&body), "SIGNATURE_NOT_ALLOWED", "{body}");
    }
    // Staff who see the form are not its signer; nobody else learns that a review exists.
    let (status, body) = f.review_as(h.b.admin, &form).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, "SIGNATURE_NOT_ALLOWED"),
        "{body}"
    );
    let (status, body) = f.sign_as(h.b.admin, &review, &signature).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "FORM_REVIEW_ENDED"),
        "{body}"
    );
    assert_eq!(f.documents().await, 0);

    let mut last = (StatusCode::FORBIDDEN, Value::Null);
    for _ in 0..50 {
        last = as_app(&clients[0], &signing, signature.clone()).await;
        if last.0 != StatusCode::FORBIDDEN {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(last.0, StatusCode::CREATED, "{}", last.1);
    let events = audited(h, "form-document.signed", 1).await;
    assert_eq!(events[0]["app"], json!(clients[0]));

    // A person's own session is audited too, with a null `app`: the event's schema requires it.
    f.signed().await;
    let events = audited(h, "form-document.signed", 2).await;
    assert_eq!(events[1]["app"], Value::Null);
    assert_eq!(events[1]["method"], "typed");
}

/// R21, R22: a refused record leaves no document, no evidence and the form to sign again; the
/// signer learns nothing of the cause, and its audit event names it.
#[sqlx::test(migrations = false)]
async fn sign_is_atomic(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f.template(template(json!({}))).await;
    let h = &f.h;
    let rule = json!({"collectionId": h.collection_id(&h.b, "elections").await, "name": "never-single",
        "errorMessage": "No singles.", "errorConditionFormula": "status = \"single\"", "active": true});
    let (status, body) = h.post(&h.b, h.b.admin, "validation-rules", rule).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let rule = body["data"]["id"].as_str().unwrap().to_owned();
    let form = f.started().await;
    let (review, signature) = f.reviewed(&form).await;
    let (status, body) = f.sign_as(f.signer, &review, &signature).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(code(&body), "FORM_WRITE_REFUSED", "{body}");
    assert!(!body.to_string().contains("singles"), "{body}");
    assert!(!body.to_string().contains("elections"), "{body}");
    assert_eq!(f.documents().await, 0);
    assert_eq!(f.elections().await, 0);
    assert_eq!(
        f.count("SELECT count(*) FROM form_evidence WHERE tenant_id = $1").await,
        0
    );
    let events = audited(h, "form-document.write-refused", 1).await;
    assert_eq!(events[0]["write"], 0, "{events:?}");
    assert!(events[0]["code"].is_string(), "{events:?}");

    let (status, body) = h
        .patch(&h.b, h.b.admin, "validation-rules", &rule, json!({"active": false}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut last = (StatusCode::OK, Value::Null);
    for _ in 0..50 {
        last = f.sign_as(f.signer, &review, &signature).await;
        if last.0 != StatusCode::UNPROCESSABLE_ENTITY {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(last.0, StatusCode::CREATED, "{}", last.1);
    assert_eq!((f.documents().await, f.elections().await), (1, 1));
    // R24: the same request again, and nothing twice.
    let (status, body) = f.sign_as(f.signer, &review, &signature).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!((f.documents().await, f.elections().await), (1, 1));
}

/// R19, R21, R24: a signature beside a second one, an answer, a second review or a delete leaves
/// either one signed form with its record or none of it.
#[sqlx::test(migrations = false)]
async fn sign_races_sign_answer_review_and_delete(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[("documents.generate.max-per-user-per-hour", "1000")]).await;
    f.template(template(json!({}))).await;
    let mut signed = 0;
    for (round, other) in [
        "sign", "answer", "review", "delete", "sign", "answer", "review", "delete",
    ]
    .iter()
    .enumerate()
    {
        let record = f.person(&format!("Person {round}"), f.signer, None).await;
        let (status, body) = f.start_of("election", &record).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let form = body["data"]["id"].as_str().unwrap().to_owned();
        let (review, signature) = f.reviewed(&form).await;
        let racing = async {
            match *other {
                "sign" => f.sign_as(f.signer, &review, &signature).await,
                "answer" => f.answer(&form, json!({"status": "joint"})).await,
                "review" => f.review_as(f.signer, &form).await,
                _ => {
                    f.call(f.h.b.admin, Method::DELETE, &format!("{FORMS}/{form}"), None)
                        .await
                }
            }
        };
        let ((mine, body), (theirs, against)) = tokio::join!(f.sign_as(f.signer, &review, &signature), racing);
        for (status, body) in [(mine, &body), (theirs, &against)] {
            assert!(!status.is_server_error(), "{other}: {status} {body}");
        }
        let done = mine.is_success() || (*other == "sign" && theirs.is_success());
        if !done {
            assert_eq!(code(&body), "FORM_REVIEW_ENDED", "{other}: {body}");
        }
        signed += i64::from(done);
        assert_eq!(f.documents().await, signed, "{other}: {mine} {theirs}");
        assert_eq!(f.elections().await as i64, signed, "{other}: {mine} {theirs}");
        assert_eq!(
            f.count("SELECT count(*) FROM form_evidence WHERE tenant_id = $1").await,
            signed,
            "{other}"
        );
    }
}

/// R21, R22: the records are written as the `runAs` user at the root record's node, wherever the
/// signer sits, and the document sits there too.
#[sqlx::test(migrations = false)]
async fn write_runs_at_the_records_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f.template(template(json!({}))).await;
    let north = f.h.region_node(&f.h.b, "North").await;
    let record = f.person("North", f.signer, Some(north)).await;
    let (status, body) = f.start_of("election", &record).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let form = body["data"]["id"].as_str().unwrap().to_owned();
    let (review, signature) = f.reviewed(&form).await;
    let (status, body) = f.sign_as(f.signer, &review, &signature).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut admin = f.h.tdb.admin().await;
    let nodes: Vec<Uuid> = sqlx::query_scalar(
        "SELECT org_node_id FROM document WHERE tenant_id = $1 UNION ALL \
         SELECT org_node_id FROM form_document WHERE tenant_id = $1",
    )
    .bind(f.h.b.uuid())
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(nodes, [north, north]);
    let (status, body) = f.call(f.h.b.admin, Method::GET, "elections", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let relationships = &body["data"][0]["relationships"];
    let node = relationships["orgNode"]["data"]["id"].as_str().unwrap();
    assert_eq!(crate::testing::parse_any(node).ok(), Some(north), "{body}");
    let writer = relationships["createdBy"]["data"]["id"].as_str().unwrap_or_default();
    assert_eq!(crate::testing::parse_any(writer).ok(), Some(f.h.b.admin), "{body}");
}

/// R9, R28, p9/06 R32: a form, its review and its signed document sit at their record's node. An
/// administrator of a sibling node finds none of them on any route, and one of the node itself
/// reads the form.
#[sqlx::test(migrations = false)]
async fn a_sibling_node_finds_no_form(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f.template(template(json!({}))).await;
    let h = &f.h;
    let (member, at_north, north, south) = super::documents::north_member(h).await;
    let mut forms = Vec::new();
    for (title, node) in [("North", north), ("South", south)] {
        let record = f.person(title, f.signer, Some(node)).await;
        let (status, body) = f.start_of("election", &record).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let form = body["data"]["id"].as_str().unwrap().to_owned();
        let (review, signature) = f.reviewed(&form).await;
        forms.push((record, form, review, signature));
    }
    let as_member = async |method: Method, rest: &str, body: Option<Value>| {
        h.call_bound(at_north, method, &f.path(rest), &h.b, member, body).await
    };
    let listed = |body: &Value| -> Vec<Uuid> {
        let ids = body["data"].as_array().unwrap().iter();
        ids.map(|form| crate::testing::parse_any(form["id"].as_str().unwrap()).unwrap())
            .collect()
    };
    let id = |form: &str| crate::testing::parse_any(form).unwrap();

    let (record, form, _, _) = &forms[0];
    let list = |record: &str| format!("{FORMS}?filter[collection]=people&filter[record]={record}");
    let (status, body) = as_member(Method::GET, &format!("{FORMS}/{form}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = as_member(Method::GET, &list(record), None).await;
    assert_eq!((status, listed(&body)), (StatusCode::OK, vec![id(form)]), "{body}");

    let (record, form, review, signature) = &forms[1];
    let start = resource(
        FORMS,
        json!({"template": "election", "collection": "people", "record": record}),
    );
    for (method, rest, body) in [
        (Method::POST, FORMS.to_owned(), Some(start)),
        (Method::GET, format!("{FORMS}/{form}"), None),
        (Method::GET, format!("{FORMS}/{form}/blank"), None),
        (Method::DELETE, format!("{FORMS}/{form}"), None),
        (Method::POST, REVIEWS.to_owned(), Some(review_body(form))),
        (Method::GET, format!("{REVIEWS}/{review}"), None),
        (Method::GET, format!("{REVIEWS}/{review}/file"), None),
    ] {
        let (status, body) = as_member(method.clone(), &rest, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {rest}: {body}");
    }
    let path = format!("{REVIEWS}/{review}/signature");
    let (status, body) = as_member(Method::POST, &path, Some(signature.clone())).await;
    assert!(status.is_client_error(), "{status} {body}");
    let (status, body) = as_member(Method::GET, &list(record), None).await;
    assert!(
        status == StatusCode::NOT_FOUND || listed(&body).is_empty(),
        "{status} {body}"
    );

    let (status, body) = f.sign_as(f.signer, review, signature).await;
    assert_eq!(status, StatusCode::CREATED, "nothing above touched it: {body}");
    let document = f.document_of(form).await;
    for rest in [format!("documents/{document}"), format!("documents/{document}/file")] {
        let (status, body) = as_member(Method::GET, &rest, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{rest}: {body}");
    }
}

/// R28: the signer reads the form and its signed PDF; staff who read the record see the status and
/// no value; a reader of the record without the permission, and a stranger, find nothing.
#[sqlx::test(migrations = false)]
async fn read_matrix(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f.template(template(json!({}))).await;
    f.profile("Reader", &["API_ACCESS"], &["people"]).await;
    let clerks = f
        .profile("Clerk", &["API_ACCESS", "START_FORM_DOCUMENTS"], &["people"])
        .await;
    f.profile("Auditor", &["API_ACCESS", "START_FORM_DOCUMENTS"], &["people"])
        .await;
    f.profile("Outsider", &["API_ACCESS", "START_FORM_DOCUMENTS"], &[])
        .await;
    let h = &f.h;
    let mut admin = h.tdb.admin().await;
    let number: Uuid = sqlx::query_scalar(
        "SELECT f.id FROM field f JOIN collection c ON c.id = f.collection_id \
         WHERE c.tenant_id = $1 AND c.name = 'people' AND f.name = 'taxNumber'",
    )
    .bind(h.b.uuid())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    let hidden = json!({"profileId": clerks, "fieldId": number, "visibility": "HIDDEN"});
    let (status, body) = h.post(&h.b, h.b.admin, "profile-field-permissions", hidden).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let auditor = h.user(&h.b, "auditor@tenant-b.example.com", "Auditor").await;
    f.reads(auditor, "people").await;
    let reader = h.user(&h.b, "reader@tenant-b.example.com", "Reader").await;
    let clerk = h.user(&h.b, "clerk@tenant-b.example.com", "Clerk").await;
    let outsider = h.user(&h.b, "outsider@tenant-b.example.com", "Outsider").await;
    f.reads(reader, "people").await;
    f.reads(clerk, "people").await;
    let (form, document) = f.signed().await;
    let one = format!("{FORMS}/{form}");

    let (status, body) = f.call(f.signer, Method::GET, &one, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["attributes"]["values"]["status"]["value"], "single",
        "{body}"
    );
    assert!(
        !body.to_string().contains(NUMBER),
        "a protected value is a hint: {body}"
    );
    let (status, body) = f.call(clerk, Method::GET, &one, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["status"], "signed", "{body}");
    assert!(body["data"]["attributes"].get("values").is_none(), "{body}");
    assert!(!body.to_string().contains("single"), "{body}");
    // Whoever may read every value the PDF shows reads the values too, a protected one as its hint.
    let (status, body) = f.call(auditor, Method::GET, &one, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["attributes"]["values"]["status"]["value"], "single",
        "{body}"
    );
    assert!(!body.to_string().contains(NUMBER), "{body}");
    for user in [reader, outsider] {
        let (status, body) = f.call(user, Method::GET, &one, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    }

    let file = format!("documents/{document}/file");
    for (user, expected) in [
        (f.signer, 200),
        (h.b.admin, 200),
        (auditor, 200),
        (clerk, 404),
        (outsider, 404),
    ] {
        let path = f.path(&file);
        let response = h.send(Method::GET, &path, &h.b, Some(user), None).await;
        assert_eq!(response.status().as_u16(), expected, "{user}");
    }
}

/// R33: retention keeps a signed document until its date, whatever the window says, and one on
/// legal hold; its record's and its collection's delete and an erasure of the record do too.
#[sqlx::test(migrations = false)]
async fn retention_skips_kept(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [
        ("documents.retention.max-age-days", "1"),
        ("documents.retention.dry-run", "false"),
    ];
    let f = Fixture::new(pool, connect, &settings).await;
    f.h.off_the_clock(&["documents-retention"]).await;
    let template_id = f.template(template(json!({"keepDays": 30}))).await;
    let (_, document) = f.signed().await;
    let h = &f.h;
    f.execute("UPDATE document SET created_at = now() - interval '9 days' WHERE tenant_id = $1")
        .await;
    let output = f.job("documents-retention").await;
    assert_eq!(output["deleted"], 0, "{output}");
    assert_eq!(f.documents().await, 1);

    // What else names the collection goes first; a signed form outlives its template (R7).
    let people = h.collection_id(&h.b, "people").await;
    let elections = h.collection_id(&h.b, "elections").await;
    for path in [
        format!("{TEMPLATES}/{template_id}"),
        format!("collections/{elections}?confirmDestructive=true"),
    ] {
        let (status, body) = f.call(h.b.admin, Method::DELETE, &path, None).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{path}: {body}");
    }
    for path in [
        format!("documents/{document}"),
        format!("people/{}", f.record),
        format!("collections/{people}?confirmDestructive=true"),
    ] {
        let (status, body) = f.call(h.b.admin, Method::DELETE, &path, None).await;
        assert_eq!(status, StatusCode::CONFLICT, "{path}: {body}");
        assert_eq!(code(&body), "DOCUMENT_KEPT", "{path}: {body}");
        assert!(body["errors"][0]["meta"]["keepUntil"].is_string(), "{path}: {body}");
    }

    f.execute("UPDATE document SET keep_until = now() - interval '1 hour' WHERE tenant_id = $1")
        .await;
    let hold = json!({"name": "case 1", "scopeType": "collection", "collection": "people"});
    let (status, body) = f
        .call(
            h.b.admin,
            Method::POST,
            "legal-holds",
            Some(create_body("legal-holds", hold)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let hold = body["data"]["id"].as_str().unwrap().to_owned();
    let output = f.job("documents-retention").await;
    assert_eq!(output["deleted"], 0, "a held record's form stays: {output}");
    let (status, body) = f
        .call(h.b.admin, Method::DELETE, &format!("documents/{document}"), None)
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "RECORD_ON_HOLD"),
        "{body}"
    );

    let mut release = create_body("legal-holds", json!({"status": "RELEASED"}));
    release["data"]["id"] = json!(hold);
    let (status, body) = f
        .call(h.b.admin, Method::PATCH, &format!("legal-holds/{hold}"), Some(release))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let output = f.job("documents-retention").await;
    assert_eq!(output["deleted"], 1, "{output}");
    assert_eq!(
        f.count("SELECT count(*) FROM form_document WHERE tenant_id = $1").await,
        0,
        "a signed form goes with its document"
    );
    let events = audited(h, "form-document.deleted", 1).await;
    assert_eq!(events[0]["reason"], "retention", "{events:?}");
}

/// R33: a purge of a subtree with a kept document is blocked by `keptDocument`.
#[sqlx::test(migrations = false)]
async fn purge_is_blocked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f.template(template(json!({"keepDays": 30}))).await;
    let north = f.h.region_node(&f.h.b, "North").await;
    f.signed().await;
    let mut admin = f.h.tdb.admin().await;
    sqlx::query("UPDATE document SET org_node_id = $2 WHERE tenant_id = $1")
        .bind(f.h.b.uuid())
        .bind(north)
        .execute(&mut admin)
        .await
        .unwrap();
    let scope = f.h.scope(&f.h.b).await;
    let root = kn_db::NodeBinding::root(crate::org_lifecycle::blockers::LABEL);
    let mut tx = f.h.db.begin_tenant(&scope, root).await.unwrap();
    let settings = crate::settings::over(&f.h.db, &core_tenancy::TenantRegistry::new(f.h.db.clone()));
    settings.load().await.unwrap();
    let found = crate::org_lifecycle::blockers::find(&mut tx, &f.h.registry, &settings, north)
        .await
        .unwrap();
    let kept: Vec<&Value> = found.iter().filter(|b| b["kind"] == "keptDocument").collect();
    assert_eq!(kept.len(), 1, "{found:?}");
    assert!(kept[0]["keepUntil"].is_string(), "{found:?}");
    sqlx::query("UPDATE document SET keep_until = now() - interval '1 hour' WHERE tenant_id = $1")
        .bind(f.h.b.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    let found = crate::org_lifecycle::blockers::find(&mut tx, &f.h.registry, &settings, north)
        .await
        .unwrap();
    assert!(found.iter().all(|b| b["kind"] != "keptDocument"), "{found:?}");
}

/// R34: an unsigned form nobody touched for `documents.forms.draft-max-age-days` goes; a touched
/// or signed one stays. A dry run only counts.
#[sqlx::test(migrations = false)]
async fn draft_retention(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [
        ("documents.forms.draft-max-age-days", "7"),
        ("documents.retention.dry-run", "false"),
    ];
    let f = Fixture::new(pool, connect, &settings).await;
    f.h.off_the_clock(&["documents-retention"]).await;
    f.template(template(json!({}))).await;
    f.signed().await;
    let untouched = f.started().await;
    f.execute("UPDATE form_document SET updated_at = now() - interval '8 days' WHERE tenant_id = $1")
        .await;
    let other = f.person("Grace", f.signer, None).await;
    let (status, body) = f.start_of("election", &other).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let output = f.job("documents-retention").await;
    assert_eq!(output["formDrafts"], json!({"matched": 1, "deleted": 1}), "{output}");
    let (status, body) = f
        .call(f.h.b.admin, Method::GET, &format!("{FORMS}/{untouched}"), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(
        f.count("SELECT count(*) FROM form_document WHERE tenant_id = $1").await,
        2
    );
    let events = audited(&f.h, "form-document.deleted", 1).await;
    assert_eq!(events[0]["reason"], "retention", "{events:?}");
}

/// R35: a review and a signature each spend one of the person's hourly documents.
#[sqlx::test(migrations = false)]
async fn rates_are_spent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[("documents.generate.max-per-user-per-hour", "2")]).await;
    f.template(template(json!({}))).await;
    f.signed().await;
    assert_eq!(
        f.count("SELECT count(*) FROM document_attempt WHERE tenant_id = $1")
            .await,
        2
    );
    let form = f.started().await;
    let (status, body) = f.answer(&form, json!({"status": "single"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = f.review_as(f.signer, &form).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(code(&body), "DOCUMENT_RATE_LIMITED", "{body}");
}

/// R33, R34: an anonymized record loses its unsigned forms and reviews and keeps its signed PDF; a
/// delete erasure of a record with a kept document is `held`.
#[sqlx::test(migrations = false)]
async fn erasure_keeps_what_must_be_kept(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f.h.off_the_clock(&["erasure-plan", "erasure-execute"]).await;
    f.template(template(json!({"keepDays": 30}))).await;
    f.signed().await;
    let open = f.started().await;
    f.reviewed(&open).await;
    let report = f.erase("delete").await;
    assert_eq!(report["counts"]["held"], 1, "{report}");
    assert_eq!(
        f.count("SELECT count(*) FROM form_document WHERE tenant_id = $1").await,
        2
    );
    let kept = &report["surfaces"]["generatedDocuments"]["kept"];
    assert!(kept[0]["keepUntil"].is_string(), "{report}");

    f.erase("anonymize").await;
    assert_eq!(
        f.count("SELECT count(*) FROM form_document WHERE tenant_id = $1 AND status <> 'signed'")
            .await,
        0
    );
    assert_eq!(
        f.count("SELECT count(*) FROM form_review WHERE tenant_id = $1").await,
        0
    );
    assert_eq!(f.documents().await, 1);
    let events = audited(&f.h, "form-document.deleted", 1).await;
    assert_eq!(events[0]["reason"], "erasure", "{events:?}");
}

/// R23: a template writes only as a user whose grants its author's profile covers.
#[sqlx::test(migrations = false)]
async fn run_as_is_covered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (h, admin) = (&f.h, f.h.b.admin);
    let profile = f
        .profile(
            "Form Author",
            &["API_ACCESS", "CUSTOMIZE_APPLICATION", "VIEW_SETUP"],
            &["people", "elections", "users"],
        )
        .await;
    let object = json!({"profileId": profile, "canCreate": true, "canRead": true, "canEdit": true,
        "collectionId": h.collection_id(&h.b, TEMPLATES).await});
    let (status, body) = h.post(&h.b, admin, "profile-object-permissions", object).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let author = h.user(&h.b, "author@tenant-b.example.com", "Form Author").await;
    f.reads(author, TEMPLATES).await;

    let (status, body) = h.post(&h.b, author, TEMPLATES, template(json!({}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "runAsNotPermitted", "{body}");
    let own = template(json!({"runAs": "author@tenant-b.example.com"}));
    let (status, body) = h.post(&h.b, author, TEMPLATES, own).await;
    assert_eq!(status, StatusCode::CREATED, "acting as oneself: {body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();

    // `runAs` is an active user of the tenant.
    let nobody = template(json!({"key": "nobody", "runAs": "nobody@tenant-b.example.com"}));
    let (status, body) = h.post(&h.b, admin, TEMPLATES, nobody).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "reference", "{body}");
    f.execute(
        "UPDATE platform_user SET status = 'INACTIVE' WHERE tenant_id = $1 AND email = 'author@tenant-b.example.com'",
    )
    .await;
    let left = template(json!({"key": "left", "runAs": "author@tenant-b.example.com"}));
    let (status, body) = h.post(&h.b, admin, TEMPLATES, left).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "runAsInactive", "{body}");
    // A template whose user has left is refused while active, and can be switched off.
    let path = format!("{TEMPLATES}/{id}");
    for (change, expected) in [
        (json!({"label": "Renamed"}), StatusCode::BAD_REQUEST),
        (json!({"active": false}), StatusCode::OK),
        (json!({"active": true}), StatusCode::BAD_REQUEST),
    ] {
        let sent = json!({"data": {"type": TEMPLATES, "id": id, "attributes": change}});
        let (status, body) = f.call(admin, Method::PATCH, &path, Some(sent)).await;
        assert_eq!(status, expected, "{change}: {body}");
    }
}

/// R1: a key is taken once per tenant, and a second template by it is told so at its key.
#[sqlx::test(migrations = false)]
async fn a_key_is_taken_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (h, admin) = (&f.h, f.h.b.admin);
    let document = json!({"key": "twice", "label": "Twice", "collection": "people", "active": false,
        "body": [{"type": "paragraph", "content": [{"type": "field", "path": "title"}]}]});
    for (collection, item) in [
        (TEMPLATES, template(json!({"key": "twice"}))),
        ("document-templates", document),
    ] {
        let (status, body) = h.post(&h.b, admin, collection, item.clone()).await;
        assert_eq!(status, StatusCode::CREATED, "{collection}: {body}");
        let (status, body) = h.post(&h.b, admin, collection, item).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{collection}: {body}");
        assert_eq!(code(&body), "unique", "{collection}: {body}");
        assert_eq!(
            body["errors"][0]["source"]["pointer"], "/data/attributes/key",
            "{collection}: {body}"
        );
    }
}

impl Fixture {
    /// The owner's connection: a change no route makes.
    async fn admin(&self) -> sqlx::PgConnection {
        self.h.tdb.admin().await
    }

    /// Review `review` as another renderer drew it, or, with `None`, as one stored before a review
    /// said by which.
    async fn drawn_by(&self, review: &str, renderer: Option<&str>) {
        use crate::form_documents::seal::{REVIEW_CONTENT, Sealer};
        let mut admin = self.admin().await;
        let id = crate::testing::parse_any(review).unwrap();
        let sealer = Sealer::with_keys(self.h.running.field_keys.clone(), self.h.b.uuid());
        let sealed: Vec<u8> = sqlx::query_scalar("SELECT content FROM form_review WHERE id = $1")
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap();
        let plain = sealer.open(REVIEW_CONTENT, id, &sealed).await.unwrap();
        let mut held: Value = serde_json::from_slice(plain.expose()).unwrap();
        match renderer {
            Some(renderer) => held["drawn"]["renderer"] = json!(renderer),
            None => drop(held.as_object_mut().unwrap().remove("drawn").unwrap()),
        }
        let sealed = sealer.seal(REVIEW_CONTENT, id, held.to_string().as_bytes()).unwrap();
        sqlx::query("UPDATE form_review SET content = $2 WHERE id = $1")
            .bind(id)
            .bind(sealed)
            .execute(&mut admin)
            .await
            .unwrap();
    }
}

/// Kn-dev spec p8/45 R20a: a person signs what they reviewed. The definition of a started form can
/// change under an open review (the migrate step `document-value-formats` rewrites its formats):
/// that review cannot be signed, and a new one can.
#[sqlx::test(migrations = false)]
async fn a_changed_definition_ends_a_review(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f.template(template(json!({}))).await;
    let form = f.started().await;
    let (review, signature) = f.reviewed(&form).await;
    sqlx::query(
        "UPDATE form_template_revision SET definition = jsonb_set(definition, '{fields,0,label}', '\"Another\"') \
         WHERE tenant_id = $1",
    )
    .bind(f.h.b.uuid())
    .execute(&mut f.admin().await)
    .await
    .unwrap();
    let (status, body) = f.sign_as(f.signer, &review, &signature).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "FORM_REVIEW_ENDED", "{body}");
    assert_eq!((f.documents().await, f.elections().await), (0, 0));
    let (review, signature) = f.reviewed(&form).await;
    let (status, body) = f.sign_as(f.signer, &review, &signature).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// Kn-dev spec p8/45 R20a: a review drawn by another renderer, or one that does not say by which,
/// is over; the form can be reviewed again.
#[sqlx::test(migrations = false)]
async fn another_renderer_ends_a_review(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f.template(template(json!({}))).await;
    let form = f.started().await;
    for renderer in [Some("0.9.0"), None] {
        let (review, signature) = f.reviewed(&form).await;
        f.drawn_by(&review, renderer).await;
        let (status, body) = f.sign_as(f.signer, &review, &signature).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(code(&body), "FORM_REVIEW_ENDED", "{body}");
        assert_eq!(f.documents().await, 0);
    }
    let (review, signature) = f.reviewed(&form).await;
    let (status, body) = f.sign_as(f.signer, &review, &signature).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}
