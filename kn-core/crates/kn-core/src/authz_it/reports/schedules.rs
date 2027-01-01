//! What sends a report by itself (kn-dev spec p11/06), over the process as `serve` wires it: who it
//! reaches, what each of them gets, what its owner learns of it, and what ends it. kn-notify is a
//! stand-in that keeps what it was asked for and answers as it is told.

use axum::response::{IntoResponse as _, Response};
use core_modules::native::NativeAddresses;

use super::*;
use crate::form_documents::render::fake;

mod copies;
mod flow_sends;
mod runs;

const SCHEDULES: &str = "report-schedules";
const RUNS: &str = "report-schedule-runs";
const DELIVERIES: &str = "report-deliveries";
const SUBSCRIPTIONS: &str = "report-subscriptions";
/// The collection whose records stand at an org node.
const VISITS: &str = "sr_visits";
/// Far enough away that the clock leaves it alone.
const YEARLY: &str = "0 6 1 1 *";

/// What the stand-in of kn-notify has and does.
#[derive(Default)]
struct Mailroom {
    /// Each `notify` by its key, once.
    sent: Vec<Value>,
    /// Each call of it, a repeat too.
    calls: usize,
    /// What it answers for a channel, by the user, address or target; `QUEUED` for all else.
    answers: BTreeMap<String, Value>,
    /// What became of the mails, by channel, for `statuses`.
    became: BTreeMap<String, (String, Value)>,
    /// How many calls fail as if it were down, after they were taken.
    down: usize,
    /// How many calls the hour's budget refuses.
    spent: usize,
}

type Room = Arc<Mutex<Mailroom>>;

async fn mailroom() -> (String, Room) {
    let room = Room::default();
    let (notify, statuses) = (room.clone(), room.clone());
    let app = axum::Router::new()
        .route(
            "/modules/kn-notify/ports/kn-notify.send/notify",
            axum::routing::post(move |body: axum::Json<Value>| {
                let room = notify.clone();
                async move { room.lock().unwrap().notify(body.0) }
            }),
        )
        .route(
            "/modules/kn-notify/ports/kn-notify.send/statuses",
            axum::routing::post(move |body: axum::Json<Value>| {
                let room = statuses.clone();
                async move { axum::Json(room.lock().unwrap().statuses(&body.0)) }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{address}/modules/kn-notify"), room)
}

impl Mailroom {
    fn notify(&mut self, body: Value) -> Response {
        assert_eq!(
            (&body["port"], &body["version"]),
            (&json!("kn-notify.send"), &json!(6)),
            "{body}"
        );
        let mut input = body["input"].clone();
        // As kn-notify has it: without a key of its own, the call's id.
        if input["idempotencyKey"].is_null() {
            input["idempotencyKey"] = body["callId"].clone();
        }
        // A notice to the owner is not a message of the report.
        self.calls += usize::from(input["purpose"] == "report-delivery");
        if self.spent > 0 {
            self.spent -= 1;
            return axum::Json(json!({"error": {"name": "Notify.LimitExceeded", "cause": "later"}})).into_response();
        }
        let key = |input: &Value| input["idempotencyKey"].clone();
        let replayed = self.sent.iter().any(|one| key(one) == key(&input));
        let to = ["recipient", "address", "target"].map(|member| input[member].as_str().unwrap_or_default());
        let to = to.concat();
        let channels = match input.get("channels") {
            Some(channels) => channels.as_array().unwrap().clone(),
            None if input.get("target").is_some() => vec![json!("chat")],
            None => vec![json!("email")],
        };
        let deliveries = self.answers.get(&to).cloned().unwrap_or_else(|| {
            channels
                .iter()
                .map(|channel| json!({"channel": channel, "status": "QUEUED"}))
                .collect()
        });
        if !replayed {
            self.sent.push(input.clone());
        }
        if self.down > 0 {
            self.down -= 1;
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        // The id is the key, so that a repeat answers alike.
        let answer =
            json!({"id": input["idempotencyKey"], "locale": "en", "replayed": replayed, "deliveries": deliveries});
        axum::Json(json!({"output": answer})).into_response()
    }

    fn statuses(&self, body: &Value) -> Value {
        let asked = body["input"]["notifications"].as_array().unwrap();
        let found: Vec<Value> = asked
            .iter()
            .filter_map(|id| {
                let sent = self.sent.iter().find(|one| one["idempotencyKey"] == *id)?;
                let to = ["recipient", "address", "target"].map(|member| sent[member].as_str().unwrap_or_default());
                let (status, error) = self
                    .became
                    .get(&to.concat())
                    .cloned()
                    .unwrap_or(("DELIVERED".into(), Value::Null));
                Some(json!({"id": id, "channels": [{"channel": "email", "status": status, "error": error}]}))
            })
            .collect();
        json!({"output": {"notifications": found}})
    }
}

/// The people of [`World`], a report over records that stand at nodes, and the mailroom.
struct Post {
    w: World,
    room: Room,
    /// A count of [`VISITS`], shared with everybody who is a member or a portal user.
    report: String,
    readers_wire: String,
}

/// How many of [`VISITS`] there are at the root, north, its branch and south.
const AT: [usize; 4] = [1, 2, 3, 4];

fn visits() -> Value {
    json!({"schemaVersion": 1, "datasets": [
        {"key": "visits", "title": "Visits", "collection": VISITS, "values": [{"key": "count", "fn": "count"}]}
    ]})
}

impl Post {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::with(pool, connect, &[]).await
    }

    async fn with(pool: PgPoolOptions, connect: PgConnectOptions, settings: &[(&str, &str)]) -> Self {
        fake::install();
        let (address, room) = mailroom().await;
        let native = NativeAddresses::of([("kn-notify", address.as_str())]).unwrap();
        let mut platform = vec![
            ("platform.public-base-url", "\"https://platform.example.test\""),
            ("jobs.queue.poll-ms", "100"),
            ("jobs.scheduler.tick-seconds", "1"),
        ];
        platform.extend(settings);
        let identity = super::super::system_calls::identity().await.0;
        let h = Harness::with_identity(pool, connect, &platform, identity, native).await;
        let w = World::over(h).await;
        w.visits().await;
        w.exporters(&["EXPORT_REPORTS"]).await;
        let report = w.saved("visits", visits()).await;
        let (status, body) = w
            .share(w.owner, &report, ("profile", "profiles", w.readers), json!({}))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let readers_wire = w.readers.to_string();
        Self {
            w,
            room,
            report,
            readers_wire,
        }
    }

    /// A schedule's request, `attributes` over a yearly mail to its owner.
    fn body(&self, attributes: Value) -> Value {
        let mut all = json!({"cron": YEARLY, "timeZone": "Europe/Zurich", "channels": ["email"], "summary": false,
            "recipients": [user(self.w.owner)]});
        for (name, value) in attributes.as_object().unwrap() {
            all[name] = value.clone();
        }
        json!({"data": {"type": SCHEDULES, "attributes": all,
            "relationships": {"report": {"data": {"type": REPORTS, "id": self.report}}}}})
    }

    async fn create(&self, user: Uuid, attributes: Value) -> (StatusCode, Value) {
        self.w
            .call(user, None, Method::POST, SCHEDULES, Some(self.body(attributes)))
            .await
    }

    /// The id of a new schedule of the owner.
    async fn scheduled(&self, attributes: Value) -> Uuid {
        let (status, body) = self.create(self.w.owner, attributes).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        id_in(&body).parse().unwrap()
    }

    async fn schedule(&self, id: Uuid) -> Value {
        let (status, body) = self
            .w
            .call(self.w.owner, None, Method::GET, &format!("{SCHEDULES}/{id}"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"]["attributes"].clone()
    }

    async fn change(&self, id: Uuid, attributes: Value) -> (StatusCode, Value) {
        let body = json!({"data": {"type": SCHEDULES, "id": id, "attributes": attributes}});
        self.w
            .call(
                self.w.owner,
                None,
                Method::PATCH,
                &format!("{SCHEDULES}/{id}"),
                Some(body),
            )
            .await
    }

    /// Sends `schedule` now, as if the last time were long ago.
    async fn send(&self, schedule: Uuid) -> Uuid {
        self.h().execute(
            "UPDATE report_schedule_run SET created_at = created_at - interval '1 hour' WHERE tenant_id = $1 AND schedule_id = $2",
            self.h().b.uuid(),
            schedule,
        )
        .await;
        let (status, body) = self.start(schedule).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        id_in(&body).parse().unwrap()
    }

    async fn start(&self, schedule: Uuid) -> (StatusCode, Value) {
        let body = json!({"data": {"type": RUNS, "attributes": {}, "relationships": {
            "schedule": {"data": {"type": SCHEDULES, "id": schedule}}}}});
        self.w.call(self.w.owner, None, Method::POST, RUNS, Some(body)).await
    }

    /// Sends `schedule` now and waits until nothing of it is left to make.
    async fn sent(&self, schedule: Uuid) -> Uuid {
        let run = self.send(schedule).await;
        self.over(run).await;
        run
    }

    fn h(&self) -> &Harness {
        &self.w.h
    }

    /// One value of a query with the tenant and `id`.
    async fn one<T>(&self, sql: &'static str, id: Uuid) -> T
    where
        T: for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send + Unpin,
    {
        let mut admin = self.h().tdb.admin().await;
        sqlx::query_scalar(sql)
            .bind(self.h().b.uuid())
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// Waits until `sql` is true for `id`, bringing forward what waits for its next try.
    async fn until(&self, sql: &'static str, id: Uuid, why: &str) {
        for _ in 0..300 {
            let found: Option<Option<bool>> = sqlx::query_scalar(sql)
                .bind(self.h().b.uuid())
                .bind(id)
                .fetch_optional(&mut self.h().tdb.admin().await)
                .await
                .unwrap();
            if found.flatten() == Some(true) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let rows: Vec<Value> = sqlx::query_scalar(
            "SELECT jsonb_build_object('run', to_jsonb(r), 'deliveries', (SELECT jsonb_agg(to_jsonb(d) - 'fingerprint') \
             FROM report_delivery d WHERE d.run_id = r.id)) FROM report_schedule_run r WHERE r.tenant_id = $1",
        )
        .bind(self.h().b.uuid())
        .fetch_all(&mut self.h().tdb.admin().await)
        .await
        .unwrap();
        panic!("never: {why}\n{}", serde_json::to_string_pretty(&rows).unwrap());
    }

    async fn over(&self, run: Uuid) {
        let sql = "SELECT NOT going FROM report_schedule_run WHERE tenant_id = $1 AND id = $2";
        self.until(sql, run, "the run ends").await;
    }

    /// What kn-notify was asked for, by whom it goes to, in order.
    fn posted(&self) -> Vec<Value> {
        std::mem::take(&mut self.room.lock().unwrap().sent)
    }

    /// The rows of `run` as the owner is served them.
    async fn rows(&self, run: Uuid) -> Vec<Value> {
        let path = format!("{DELIVERIES}?filter[run]={run}");
        let (status, body) = self.w.call(self.w.owner, None, Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["attributes"].clone())
            .collect()
    }

    async fn run(&self, run: Uuid) -> Value {
        let (status, body) = self
            .w
            .call(self.w.owner, None, Method::GET, &format!("{RUNS}/{run}"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"]["attributes"].clone()
    }

    /// Runs the settling of everything that is under way now.
    async fn settles(&self, run: Uuid) {
        for _ in 0..4 {
            self.h().execute(
                "UPDATE job_queue SET run_at = now() WHERE tenant_id = $1 AND kind = 'core.report.settle' AND $2 = $2",
                self.h().b.uuid(),
                run,
            )
            .await;
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let sql =
            "SELECT NOT EXISTS (SELECT 1 FROM report_delivery WHERE tenant_id = $1 AND run_id = $2 AND NOT settled)";
        self.until(sql, run, "the run settles").await;
    }

    async fn status_of(&self, user: Uuid, status: &str) {
        let change = json!({"status": status});
        self.h()
            .write_user(&self.h().b, &PLATFORM, Some(user), change)
            .await
            .unwrap();
    }
}

impl World {
    /// [`VISITS`], and its records.
    async fn visits(&self) {
        let (h, t) = (&self.h, &self.h.b);
        let mut body = definition(VISITS, json!([{"name": "title", "type": "STRING"}]));
        body["data"]["attributes"]["displayField"] = json!("title");
        body["data"]["attributes"]["idPrefix"] = json!("srv");
        body["data"]["attributes"]["treeScope"] = json!("node");
        let path = definitions_path(t, None);
        let (status, answer) = h.call(Method::POST, &path, t, Some(t.admin), Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        let visits = h.collection_id(t, VISITS).await;
        for name in ["Report authors", "Report readers"] {
            let profile = h.profile(t, name).await;
            let grant = json!({"profileId": profile, "collectionId": visits, "canRead": true});
            let (status, answer) = h.post(t, t.admin, "profile-object-permissions", grant).await;
            assert_eq!(status, StatusCode::CREATED, "{answer}");
        }
        for (place, node) in [t.uuid(), self.tree.north, self.tree.north_1, self.tree.south]
            .into_iter()
            .enumerate()
        {
            for _ in 0..AT[place] {
                self.visit(node).await;
            }
        }
        for user in [self.owner, self.reader] {
            let mut reads = false;
            for _ in 0..200 {
                let path = format!("/{}/api/me/permissions", t.slug);
                let (_, body) = h.get(&path, t, user).await;
                reads = body["data"]["attributes"]["objectPermissions"][VISITS]["canRead"] == true;
                if reads {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(reads);
        }
    }

    /// One more record at `node`.
    async fn visit(&self, node: Uuid) {
        let schema = self.h.scope(&self.h.b).await.data_schema().as_str().to_owned();
        let sql = format!(
            "SET session_replication_role = replica; INSERT INTO \"{schema}\".{VISITS} \
             (id, tenant_id, org_node_id, created_at, updated_at, title) \
             VALUES ('{}', '{}', '{node}', now(), now(), 'a visit');",
            Uuid::now_v7(),
            self.h.b.uuid()
        );
        self.h.tdb.try_as_superuser(&sql).await.unwrap();
    }
}

fn user(id: Uuid) -> Value {
    json!({"kind": "user", "id": id})
}

fn node(id: Uuid) -> Value {
    json!({"kind": "node", "id": id, "includeBelow": true})
}

/// The one figure of a message.
fn figure(sent: &Value) -> &Value {
    &sent["variables"]["figures"][0]["value"]
}

/// The message to `user`.
fn to(sent: &[Value], user: Uuid) -> &Value {
    sent.iter()
        .find(|one| one["recipient"] == json!(user))
        .unwrap_or_else(|| panic!("nothing to {user}: {sent:?}"))
}
