//! A report as a file (kn-dev spec p11/05 R14 to R19, R22, R26, R28): who makes one and has it, what
//! is in it, and when it is gone. The pages are not drawn here: the stand-in renderer's "PDF" is the
//! page document the real one would typeset.

use core_modules::native::NativeAddresses;

use super::*;
use crate::form_documents::render::fake;

const FILES: &str = "report-files";
const PREVIEWS: &str = "report-paper-previews";

/// A count, and a list of the records it counts.
pub(super) fn totals_and_list() -> Value {
    json!({"schemaVersion": 1, "datasets": [
        {"key": "jobs", "title": "Jobs", "collection": JOBS, "values": [{"key": "count", "fn": "count"}]},
        {"key": "each", "title": "Each job", "collection": JOBS, "kind": "records", "fields": [{"key": "title", "field": "title"}]},
    ]})
}

fn list_only() -> Value {
    let mut definition = totals_and_list();
    definition["datasets"].as_array_mut().unwrap().remove(0);
    definition
}

/// A file's answer: its status, headers and bytes.
type Bytes = (StatusCode, reqwest::header::HeaderMap, Vec<u8>);

impl World {
    pub(super) async fn grant(&self, profile: &str, permission: &str) {
        let t = &self.h.b;
        let profile = self.h.profile(t, profile).await;
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = self.h.post(t, t.admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    /// Waits until `user` holds `permission`, or does not.
    pub(super) async fn holds(&self, user: Uuid, permission: &str, held: bool) {
        let t = &self.h.b;
        for _ in 0..200 {
            let (_, body) = self.h.get(&format!("/{}/api/me/permissions", t.slug), t, user).await;
            if (body["data"]["attributes"]["systemPermissions"][permission] == true) == held {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{permission} never became {held}");
    }

    /// Both permissions for the authors and the readers.
    pub(super) async fn exporters(&self, permissions: &[&str]) {
        for permission in permissions {
            self.grant("Report authors", permission).await;
            self.grant("Report readers", permission).await;
        }
        for permission in permissions {
            self.holds(self.owner, permission, true).await;
            self.holds(self.reader, permission, true).await;
        }
    }

    pub(super) async fn setting(&self, key: &str, value: Value) {
        let t = &self.h.b;
        let body = json!({"data": {"type": "setting-values",
            "attributes": {"key": key, "scope": "tenant", "value": value}}});
        let path = format!("/{}/api/admin/setting-values", t.slug);
        let (status, body) = self.h.call(Method::POST, &path, t, Some(t.admin), Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        tokio::time::sleep(Duration::from_millis(600)).await;
    }

    pub(super) async fn saved(&self, name: &str, definition: Value) -> String {
        let mut body = report(name);
        body["data"]["attributes"]["definition"] = definition;
        let (status, body) = self.call(self.owner, None, Method::POST, REPORTS, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        id_in(&body)
    }

    /// Asks for `report` as `format`.
    async fn ask(&self, user: Uuid, at: Option<Binding>, report: &str, attributes: Value) -> (StatusCode, Value) {
        let body = json!({"data": {"type": FILES, "attributes": attributes, "relationships": {
            "report": {"data": {"type": REPORTS, "id": report}},
        }}});
        self.call(user, at, Method::POST, FILES, Some(body)).await
    }

    /// The file `id` once it ended.
    async fn made(&self, user: Uuid, at: Option<Binding>, id: &str) -> Value {
        let mut last = Value::Null;
        for _ in 0..300 {
            let (status, body) = self.call(user, at, Method::GET, &format!("{FILES}/{id}"), None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            last = body["data"]["attributes"].clone();
            if !["queued", "running"].contains(&last["status"].as_str().unwrap()) {
                return last;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("never ended: {last}");
    }

    /// A finished file of `report`: its id and attributes.
    async fn file(&self, user: Uuid, at: Option<Binding>, report: &str, attributes: Value) -> (String, Value) {
        let (status, body) = self.ask(user, at, report, attributes).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        let id = id_in(&body);
        let made = self.made(user, at, &id).await;
        (id, made)
    }

    async fn bytes(&self, user: Uuid, id: &str) -> Bytes {
        let t = &self.h.b;
        let path = api_path(t, &format!("{FILES}/{id}/content"));
        let made = whole(self.h.send(Method::GET, &path, t, Some(user), None).await).await;
        if let Some(page) = made.2.strip_prefix(b"%PDF-1.7 ") {
            as_the_renderer_takes_it(page);
        }
        made
    }

    /// kn-notify's read of `id` for `recipient`.
    async fn delivery(&self, token: Option<&str>, tenant: Uuid, id: &str, recipient: Uuid) -> Bytes {
        let path = format!("/internal/report-files/{tenant}/{id}/content?recipient={recipient}");
        let mut request = self.h.http.get(self.h.running.url(&path));
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        whole(request.send().await.unwrap()).await
    }

    /// Waits until the file `id` answers `status` with `code`: a change takes a moment to arrive.
    async fn refuses(&self, user: Uuid, id: &str, status: StatusCode, expected: &str, why: &str) {
        let mut last = (StatusCode::OK, Value::Null);
        for _ in 0..200 {
            let (found, _, bytes) = self.bytes(user, id).await;
            last = (found, serde_json::from_slice(&bytes).unwrap_or_default());
            if found != StatusCode::OK {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!((last.0, code(&last.1)), (status, expected), "{why}: {}", last.1);
        let (found, body) = self.call(user, None, Method::GET, &format!("{FILES}/{id}"), None).await;
        assert_eq!(found, status, "{why}: its resource too: {body}");
    }
}

/// The page document is the contract's. Nobody else reads it before the real renderer does.
fn as_the_renderer_takes_it(page: &[u8]) {
    /// Kn-protocol's `schemas/documents/`: the page's formatted text is a document's.
    struct Documents;
    impl Documents {
        fn read(name: &str) -> Value {
            let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../kn-protocol/schemas/documents/");
            serde_json::from_str(&std::fs::read_to_string(format!("{folder}{name}")).unwrap()).unwrap()
        }
    }
    impl jsonschema::Retrieve for Documents {
        fn retrieve(&self, uri: &jsonschema::Uri<String>) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
            match uri.as_str().trim_end_matches('#').rsplit('/').next() {
                Some(name) if uri.as_str().contains("/schemas/documents/") => Ok(Self::read(name)),
                _ => Err("no other schema".into()),
            }
        }
    }
    let page: Value = serde_json::from_slice(page).unwrap();
    let validator = jsonschema::draft202012::options()
        .with_retriever(Documents)
        .build(&Documents::read("report-render.v1.schema.json"))
        .unwrap();
    let wrong: Vec<String> = validator
        .iter_errors(&page)
        .map(|error| format!("{}: {error}", error.instance_path()))
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

async fn whole(response: reqwest::Response) -> Bytes {
    let (status, headers) = (response.status(), response.headers().clone());
    (status, headers, response.bytes().await.unwrap().to_vec())
}

fn header<'a>(headers: &'a reqwest::header::HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

/// R14 to R17, R19: each format is made by the queue, named after the report and the day, sealed, and
/// its person's alone; without `EXPORT_REPORTS`, and for a portal user with it, there is none.
#[sqlx::test(migrations = false)]
async fn a_file_of_a_report(pool: PgPoolOptions, connect: PgConnectOptions) {
    fake::install();
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let id = w.saved("bookings", count_of_jobs()).await;
    for to in [w.reader, w.portal] {
        let (status, body) = w.share(w.owner, &id, ("user", "users", to), json!({})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let pdf = json!({"format": "pdf"});
    let (status, body) = w.ask(w.owner, None, &id, pdf.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "no EXPORT_REPORTS yet: {body}");
    w.exporters(&["EXPORT_REPORTS"]).await;
    // The same profile as the reader's.
    let (status, body) = w.ask(w.portal, None, &id, pdf.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a portal user: {body}");

    for (format, media_type, starts) in [
        ("pdf", "application/pdf", &b"%PDF-"[..]),
        (
            "xlsx",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            &b"PK\x03\x04"[..],
        ),
        ("csv", "text/csv; charset=utf-8", &b"\xef\xbb\xbf"[..]),
    ] {
        let (file, made) = w.file(w.reader, None, &id, json!({"format": format})).await;
        assert_eq!(made["status"], "completed", "{format}: {made}");
        let name = made["name"].as_str().unwrap().to_owned();
        assert!(
            name.starts_with("bookings 20") && name.ends_with(&format!(".{format}")),
            "{name}"
        );
        let (status, headers, bytes) = w.bytes(w.reader, &file).await;
        assert_eq!(status, StatusCode::OK, "{format}");
        assert!(bytes.starts_with(starts), "{format}");
        assert_eq!(made["bytes"].as_u64(), Some(bytes.len() as u64), "{format}");
        assert_eq!(header(&headers, "content-type"), media_type);
        assert_eq!(header(&headers, "x-content-type-options"), "nosniff");
        assert!(header(&headers, "cache-control").contains("no-store"), "{headers:?}");
        let disposition = header(&headers, "content-disposition");
        assert!(
            disposition.starts_with("attachment") && disposition.contains(&name),
            "{disposition}"
        );
        // Nobody else's: its report's owner, an administrator.
        for user in [w.owner, t.admin] {
            let (status, _, _) = w.bytes(user, &file).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            let one = format!("{FILES}/{file}");
            for (method, body) in [
                (Method::GET, None),
                (Method::DELETE, None),
                (
                    Method::PATCH,
                    Some(json!({"data": {"type": FILES, "id": file, "attributes": {"emailMe": true}}})),
                ),
            ] {
                let (status, body) = w.call(user, None, method.clone(), &one, body).await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{method}: {body}");
            }
        }
        let sealed: Vec<u8> = sqlx::query_scalar("SELECT content FROM report_file WHERE tenant_id = $1 AND id = $2")
            .bind(t.uuid())
            .bind(file.parse::<Uuid>().unwrap())
            .fetch_one(&mut w.h.tdb.admin().await)
            .await
            .unwrap();
        assert!(!sealed.starts_with(starts), "{format} is sealed");
        let (status, body) = w
            .call(w.reader, None, Method::DELETE, &format!("{FILES}/{file}"), None)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        assert_eq!(w.bytes(w.reader, &file).await.0, StatusCode::NOT_FOUND);
    }

    // Each is in its person's history as a run in the background, which keeps no result.
    let (_, body) = w.call(w.reader, None, Method::GET, "report-runs", None).await;
    let runs = body["data"].as_array().unwrap();
    assert_eq!(runs.len(), 3, "{body}");
    assert!(
        runs.iter().all(|run| run["attributes"]["mode"] == "background"),
        "{body}"
    );
    let (status, body) = w.result(w.reader, None, runs[0]["id"].as_str().unwrap()).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // And in the audit trail, with what was taken and no value of it.
    let audited = super::super::apis::audited(&w.h, t, "report.exported", 3).await;
    assert_eq!(
        audited,
        ["pdf", "xlsx", "csv"].map(|format| json!({"format": format, "datasets": 1, "rows": 1, "records": false}))
    );
}

/// R17, R18: a list of records needs `EXPORT_RECORDS` in every format. Without it the PDF and the
/// workbook leave the list out and say so, and there is no CSV of it.
#[sqlx::test(migrations = false)]
async fn lists_need_their_own_permission(pool: PgPoolOptions, connect: PgConnectOptions) {
    const LEFT_OUT: &str = "A list of records was left out. You need permission to export records.";
    fake::install();
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let (status, body) = w.h.post(t, t.admin, JOBS, json!({"title": "Paint the fence"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    w.exporters(&["EXPORT_REPORTS"]).await;
    let both = w.saved("both", totals_and_list()).await;
    let each = w.saved("each", list_only()).await;
    let text = async |report: &str, attributes: Value| {
        let (file, made) = w.file(w.owner, None, report, attributes).await;
        assert_eq!(made["status"], "completed", "{made}");
        String::from_utf8_lossy(&w.bytes(w.owner, &file).await.2).into_owned()
    };
    let page = text(&both, json!({"format": "pdf"})).await;
    assert!(page.contains(LEFT_OUT) && !page.contains("Paint the fence"), "{page}");
    let refused = [
        (&each, json!({"format": "pdf"})),
        (&each, json!({"format": "xlsx"})),
        (&each, json!({"format": "csv"})),
        (&both, json!({"format": "csv", "dataset": "each"})),
    ];
    for (report, attributes) in refused {
        let (status, body) = w.ask(w.owner, None, report, attributes.clone()).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::FORBIDDEN, "REPORT_RECORDS_NOT_EXPORTABLE"),
            "{attributes}: {body}"
        );
        assert_eq!(body["errors"][0]["meta"]["permission"], "EXPORT_RECORDS", "{body}");
    }
    for (attributes, wrong) in [
        (json!({"format": "csv"}), "several datasets"),
        (json!({"format": "csv", "dataset": "gone"}), "no such dataset"),
        (
            json!({"format": "pdf", "dataset": "jobs"}),
            "a PDF is of the whole report",
        ),
    ] {
        let (status, body) = w.ask(w.owner, None, &both, attributes).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::BAD_REQUEST, "reportDataset"),
            "{wrong}: {body}"
        );
    }

    w.exporters(&["EXPORT_RECORDS"]).await;
    let page = text(&both, json!({"format": "pdf"})).await;
    assert!(!page.contains(LEFT_OUT) && page.contains("Paint the fence"), "{page}");
    let list = text(&both, json!({"format": "csv", "dataset": "each"})).await;
    assert!(list.contains("Paint the fence"), "{list}");
    // The permission goes, and the file with it, while the one of totals stays.
    let (rows, _) = w.file(w.owner, None, &both, json!({"format": "xlsx"})).await;
    let held: Uuid = sqlx::query_scalar(
        "SELECT id FROM profile_system_permission WHERE tenant_id = $1 AND permission_name = 'EXPORT_RECORDS' \
         AND profile_id = (SELECT profile_id FROM platform_user WHERE id = $2)",
    )
    .bind(t.uuid())
    .bind(w.owner)
    .fetch_one(&mut w.h.tdb.admin().await)
    .await
    .unwrap();
    let (status, body) =
        w.h.delete(t, t.admin, "profile-system-permissions", &held.to_string())
            .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    w.holds(w.owner, "EXPORT_RECORDS", false).await;
    let refused = (StatusCode::CONFLICT, "REPORT_RESULT_OUTDATED");
    w.refuses(w.owner, &rows, refused.0, refused.1, "no longer may export records")
        .await;
}

/// R15: a file is served while what it was made with stands, by every route, kn-notify's among them.
#[sqlx::test(migrations = false)]
async fn a_file_dies_with_its_access(pool: PgPoolOptions, connect: PgConnectOptions) {
    fake::install();
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    w.exporters(&["EXPORT_REPORTS"]).await;
    let id = w.saved("mine", count_of_jobs()).await;
    let (status, body) = w.share(w.owner, &id, ("user", "users", w.reader), json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let csv = json!({"format": "csv"});

    // R22: with the internal token, for its own person in its own tenant, and no one else.
    let (file, _) = w.file(w.reader, None, &id, csv.clone()).await;
    let (status, headers, bytes) = w.delivery(Some(TOKEN), t.uuid(), &file, w.reader).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, w.bytes(w.reader, &file).await.2);
    assert_eq!(header(&headers, "cache-control"), "no-store");
    for (token, tenant, recipient, expected) in [
        (None, t.uuid(), w.reader, StatusCode::UNAUTHORIZED),
        (Some("wrong"), t.uuid(), w.reader, StatusCode::UNAUTHORIZED),
        (Some(TOKEN), t.uuid(), w.owner, StatusCode::NOT_FOUND),
        (Some(TOKEN), t.uuid(), t.admin, StatusCode::NOT_FOUND),
        (Some(TOKEN), w.h.a.uuid(), w.reader, StatusCode::NOT_FOUND),
    ] {
        let (status, _, bytes) = w.delivery(token, tenant, &file, recipient).await;
        assert_eq!(status, expected, "{token:?} {recipient}");
        assert!(bytes.is_empty(), "it says nothing more");
    }

    // Made at one place, it is not another's; kn-notify's read is at the place it was made.
    let north = Some(w.north[&w.reader]);
    let (there, made) = w.file(w.reader, north, &id, csv.clone()).await;
    assert_eq!(made["status"], "completed", "{made}");
    let (status, _, _) = w.delivery(Some(TOKEN), t.uuid(), &there, w.reader).await;
    assert_eq!(status, StatusCode::OK, "as the person where they worked");
    w.refuses(
        w.reader,
        &there,
        StatusCode::CONFLICT,
        "REPORT_RESULT_OUTDATED",
        "another place",
    )
    .await;

    // The definition changes.
    let mut other = count_of_jobs();
    other["datasets"][0]["title"] = json!("All jobs");
    let patch = json!({"data": {"type": REPORTS, "id": id, "attributes": {"definition": other}}});
    let (status, body) = w
        .call(w.owner, None, Method::PATCH, &format!("{REPORTS}/{id}"), Some(patch))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    w.refuses(
        w.reader,
        &file,
        StatusCode::CONFLICT,
        "REPORT_RESULT_OUTDATED",
        "the definition",
    )
    .await;
    let (status, _, _) = w.delivery(Some(TOKEN), t.uuid(), &file, w.reader).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "nor is it mailed");

    // An erasure takes every file.
    let (file, _) = w.file(w.reader, None, &id, csv.clone()).await;
    let scope = w.h.scope(t).await;
    let mut tx =
        w.h.db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    crate::reports::runs::forget_results(&mut tx).await.unwrap();
    tx.commit().await.unwrap();
    w.refuses(w.reader, &file, StatusCode::NOT_FOUND, "NOT_FOUND", "an erasure")
        .await;

    // The share goes.
    let (file, _) = w.file(w.reader, None, &id, csv).await;
    w.unshare(&id).await;
    w.refuses(w.reader, &file, StatusCode::NOT_FOUND, "NOT_FOUND", "the share")
        .await;
    let (status, _, _) = w.delivery(Some(TOKEN), t.uuid(), &file, w.reader).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// R8, R13, R19: what is too much makes no file and says how much there may be; a person makes so
/// many an hour, deleted ones counted; a workspace keeps so much.
#[sqlx::test(migrations = false)]
async fn files_have_limits(pool: PgPoolOptions, connect: PgConnectOptions) {
    fake::install();
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    for title in ["One", "Two", "Three"] {
        let (status, body) = w.h.post(t, t.admin, JOBS, json!({"title": title})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    w.exporters(&["EXPORT_REPORTS", "EXPORT_RECORDS"]).await;
    let id = w.saved("each", list_only()).await;
    // R13: a file has more rows than the screen, and as many as its own limit.
    w.setting("reports.max-records", json!(1)).await;
    let (file, made) = w.file(w.owner, None, &id, json!({"format": "csv"})).await;
    assert_eq!(made["status"], "completed", "{made}");
    let text = String::from_utf8(w.bytes(w.owner, &file).await.2).unwrap();
    assert_eq!(text.lines().count(), 4, "a heading and three jobs: {text}");
    w.setting("reports.files.max-records", json!(2)).await;
    let (file, made) = w.file(w.owner, None, &id, json!({"format": "csv"})).await;
    assert_eq!(made["status"], "failed", "{made}");
    assert_eq!(
        made["problem"],
        json!({"code": "REPORT_FILE_TOO_LARGE", "of": "records", "limit": 2})
    );
    assert_eq!(w.bytes(w.owner, &file).await.0, StatusCode::NOT_FOUND);
    let total = w.saved("total", count_of_jobs()).await;
    w.setting("reports.files.max-bytes", json!(1024)).await;
    let (_, made) = w.file(w.owner, None, &total, json!({"format": "xlsx"})).await;
    assert_eq!(
        made["problem"],
        json!({"code": "REPORT_FILE_TOO_LARGE", "of": "bytes", "limit": 1024})
    );
    let (kept, made) = w.file(w.owner, None, &total, json!({"format": "csv"})).await;
    assert_eq!(made["status"], "completed", "{made}");

    // Two wait at most.
    let mut admin = w.h.tdb.admin().await;
    sqlx::query("UPDATE report_file SET status = 'queued' WHERE tenant_id = $1 AND status = 'failed'")
        .bind(t.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    let (status, body) = w.ask(w.owner, None, &total, json!({"format": "csv"})).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::TOO_MANY_REQUESTS, "REPORT_BUSY"),
        "{body}"
    );

    // What the workspace keeps.
    sqlx::query("UPDATE report_file SET size = 2000000000 WHERE tenant_id = $1 AND id = $2")
        .bind(t.uuid())
        .bind(kept.parse::<Uuid>().unwrap())
        .execute(&mut admin)
        .await
        .unwrap();
    let (status, body) = w
        .ask(t.admin, None, &w.workspace("ours").await, json!({"format": "csv"}))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "REPORT_FILE_STORAGE_FULL"),
        "{body}"
    );
    let (status, body) = w
        .call(w.owner, None, Method::DELETE, &format!("{FILES}/{kept}"), None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // Four were made this hour, one of them deleted.
    w.setting("reports.files.max-per-user-per-hour", json!(4)).await;
    let t = &w.h.b;
    let path = api_path(t, FILES);
    let body = json!({"data": {"type": FILES, "attributes": {"format": "csv"}, "relationships": {
        "report": {"data": {"type": REPORTS, "id": total}}}}});
    let response = w.h.send(Method::POST, &path, t, Some(w.owner), Some(body)).await;
    let wait: u64 = header(response.headers(), "retry-after").parse().unwrap();
    assert!((1..=3600).contains(&wait), "{wait}");
    let (status, body) = read(response).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::TOO_MANY_REQUESTS, "REPORT_FILE_LIMIT"),
        "{body}"
    );
}

/// kn-notify's port: each `notify` it was asked for.
async fn notify() -> (String, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = seen.clone();
    let app = axum::Router::new().route(
        "/modules/kn-notify/ports/kn-notify.send/notify",
        axum::routing::post(move |body: axum::Json<Value>| {
            let kept = kept.clone();
            async move {
                kept.lock().unwrap().push(body.0);
                axum::Json(json!({"output": {"id": "n-1", "status": "QUEUED", "replayed": false}}))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{address}/modules/kn-notify"), seen)
}

/// R20, R24, R26: a file is mailed to the person who made it and nobody else, by its id. One over the
/// limit goes as a link.
#[sqlx::test(migrations = false)]
async fn a_file_is_mailed_to_its_person(pool: PgPoolOptions, connect: PgConnectOptions) {
    fake::install();
    let (address, seen) = notify().await;
    let native = NativeAddresses::of([("kn-notify", address.as_str())]).unwrap();
    let h = Harness::with_identity(
        pool,
        connect,
        &[("platform.public-base-url", "\"https://platform.example.test\"")],
        super::super::system_calls::identity().await.0,
        native,
    )
    .await;
    let w = World::over(h).await;
    w.exporters(&["EXPORT_REPORTS"]).await;
    let id = w.saved("bookings", count_of_jobs()).await;
    let wait = async |file: &str, count: usize| {
        for _ in 0..200 {
            let (_, body) = w
                .call(w.owner, None, Method::GET, &format!("{FILES}/{file}"), None)
                .await;
            if seen.lock().unwrap().len() >= count && body["data"]["attributes"]["mailed"] == true {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), count, "{seen:?}");
        seen[count - 1].clone()
    };
    let ask = json!({"format": "pdf", "emailMe": true});
    let (file, made) = w.file(w.owner, None, &id, ask).await;
    let sent = wait(&file, 1).await;
    assert_eq!(
        (&sent["port"], &sent["version"]),
        (&json!("kn-notify.send"), &json!(5)),
        "{sent}"
    );
    // The harness reads every id of an answer back; a mail has it as the API writes it.
    let wire =
        w.h.registry
            .prefixes()
            .wire("reports", &crate::testing::parse_any(&id).unwrap().to_string());
    assert_eq!(
        sent["input"],
        json!({
            "recipient": w.owner,
            "templateKey": "report.file_ready",
            "variables": {
                "report": "bookings",
                "attached": true,
                "address": format!("https://platform.example.test/{}/app/reports/{}?file={file}",
                    w.h.b.slug, wire),
            },
            "params": {"id": wire, "file": file},
            "attachments": [{"kind": "report-file", "id": file, "name": made["name"]}],
        }),
        "{sent}"
    );

    // Asked later, and too large to attach. What was mailed cannot be taken back.
    w.setting("notify.email.max-attachment-bytes", json!(10)).await;
    let (file, _) = w.file(w.owner, None, &id, json!({"format": "csv"})).await;
    let body = json!({"data": {"type": FILES, "id": file, "attributes": {"emailMe": true}}});
    for _ in 0..2 {
        let (status, body) = w
            .call(
                w.owner,
                None,
                Method::PATCH,
                &format!("{FILES}/{file}"),
                Some(body.clone()),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["attributes"]["emailMe"], true, "{body}");
    }
    let sent = wait(&file, 2).await;
    assert_eq!(sent["input"]["variables"]["attached"], false, "{sent}");
    assert!(sent["input"].get("attachments").is_none(), "{sent}");

    // Taken back: once it was mailed it stays so, before that it is not mailed (R27).
    let back = async |file: &str| {
        let body = json!({"data": {"type": FILES, "id": file, "attributes": {"emailMe": false}}});
        let (status, body) = w
            .call(w.owner, None, Method::PATCH, &format!("{FILES}/{file}"), Some(body))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"]["attributes"]["emailMe"].clone()
    };
    assert_eq!(back(&file).await, true);
    let (waiting, _) = w.file(w.owner, None, &id, json!({"format": "csv"})).await;
    sqlx::query("UPDATE report_file SET email_me = true WHERE tenant_id = $1 AND id = $2")
        .bind(w.h.b.uuid())
        .bind(waiting.parse::<Uuid>().unwrap())
        .execute(&mut w.h.tdb.admin().await)
        .await
        .unwrap();
    assert_eq!(back(&waiting).await, false);
    assert_eq!(seen.lock().unwrap().len(), 2);
}

/// R28: the builder's pages are of the definition as it is, for someone who may make reports.
#[sqlx::test(migrations = false)]
async fn paper_previews(pool: PgPoolOptions, connect: PgConnectOptions) {
    fake::install();
    let w = World::new(pool, connect).await;
    let ask = async |user: Uuid, definition: Value, pages: Value| {
        let body = json!({"data": {"type": PREVIEWS, "attributes": {
            "title": "Bookings", "definition": definition, "pages": pages}}});
        w.call(user, None, Method::POST, PREVIEWS, Some(body)).await
    };
    let (status, body) = ask(w.owner, count_of_jobs(), json!([1])).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        (
            &body["data"]["attributes"]["pageCount"],
            &body["data"]["attributes"]["maxPages"]
        ),
        (&json!(1), &json!(100)),
        "{body}"
    );
    let (status, body) = ask(w.reader, count_of_jobs(), json!([1])).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "no CREATE_REPORTS: {body}");
    let (status, body) = ask(w.owner, count_of_jobs(), json!([1, 2, 3, 4])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = ask(w.owner, json!({"schemaVersion": 1, "datasets": []}), json!([1])).await;
    assert!(status.is_client_error(), "{body}");
    // R17: no file is stored, and its records still need their permission.
    let (status, body) = ask(w.owner, list_only(), json!([1])).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, "REPORT_RECORDS_NOT_EXPORTABLE"),
        "{body}"
    );
    assert_eq!(
        w.h.count("SELECT count(*) FROM report_file WHERE tenant_id = $1", &w.h.b)
            .await,
        0
    );
}
