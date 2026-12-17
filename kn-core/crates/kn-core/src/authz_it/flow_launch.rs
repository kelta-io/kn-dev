//! Member flow launches (kn-dev spec p8/19 R5–R13) over the running core: a member without
//! `MANAGE_WORKFLOWS` launches a `manual` flow whose `launchers` name their profile, about one
//! record, and nothing else a run can do opens to them.

use super::*;

pub(super) const QUOTES: &str = "quotes";
/// A collection no member reads.
pub(super) const LEDGER: &str = "ledger";
pub(super) const REP: &str = "Sales Rep";
pub(super) const VIEWER: &str = "Quote Viewer";
pub(super) const AGENT: &str = "Support Agent";
/// R12's setting.
const CAP: &str = "flows.launch.max-active-per-user";

pub(super) fn done() -> Value {
    json!({"startAt": "Done", "states": {"Done": {"type": "succeed"}}})
}

/// A `manual` trigger on `quotes` opened to `profiles`, with `recordAccess` when given.
pub(super) fn launched_by(profiles: &[&str], access: Option<&str>) -> Value {
    let mut launchers = json!({"profiles": profiles});
    if let Some(access) = access {
        launchers["recordAccess"] = json!(access);
    }
    json!({"type": "manual", "config": {"collection": QUOTES, "launchers": launchers}})
}

/// A profile of `b` with `API_ACCESS` and `crud` on `quotes`, and its user.
async fn member(h: &Harness, name: &str, email: &str, crud: Value) -> Uuid {
    let admin = h.b.admin;
    let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": name})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    let grant = json!({"profileId": profile, "permissionName": "API_ACCESS"});
    let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut object = crud;
    object["profileId"] = json!(profile);
    object["collectionId"] = json!(h.collection_id(&h.b, QUOTES).await);
    let (status, body) = h.post(&h.b, admin, "profile-object-permissions", object).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    h.user(&h.b, email, name).await
}

/// Waits until `user` reads `quotes`.
async fn converged(h: &Harness, user: Uuid) {
    let path = format!("/{}/api/me/permissions", h.b.slug);
    for _ in 0..200 {
        let (status, body) = h.get(&path, &h.b, user).await;
        if status == StatusCode::OK && body["data"]["attributes"]["objectPermissions"][QUOTES]["canRead"] == true {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the permissions of {user} never converged");
}

/// `b` with `quotes` (`title`) and `ledger` (`title`), one record of each by the admin, and three
/// members: a rep who reads, creates and edits quotes, a viewer who reads them and an agent who
/// reads them. `send-quote` opens to the rep and the viewer (`recordAccess: edit`), `look-quote`
/// to both with `recordAccess: read`.
pub(super) struct World {
    pub(super) h: Harness,
    pub(super) rep: Uuid,
    pub(super) viewer: Uuid,
    pub(super) agent: Uuid,
    /// The admin's quote, which the rep and the viewer read but only the rep edits.
    pub(super) quote: String,
    pub(super) ledger: String,
    pub(super) send: String,
    pub(super) look: String,
}

impl World {
    pub(super) async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::on(Harness::new(pool, connect).await).await
    }

    pub(super) async fn on(h: Harness) -> Self {
        for name in [QUOTES, LEDGER] {
            let fields = json!([{"name": "title", "type": "STRING"}]);
            let (status, body) = h
                .call(
                    Method::POST,
                    &definitions_path(&h.b, None),
                    &h.b,
                    Some(h.b.admin),
                    Some(definition(name, fields)),
                )
                .await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
        let rep = member(
            &h,
            REP,
            "rep@tenant-b.example.com",
            json!({"canRead": true, "canCreate": true, "canEdit": true}),
        )
        .await;
        let viewer = member(&h, VIEWER, "viewer@tenant-b.example.com", json!({"canRead": true})).await;
        let agent = member(&h, AGENT, "agent@tenant-b.example.com", json!({"canRead": true})).await;
        let (status, body) = h.post(&h.b, h.b.admin, QUOTES, json!({"title": "q-1"})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let quote = resource_id(&body);
        let (status, body) = h.post(&h.b, h.b.admin, LEDGER, json!({"title": "l-1"})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let ledger = resource_id(&body);
        for user in [rep, viewer, agent] {
            converged(&h, user).await;
        }
        let mut world = Self {
            h,
            rep,
            viewer,
            agent,
            quote,
            ledger,
            send: String::new(),
            look: String::new(),
        };
        world.send = world
            .flow("send-quote", launched_by(&[REP, VIEWER], None), done())
            .await;
        world.look = world
            .flow("look-quote", launched_by(&[VIEWER, REP], Some("read")), done())
            .await;
        world
    }

    /// An active flow `name` with `trigger` and `definition`, saved by the admin: its id.
    pub(super) async fn flow(&self, name: &str, trigger: Value, definition: Value) -> String {
        self.flow_with(name, trigger, definition, json!({})).await
    }

    pub(super) async fn flow_with(&self, name: &str, trigger: Value, definition: Value, extra: Value) -> String {
        let mut attributes = json!({"name": name, "displayName": name, "trigger": trigger, "active": true,
            "definition": definition});
        for (key, value) in extra.as_object().unwrap() {
            attributes[key] = value.clone();
        }
        let (status, body) = self.h.post(&self.h.b, self.h.b.admin, "flows", attributes).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    /// The launch body of `flow` with `attributes`, naming `record` as `{type, id}` when given.
    pub(super) fn body(flow: &str, record: Option<(&str, &str)>, attributes: Value) -> Value {
        let mut body = json!({"data": {"type": "flow-runs", "attributes": attributes,
            "relationships": {"flow": {"data": {"type": "flows", "id": flow}}}}});
        if let Some((kind, id)) = record {
            body["data"]["relationships"]["record"] = json!({"data": {"type": kind, "id": id}});
        }
        body
    }

    /// `user`'s launch of `flow` about the admin's quote, with `input: {}`.
    pub(super) async fn launch(&self, user: Uuid, flow: &str) -> (StatusCode, Value) {
        self.launch_with(
            Some(user),
            Self::body(flow, Some((QUOTES, &self.quote)), json!({"input": {}})),
        )
        .await
    }

    pub(super) async fn launch_with(&self, user: Option<Uuid>, body: Value) -> (StatusCode, Value) {
        let path = api_path(&self.h.b, "flow-runs");
        self.h.call(Method::POST, &path, &self.h.b, user, Some(body)).await
    }

    pub(super) async fn get(&self, user: Uuid, rest: &str) -> (StatusCode, Value) {
        self.h.get(&api_path(&self.h.b, rest), &self.h.b, user).await
    }

    /// The run `id` once it is final, as the admin reads it.
    pub(super) async fn ended(&self, id: &str) -> Value {
        for _ in 0..150 {
            let (_, body) = self.get(self.h.b.admin, &format!("flow-runs/{id}")).await;
            let status = body["data"]["attributes"]["status"].as_str().unwrap_or_default();
            if ["SUCCEEDED", "FAILED", "TIMED_OUT", "CANCELLED"].contains(&status) {
                return body["data"].clone();
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("the run {id} did not end");
    }

    /// The admin's email.
    pub(super) async fn admin_email(&self) -> String {
        let mut db = self.h.tdb.admin().await;
        sqlx::query_scalar("SELECT email FROM platform_user WHERE tenant_id = $1 AND id = $2")
            .bind(self.h.b.uuid())
            .bind(self.h.b.admin)
            .fetch_one(&mut db)
            .await
            .unwrap()
    }
}

/// On `h`'s tenant b: `quotes`, a rep who reads and edits them, one quote by the admin and the
/// active `send-quote` opened to the rep (for a fixture that owns its harness): the rep, the
/// quote and the flow.
pub(super) async fn rep_and_flow(h: &Harness) -> (Uuid, String, String) {
    let fields = json!([{"name": "title", "type": "STRING"}]);
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(definition(QUOTES, fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let rep = member(
        h,
        REP,
        "rep@tenant-b.example.com",
        json!({"canRead": true, "canCreate": true, "canEdit": true}),
    )
    .await;
    let (status, body) = h.post(&h.b, h.b.admin, QUOTES, json!({"title": "q-1"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let quote = resource_id(&body);
    converged(h, rep).await;
    let attributes = json!({"name": "send-quote", "displayName": "Send quote", "active": true,
        "trigger": launched_by(&[REP], None), "definition": done()});
    let (status, body) = h.post(&h.b, h.b.admin, "flows", attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    (rep, quote, resource_id(&body))
}

/// The first error, less the members every error of a request carries (`meta.requestId`,
/// `meta.path`).
pub(super) fn refusal(body: &Value) -> Value {
    let mut error = body["errors"][0].clone();
    if let Some(meta) = error.get_mut("meta").and_then(Value::as_object_mut) {
        meta.remove("requestId");
        meta.remove("path");
        if meta.is_empty() {
            error.as_object_mut().unwrap().remove("meta");
        }
    }
    error
}

fn pointer(body: &Value) -> &str {
    body["errors"][0]["source"]["pointer"].as_str().unwrap_or_default()
}

fn code(body: &Value) -> &str {
    body["errors"][0]["code"].as_str().unwrap_or_default()
}

/// R5: a launch with no user is `401`, as on every `flow-runs` path.
#[sqlx::test(migrations = false)]
async fn a_guest_is_401(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let body = World::body(&w.send, Some((QUOTES, &w.quote)), json!({"input": {}}));
    let (status, body) = w.launch_with(None, body).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

/// R6: a launcher's retry, `mode` or test run is `403 FORBIDDEN`.
#[sqlx::test(migrations = false)]
async fn retry_and_test_stay_admin(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (status, body) = w.launch(w.rep, &w.send).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let run = resource_id(&body);
    let record = Some((QUOTES, w.quote.as_str()));
    let test = World::body(&w.send, record, json!({"input": {}, "test": true}));
    let mode = World::body(&w.send, record, json!({"input": {}, "mode": "full"}));
    let mut retry = json!({"data": {"type": "flow-runs", "attributes": {"mode": "full"},
        "relationships": {"retryOf": {"data": {"type": "flow-runs", "id": run}}}}});
    for body in [test, mode, retry.clone()] {
        let (status, answer) = w.launch_with(Some(w.rep), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(code(&answer), "FORBIDDEN", "{answer}");
    }
    retry["data"]["attributes"] = json!({});
    let (status, answer) = w.launch_with(Some(w.rep), retry).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
}

/// R7, D4: a profile the flow does not name, an unknown, inactive or record-triggered flow and a
/// manual flow without `launchers` answer the same `403 FORBIDDEN` with no `meta`.
#[sqlx::test(migrations = false)]
async fn not_a_launcher_is_one_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (status, baseline) = w.launch(w.agent, &w.send).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{baseline}");
    let baseline = refusal(&baseline);
    assert_eq!(baseline["code"], "FORBIDDEN", "{baseline}");
    assert!(baseline.get("meta").is_none(), "{baseline}");
    let inactive = w
        .flow_with("dormant", launched_by(&[REP], None), done(), json!({"active": false}))
        .await;
    let record = json!({"type": "record", "config": {"collection": QUOTES, "changeTypes": ["UPDATED"]}});
    let email = w.admin_email().await;
    let on_record = w.flow_with("on-record", record, done(), json!({"runAs": email})).await;
    let bare = w
        .flow(
            "bare",
            json!({"type": "manual", "config": {"collection": QUOTES}}),
            done(),
        )
        .await;
    for flow in [inactive, on_record, bare, Uuid::now_v7().to_string()] {
        let (status, body) = w.launch(w.rep, &flow).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{flow}: {body}");
        assert_eq!(refusal(&body), baseline, "{flow}: {body}");
    }
}

/// R7: the decision reads the flow's row in the launch's transaction: a profile removed from
/// `launchers` stops the very next launch.
#[sqlx::test(migrations = false)]
async fn launch_reads_the_flow_row_not_a_cache(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (status, body) = w.launch(w.viewer, &w.look).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let trigger = launched_by(&[REP], Some("read"));
    let (status, body) =
        w.h.patch(&w.h.b, w.h.b.admin, "flows", &w.look, json!({"trigger": trigger}))
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = w.launch(w.viewer, &w.look).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// R9: a flow with no input schema admits only `{}` from a launcher (`400 inputNotAllowed`); a
/// flow with one checks the input against it.
#[sqlx::test(migrations = false)]
async fn input_without_schema_is_empty_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let record = Some((QUOTES, w.quote.as_str()));
    let sent = World::body(&w.send, record, json!({"input": {"note": "hi"}}));
    let (status, body) = w.launch_with(Some(w.rep), sent).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "inputNotAllowed", "{body}");
    assert_eq!(pointer(&body), "/data/attributes/input", "{body}");
    let empty = World::body(&w.send, record, json!({}));
    let (status, body) = w.launch_with(Some(w.rep), empty).await;
    assert_eq!(status, StatusCode::CREATED, "no input is {{}}: {body}");
    let schema = json!({"type": "object", "properties": {"message": {"type": "string", "maxLength": 5}},
        "additionalProperties": false});
    let declared = w
        .flow_with(
            "with-input",
            launched_by(&[REP], None),
            done(),
            json!({"inputSchema": schema}),
        )
        .await;
    let sent = World::body(&declared, record, json!({"input": {"message": "too long"}}));
    let (status, body) = w.launch_with(Some(w.rep), sent).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(pointer(&body), "/data/attributes/input/message", "{body}");
    let sent = World::body(&declared, record, json!({"input": {"message": "hi"}}));
    let (status, body) = w.launch_with(Some(w.rep), sent).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// R10: a launcher names a record: none is `400 required`, another collection's is `400
/// reference`, an unknown or unreadable one is one `404`.
#[sqlx::test(migrations = false)]
async fn record_required_and_guarded(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (status, body) = w
        .launch_with(Some(w.rep), World::body(&w.send, None, json!({"input": {}})))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "required", "{body}");
    assert_eq!(pointer(&body), "/data/relationships/record", "{body}");
    let other = World::body(&w.send, Some((LEDGER, &w.ledger)), json!({"input": {}}));
    let (status, body) = w.launch_with(Some(w.rep), other).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "reference", "{body}");
    let unknown = Uuid::now_v7().to_string();
    let quote_prefix = crate::testing::test_prefix(QUOTES);
    let ledger_prefix = crate::testing::test_prefix(LEDGER);
    let prefixes = core_model::Prefixes::of([(QUOTES, quote_prefix.as_str()), (LEDGER, ledger_prefix.as_str())]);
    let missing_quote = prefixes.wire(QUOTES, &unknown);
    let missing_ledger = prefixes.wire(LEDGER, &unknown);
    let missing = World::body(&w.send, Some((QUOTES, &missing_quote)), json!({"input": {}}));
    let (status, body) = w.launch_with(Some(w.rep), missing).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    // A flow on a collection the rep cannot read: the record is one `404` too.
    let ledgers = json!({"type": "manual", "config": {"collection": LEDGER,
        "launchers": {"profiles": [REP], "recordAccess": "read"}}});
    let flow = w.flow("on-ledger", ledgers, done()).await;
    let unreadable = World::body(&flow, Some((LEDGER, &w.ledger)), json!({"input": {}}));
    let (status, answer) = w.launch_with(Some(w.rep), unreadable).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    let missing = World::body(&flow, Some((LEDGER, &missing_ledger)), json!({"input": {}}));
    let (status, other) = w.launch_with(Some(w.rep), missing).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{other}");
    assert_eq!(code(&answer), code(&other));
}

/// R11: `recordAccess: edit` needs the update admission of an empty `PATCH` as the caller: the
/// viewer reads the quote but may not edit it (`403` `meta.reason` `recordAccess`); with
/// `recordAccess: read` the read is enough, and the rep, who edits, launches either.
#[sqlx::test(migrations = false)]
async fn record_access_edit_uses_the_update_decision(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (status, body) = w.launch(w.viewer, &w.send).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(code(&body), "FORBIDDEN", "{body}");
    assert_eq!(body["errors"][0]["meta"]["reason"], "recordAccess", "{body}");
    for (user, flow) in [(w.viewer, &w.look), (w.rep, &w.send), (w.rep, &w.look)] {
        let (status, body) = w.launch(user, flow).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
}

/// R12: past `flows.launch.max-active-per-user` a launch is `429 FLOW_LAUNCH_LIMIT` with
/// `meta.limit` and no run; two launches at the limit cannot both pass; an admin is not counted.
#[sqlx::test(migrations = false)]
async fn the_active_cap_holds_under_two_launches(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::on(Harness::with_settings(pool, connect, &[(CAP, "1")]).await).await;
    let waits = json!({"startAt": "Wait", "states": {
        "Wait": {"type": "wait", "seconds": 30, "next": "Done"}, "Done": {"type": "succeed"}}});
    let slow = w.flow("slow", launched_by(&[REP], None), waits).await;
    let (first, second) = tokio::join!(w.launch(w.rep, &slow), w.launch(w.rep, &slow));
    let mut statuses = [first.0, second.0];
    statuses.sort();
    assert_eq!(
        statuses,
        [StatusCode::CREATED, StatusCode::TOO_MANY_REQUESTS],
        "{first:?} {second:?}"
    );
    let refused = if first.0 == StatusCode::TOO_MANY_REQUESTS {
        &first.1
    } else {
        &second.1
    };
    assert_eq!(code(refused), "FLOW_LAUNCH_LIMIT", "{refused}");
    assert_eq!(refused["errors"][0]["meta"]["limit"], 1, "{refused}");
    let mut db = w.h.tdb.admin().await;
    let runs: i64 = sqlx::query_scalar("SELECT count(*) FROM flow_run WHERE tenant_id = $1 AND flow_name = 'slow'")
        .bind(w.h.b.uuid())
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(runs, 1, "the refused launch made no run");
    let (status, body) = w.launch(w.h.b.admin, &slow).await;
    assert_eq!(status, StatusCode::CREATED, "an admin is not capped: {body}");
    let (status, body) = w.launch(w.h.b.admin, &slow).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// The admin's launch is unchanged: a flow without `launchers`, no record, a test run, and the
/// whole run in the answer.
#[sqlx::test(migrations = false)]
async fn admins_are_unchanged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let bare = w.flow("bare", json!({"type": "manual", "config": {}}), done()).await;
    for attributes in [json!({"input": {"any": 1}}), json!({"input": {}, "test": true})] {
        let (status, body) = w
            .launch_with(Some(w.h.b.admin), World::body(&bare, None, attributes.clone()))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["data"]["attributes"]["input"], attributes["input"], "{body}");
    }
    let (status, body) = w.launch(w.h.b.admin, &w.send).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(
        body["data"]["attributes"].get("actorSource").is_some(),
        "the whole run: {body}"
    );
}

/// R13: a member's launch acts as the member: `actor` the caller, `actorSource` `CALLER`; the
/// flow's `runAs` never applies, so a record write the launcher may not make fails the step.
#[sqlx::test(migrations = false)]
async fn a_member_launch_never_takes_run_as(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let update = json!({"startAt": "Update", "states": {
        "Update": {"type": "task", "tool": "record.update", "parameters": {"collection": QUOTES,
            "id.$": "$.record.id", "attributes": {"title": "by the viewer"}}, "end": true}}});
    let email = w.admin_email().await;
    let flow = w
        .flow_with(
            "edits",
            launched_by(&[VIEWER], Some("read")),
            update,
            json!({"runAs": email}),
        )
        .await;
    let (status, body) = w.launch(w.viewer, &flow).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let run = w.ended(&resource_id(&body)).await;
    assert_eq!(run["attributes"]["status"], "FAILED", "{run}");
    assert_eq!(run["attributes"]["actorSource"], "CALLER", "{run}");
    assert_eq!(
        run["relationships"]["actor"]["data"]["id"],
        json!(w.viewer.to_string()),
        "{run}"
    );
    let (status, body) = w.get(w.h.b.admin, &format!("{QUOTES}/{}", w.quote)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["attributes"]["title"], "q-1",
        "the record is unchanged: {body}"
    );
}
