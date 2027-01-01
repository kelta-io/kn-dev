//! Figures from a few minutes ago, and what the runs cost (kn-dev spec p11/07 R5, R26).

use super::*;

const RUNS: &str = "report-runs";

/// What a live run that may answer with older figures says.
struct Told {
    status: StatusCode,
    run: String,
    body: Value,
}

impl World {
    async fn live(&self, user: Uuid, at: Option<Binding>, report: &str, attributes: Value) -> Told {
        let body = asking(report, attributes);
        let (status, body) = self.call(user, at, Method::POST, RUNS, Some(body)).await;
        assert!(
            status == StatusCode::OK || status == StatusCode::CREATED,
            "{status}: {body}"
        );
        Told {
            status,
            run: id_in(&body),
            body,
        }
    }

    /// As [`Self::live`], with figures of the last five minutes.
    async fn recent(&self, user: Uuid, at: Option<Binding>, report: &str) -> Told {
        self.live(user, at, report, json!({"maxAgeSeconds": 300})).await
    }

    /// A report over [`JOBS`] that the readers open.
    async fn shared(&self, name: &str, definition: Value) -> String {
        let report = self.saved(name, definition).await;
        let to = ("profile", "profiles", self.readers);
        let (status, body) = self.share(self.owner, &report, to, json!({})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        report
    }

    async fn kept(&self) -> i64 {
        let sql = "SELECT count(*) FROM report_run_result WHERE tenant_id = $1";
        sqlx::query_scalar(sql)
            .bind(self.h.b.uuid())
            .fetch_one(&mut self.h.tdb.admin().await)
            .await
            .unwrap()
    }
}

fn asking(report: &str, attributes: Value) -> Value {
    json!({"data": {"type": RUNS, "attributes": attributes, "relationships": {
        "report": {"data": {"type": REPORTS, "id": report}}}}})
}

/// The same question again is the same run and the same figures; for anyone else, elsewhere, with
/// other values or for too long ago it is a new one.
#[sqlx::test(migrations = false)]
async fn same_person_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let report = w.shared("jobs", count_of_jobs()).await;
    let north = Some(w.north[&w.reader]);
    // Nobody asked to have it kept.
    w.live(w.reader, None, &report, json!({})).await;
    assert_eq!(w.kept().await, 0);
    let first = w.recent(w.reader, None, &report).await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.body);
    let attributes = &first.body["data"]["attributes"];
    assert!(
        attributes["databaseMs"].is_u64() && attributes["rowsRead"].is_u64(),
        "{attributes}"
    );
    let again = w.recent(w.reader, None, &report).await;
    assert_eq!(
        (again.status, &again.run),
        (StatusCode::OK, &first.run),
        "{}",
        again.body
    );
    assert_eq!(
        again.body["included"], first.body["included"],
        "the same figures, of the same time"
    );
    for (who, user, at) in [
        ("another reader", w.owner, None),
        ("the same one elsewhere", w.reader, north),
    ] {
        let other = w.recent(user, at, &report).await;
        assert_eq!(other.status, StatusCode::CREATED, "{who}: {}", other.body);
    }
    let zone = json!({"maxAgeSeconds": 300, "timeZone": "Asia/Tokyo"});
    assert_eq!(w.live(w.reader, None, &report, zone).await.status, StatusCode::CREATED);
    w.h.execute(
        "UPDATE report_run SET started_at = started_at - interval '2 minutes' WHERE tenant_id = $1 AND user_id = $2",
        w.h.b.uuid(),
        w.reader,
    )
    .await;
    let old = w.live(w.reader, None, &report, json!({"maxAgeSeconds": 60})).await;
    assert_eq!(old.status, StatusCode::CREATED, "two minutes are too old for one");
    // Who asks for old figures asks for nothing else.
    for more in [json!({"mode": "background"}), json!({"summary": true})] {
        let mut attributes = more;
        attributes["maxAgeSeconds"] = json!(60);
        let body = asking(&report, attributes);
        let (status, body) = w.call(w.reader, None, Method::POST, RUNS, Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
}

/// What the reader may see now decides: a field hidden, or the report gone, and the figures are too.
#[sqlx::test(migrations = false)]
async fn not_after_a_field_is_hidden(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let report = w.shared("jobs", count_of_jobs()).await;
    let first = w.recent(w.reader, None, &report).await;
    assert_eq!(w.recent(w.reader, None, &report).await.run, first.run);
    let title: Uuid =
        sqlx::query_scalar("SELECT id FROM field WHERE tenant_id = $1 AND collection_id = $2 AND name = 'title'")
            .bind(t.uuid())
            .bind(w.h.collection_id(t, JOBS).await)
            .fetch_one(&mut w.h.tdb.admin().await)
            .await
            .unwrap();
    let grant = json!({"profileId": w.readers, "fieldId": title, "visibility": "HIDDEN"});
    let (status, body) = w.h.post(t, t.admin, "profile-field-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut other = false;
    for _ in 0..200 {
        other = w.recent(w.reader, None, &report).await.run != first.run;
        if other {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(other, "figures from before the field was hidden");
    // And never to one who can no longer open the report.
    w.unshare(&report).await;
    let body = asking(&report, json!({"maxAgeSeconds": 300}));
    let (status, body) = w.call(w.reader, None, Method::POST, RUNS, Some(body)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// A dataset the reader may not see makes the answer a part of one, which is not kept.
#[sqlx::test(migrations = false)]
async fn not_a_partial_result(pool: PgPoolOptions, connect: PgConnectOptions) {
    const COSTS: &str = "sr-costs";
    let w = World::new(pool, connect).await;
    let (h, t) = (&w.h, &w.h.b);
    let fields = json!([{"name": "title", "type": "STRING"}]);
    let path = definitions_path(t, None);
    let (status, body) = h
        .call(Method::POST, &path, t, Some(t.admin), Some(definition(COSTS, fields)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let grant = json!({"profileId": h.profile(t, "Report authors").await,
        "collectionId": h.collection_id(t, COSTS).await, "canRead": true});
    let (status, body) = h.post(t, t.admin, "profile-object-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut reads = false;
    for _ in 0..200 {
        let (_, body) = h.get(&format!("/{}/api/me/permissions", t.slug), t, w.owner).await;
        reads = body["data"]["attributes"]["objectPermissions"][COSTS]["canRead"] == true;
        if reads {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(reads);
    let mut definition = count_of_jobs();
    definition["datasets"]
        .as_array_mut()
        .unwrap()
        .push(json!({"key": "costs", "title": "Costs",
        "collection": COSTS, "values": [{"key": "count", "fn": "count"}]}));
    let report = w.shared("cost", definition).await;
    let first = w.recent(w.reader, None, &report).await;
    let datasets = &first.body["data"]["attributes"]["datasets"];
    assert_ne!(datasets[1]["status"], "ok", "{datasets}");
    assert_eq!(w.kept().await, 0);
    assert_eq!(w.recent(w.reader, None, &report).await.status, StatusCode::CREATED);
    // The author sees all of it, so theirs is kept.
    w.recent(w.owner, None, &report).await;
    assert_eq!(w.recent(w.owner, None, &report).await.status, StatusCode::OK);
}

/// Staff who act for the person get fresh figures, and leave none behind.
#[sqlx::test(migrations = false)]
async fn not_for_a_stand_in(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (h, t) = (&w.h, &w.h.b);
    let report = w.shared("jobs", count_of_jobs()).await;
    let staff = async || {
        let path = &crate::testing::wire_path(h.registry.prefixes(), &api_path(t, RUNS));
        let now = jiff::Timestamp::now().as_second();
        let assertion = h.running.sign_bound(&json!({
            "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now, "exp": now + 30,
            "tid": t.uuid(), "sub": w.reader, "amr": "impersonation", "act": t.admin,
            "htm": "POST", "htu": path,
        }));
        let body = asking(&report, json!({"maxAgeSeconds": 300}));
        let body = crate::testing::wire_body(h.registry.prefixes(), &body);
        let request = h
            .http
            .post(h.running.url(path))
            .header(kn_service::assertion::HEADER, assertion);
        let request = request.header("content-type", "application/vnd.api+json");
        read(request.body(body.to_string()).send().await.unwrap()).await
    };
    let (status, body) = staff().await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(w.kept().await, 0, "nothing of theirs is kept");
    w.recent(w.reader, None, &report).await;
    assert_eq!(w.recent(w.reader, None, &report).await.status, StatusCode::OK);
    let (status, body) = staff().await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "nor does the person's own answer them: {body}"
    );
}

/// A run that read before an erasure and ends after it keeps nothing.
#[sqlx::test(migrations = false)]
async fn not_across_an_erasure(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let report = w.shared("jobs", count_of_jobs()).await;
    let first = w.recent(w.reader, None, &report).await;
    let scope = w.h.scope(&w.h.b).await;
    let mut tx =
        w.h.db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    crate::reports::runs::forget_results(&mut tx).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(w.kept().await, 0);
    let second = w.recent(w.reader, None, &report).await;
    assert_ne!(second.run, first.run);
    // The run is slow to end: the erasure comes between what it read and what it keeps.
    w.h.tdb
        .try_as_superuser(
            "CREATE FUNCTION kn_test_erased() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
             UPDATE report_result_epoch SET epoch = epoch + 1 WHERE tenant_id = NEW.tenant_id; RETURN NEW; END $$; \
             CREATE TRIGGER kn_test_erased AFTER INSERT ON report_run FOR EACH ROW EXECUTE FUNCTION kn_test_erased();",
        )
        .await
        .unwrap();
    w.h.execute(
        "DELETE FROM report_run_result WHERE tenant_id = $1 AND $2 = $2",
        w.h.b.uuid(),
        w.reader,
    )
    .await;
    w.recent(w.reader, None, &report).await;
    assert_eq!(w.kept().await, 0);
}

/// R26: an administrator sees what a report costs, and never who ran it, nor how many when that says who.
#[sqlx::test(migrations = false)]
async fn usage_has_no_reader(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let admin = w.h.b.admin;
    let report = w.shared("jobs", count_of_jobs()).await;
    let usage = async |query: &str| {
        let (status, body) = w
            .call(admin, None, Method::GET, &format!("admin/report-usage{query}"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    };
    assert_eq!(usage("").await["data"], json!([]));
    w.live(w.reader, None, &report, json!({})).await;
    w.live(w.reader, None, &report, json!({})).await;
    w.live(w.owner, None, &report, json!({})).await;
    let body = usage("").await;
    let row = &body["data"][0];
    assert_eq!(
        (&row["id"], &row["attributes"]["runs"]),
        (&json!(report), &json!(3)),
        "{body}"
    );
    assert_eq!(
        row["attributes"]["people"],
        Value::Null,
        "two are too few to count: {body}"
    );
    assert!(row["attributes"]["medianMs"].is_u64(), "{body}");
    w.live(w.owner, None, &w.saved("other", count_of_jobs()).await, json!({}))
        .await;
    w.h.execute(
        "INSERT INTO report_run (id, tenant_id, report_id, user_id, mode, status, parameters, datasets, definition_hash) \
         SELECT gen_random_uuid(), r.tenant_id, r.report_id, $2, 'live', 'failed', '{}', '[]', r.definition_hash \
         FROM report_run r WHERE r.tenant_id = $1 AND r.user_id <> $2 LIMIT 1",
        w.h.b.uuid(),
        w.editor,
    )
    .await;
    let body = usage("?filter[days]=30").await;
    assert_eq!(body["meta"]["page"]["total"], 2, "{body}");
    let rows = body["data"].as_array().unwrap();
    let all = rows.iter().find(|row| row["id"] == json!(report)).unwrap();
    assert_eq!(
        (&all["attributes"]["people"], &all["attributes"]["failures"]),
        (&json!(3), &json!(1)),
        "{body}"
    );
    let text = body.to_string();
    for user in [w.reader, w.editor] {
        assert!(!text.contains(&user.to_string()), "{text}");
    }
    assert!(!text.contains("sr-reader@"), "{text}");
    for user in [w.owner, w.reader, w.portal] {
        let (status, body) = w.call(user, None, Method::GET, "admin/report-usage", None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    }
    for query in ["?filter[days]=14", "?filter[user][eq]=x"] {
        let path = format!("admin/report-usage{query}");
        let (status, body) = w.call(admin, None, Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
    }
}

/// R7: what others keep for themselves takes no place among the reports a reader is offered.
#[sqlx::test(migrations = false)]
async fn others_reports_take_no_place(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let mut about = count_of_jobs();
    about["parameters"] = json!([{"key": "job", "type": "reference", "collection": JOBS, "label": "Job"}]);
    let mine = w.shared("zz-jobs", about).await;
    w.h.execute(
        "INSERT INTO report (id, tenant_id, name, display_name, definition, owner_id) \
         SELECT gen_random_uuid(), r.tenant_id, 'a' || i, 'A' || i, r.definition, r.owner_id FROM report r, generate_series(1, 1001) i \
         WHERE r.tenant_id = $1 AND r.owner_id = $2",
        w.h.b.uuid(),
        w.owner,
    )
    .await;
    let path = format!("{REPORTS}?filter[forCollection]={JOBS}");
    let (status, body) = w.call(w.reader, None, Method::GET, &path, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let found: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["id"].as_str())
        .collect();
    assert_eq!(found, [mine.as_str()], "{body}");
}
