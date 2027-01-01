//! Figures from the owner's own access for others (kn-dev spec p11/06 R21 to R26).

use super::super::super::apis::audited;
use super::*;

const SEND: &str = "SEND_REPORT_COPIES";

fn address(address: &str) -> Value {
    json!({"kind": "address", "address": address})
}

/// A copy of `more` to the reader and the editor, confirmed.
fn copy(w: &World, more: &Value) -> Value {
    let mut all = json!({"data": "copy", "confirmed": true, "recipients": [user(w.reader), user(w.editor)]});
    for (name, value) in more.as_object().unwrap() {
        all[name] = value.clone();
    }
    all
}

impl Post {
    async fn copies(&self) {
        self.w.grant("Report authors", SEND).await;
        self.w.holds(self.w.owner, SEND, true).await;
    }
}

/// R21 to R24: one permission, one confirmation, and everyone gets the owner's figures, saying whose.
#[sqlx::test(migrations = false)]
async fn a_copy_is_the_owners(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let w = &p.w;
    let (status, body) = p.create(w.owner, copy(w, &json!({}))).await;
    assert_eq!(
        (status, &body["errors"][0]["meta"]["permission"]),
        (StatusCode::FORBIDDEN, &json!(SEND)),
        "{body}"
    );
    p.copies().await;
    let unsaid = json!({"data": "copy", "recipients": [user(w.reader)]});
    let (status, body) = p.create(w.owner, unsaid).await;
    assert_eq!(
        (status, &body["errors"][0]["code"]),
        (StatusCode::CONFLICT, &json!("REPORT_COPY_UNCONFIRMED")),
        "{body}"
    );
    let schedule = p
        .scheduled(copy(
            w,
            &json!({"channels": ["email", "in-app"], "attach": [{"format": "csv"}],
            "recipients": [node(w.tree.north), user(w.editor)]}),
        ))
        .await;
    let run = p.sent(schedule).await;
    let sent = p.posted();
    assert_eq!(sent.len(), 5, "who works there, and the editor once: {sent:?}");
    for one in &sent {
        assert_eq!(figure(one), "10", "{one}");
        let of = &one["variables"]["copyOf"];
        assert_eq!((&of["name"], &of["people"]), (&json!("Test User"), &json!(5)), "{one}");
        assert_eq!(one["unlisted"], false, "{one}");
        assert_eq!(one["attachments"][0]["part"], "csv", "{one}");
    }
    // Who cannot open the report gets a mail, and whom to ask.
    let editor = to(&sent, w.editor);
    assert_eq!(editor["channels"], json!(["email"]), "{editor}");
    assert_eq!(editor["variables"]["ask"], "Test User", "{editor}");
    assert!(
        editor["variables"].get("address").is_none() && editor.get("params").is_none(),
        "{editor}"
    );
    let reader = to(&sent, w.reader);
    assert!(
        reader["variables"]["address"].is_string() && reader["params"]["id"].is_string(),
        "{reader}"
    );
    // The one file, for each of them while it may go.
    let id: Uuid = editor["idempotencyKey"].as_str().unwrap().parse().unwrap();
    let (status, _, bytes) = p.file(Some(TOKEN), id, "csv", Some(w.editor)).await;
    assert!(
        status == StatusCode::OK && String::from_utf8_lossy(&bytes).contains("10"),
        "{status}"
    );
    assert_eq!(
        p.file(Some(TOKEN), id, "csv", Some(w.reader)).await.0,
        StatusCode::NOT_FOUND
    );
    // Its owner sees what became of each.
    let rows = p.rows(run).await;
    assert!(rows.iter().all(|row| row["status"] == "sent"), "{rows:?}");
    p.settles(run).await;
    let t = &w.h.b;
    let agreed = audited(&w.h, t, "report.copy-scheduled", 1).await;
    assert_eq!(agreed.len(), 1);
    assert_eq!(
        (&agreed[0]["people"], &agreed[0]["groups"], &agreed[0]["domains"]),
        (&json!(1), &json!(1), &json!([])),
        "{agreed:?}"
    );
    let went = audited(&w.h, t, "report.copy-sent", 1).await;
    assert_eq!(
        (&went[0]["people"], &went[0]["addresses"]),
        (&json!(5), &json!(0)),
        "{went:?}"
    );
}

/// R23: what was agreed to is what goes. Anyone's change of the report stops it until its owner looks.
#[sqlx::test(migrations = false)]
async fn a_change_needs_a_new_yes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let w = &p.w;
    p.copies().await;
    let schedule = p.scheduled(copy(w, &json!({"attach": [{"format": "csv"}]}))).await;
    p.sent(schedule).await;
    let id: Uuid = to(&p.posted(), w.reader)["idempotencyKey"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(p.file(Some(TOKEN), id, "csv", Some(w.reader)).await.0, StatusCode::OK);
    let mut definition = visits();
    definition["datasets"][0]["title"] = json!("All visits");
    let change = json!({"data": {"type": REPORTS, "id": p.report, "attributes": {"definition": definition}}});
    let (status, body) = w
        .call(
            w.owner,
            None,
            Method::PATCH,
            &format!("{REPORTS}/{}", p.report),
            Some(change),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        p.file(Some(TOKEN), id, "csv", Some(w.reader)).await.0,
        StatusCode::NOT_FOUND,
        "one on its way too"
    );
    let run = p.sent(schedule).await;
    assert!(p.posted().iter().all(|one| one["templateKey"] != "report.delivery"));
    assert_eq!(
        (&p.run(run).await["status"], &p.run(run).await["reason"]),
        (&json!("skipped"), &json!("reportChanged"))
    );
    assert_eq!(p.schedule(schedule).await["pausedReason"], "copyChanged");
    let (status, body) = p.start(schedule).await;
    assert_eq!(
        (status, &body["errors"][0]["code"]),
        (StatusCode::CONFLICT, &json!("REPORT_COPY_UNCONFIRMED")),
        "{body}"
    );
    let (status, body) = p.change(schedule, json!({"active": true})).await;
    assert_eq!(
        (status, &body["errors"][0]["code"]),
        (StatusCode::CONFLICT, &json!("REPORT_COPY_UNCONFIRMED")),
        "{body}"
    );
    let (status, body) = p.change(schedule, json!({"active": true, "confirmed": true})).await;
    assert_eq!(
        (status, &body["data"]["attributes"]["active"]),
        (StatusCode::OK, &json!(true)),
        "{body}"
    );
    p.sent(schedule).await;
    let sent = p.posted();
    assert_eq!(
        sent.iter()
            .filter(|one| one["templateKey"] == "report.delivery")
            .count(),
        2,
        "{sent:?}"
    );

    // Another recipient is another thing to agree to.
    let more = json!({"recipients": [user(w.reader), user(w.editor), user(w.portal)]});
    let (status, body) = p.change(schedule, more).await;
    assert_eq!(
        (status, &body["errors"][0]["code"]),
        (StatusCode::CONFLICT, &json!("REPORT_COPY_UNCONFIRMED")),
        "{body}"
    );

    // And without the permission none goes, whatever was agreed.
    w.h.execute(
        "DELETE FROM profile_system_permission WHERE tenant_id = $1 AND permission_name = 'SEND_REPORT_COPIES' AND $2 = $2",
        w.h.b.uuid(),
        schedule,
    )
    .await;
    w.grant("Report readers", "CREATE_REPORTS").await;
    w.holds(w.owner, SEND, false).await;
    p.sent(schedule).await;
    assert!(p.posted().iter().all(|one| one["templateKey"] != "report.delivery"));
    assert_eq!(p.schedule(schedule).await["pausedReason"], "noPermission");
}

/// R23: a run sends what its owner had agreed to when it began, or nothing.
#[sqlx::test(migrations = false)]
async fn a_run_keeps_its_terms(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let w = &p.w;
    p.copies().await;
    let waits = async |schedule: Uuid| {
        // The hour's budget is spent, so its messages wait.
        p.room.lock().unwrap().spent = usize::MAX;
        let run = p.send(schedule).await;
        // Each of them: one that is being handed over just now would still go.
        let sql = "SELECT count(*) > 0 AND bool_and(not_before IS NOT NULL AND job_id IS NULL) \
                   FROM report_delivery WHERE tenant_id = $1 AND run_id = $2";
        p.until(sql, run, "its messages wait").await;
        run
    };
    let ends = async |run: Uuid| {
        p.room.lock().unwrap().spent = 0;
        for _ in 0..100 {
            p.hurry().await;
            if p.one::<bool>(
                "SELECT NOT going FROM report_schedule_run WHERE tenant_id = $1 AND id = $2",
                run,
            )
            .await
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        p.over(run).await;
        p.posted()
    };

    // Everyone's own figures, made into a copy of the owner's on the way.
    let schedule = p.scheduled(json!({"recipients": [user(w.reader)]})).await;
    let run = waits(schedule).await;
    let (status, body) = p.change(schedule, copy(w, &json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        ends(run).await,
        Vec::<Value>::new(),
        "nothing of the run that was for own figures"
    );

    // A copy agreed to anew on the way: what was read for the old one stays here.
    let run = waits(schedule).await;
    let (status, body) = p
        .change(schedule, json!({"attach": [{"format": "csv"}], "confirmed": true}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        ends(run).await,
        Vec::<Value>::new(),
        "nothing of the copy they agreed to before"
    );
    p.sent(schedule).await;
    assert_eq!(p.posted().len(), 2, "and the next goes as it is now");
}

/// R25: an address outside goes only to a domain that is listed, is stopped by itself and is not kept.
#[sqlx::test(migrations = false)]
async fn outside_addresses(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let w = &p.w;
    p.copies().await;
    let outside = json!([address("Ann@partner.example"), address("bob@partner.example")]);
    let all = copy(w, &json!({"recipients": outside, "attach": [{"format": "csv"}]}));
    let (status, body) = p.create(w.owner, all.clone()).await;
    assert_eq!(
        (status, &body["errors"][0]["code"]),
        (StatusCode::BAD_REQUEST, &json!("reportCopyDomain")),
        "{body}"
    );
    w.setting("reports.copies.allowed-domains", json!(["partner.example"]))
        .await;
    let mut own = all.clone();
    own["data"] = json!("own");
    own.as_object_mut().unwrap().remove("confirmed");
    let (status, body) = p.create(w.owner, own).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "own figures have no place there: {body}"
    );
    let schedule = p.scheduled(all).await;
    let run = p.sent(schedule).await;
    let sent = p.posted();
    let first = sent
        .iter()
        .find(|one| one["address"] == "ann@partner.example")
        .unwrap_or_else(|| panic!("{sent:?}"));
    assert!(
        first.get("recipient").is_none() && first.get("channels").is_none(),
        "{first}"
    );
    assert!(
        first["variables"].get("address").is_none() && first["variables"]["ask"].is_string(),
        "{first}"
    );
    assert_eq!(first["stop"]["id"], json!(schedule), "{first}");
    let id: Uuid = first["idempotencyKey"].as_str().unwrap().parse().unwrap();
    assert_eq!(p.file(Some(TOKEN), id, "csv", None).await.0, StatusCode::OK);
    p.settles(run).await;
    let names: Vec<Value> = p.rows(run).await.iter().map(|row| row["name"].clone()).collect();
    assert_eq!(names, ["a…@partner.example", "b…@partner.example"]);
    assert_eq!(p.file(Some(TOKEN), id, "csv", None).await.0, StatusCode::NOT_FOUND);
    let went = audited(&w.h, &w.h.b, "report.copy-sent", 1).await;
    assert_eq!(
        (&went[0]["addresses"], &went[0]["domains"]),
        (&json!(2), &json!(["partner.example"])),
        "{went:?}"
    );

    let stop = json!({"tenantId": w.h.b.uuid(), "scheduleId": schedule, "address": "ann@partner.example"});
    assert_eq!(p.stop(Some(TOKEN), stop).await, StatusCode::NO_CONTENT);
    let run = p.sent(schedule).await;
    let sent = p.posted();
    assert_eq!(
        (sent.len(), &sent[0]["address"]),
        (1, &json!("bob@partner.example")),
        "{sent:?}"
    );
    assert_eq!(p.rows(run).await[0]["reason"], "stopped");
    let kept: i64 = p
        .one(
            "SELECT count(*) FROM report_delivery_stop x WHERE x.tenant_id = $1 AND x.schedule_id = $2 \
            AND to_jsonb(x)::text NOT LIKE '%ann@%'",
            schedule,
        )
        .await;
    assert_eq!(kept, 1);
    // A domain that is taken off the list.
    w.h.execute("UPDATE setting_value SET value = '[]' WHERE tenant_id = $1 AND key = 'reports.copies.allowed-domains' AND $2 = $2",
        w.h.b.uuid(), schedule).await;
    w.setting("reports.ai.max-requests-per-user-per-hour", json!(7)).await;
    let run = p.sent(schedule).await;
    assert!(p.posted().iter().all(|one| one["templateKey"] != "report.delivery"));
    assert_eq!(p.rows(run).await[1]["reason"], "mailRefused");
}

/// R26: a channel gets a copy's figures, or of everyone's own only the title.
#[sqlx::test(migrations = false)]
async fn chat_channels(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let w = &p.w;
    let team = json!({"kind": "chat", "target": "team"});
    let own = json!({"recipients": [team]});
    let (status, body) = p.create(w.owner, own.clone()).await;
    assert_eq!(
        (status, &body["errors"][0]["code"]),
        (StatusCode::BAD_REQUEST, &json!("reportScheduleRecipient")),
        "{body}"
    );
    w.h.execute(
        "INSERT INTO channel_provider (id, tenant_id, name, channel, kind, connector, operation, targets, updated_at) \
         VALUES ($2, $1, 'team-chat', 'chat', 'connector', 'chat', 'post', '{\"team\": \"C1\"}', now())",
        w.h.b.uuid(),
        Uuid::now_v7(),
    )
    .await;
    let (status, body) = w.call(w.owner, None, Method::GET, "report-options", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let offered = &body["data"]["attributes"]["delivery"];
    assert_eq!(
        (&offered["chat"], &offered["others"], &offered["copies"]),
        (&json!(["team"]), &json!(true), &json!(false)),
        "{offered}"
    );
    let schedule = p.scheduled(own).await;
    p.sent(schedule).await;
    let sent = p.posted();
    assert_eq!((sent.len(), &sent[0]["target"]), (1, &json!("team")), "{sent:?}");
    let said: BTreeSet<&str> = sent[0]["variables"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(said, BTreeSet::from(["address", "report"]), "{sent:?}");
    assert!(sent[0].get("stop").is_none(), "{sent:?}");
    // Nor what was crossed, which is a figure of its owner.
    let crossed = json!({"dataset": "visits", "value": "count", "of": "total", "is": "above", "amount": "5"});
    let schedule = p.scheduled(json!({"recipients": [team], "condition": crossed})).await;
    p.sent(schedule).await;
    let sent = p.posted();
    let said: BTreeSet<&String> = sent[0]["variables"].as_object().unwrap().keys().collect();
    assert_eq!(
        said,
        BTreeSet::from([&"address".to_owned(), &"report".to_owned()]),
        "{sent:?}"
    );
    p.copies().await;
    let schedule = p
        .scheduled(copy(w, &json!({"recipients": [team], "attach": [{"format": "csv"}]})))
        .await;
    p.sent(schedule).await;
    let sent = p.posted();
    assert_eq!(figure(&sent[0]), "10", "{sent:?}");
    assert!(
        sent[0].get("attachments").is_none() && sent[0]["variables"].get("files").is_none(),
        "{sent:?}"
    );
}
