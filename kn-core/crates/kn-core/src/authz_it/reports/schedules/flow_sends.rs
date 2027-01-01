//! The flow tool `report.send` (kn-dev spec p11/07 R17, R17a, R17b): whose figures go, what the flow
//! learns, and what ends them.

use super::super::super::documents::{error_name, run_flow};
use super::*;

/// The address of [`World::owner`], for a flow's `runAs`.
const OWNER: &str = "sr-owner@tenant-b.example.com";

/// The ids a flow names `users` by.
fn people(users: &[Uuid]) -> Vec<String> {
    let prefix = kn_wire_id::Prefix::parse("usr").unwrap();
    users.iter().map(|user| kn_wire_id::encode(prefix, *user)).collect()
}

impl Post {
    /// The report of the workspace `name`, over [`VISITS`].
    async fn ours(&self, name: &str) -> String {
        let id = self.w.saved(name, visits()).await;
        let sql = "UPDATE report SET owner_id = NULL WHERE tenant_id = $1 AND id = $2";
        let row = crate::testing::parse_any(&id).unwrap();
        self.h().execute(sql, self.h().b.uuid(), row).await;
        id
    }

    /// The id of the flow `name`, which sends with `parameters` and runs as `run_as`. The administrator
    /// saves it, so a flow that names someone is saved before [`Self::copiers`]: their seeded profile,
    /// which may not send copies, no longer covers that person's then.
    async fn flow(&self, name: &str, run_as: Option<&str>, parameters: Value) -> String {
        let t = &self.h().b;
        let definition = json!({"startAt": "Send", "states": {"Send": {"type": "task", "tool": "report.send",
            "parameters": parameters, "retry": [], "resultPath": "$.sent", "end": true}}});
        let body = json!({"name": name, "displayName": name, "trigger": {"type": "manual", "config": {}},
            "runAs": run_as, "definition": definition, "active": true});
        let (status, body) = self.h().post(t, t.admin, "flows", body).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        id_in(&body)
    }

    /// [`World::owner`] may start flows: what they start by hand runs as them. A launch names its
    /// starter, so it needs to read users too.
    async fn starters(&self) {
        let (h, t) = (self.h(), &self.h().b);
        self.w.grant("Report authors", "MANAGE_WORKFLOWS").await;
        let profile = h.profile(t, "Report authors").await;
        let users = h.collection_id(t, "users").await;
        let grant = json!({"profileId": profile, "collectionId": users, "canRead": true});
        let (status, body) = h.post(t, t.admin, "profile-object-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let path = format!("/{}/api/me/permissions", t.slug);
        for _ in 0..200 {
            let (_, body) = h.get(&path, t, self.w.owner).await;
            if body["data"]["attributes"]["objectPermissions"]["users"]["canRead"] == true {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the owner never came to read users");
    }

    /// Whoever starts flows may send copies too.
    async fn copiers(&self) {
        self.w.grant("Report authors", "SEND_REPORT_COPIES").await;
        self.w.holds(self.w.owner, "SEND_REPORT_COPIES", true).await;
    }

    /// Runs `flow`, which `user` starts: the flow's run, and the one that sends.
    async fn launched(&self, flow: &str, user: Uuid) -> (Value, Uuid) {
        let ended = run_flow(self.h(), flow, user, json!({})).await;
        assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
        let sql = "SELECT id FROM report_schedule_run WHERE tenant_id = $1 AND sender_id IS NOT NULL AND $2 = $2 \
                   ORDER BY created_at DESC, id DESC LIMIT 1";
        let run = self.one(sql, Uuid::nil()).await;
        (ended, run)
    }

    /// Nothing of a report is made before [`Self::let_go`].
    async fn held(&self) {
        self.h()
            .tdb
            .try_as_superuser(
                "CREATE FUNCTION kn_test_hold() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
                 IF NEW.kind = 'core.report.deliver' THEN NEW.run_at := now() + interval '1 hour'; END IF; \
                 RETURN NEW; END $$; \
                 CREATE TRIGGER kn_test_hold BEFORE INSERT ON job_queue FOR EACH ROW EXECUTE FUNCTION kn_test_hold();",
            )
            .await
            .unwrap();
    }

    async fn let_go(&self) {
        self.h()
            .tdb
            .try_as_superuser(
                "DROP TRIGGER kn_test_hold ON job_queue; \
                 UPDATE job_queue SET run_at = now() WHERE kind = 'core.report.deliver';",
            )
            .await
            .unwrap();
    }
}

/// Each gets their own figures. The flow hears that it began, and nothing of who can open the report,
/// who stopped it or whether it went; the one it runs as is told what any owner of a schedule is.
#[sqlx::test(migrations = false)]
async fn the_flow_learns_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let w = &p.w;
    p.starters().await;
    p.ours("rounds").await;
    let parameters =
        json!({"report": "rounds", "recipients": people(&[w.owner, w.reader, w.portal]), "channels": ["email"]});
    let flow = p.flow("weekly-rounds", Some(OWNER), parameters).await;
    let (ended, run) = p.launched(&flow, w.owner).await;
    let said = &ended["output"]["sent"];
    assert_eq!(*said, json!({"run": run}), "{ended}");
    p.over(run).await;
    let sent = p.posted();
    // A portal user opens no report of the workspace: theirs is not sent, and the flow is not told.
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(figure(to(&sent, w.owner)), "10", "{sent:?}");
    assert!(to(&sent, w.reader)["variables"].get("copyOf").is_none(), "{sent:?}");
    // A person's own stop is by the flow, and it cannot be read from the run either.
    let served = p.run(run).await;
    assert_eq!(
        (&served["status"], &served["flow"], &served["recipients"]),
        (&json!("done"), &json!("weekly-rounds"), &json!(3)),
        "{served}"
    );
    for row in p.rows(run).await {
        assert!(row["status"] != "failed" && row["reason"] != "conditionNotMet", "{row}");
    }
    let t = &w.h.b;
    let (status, _) = w.call(t.admin, None, Method::GET, &format!("{RUNS}/{run}"), None).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "the run is its person's, not an administrator's"
    );

    // Whoever it does not run as by name has agreed to no copy, and nobody holds the permission at first.
    let copy = json!({"report": "rounds", "recipients": people(&[w.reader]), "data": "copy"});
    let named = p.flow("copies-named", Some(OWNER), copy.clone()).await;
    let ended = run_flow(p.h(), &named, w.owner, json!({})).await;
    assert_eq!(error_name(&ended), "Report.Forbidden", "{ended}");
    p.copiers().await;
    let (_, run) = p.launched(&named, w.owner).await;
    p.over(run).await;
    let sent = p.posted();
    assert_eq!(figure(to(&sent, w.reader)), "10", "the owner's figures: {sent:?}");
    assert_eq!(
        to(&sent, w.reader)["variables"]["copyOf"]["name"],
        "Test User",
        "{sent:?}"
    );
    let unnamed = p.flow("copies-unnamed", None, copy).await;
    let ended = run_flow(p.h(), &unnamed, w.owner, json!({})).await;
    assert_eq!(error_name(&ended), "Report.Forbidden", "{ended}");
}

/// A copy of what was agreed to, and of nothing that the report became since.
#[sqlx::test(migrations = false)]
async fn a_changed_report_sends_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let w = &p.w;
    p.starters().await;
    let report = p.ours("rounds").await;
    let copy = json!({"report": "rounds", "recipients": people(&[w.reader]), "data": "copy"});
    let flow = p.flow("copies", Some(OWNER), copy).await;
    p.copiers().await;
    p.held().await;
    let (_, run) = p.launched(&flow, w.owner).await;
    let row = crate::testing::parse_any(&report).unwrap();
    let sql = "UPDATE report SET definition = jsonb_set(definition, '{datasets,0,title}', '\"All\"') \
               WHERE tenant_id = $1 AND id = $2";
    p.h().execute(sql, p.h().b.uuid(), row).await;
    p.let_go().await;
    p.over(run).await;
    assert!(p.posted().iter().all(|one| one["templateKey"] != "report.delivery"));
    let served = p.run(run).await;
    assert_eq!(
        (&served["status"], &served["reason"]),
        (&json!("skipped"), &json!("reportChanged")),
        "{served}"
    );
    // The next run of the flow agrees to what the report is now.
    let (_, run) = p.launched(&flow, w.owner).await;
    p.over(run).await;
    assert_eq!(p.posted().len(), 1);
}

/// Who stops it gets neither the next one nor the file of the last, and it holds for a flow of that
/// name that is made again.
#[sqlx::test(migrations = false)]
async fn a_file_is_refused_after_a_stop(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let w = &p.w;
    p.starters().await;
    p.ours("rounds").await;
    let parameters = json!({"report": "rounds", "recipients": people(&[w.reader, w.owner]), "channels": ["email"],
        "attach": [{"format": "csv"}]});
    let flow = p.flow("rounds-mail", Some(OWNER), parameters.clone()).await;
    let (_, run) = p.launched(&flow, w.owner).await;
    p.over(run).await;
    let sent = p.posted();
    let id: Uuid = to(&sent, w.reader)["idempotencyKey"].as_str().unwrap().parse().unwrap();
    assert_eq!(p.file(Some(TOKEN), id, "csv", Some(w.reader)).await.0, StatusCode::OK);
    let (status, body) = w.call(w.reader, None, Method::GET, SUBSCRIPTIONS, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let row = &body["data"][0];
    assert_eq!(
        (
            &row["attributes"]["flow"],
            &row["attributes"]["cron"],
            &row["attributes"]["stopped"]
        ),
        (&json!("rounds-mail"), &Value::Null, &json!(false)),
        "{body}"
    );
    let sender: Uuid = row["id"].as_str().unwrap().parse().unwrap();
    let stop = json!({"tenantId": w.h.b.uuid(), "scheduleId": sender, "userId": w.reader});
    assert_eq!(p.stop(Some(TOKEN), stop).await, StatusCode::NO_CONTENT);
    assert_eq!(
        p.file(Some(TOKEN), id, "csv", Some(w.reader)).await.0,
        StatusCode::NOT_FOUND,
        "one on its way too"
    );
    let path = format!("flows/{flow}");
    let t = &w.h.b;
    let (status, body) = w.call(t.admin, None, Method::DELETE, &path, None).await;
    assert!(status.is_success(), "{status}: {body}");
    // Made again, it runs as someone else.
    let flow = p.flow("rounds-mail", None, parameters).await;
    let (_, run) = p.launched(&flow, t.admin).await;
    p.over(run).await;
    let sent = p.posted();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["recipient"], json!(w.owner));
}

/// What flows send is counted for the workspace, and not against the person they run as.
#[sqlx::test(migrations = false)]
async fn counted_apart(pool: PgPoolOptions, connect: PgConnectOptions) {
    let limits = [
        ("reports.flow.max-sends-per-day", "2"),
        ("reports.schedules.max-runs-per-day", "1"),
    ];
    let p = Post::with(pool, connect, &limits).await;
    let w = &p.w;
    p.starters().await;
    p.ours("rounds").await;
    let parameters = json!({"report": "rounds", "recipients": people(&[w.owner]), "channels": ["email"]});
    let flow = p.flow("rounds-mail", Some(OWNER), parameters).await;
    for _ in 0..2 {
        let (_, run) = p.launched(&flow, w.owner).await;
        p.over(run).await;
    }
    let ended = run_flow(p.h(), &flow, w.owner, json!({})).await;
    assert_eq!(error_name(&ended), "Report.LimitReached", "{ended}");
    let schedule = p.scheduled(json!({})).await;
    p.sent(schedule).await;
    assert_eq!(p.posted().len(), 3, "the owner's own one still goes");
}

/// A run reads at its node, as its person there. One with no person reads nothing, one that an
/// assistant started sends nothing, and a step that does not commit has sent nothing.
#[sqlx::test(migrations = false)]
async fn who_it_runs_as(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let w = &p.w;
    p.starters().await;
    p.ours("rounds").await;
    let sends = json!({"report": "rounds", "recipients": people(&[w.owner]), "channels": ["email"]});
    let flow: Uuid = crate::testing::parse_any(&p.flow("rounds-mail", Some(OWNER), sends.clone()).await).unwrap();
    let (records, _) = super::super::super::run_identity::state(p.h()).await;
    let [(_, run), (_, send)] = crate::reports::report_tools::tools(&records, &Arc::default());
    let scope = p.h().scope(&p.h().b).await;
    let mut tx = p
        .h()
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let north = w.north[&w.owner];
    let now = jiff::Timestamp::now();
    let context = kn_jobs::NodeContext::narrowed(&mut tx, north.node, Some(north.assignment), now).await;
    tx.rollback().await.unwrap();
    let asks = json!({"report": "rounds"});
    // The same step each time, as an attempt that is made again has.
    let call = |parameters, actor, actor_via, context| core_flow_runs::ToolCall {
        tenant: &scope,
        run_id: Uuid::nil(),
        step_id: Uuid::nil(),
        call_id: Uuid::nil(),
        flow_id: Some(flow),
        record: None,
        deadline: tokio::time::Instant::now() + Duration::from_secs(30),
        root_run_id: Uuid::nil(),
        actor,
        parameters,
        written: Some(parameters),
        context,
        actor_via,
    };
    let at_root = kn_db::NodeBinding::root("test");

    let prepared = run
        .prepare(call(&asks, Some(w.owner), None, Some(context.unwrap())))
        .await;
    let mut tx = p.h().db.begin_tenant(&scope, at_root).await.unwrap();
    let answer = prepared.ok().unwrap().call(&mut tx).await.ok().unwrap();
    tx.rollback().await.unwrap();
    let count = &answer.output["datasets"]["visits"]["total"]["count"];
    assert_eq!(*count, json!(AT[1] + AT[2]), "{}", answer.output);

    for (tool, parameters) in [(&run, &asks), (&send, &sends)] {
        let error = tool.prepare(call(parameters, None, None, None)).await.err().unwrap();
        assert_eq!(error.name, "Record.ActorUnavailable", "{error:?}");
    }
    let assistant = Some(Uuid::now_v7());
    let error = send.prepare(call(&sends, Some(w.owner), assistant, None)).await;
    assert_eq!(error.err().unwrap().name, "Report.Forbidden");

    let runs = "SELECT count(*) FROM report_schedule_run WHERE tenant_id = $1 AND $2 = $2";
    for commits in [false, true] {
        let prepared = send.prepare(call(&sends, Some(w.owner), None, None)).await;
        let prepared = prepared.unwrap_or_else(|error| panic!("{error:?}"));
        let mut tx = p.h().db.begin_tenant(&scope, at_root).await.unwrap();
        assert!(prepared.call(&mut tx).await.is_ok());
        if commits {
            tx.commit().await.unwrap();
        } else {
            tx.rollback().await.unwrap();
        }
        let begun: i64 = p.one(runs, Uuid::nil()).await;
        assert_eq!(begun, i64::from(commits));
    }
}
