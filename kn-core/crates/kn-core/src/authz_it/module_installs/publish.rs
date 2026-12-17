//! Kn-dev spec p4/05 C22, C23 on the core process as `serve` wires it: a module publishes its own
//! event as its install's principal (`POST /api/module-events`), and the dead letters' replay and
//! discard routes (C18) refuse a caller without `MANAGE_MODULES`.

use super::super::apply_prereqs::SERVICE;
use super::*;

const MODULE: &str = "acc-ledger";
pub(super) const PAID: &str = "acc-ledger.paid";
const EVENTS: &str = "module-events";
const RATE: &str = "modules.events.publish-max-per-minute";

fn paid_type() -> Value {
    json!({
        "name": PAID, "displayName": "Paid", "description": "An invoice was paid.",
        "category": MODULE, "owner": format!("module:{MODULE}"), "producers": [format!("module:{MODULE}")],
        "scope": "tenant", "stream": "KELTA_EVENTS", "subject": format!("kelta.event.<tenantId>.{PAID}"),
        "audit": false, "triggerable": true,
        "inputSchema": {"type": "object", "required": ["invoiceId"], "properties": {"invoiceId": {"type": "string"}}},
    })
}

pub(super) fn publisher() -> Version<'static> {
    Version {
        id: MODULE,
        version: "1.0.0",
        files: vec![records("event-types", json!([paid_type()]))],
        permissions: json!({}),
    }
}

pub(super) fn event(id: Option<Uuid>, event_type: &str, payload: Value) -> Value {
    let mut data = json!({"type": EVENTS, "attributes": {"eventType": event_type, "payload": payload}});
    if let Some(id) = id {
        data["id"] = json!(id);
    }
    json!({ "data": data })
}

/// An answer: its status, `Retry-After`, `Location` and body.
pub(super) struct Answered {
    pub(super) status: StatusCode,
    pub(super) retry_after: Option<String>,
    pub(super) location: Option<String>,
    pub(super) body: Value,
}

impl Answered {
    pub(super) fn refused(&self) -> (StatusCode, &str) {
        (self.status, code(&self.body))
    }
}

impl Fixture {
    /// `method path` with `document` as `user`, on an assertion whose `amr` is `amr`.
    pub(super) async fn as_user(
        &self,
        user: Uuid,
        amr: &str,
        method: Method,
        path: &str,
        document: Option<&Value>,
    ) -> Answered {
        let path = &crate::testing::wire_path(self.h.registry.prefixes(), path);
        let document = document.map(|body| crate::testing::wire_body(self.h.registry.prefixes(), body));
        let now = jiff::Timestamp::now().as_second();
        let assertion = self.h.running.sign_bound(&json!({
            "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now, "exp": now + 30,
            "tid": self.h.b.uuid(), "sub": user, "amr": amr, "htm": method.as_str(), "htu": path,
        }));
        let mut request = self
            .h
            .http
            .request(method, self.h.running.url(path))
            .header(kn_service::assertion::HEADER, assertion);
        if let Some(document) = document {
            request = request
                .header("content-type", "application/vnd.api+json")
                .body(document.to_string());
        }
        let response = request.send().await.unwrap();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let (retry_after, location) = (header("retry-after"), header("location"));
        let (status, body) = read(response).await;
        Answered {
            status,
            retry_after,
            location,
            body,
        }
    }

    pub(super) async fn publish(&self, user: Uuid, amr: &str, document: &Value) -> Answered {
        let path = api_path(&self.h.b, EVENTS);
        self.as_user(user, amr, Method::POST, &path, Some(document)).await
    }

    /// Installs the publisher and waits until it is `active`; the install and its principal.
    async fn publisher(&self) -> (Uuid, Uuid) {
        let version = self.stored_with(&publisher(), &json!({})).await;
        let (install, _) = self.install(&version).await;
        let row = self.settled(install).await;
        assert_eq!(row.status, "active", "{row:?}");
        (install, row.principal)
    }

    /// The envelope of the event `id` on `KELTA_EVENTS`, from the outbox or the stream.
    async fn published(&self, id: Uuid) -> Value {
        let subject = format!("kelta.event.{}.{PAID}", self.h.b.uuid());
        for _ in 0..100 {
            let mut admin = self.h.tdb.admin().await;
            let queued: Vec<Vec<u8>> =
                sqlx::query_scalar("SELECT payload FROM outbox WHERE tenant_id = $1 AND kind = $2")
                    .bind(self.h.b.uuid())
                    .bind(&subject)
                    .fetch_all(&mut admin)
                    .await
                    .unwrap();
            let stream = self.h.nats.jetstream().get_stream("KELTA_EVENTS").await.unwrap();
            let sent = stream
                .get_last_raw_message_by_subject(&subject)
                .await
                .ok()
                .map(|message| message.payload.to_vec());
            for body in queued.into_iter().chain(sent) {
                let envelope: Value = serde_json::from_slice(&body).unwrap();
                if envelope["eventId"] == json!(id) {
                    return envelope;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("no event {id}");
    }
}

/// C22: the checks in order, each before the next: a user is `403 FORBIDDEN` even on a type the
/// module owns; a disabled install is `409` even on another's type; another module's type and an
/// unknown one are `403 EVENT_TYPE_NOT_OWNED` alike, even with a bad id; a bad id is `400`; a
/// payload outside the schema `422`; a spent rate `429`. A publish enqueues the event with its
/// id, the principal as `userId` and the request's id as `correlationId`; `201`, no `Location`.
#[sqlx::test(migrations = false)]
async fn a_publish_is_checked_in_order_and_reaches_the_stream(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[(RATE, "2")]).await;
    let (install, principal) = f.publisher().await;
    let paid = event(None, PAID, json!({"invoiceId": "inv-1"}));

    let user = f.publish(f.h.b.admin, "oidc", &paid).await;
    assert_eq!(user.refused(), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{}", user.body);
    let mut bad_id = event(None, "record.created", json!({}));
    bad_id["data"]["id"] = json!("nope");
    let other = f.publish(principal, SERVICE, &bad_id).await;
    assert_eq!(
        other.refused(),
        (StatusCode::FORBIDDEN, "EVENT_TYPE_NOT_OWNED"),
        "{}",
        other.body
    );
    let unknown = f
        .publish(principal, SERVICE, &event(None, "acc-ledger.nope", json!({})))
        .await;
    assert_eq!(unknown.body["errors"][0]["detail"], other.body["errors"][0]["detail"]);
    let mut bad_id = paid.clone();
    bad_id["data"]["id"] = json!("nope");
    let format = f.publish(principal, SERVICE, &bad_id).await;
    assert_eq!(format.refused(), (StatusCode::BAD_REQUEST, "format"), "{}", format.body);
    let outside = f
        .publish(principal, SERVICE, &event(None, PAID, json!({"invoiceId": 7})))
        .await;
    assert_eq!(
        outside.refused(),
        (StatusCode::UNPROCESSABLE_ENTITY, "EVENT_PAYLOAD_INVALID"),
        "{}",
        outside.body
    );
    assert_eq!(
        outside.body["errors"][0]["source"]["pointer"],
        "/data/attributes/payload/invoiceId"
    );

    let id = Uuid::now_v7();
    let ok = f
        .publish(
            principal,
            SERVICE,
            &event(Some(id), PAID, json!({"invoiceId": "inv-1"})),
        )
        .await;
    assert_eq!(ok.status, StatusCode::CREATED, "{}", ok.body);
    assert!(ok.location.is_none(), "nothing stored");
    assert_eq!(ok.body["data"]["id"], json!(id));
    assert_eq!(ok.body["data"]["attributes"]["eventType"], PAID);
    let envelope = f.published(id).await;
    assert_eq!(envelope["eventType"], PAID);
    assert_eq!(envelope["tenantId"], json!(f.h.b.uuid()));
    assert_eq!(envelope["userId"], json!(principal));
    assert_eq!(envelope["payload"], json!({"invoiceId": "inv-1"}));
    assert!(envelope["correlationId"].as_str().is_some_and(|c| !c.is_empty()));

    let again = f
        .publish(
            principal,
            SERVICE,
            &event(Some(id), PAID, json!({"invoiceId": "inv-1"})),
        )
        .await;
    assert_eq!(
        again.status,
        StatusCode::CREATED,
        "a repeat is accepted: {}",
        again.body
    );
    let spent = f.publish(principal, SERVICE, &paid).await;
    assert_eq!(
        spent.refused(),
        (StatusCode::TOO_MANY_REQUESTS, "RATE_LIMIT_EXCEEDED"),
        "{}",
        spent.body
    );
    assert!(spent.retry_after.is_some());

    // A failed install keeps its principal (a disabled one's is suspended: 401 at the edge).
    let mut admin = f.h.tdb.admin().await;
    sqlx::query("UPDATE tenant_module SET last_error = '{\"code\": \"X\", \"detail\": \"x\"}'::jsonb WHERE id = $1")
        .bind(install)
        .execute(&mut admin)
        .await
        .unwrap();
    let disabled = f
        .publish(principal, SERVICE, &event(None, "record.created", json!({})))
        .await;
    assert_eq!(
        disabled.refused(),
        (StatusCode::CONFLICT, "MODULE_NOT_ACTIVE"),
        "{}",
        disabled.body
    );
}

/// C23: a named run must be the tenant's (`400 reference`); a run's root becomes the event's
/// `correlationId`.
/// Kn-dev spec p9/06 R48: a module publishes at a node it names, one of the tenant's, else the
/// root; an unknown node is `400 reference` at the relationship.
#[sqlx::test(migrations = false)]
async fn names_the_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, principal) = f.publisher().await;
    let x = f.h.region_node(&f.h.b, "X").await;
    let at = |node: Uuid| {
        let mut document = event(Some(Uuid::now_v7()), PAID, json!({"invoiceId": "inv-1"}));
        document["data"]["relationships"] = json!({"orgNode": {"data": {"type": "org-nodes", "id": node}}});
        document
    };
    let named = f.publish(principal, SERVICE, &at(x)).await;
    assert_eq!(named.status, StatusCode::CREATED, "{}", named.body);
    assert_eq!(named.body["data"]["relationships"]["orgNode"]["data"]["id"], json!(x));
    let id = crate::testing::parse_any(named.body["data"]["id"].as_str().unwrap()).unwrap();
    assert_eq!(f.published(id).await["eventType"], PAID);

    let root = f
        .publish(principal, SERVICE, &event(None, PAID, json!({"invoiceId": "inv-2"})))
        .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    assert_eq!(
        root.body["data"]["relationships"]["orgNode"]["data"]["id"],
        json!(f.h.b.uuid()),
        "absent is the root"
    );

    let unknown = f.publish(principal, SERVICE, &at(Uuid::now_v7())).await;
    assert_eq!(
        unknown.refused(),
        (StatusCode::BAD_REQUEST, "reference"),
        "{}",
        unknown.body
    );
    assert_eq!(
        unknown.body["errors"][0]["source"]["pointer"],
        "/data/relationships/orgNode"
    );
    let other = f.h.region_node(&f.h.a, "Elsewhere").await;
    let foreign = f.publish(principal, SERVICE, &at(other)).await;
    assert_eq!(
        foreign.refused(),
        (StatusCode::BAD_REQUEST, "reference"),
        "another tenant's node"
    );
}

#[sqlx::test(migrations = false)]
async fn a_named_run_sets_the_correlation_id(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, principal) = f.publisher().await;
    let mut named = event(None, PAID, json!({"invoiceId": "inv-2"}));
    named["data"]["relationships"] = json!({"run": {"data": {"type": "flow-runs", "id": Uuid::now_v7()}}});
    let unknown = f.publish(principal, SERVICE, &named).await;
    assert_eq!(
        unknown.refused(),
        (StatusCode::BAD_REQUEST, "reference"),
        "{}",
        unknown.body
    );
    assert_eq!(
        unknown.body["errors"][0]["source"]["pointer"],
        "/data/relationships/run"
    );

    let (root, child) = (Uuid::now_v7(), Uuid::now_v7());
    let mut admin = f.h.tdb.admin().await;
    for (id, parent) in [(root, None), (child, Some(root))] {
        sqlx::query(
            "INSERT INTO flow_run (id, tenant_id, flow_name, flow_display_name, flow_version, status, trigger, actor_source, \
             parent_run_id, root_run_id, org_node_id, bound_at) VALUES ($1, $2, 'invoice-paid', 'Invoice paid', 1, 'RUNNING', \
             '{\"type\": \"manual\"}', 'CALLER', $3, $3, $2, now())",
        )
        .bind(id)
        .bind(f.h.b.uuid())
        .bind(parent)
        .execute(&mut admin)
        .await
        .unwrap();
    }
    let id = Uuid::now_v7();
    let mut named = event(Some(id), PAID, json!({"invoiceId": "inv-3"}));
    named["data"]["relationships"] = json!({"run": {"data": {"type": "flow-runs", "id": child}}});
    let ok = f.publish(principal, SERVICE, &named).await;
    assert_eq!(ok.status, StatusCode::CREATED, "{}", ok.body);
    assert_eq!(f.published(id).await["correlationId"], json!(root.to_string()));
}

/// C2, C7, C21: one module's event reaches another module's subscription, and never the
/// publisher's own subscription to it.
#[sqlx::test(migrations = false)]
async fn one_modules_event_is_delivered_to_another_and_not_back(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let own = json!({"subscriptions": [{"key": "own", "eventTypes": [PAID], "timeoutMs": 5000}]});
    let version = f.stored_with(&publisher(), &own).await;
    let (install, _) = f.install(&version).await;
    let row = f.settled(install).await;
    assert_eq!(row.status, "active", "{row:?}");
    let principal = row.principal;
    let other = Version {
        id: "acc-billing",
        version: "1.0.0",
        files: Vec::new(),
        permissions: json!({}),
    };
    let theirs = json!({"subscriptions": [{"key": "paid", "eventTypes": [PAID], "timeoutMs": 5000}]});
    let version = f.stored_with(&other, &theirs).await;
    let (subscriber, _) = f.install(&version).await;
    assert_eq!(f.settled(subscriber).await.status, "active");
    for id in [install, subscriber] {
        let name = crate::module_deliveries::consumer(id);
        let mut found = false;
        for _ in 0..100 {
            let stream = f.h.nats.jetstream().get_stream("KN_MODULE_DELIVERIES").await.unwrap();
            if stream.consumer_info(&name).await.is_ok() {
                found = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(found, "no durable {name}");
    }

    let id = Uuid::now_v7();
    let ok = f
        .publish(
            principal,
            SERVICE,
            &event(Some(id), PAID, json!({"invoiceId": "inv-9"})),
        )
        .await;
    assert_eq!(ok.status, StatusCode::CREATED, "{}", ok.body);
    let seen = f.delivered(1).await;
    assert_eq!(seen[0].target(), "/events/paid");
    let body: Value = serde_json::from_slice(&seen[0].body).unwrap();
    let delivered_id = body["event"]["id"]
        .as_str()
        .and_then(|id| crate::testing::parse_any(id).ok());
    assert_eq!(delivered_id, Some(id));
    assert_eq!(body["event"]["type"], PAID);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(f.deliveries().len(), 1, "the publisher's own subscription gets nothing");
}

/// C23 with spec p3/09 C10: an event a module publishes naming a run starts runs one deeper than
/// that run's root; past `flows.trigger.max-chain-depth` the run is created `FAILED`
/// (`Flow.ChainDepthExceeded`), so a flow that makes the module publish what starts it stops.
#[sqlx::test(migrations = false)]
async fn a_module_event_past_the_chain_depth_fails_the_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_flow_runs::events::CHAIN_DEPTH_EXCEEDED;

    let f = Fixture::new(pool, connect, &[("flows.trigger.max-chain-depth", "1")]).await;
    let (_, principal) = f.publisher().await;
    let flow = json!({
        "name": "on-paid", "displayName": "On paid",
        "trigger": {"type": "event", "config": {"event": PAID}},
        "runAs": format!("admin@{}.example.com", f.h.b.slug), "active": true,
        "definition": {"startAt": "Done", "states": {"Done": {"type": "succeed"}}},
    });
    let (status, body) = f.h.post(&f.h.b, f.h.b.admin, "flows", flow).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let mut cause: Option<Uuid> = None;
    let mut chain = Vec::new();
    for n in 0..3 {
        let id = Uuid::now_v7();
        let mut paid = event(Some(id), PAID, json!({"invoiceId": format!("inv-{n}")}));
        if let Some(run) = cause {
            paid["data"]["relationships"] = json!({"run": {"data": {"type": "flow-runs", "id": run}}});
        }
        let ok = f.publish(principal, SERVICE, &paid).await;
        assert_eq!(ok.status, StatusCode::CREATED, "{}", ok.body);
        let (run, status, error, depth) = f.run_started_by(id).await;
        chain.push((depth, error, status));
        cause = Some(run);
    }
    assert_eq!(
        chain,
        [
            (0, None, "SUCCEEDED".to_owned()),
            (1, None, "SUCCEEDED".to_owned()),
            (2, Some(CHAIN_DEPTH_EXCEEDED.to_owned()), "FAILED".to_owned()),
        ]
    );
}

impl Fixture {
    /// The run the event `id` started, once it ended: `(run, status, error name, chain depth)`.
    async fn run_started_by(&self, id: Uuid) -> (Uuid, String, Option<String>, i32) {
        for _ in 0..150 {
            let mut admin = self.h.tdb.admin().await;
            let run: Option<(Uuid, String, Option<String>, i32)> = sqlx::query_as(
                "SELECT id, status, error ->> 'name', chain_depth FROM flow_run WHERE trigger_event = $1",
            )
            .bind(id.to_string())
            .fetch_optional(&mut admin)
            .await
            .unwrap();
            if let Some(run) = run
                && ["SUCCEEDED", "FAILED", "CANCELLED"].contains(&run.1.as_str())
            {
                return run;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("no ended run for the event {id}");
    }
}
