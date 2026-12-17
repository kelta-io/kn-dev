//! The record scope of flow runs (kn-dev spec p3/12 C6) and the manual trigger's collection (C7,
//! C8), over the running core. A record's reader without `MANAGE_WORKFLOWS` reads that record's
//! runs through exactly one `eq` value of `filter[collection]` and of `filter[record]`, projected
//! to a run's facts; every other run path stays the admin's.
//!
//! The spec's internal test map names these `core_authz::read_scope::run_record_scope_*` and
//! `core_flows::launch::*`: they need the running core (the record's read gate, the pinned flow
//! versions, the projection), so they live here under the same names.

use super::*;

const READER: &str = "Invoice Reader";
const READER_EMAIL: &str = "reader@tenant-b.example.com";
const STRANGER: &str = "Stranger";
const STRANGER_EMAIL: &str = "stranger@tenant-b.example.com";
const INVOICES: &str = "invoices";

/// The attributes the scope serves (C6).
const SERVED: [&str; 7] = [
    "status",
    "flowName",
    "flowDisplayName",
    "trigger",
    "queuedAt",
    "startedAt",
    "finishedAt",
];

fn done() -> Value {
    json!({"startAt": "Done", "states": {"Done": {"type": "succeed"}}})
}

/// A profile of `b` with `API_ACCESS` and `crud` on `invoices` (none without), and its user.
async fn profile_user(h: &Harness, name: &str, email: &str, crud: Option<Value>) -> Uuid {
    let admin = h.b.admin;
    let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": name})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    let grant = json!({"profileId": profile, "permissionName": "API_ACCESS"});
    let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    if let Some(mut object) = crud {
        object["profileId"] = json!(profile);
        object["collectionId"] = json!(h.collection_id(&h.b, INVOICES).await);
        let (status, body) = h.post(&h.b, admin, "profile-object-permissions", object).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let mut sql = h.tdb.admin().await;
        let amount: Uuid = sqlx::query_scalar(
            "SELECT f.id FROM field f JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
             WHERE f.tenant_id = $1 AND c.name = 'invoices' AND f.name = 'amount'",
        )
        .bind(h.b.uuid())
        .fetch_one(&mut sql)
        .await
        .unwrap();
        let hidden = json!({"profileId": profile, "fieldId": amount, "visibility": "HIDDEN"});
        let (status, body) = h.post(&h.b, admin, "profile-field-permissions", hidden).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    h.user(&h.b, email, name).await
}

/// Waits until `user`'s permissions show `invoices` read with `amount` hidden, or not read.
async fn converged(h: &Harness, user: Uuid, reads: bool) {
    let path = format!("/{}/api/me/permissions", h.b.slug);
    for _ in 0..200 {
        let (status, body) = h.get(&path, &h.b, user).await;
        let attributes = &body["data"]["attributes"];
        let read = attributes["objectPermissions"][INVOICES]["canRead"] == true;
        let hidden = attributes["fieldPermissions"][INVOICES]["amount"] == "HIDDEN";
        if status == StatusCode::OK && read == reads && (!reads || hidden) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the permissions of {user} never converged");
}

/// `b` with `invoices` (`title`, `amount`), one invoice, a reader of it with `amount` hidden and
/// a stranger who reads no invoice; and, when `runs`, its runs: four launched by the admin against
/// the invoice (the manual `stamp`, and the record flows `by-amount`, `by-title` and
/// `by-condition`), a test run of `stamp` and a child run of `stamp`'s run.
struct World {
    h: Harness,
    record: String,
    reader: Uuid,
    stranger: Uuid,
    /// The run of `stamp`, of `by-title`, and of the hidden ones, in that order.
    runs: Vec<String>,
}

impl World {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions, runs: bool) -> Self {
        let h = Harness::new(pool, connect).await;
        let fields = json!([
            {"name": "title", "type": "STRING"},
            {"name": "amount", "type": "INTEGER"},
        ]);
        let (status, body) = h
            .call(
                Method::POST,
                &definitions_path(&h.b, None),
                &h.b,
                Some(h.b.admin),
                Some(definition(INVOICES, fields)),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let reader = profile_user(&h, READER, READER_EMAIL, Some(json!({"canRead": true}))).await;
        let stranger = profile_user(&h, STRANGER, STRANGER_EMAIL, None).await;
        let (status, body) = h
            .post(&h.b, h.b.admin, INVOICES, json!({"title": "claim", "amount": 2}))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let record = resource_id(&body);
        converged(&h, reader, true).await;
        converged(&h, stranger, false).await;
        let mut world = Self {
            h,
            record,
            reader,
            stranger,
            runs: Vec::new(),
        };
        if runs {
            world.launch_runs().await;
        }
        world
    }

    async fn flow(&self, name: &str, display: &str, trigger: Value) -> String {
        let attributes = json!({"name": name, "displayName": display, "trigger": trigger, "active": true,
            "definition": done()});
        let (status, body) = self.h.post(&self.h.b, self.h.b.admin, "flows", attributes).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    /// A launch of `flow` as `user`, naming `record` as `{type, id}` when given.
    async fn launch(&self, user: Uuid, flow: &str, record: Option<(&str, &str)>, test: bool) -> (StatusCode, Value) {
        let mut body = json!({"data": {"type": "flow-runs", "attributes": {"input": {}, "test": test},
            "relationships": {"flow": {"data": {"type": "flows", "id": flow}}}}});
        if let Some((kind, id)) = record {
            body["data"]["relationships"]["record"] = json!({"data": {"type": kind, "id": id}});
        }
        let path = api_path(&self.h.b, "flow-runs");
        self.h
            .call(Method::POST, &path, &self.h.b, Some(user), Some(body))
            .await
    }

    async fn launched(&self, flow: &str, test: bool) -> String {
        let (status, body) = self
            .launch(self.h.b.admin, flow, Some((INVOICES, &self.record)), test)
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    async fn launch_runs(&mut self) {
        let manual = json!({"type": "manual", "config": {"collection": INVOICES}});
        let on = |config: Value| {
            let mut config = config;
            config["collection"] = json!(INVOICES);
            config["changeTypes"] = json!(["UPDATED"]);
            json!({"type": "record", "config": config})
        };
        let stamp = self.flow("stamp", "Stamp the invoice", manual).await;
        let by_title = self
            .flow("by-title", "By title", on(json!({"fields": ["title"]})))
            .await;
        let by_amount = self
            .flow("by-amount", "By amount", on(json!({"fields": ["amount"]})))
            .await;
        let by_condition = self
            .flow("by-condition", "By condition", on(json!({"condition": "amount > 10"})))
            .await;
        let stamped = self.launched(&stamp, false).await;
        self.runs = vec![
            stamped.clone(),
            self.launched(&by_title, false).await,
            self.launched(&by_amount, false).await,
            self.launched(&by_condition, false).await,
        ];
        self.launched(&stamp, true).await;
        // A child run of the stamp run, against the same record (a child's facts are its parent's).
        let child = Uuid::now_v7();
        let tenant = self.h.b.uuid();
        let record = &self.record;
        self.h
            .tdb
            .run_as_platform(&format!(
                "INSERT INTO flow_run (id, tenant_id, flow_id, flow_name, flow_display_name, flow_version, status, \
                 trigger, actor_source, queued_at, parent_run_id, root_run_id, record_collection, record_id, \
                 org_node_id, org_assignment_id, bound_at) \
                 SELECT '{child}', tenant_id, flow_id, flow_name, flow_display_name, flow_version, 'QUEUED', \
                 '{{\"type\": \"subflow\"}}', 'CALLER', now(), id, id, record_collection, '{record}', \
                 org_node_id, org_assignment_id, bound_at \
                 FROM flow_run WHERE tenant_id = '{tenant}' AND id = '{stamped}'"
            ))
            .await;
    }

    async fn get(&self, user: Uuid, rest: &str) -> (StatusCode, Value) {
        self.h.get(&api_path(&self.h.b, rest), &self.h.b, user).await
    }

    /// The record's runs as `user` reads them, oldest first, by `filter[…]` or `filter[…][eq]`.
    async fn runs_of(&self, user: Uuid, extra: &str) -> (StatusCode, Value) {
        let sort = if extra.contains("sort=") { "" } else { "&sort=queuedAt" };
        let rest = format!(
            "flow-runs?filter[collection]={INVOICES}&filter[record][eq]={}{sort}{extra}",
            self.record
        );
        self.get(user, &rest).await
    }
}

fn ids(body: &Value) -> Vec<String> {
    body["data"]
        .as_array()
        .unwrap_or_else(|| panic!("no data: {body}"))
        .iter()
        .map(|run| run["id"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn parameter(body: &Value) -> &str {
    body["errors"][0]["source"]["parameter"].as_str().unwrap_or_default()
}

/// C6, C7: a reader's page holds the record's root, non-test runs whose triggers read no hidden
/// field, each with only the run's facts: the served attributes, `trigger` as its type, `actor` and
/// `record` with `data` only, `links.self`, no `meta`; `flowDisplayName` is the pinned version's.
#[sqlx::test(migrations = false)]
async fn run_record_scope_projects_runs(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, true).await;
    let (status, body) = w.runs_of(w.reader, "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(ids(&body), w.runs[..2].to_vec(), "{body}");
    for run in body["data"].as_array().unwrap() {
        let attributes = run["attributes"].as_object().unwrap();
        let mut names: Vec<&str> = attributes.keys().map(String::as_str).collect();
        names.sort_unstable();
        let mut served = SERVED.to_vec();
        served.sort_unstable();
        assert_eq!(names, served, "{run}");
        assert_eq!(run["attributes"]["trigger"], json!({"type": "launch"}), "{run}");
        let relationships = run["relationships"].as_object().unwrap();
        let mut names: Vec<&str> = relationships.keys().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(names, ["actor", "record"], "{run}");
        for relationship in relationships.values() {
            assert_eq!(
                relationship.as_object().unwrap().keys().collect::<Vec<_>>(),
                ["data"],
                "{run}"
            );
        }
        assert_eq!(
            run["relationships"]["record"]["data"],
            json!({"type": INVOICES, "id": w.record}),
            "{run}"
        );
        assert_eq!(
            run["relationships"]["actor"]["data"]["id"],
            json!(w.h.b.admin.to_string()),
            "{run}"
        );
        assert!(run["links"]["self"].as_str().is_some(), "{run}");
        assert!(run.get("meta").is_none(), "{run}");
    }
    assert_eq!(body["data"][0]["attributes"]["flowName"], "stamp", "{body}");
    assert_eq!(
        body["data"][0]["attributes"]["flowDisplayName"], "Stamp the invoice",
        "C7: {body}"
    );
    assert_eq!(body["data"][1]["attributes"]["flowDisplayName"], "By title", "{body}");
    assert_eq!(body["meta"]["page"]["total"], 2, "{body}");
    // The page links carry the two filters and never the admin's test default.
    let next = body["links"]["first"].as_str().unwrap_or_default();
    assert!(
        next.contains("filter%5Bcollection%5D") || next.contains("filter[collection]"),
        "{body}"
    );
    assert!(!next.contains("test"), "{body}");

    // The admin's list is unchanged: every root and child run but the test one, every field.
    let (status, admin) = w.runs_of(w.h.b.admin, "").await;
    assert_eq!(status, StatusCode::OK, "{admin}");
    assert_eq!(admin["data"].as_array().unwrap().len(), 5, "{admin}");
    assert!(admin["data"][0]["attributes"].get("input").is_some(), "{admin}");
    assert!(admin["data"][0]["relationships"].get("flow").is_some(), "{admin}");
    let (status, admin) = w.runs_of(w.h.b.admin, "&filter[test]=true").await;
    assert_eq!(status, StatusCode::OK, "{admin}");
    assert_eq!(admin["data"].as_array().unwrap().len(), 1, "{admin}");
}

/// C6: exactly one `eq` value of each filter; any other operator, a repeat or a list is `400
/// INVALID_QUERY` at that parameter, before any read; `filter[…]` and `filter[…][eq]` both name it.
#[sqlx::test(migrations = false)]
async fn run_record_scope_takes_one_eq_each(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, false).await;
    let record = &w.record;
    let other = Uuid::now_v7();
    let base = format!("flow-runs?filter[collection]={INVOICES}");
    for (rest, at) in [
        (format!("{base}&filter[record][neq]={record}"), "filter[record][neq]"),
        (
            format!("{base}&filter[record][in]={record},{other}"),
            "filter[record][in]",
        ),
        (format!("{base}&filter[record][isnull]=false"), "filter[record][isnull]"),
        (format!("{base}&filter[record]={record},{other}"), "filter[record]"),
        (
            format!("{base}&filter[record]={record}&filter[record]={other}"),
            "filter[record]",
        ),
        (
            format!("flow-runs?filter[collection][neq]={INVOICES}&filter[record]={record}"),
            "filter[collection][neq]",
        ),
        (
            format!("flow-runs?filter[collection][ieq]={INVOICES}&filter[record]={record}"),
            "filter[collection][ieq]",
        ),
    ] {
        for user in [w.reader, w.stranger] {
            let (status, body) = w.get(user, &rest).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{rest}: {body}");
            assert_eq!(code(&body), "INVALID_QUERY", "{rest}: {body}");
            assert_eq!(parameter(&body), at, "{rest}: {body}");
        }
    }
    for rest in [
        format!("{base}&filter[record]={record}"),
        format!("flow-runs?filter[collection][eq]={INVOICES}&filter[record][eq]={record}"),
    ] {
        let (status, body) = w.get(w.reader, &rest).await;
        assert_eq!(status, StatusCode::OK, "{rest}: {body}");
    }
}

/// C6: a run whose pinned version's record trigger names a field the reader does not read, in its
/// `fields` or its condition, is left out; once the field is visible again, it is listed.
#[sqlx::test(migrations = false)]
async fn run_record_scope_leaves_out_runs_whose_trigger_reads_hidden_fields(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let w = World::new(pool, connect, true).await;
    let (status, admin) = w.runs_of(w.h.b.admin, "&filter[parentRun][isnull]=true").await;
    assert_eq!(status, StatusCode::OK, "{admin}");
    assert_eq!(ids(&admin), w.runs, "{admin}");
    let (status, body) = w.runs_of(w.reader, "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(ids(&body), w.runs[..2].to_vec(), "{body}");
    let (status, body) = w.runs_of(w.reader, "&filter[flowName]=by-amount").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(ids(&body).is_empty(), "no filter finds a left-out run: {body}");

    // Without the hidden grant the reader reads amount, and so every run.
    let mut sql = w.h.tdb.admin().await;
    sqlx::query(
        "DELETE FROM profile_field_permission WHERE tenant_id = $1 AND profile_id = \
         (SELECT id FROM profile WHERE tenant_id = $1 AND name = $2)",
    )
    .bind(w.h.b.uuid())
    .bind(READER)
    .execute(&mut sql)
    .await
    .unwrap();
    drop(sql);
    let (status, body) =
        w.h.post(
            &w.h.b,
            w.h.b.admin,
            "profile-field-permissions",
            json!({"profileId": w.h.profile(&w.h.b, READER).await, "fieldId": field_id(&w, "amount").await,
                "visibility": "VISIBLE"}),
        )
        .await;
    assert!(status.is_success(), "{body}");
    for _ in 0..200 {
        let (status, body) = w.runs_of(w.reader, "").await;
        if status == StatusCode::OK && ids(&body) == w.runs {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("a reader of every field never saw every run");
}

async fn field_id(w: &World, name: &str) -> Uuid {
    let mut sql = w.h.tdb.admin().await;
    sqlx::query_scalar(
        "SELECT f.id FROM field f JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
         WHERE f.tenant_id = $1 AND c.name = $2 AND f.name = $3",
    )
    .bind(w.h.b.uuid())
    .bind(INVOICES)
    .bind(name)
    .fetch_one(&mut sql)
    .await
    .unwrap()
}

/// C6, spec p2/24 §7 step 3: a hidden name is dropped from `fields` (`200`); in a filter, a sort
/// or an include it is `403 FORBIDDEN` at its parameter; so is `trigger`, served reduced, and
/// `filter[test]`.
#[sqlx::test(migrations = false)]
async fn run_record_scope_follows_p2_24_answers(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, true).await;
    let (status, body) = w.runs_of(w.reader, "&fields[flow-runs]=status,input,flow").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let run = &body["data"][0];
    assert_eq!(
        run["attributes"].as_object().unwrap().keys().collect::<Vec<_>>(),
        ["status"],
        "{body}"
    );
    assert!(
        run.get("relationships").is_none_or(|r| r.get("flow").is_none()),
        "{body}"
    );
    let (status, body) = w.runs_of(w.reader, "&fields[flow-runs]=trigger").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"][0]["attributes"]["trigger"],
        json!({"type": "launch"}),
        "{body}"
    );
    let (status, body) = w.runs_of(w.reader, "&filter[status]=SUCCEEDED").await;
    assert_eq!(status, StatusCode::OK, "a served field filters: {body}");
    for (extra, at) in [
        ("&filter[test]=true", "filter[test]"),
        ("&filter[test][eq]=false", "filter[test][eq]"),
        ("&filter[input][isnull]=false", "filter[input][isnull]"),
        ("&filter[trigger][isnull]=false", "filter[trigger][isnull]"),
        ("&filter[parentRun][isnull]=true", "filter[parentRun][isnull]"),
        ("&sort=-error", "sort"),
        ("&sort=trigger", "sort"),
        ("&include=flow", "include"),
    ] {
        let (status, body) = w.runs_of(w.reader, extra).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{extra}: {body}");
        assert_eq!(code(&body), "FORBIDDEN", "{extra}: {body}");
        assert_eq!(parameter(&body), at, "{extra}: {body}");
    }
    // An include follows its target's own read scope, as on any read: the reader reads no user,
    // so `actor` includes none, where the admin's includes the admin; `record`, a polymorphic
    // reference, answers as it does the admin.
    let (status, body) = w.runs_of(w.reader, "&include=actor").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["included"], json!([]), "{body}");
    let (status, body) = w.runs_of(w.h.b.admin, "&include=actor").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["included"][0]["id"], json!(w.h.b.admin.to_string()), "{body}");
    let (status, body) = w.runs_of(w.reader, "&include=record").await;
    let (admin_status, admin) = w.runs_of(w.h.b.admin, "&include=record").await;
    assert_eq!((status, code(&body)), (admin_status, code(&admin)), "{body} {admin}");
}

/// C6: an unknown collection, an id that is none, an unknown record and one the caller cannot
/// read each answer an empty page, never which.
#[sqlx::test(migrations = false)]
async fn run_record_scope_unknown_or_unreadable_is_empty(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, true).await;
    let record = &w.record;
    let unknown = Uuid::now_v7();
    for (user, rest) in [
        (
            w.stranger,
            format!("flow-runs?filter[collection]={INVOICES}&filter[record]={record}"),
        ),
        (
            w.reader,
            format!("flow-runs?filter[collection]=no-such&filter[record]={record}"),
        ),
        (
            w.reader,
            format!("flow-runs?filter[collection]={INVOICES}&filter[record]=not-an-id"),
        ),
        (
            w.reader,
            format!("flow-runs?filter[collection]={INVOICES}&filter[record]={unknown}"),
        ),
        (
            w.reader,
            format!("flow-runs?filter[collection]=users&filter[record]={record}"),
        ),
    ] {
        let (status, body) = w.get(user, &rest).await;
        assert_eq!(status, StatusCode::OK, "{rest}: {body}");
        assert!(ids(&body).is_empty(), "{rest}: {body}");
        assert_eq!(body["meta"]["page"]["total"], 0, "{rest}: {body}");
    }
}

/// C6: a guest is refused every run path with the uniform `401` (spec p2/25), even with a read
/// grant on the record's collection.
#[sqlx::test(migrations = false)]
async fn run_record_scope_refuses_guests(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, false).await;
    let guest = w.h.profile(&w.h.b, "Guest").await;
    let collection = w.h.collection_id(&w.h.b, INVOICES).await;
    let grant = json!({"profileId": guest, "collectionId": collection, "canRead": true});
    let (status, body) = w.h.post(&w.h.b, w.h.b.admin, "profile-object-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let w = &w;
    let anonymous = |rest: String| {
        let path = api_path(&w.h.b, &rest);
        async move { w.h.call(Method::GET, &path, &w.h.b, None, None).await }
    };
    let mut open = false;
    for _ in 0..200 {
        if anonymous(INVOICES.to_owned()).await.0 == StatusCode::OK {
            open = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(open, "the guest grant never reached the bundle");
    let filters = format!("filter[collection]={INVOICES}&filter[record]={}", w.record);
    for rest in [
        format!("flow-runs?{filters}"),
        format!("flow-runs/_aggregate?{filters}&groupBy=status"),
        format!("flow-runs/{}", Uuid::now_v7()),
    ] {
        let (status, body) = anonymous(rest.clone()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{rest}: {body}");
    }
}

/// C6: `_aggregate` takes the record scope, with the same filters and answers; its `links.self`
/// names them.
#[sqlx::test(migrations = false)]
async fn run_aggregate_takes_the_record_scope(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, true).await;
    let filters = format!("filter[collection]={INVOICES}&filter[record]={}", w.record);
    let (status, body) = w
        .get(w.reader, &format!("flow-runs/_aggregate?{filters}&groupBy=flowName"))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["total"], 2, "{body}");
    let self_link = body["links"]["self"].as_str().unwrap_or_default();
    assert!(
        self_link.contains("collection") && self_link.contains(&w.record),
        "{body}"
    );
    let (status, admin) = w
        .get(w.h.b.admin, &format!("flow-runs/_aggregate?{filters}&groupBy=flowName"))
        .await;
    assert_eq!(status, StatusCode::OK, "{admin}");
    assert_eq!(
        admin["data"]["attributes"]["total"], 6,
        "the admin's has no test default: {admin}"
    );
    for (rest, expected, at) in [
        (
            format!("flow-runs/_aggregate?{filters}&groupBy=flow"),
            StatusCode::FORBIDDEN,
            "groupBy",
        ),
        (
            format!("flow-runs/_aggregate?{filters}&groupBy=trigger"),
            StatusCode::FORBIDDEN,
            "groupBy",
        ),
        (
            format!("flow-runs/_aggregate?{filters}&filter[test]=false"),
            StatusCode::FORBIDDEN,
            "filter[test]",
        ),
        (
            format!(
                "flow-runs/_aggregate?filter[collection]={INVOICES}&filter[record][neq]={}",
                w.record
            ),
            StatusCode::BAD_REQUEST,
            "filter[record][neq]",
        ),
    ] {
        let (status, body) = w.get(w.reader, &rest).await;
        assert_eq!(status, expected, "{rest}: {body}");
        assert_eq!(parameter(&body), at, "{rest}: {body}");
    }
    let (status, body) = w.get(w.reader, "flow-runs/_aggregate?groupBy=status").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// C6, spec p3/03 C15: a list without both filters stays `MANAGE_WORKFLOWS`-only; a member naming
/// one filter is refused as the list is, never told the other is missing. Another actor's run by
/// id, and so its steps, is `404` (amended by kn-dev spec p8/19 R19).
#[sqlx::test(migrations = false)]
async fn runs_without_both_filters_stay_admin_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, true).await;
    let run = &w.runs[0];
    for rest in [
        "flow-runs".to_owned(),
        format!("flow-runs?filter[collection]={INVOICES}"),
        format!("flow-runs?filter[record]={}", w.record),
        format!("flow-runs?filter[status]=SUCCEEDED&filter[record][neq]={}", w.record),
    ] {
        let (status, body) = w.get(w.reader, &rest).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{rest}: {body}");
        assert_eq!(code(&body), "FORBIDDEN", "{rest}: {body}");
    }
    // The steps answer the run's read first (spec p3/03 C15), so both are an unknown id's `404`.
    for rest in [format!("flow-runs/{run}"), format!("flow-runs/{run}/steps")] {
        let (status, body) = w.get(w.reader, &rest).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{rest}: {body}");
        assert_eq!(code(&body), "NOT_FOUND", "{rest}: {body}");
    }
    // The admin's list still names both or neither (spec p3/07 C8).
    let (status, body) = w
        .get(w.h.b.admin, &format!("flow-runs?filter[collection]={INVOICES}"))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "required", "{body}");
    assert_eq!(parameter(&body), "filter[record]", "{body}");
}

/// C8: a manual flow that declares its collection is launched against a record of it; the run
/// gets the record and `$.record`, its trigger stays a launch, and C7's display name is pinned.
#[sqlx::test(migrations = false)]
async fn manual_collection_admits_a_record(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, false).await;
    let stamp = w
        .flow(
            "stamp",
            "Stamp the invoice",
            json!({"type": "manual", "config": {"collection": INVOICES}}),
        )
        .await;
    let (status, body) = w.launch(w.h.b.admin, &stamp, Some((INVOICES, &w.record)), false).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["data"]["relationships"]["record"]["data"],
        json!({"type": INVOICES, "id": w.record}),
        "{body}"
    );
    assert_eq!(
        body["data"]["attributes"]["trigger"],
        json!({"type": "launch"}),
        "{body}"
    );
    assert_eq!(
        body["data"]["attributes"]["flowDisplayName"], "Stamp the invoice",
        "{body}"
    );
    let run = crate::testing::parse_any(&resource_id(&body)).unwrap();
    let mut sql = w.h.tdb.admin().await;
    let kept: Value = sqlx::query_scalar("SELECT record_state FROM flow_run WHERE id = $1")
        .bind(run)
        .fetch_one(&mut sql)
        .await
        .unwrap();
    let prefix = crate::testing::test_prefix(INVOICES);
    let prefixes = core_model::Prefixes::of([(INVOICES, prefix.as_str())]);
    assert_eq!(
        kept["record"]["id"],
        json!(prefixes.wire(INVOICES, &w.record)),
        "{kept}"
    );
    assert_eq!(kept["record"]["attributes"]["title"], "claim", "{kept}");
    // A launch without a record stays allowed.
    let (status, body) = w.launch(w.h.b.admin, &stamp, None, false).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body["data"]["relationships"]["record"]["data"].is_null(), "{body}");
    // C7: a later rename is a new version, which later runs pin; earlier runs keep theirs.
    let path = api_path(&w.h.b, &format!("flows/{stamp}"));
    let rename = json!({"data": {"type": "flows", "id": stamp, "attributes": {"displayName": "Stamp it"}}});
    let (status, body) =
        w.h.call(Method::PATCH, &path, &w.h.b, Some(w.h.b.admin), Some(rename))
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = w.launch(w.h.b.admin, &stamp, None, false).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["flowDisplayName"], "Stamp it", "{body}");
    let (_, first) = w.get(w.h.b.admin, &format!("flow-runs/{run}")).await;
    assert_eq!(
        first["data"]["attributes"]["flowDisplayName"], "Stamp the invoice",
        "{first}"
    );
}

/// C8, spec p3/07 C9: an unknown record and one the caller cannot read are one `404`.
#[sqlx::test(migrations = false)]
async fn unknown_or_unreadable_record_is_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, false).await;
    let stamp = w
        .flow(
            "stamp",
            "Stamp",
            json!({"type": "manual", "config": {"collection": INVOICES}}),
        )
        .await;
    let prefix = crate::testing::test_prefix(INVOICES);
    let prefixes = core_model::Prefixes::of([(INVOICES, prefix.as_str())]);
    let unknown = prefixes.wire(INVOICES, &Uuid::now_v7().to_string());
    let (status, body) = w.launch(w.h.b.admin, &stamp, Some((INVOICES, &unknown)), false).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    // A launcher who runs flows but cannot read the record answers the same.
    let (status, body) =
        w.h.post(&w.h.b, w.h.b.admin, "profiles", json!({"name": "Launcher"}))
            .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    for permission in ["API_ACCESS", "MANAGE_WORKFLOWS"] {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = w.h.post(&w.h.b, w.h.b.admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    // As spec p3/03's runners: a launch's actor is a user the launcher reads.
    let users = w.h.collection_id(&w.h.b, "users").await;
    let object = json!({"profileId": profile, "collectionId": users, "canRead": true});
    let (status, body) =
        w.h.post(&w.h.b, w.h.b.admin, "profile-object-permissions", object)
            .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let launcher = w.h.user(&w.h.b, "launcher@tenant-b.example.com", "Launcher").await;
    let mut last = Value::Null;
    for _ in 0..200 {
        let (status, body) = w.launch(launcher, &stamp, Some((INVOICES, &w.record)), false).await;
        if status == StatusCode::NOT_FOUND {
            assert_eq!(code(&body), "NOT_FOUND", "{body}");
            return;
        }
        last = body;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("a launcher who cannot read the record was not answered 404: {last}");
}

/// C8: a record of another collection, an unknown collection's included, is `400 reference` at
/// `/data/relationships/record`.
#[sqlx::test(migrations = false)]
async fn other_collection_is_reference(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, false).await;
    let stamp = w
        .flow(
            "stamp",
            "Stamp",
            json!({"type": "manual", "config": {"collection": INVOICES}}),
        )
        .await;
    let admin = w.h.b.admin.to_string();
    for (kind, id) in [("users", admin.as_str()), ("no-such", w.record.as_str())] {
        let (status, body) = w.launch(w.h.b.admin, &stamp, Some((kind, id)), false).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{kind}: {body}");
        assert_eq!(code(&body), "reference", "{kind}: {body}");
        assert_eq!(
            body["errors"][0]["source"]["pointer"], "/data/relationships/record",
            "{kind}: {body}"
        );
    }
}

/// C8: naming a record for a manual flow with no collection is `400 recordNotAllowed`.
#[sqlx::test(migrations = false)]
async fn no_collection_is_record_not_allowed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, false).await;
    let bare = w.flow("bare", "Bare", json!({"type": "manual", "config": {}})).await;
    let (status, body) = w.launch(w.h.b.admin, &bare, Some((INVOICES, &w.record)), false).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "recordNotAllowed", "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"], "/data/relationships/record",
        "{body}"
    );
}

/// C8, spec p3/07 C8: a retry keeps the run's record, its record state and its display name.
#[sqlx::test(migrations = false)]
async fn retry_keeps_the_record(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, false).await;
    let attributes = json!({"name": "breaks", "displayName": "Breaks", "active": true,
        "trigger": {"type": "manual", "config": {"collection": INVOICES}},
        "definition": {"startAt": "Boom", "states": {"Boom": {"type": "fail", "error": "Test.Boom"}}}});
    let (status, body) = w.h.post(&w.h.b, w.h.b.admin, "flows", attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let flow = resource_id(&body);
    let (status, body) = w.launch(w.h.b.admin, &flow, Some((INVOICES, &w.record)), false).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let run = resource_id(&body);
    let mut failed = false;
    for _ in 0..150 {
        let (_, body) = w.get(w.h.b.admin, &format!("flow-runs/{run}")).await;
        if body["data"]["attributes"]["status"] == "FAILED" {
            failed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(failed, "the run {run} did not fail");
    let retry = json!({"data": {"type": "flow-runs", "attributes": {"mode": "full"},
        "relationships": {"retryOf": {"data": {"type": "flow-runs", "id": run}}}}});
    let path = api_path(&w.h.b, "flow-runs");
    let (status, body) =
        w.h.call(Method::POST, &path, &w.h.b, Some(w.h.b.admin), Some(retry))
            .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["data"]["relationships"]["record"]["data"],
        json!({"type": INVOICES, "id": w.record}),
        "{body}"
    );
    assert_eq!(body["data"]["attributes"]["flowDisplayName"], "Breaks", "{body}");
    let mut sql = w.h.tdb.admin().await;
    let states: Vec<Option<Value>> =
        sqlx::query_scalar("SELECT record_state FROM flow_run WHERE id = ANY($1) ORDER BY queued_at")
            .bind(vec![
                crate::testing::parse_any(&run).unwrap(),
                crate::testing::parse_any(&resource_id(&body)).unwrap(),
            ])
            .fetch_all(&mut sql)
            .await
            .unwrap();
    assert_eq!(states.len(), 2);
    assert!(states[0].is_some(), "{states:?}");
    assert_eq!(states[0], states[1]);
}

/// C8: the manual trigger's collection is a reference: an unknown one is `400 reference`, one
/// flows may not read `400 noFlowAccess`, and deleting a named one is `409 IN_USE`.
#[sqlx::test(migrations = false)]
async fn manual_collection_is_a_graph_edge(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, false).await;
    let manual = |collection: &str| json!({"type": "manual", "config": {"collection": collection}});
    let attributes = json!({"name": "nowhere", "displayName": "Nowhere", "trigger": manual("no-such"),
        "active": true, "definition": done()});
    let (status, body) = w.h.post(&w.h.b, w.h.b.admin, "flows", attributes).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "reference", "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"], "/data/attributes/trigger/config/collection",
        "{body}"
    );
    // `flows` may not be read by flows: refused, as a record trigger's is (spec p3/07 C2).
    let attributes = json!({"name": "closed", "displayName": "Closed", "trigger": manual("flows"),
        "active": true, "definition": done()});
    let (status, body) = w.h.post(&w.h.b, w.h.b.admin, "flows", attributes).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "noFlowAccess", "{body}");
    w.flow("stamp", "Stamp", manual(INVOICES)).await;
    let collection = w.h.collection_id(&w.h.b, INVOICES).await;
    let path = api_path(&w.h.b, &format!("collections/{collection}?confirmDestructive=true"));
    let (status, body) = w.h.call(Method::DELETE, &path, &w.h.b, Some(w.h.b.admin), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "IN_USE", "{body}");
}

// Kn-dev spec p8/19 R18, R19: a launcher's own runs, the scope's third case.

/// The run's facts only, as C6 projects them: the served attributes, `actor` and `record` with
/// `data` only, `links.self`, no `meta`, no `input`.
fn assert_projected(run: &Value) {
    let attributes = run["attributes"].as_object().unwrap();
    let mut names: Vec<&str> = attributes.keys().map(String::as_str).collect();
    names.sort_unstable();
    let mut served = SERVED.to_vec();
    served.sort_unstable();
    assert_eq!(names, served, "{run}");
    let relationships = run["relationships"].as_object().unwrap();
    let mut names: Vec<&str> = relationships.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(names, ["actor", "record"], "{run}");
    for relationship in relationships.values() {
        assert_eq!(
            relationship.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["data"],
            "{run}"
        );
    }
    assert!(run.get("meta").is_none(), "{run}");
    assert!(run["links"]["self"].is_string(), "{run}");
}

/// R18: a launcher's `201` is the projected run: no `input`, no `meta`, `actor` the launcher.
#[sqlx::test(migrations = false)]
async fn a_member_launch_answer_is_projected(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = super::flow_launch::World::new(pool, connect).await;
    let (status, body) = w.launch(w.rep, &w.send).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_projected(&body["data"]);
    assert!(body.get("meta").is_none(), "{body}");
    assert_eq!(
        body["data"]["relationships"]["actor"]["data"]["id"],
        json!(w.rep.to_string())
    );
    assert_eq!(
        body["data"]["attributes"]["trigger"],
        json!({"type": "launch"}),
        "{body}"
    );
}

/// R19: `GET /flow-runs/{id}` of the launcher's own run is the same projection.
#[sqlx::test(migrations = false)]
async fn own_run_by_id_is_projected(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = super::flow_launch::World::new(pool, connect).await;
    let (status, body) = w.launch(w.rep, &w.send).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let run = resource_id(&body);
    let (status, body) = w.get(w.rep, &format!("flow-runs/{run}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_projected(&body["data"]);
    let (status, body) = w.get(w.rep, &format!("flow-runs/{run}?fields[flow-runs]=input")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["data"].get("attributes").is_none_or(|a| a.get("input").is_none()),
        "input stays hidden: {body}"
    );
}

/// R19: another user's run, the admin's included, is `404`, the answer of an unknown id.
#[sqlx::test(migrations = false)]
async fn another_actors_run_is_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = super::flow_launch::World::new(pool, connect).await;
    let (status, body) = w.launch(w.viewer, &w.look).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let viewers = resource_id(&body);
    let (status, body) = w.launch(w.h.b.admin, &w.send).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let admins = resource_id(&body);
    let (status, baseline) = w.get(w.rep, &format!("flow-runs/{}", Uuid::now_v7())).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{baseline}");
    for run in [viewers, admins] {
        let (status, body) = w.get(w.rep, &format!("flow-runs/{run}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["errors"][0]["code"], baseline["errors"][0]["code"], "{body}");
    }
}

/// R19: steps, signals, the run list and a cancel stay `MANAGE_WORKFLOWS`-only, own run or not.
#[sqlx::test(migrations = false)]
async fn steps_and_signals_stay_admin(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = super::flow_launch::World::new(pool, connect).await;
    let (status, body) = w.launch(w.rep, &w.send).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let run = resource_id(&body);
    for rest in [
        format!("flow-runs/{run}/steps"),
        format!("flow-runs/{run}/signals"),
        "flow-runs".to_owned(),
        format!("flow-runs?filter[flow]={}", w.send),
    ] {
        let (status, body) = w.get(w.rep, &rest).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{rest}: {body}");
    }
    let (status, body) =
        w.h.patch(&w.h.b, w.rep, "flow-runs", &run, json!({"status": "CANCELLED"}))
            .await;
    assert!(
        [StatusCode::FORBIDDEN, StatusCode::NOT_FOUND].contains(&status),
        "a launcher does not cancel: {body}"
    );
}
