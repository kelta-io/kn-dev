//! Everyone's own figures (kn-dev spec p11/06 R1 to R20, R28 to R33).

use super::super::super::apis::audited;
use super::*;

/// R2, R3, R4, R9, R11, R13, R17: one run reaches each person once, in the place that named them,
/// with what they see there; its owner learns what became of their own message alone.
#[sqlx::test(migrations = false)]
async fn each_gets_their_own(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let w = &p.w;
    // As with a share, a node names who works there, and a portal user is named themself.
    let everyone = json!([user(w.owner), node(w.tree.north), user(w.portal)]);
    // The keeper of the report is told who cannot open it.
    let (status, body) = p
        .create(w.owner, json!({"recipients": [user(w.owner), user(w.editor)]}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], "REPORT_RECIPIENT_CANNOT_OPEN", "{body}");
    assert_eq!(
        body["errors"][0]["meta"]["recipients"].as_array().unwrap().len(),
        1,
        "{body}"
    );

    let schedule = p
        .scheduled(json!({"channels": ["email", "in-app"], "recipients": everyone}))
        .await;
    let run = p.sent(schedule).await;
    let sent = p.posted();
    assert_eq!(sent.len(), 3, "the owner, the reader and the portal user: {sent:#?}");
    let own = to(&sent, w.owner);
    assert_eq!(figure(own), "10", "{own}");
    assert_eq!(own["templateKey"], "report.delivery", "{own}");
    assert_eq!(own["purpose"], "report-delivery", "{own}");
    assert_eq!(own["channels"], json!(["email", "in-app"]), "{own}");
    assert_eq!(own["stop"], json!({"kind": "report-schedule", "id": schedule}), "{own}");
    assert_eq!(own["unlisted"], false, "{own}");
    assert_eq!(own["variables"]["report"], "visits", "{own}");
    assert!(own["variables"].get("place").is_none(), "{own}");
    let link = own["variables"]["address"].as_str().unwrap();
    assert!(
        link.starts_with(&format!("https://platform.example.test/{}/app/reports/", w.h.b.slug)),
        "{own}"
    );
    // Read at north, with its branch, and not at the root.
    let reader = to(&sent, w.reader);
    assert_eq!(figure(reader), "5", "{reader}");
    assert_eq!(reader["variables"]["place"], "North", "{reader}");
    assert_eq!(reader["unlisted"], true, "{reader}");
    // A portal user gets the title and the button.
    let portal = to(&sent, w.portal);
    assert!(portal["variables"].get("figures").is_none(), "{portal}");
    assert!(portal["variables"]["address"].is_string(), "{portal}");

    assert_eq!(p.run(run).await["status"], "done");
    let rows = p.rows(run).await;
    assert_eq!(rows.len(), 6, "three more work at north: {rows:?}");
    assert_eq!(
        (&rows[0]["status"], rows[0]["channels"].as_array().unwrap().len()),
        (&json!("sent"), 2),
        "{rows:?}"
    );
    // Three cannot open it, and the keeper of the report may know.
    let others: Vec<(&Value, &Value)> = rows[1..].iter().map(|row| (&row["status"], &row["reason"])).collect();
    assert_eq!(
        others
            .iter()
            .filter(|row| **row == (&json!("handled"), &Value::Null))
            .count(),
        2,
        "{rows:?}"
    );
    assert!(others.contains(&(&json!("notSent"), &json!("noAccess"))), "{rows:?}");
    // Nobody else sees the schedule, its runs or its rows.
    for path in [
        format!("{SCHEDULES}/{schedule}"),
        format!("{RUNS}/{run}"),
        format!("{DELIVERIES}?filter[run]={run}"),
        format!("{RUNS}?filter[schedule]={schedule}"),
    ] {
        let (status, body) = w.call(w.editor, None, Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
    }
    // A portal user makes none.
    let (status, body) = p.create(w.portal, json!({"recipients": [user(w.portal)]})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // Without the permission to share, only to oneself.
    let (status, body) = p
        .create(w.reader, json!({"recipients": [user(w.reader), user(w.owner)]}))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = p.create(w.reader, json!({"recipients": [user(w.reader)]})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// R3: a profile's people are looked up when it runs.
#[sqlx::test(migrations = false)]
async fn a_profile_is_read_at_run_time(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let w = &p.w;
    let readers = json!({"kind": "profile", "id": p.readers_wire});
    let schedule = p.scheduled(json!({"recipients": [readers, user(w.reader)]})).await;
    p.sent(schedule).await;
    let sent = p.posted();
    let people: BTreeSet<&str> = sent.iter().filter_map(|one| one["recipient"].as_str()).collect();
    assert_eq!((sent.len(), people.len()), (2, 2), "each once: {sent:?}");
    // One leaves, another comes.
    let late = w.h.user(&w.h.b, "sr-late@tenant-b.example.com", "Report readers").await;
    p.status_of(w.portal, "INACTIVE").await;
    p.sent(schedule).await;
    let sent = p.posted();
    assert!(sent.iter().any(|one| one["recipient"] == json!(late)), "{sent:?}");
    assert!(sent.iter().all(|one| one["recipient"] != json!(w.portal)), "{sent:?}");
}

/// R8, R10: a message kn-notify took while its answer was lost is not sent again.
#[sqlx::test(migrations = false)]
async fn a_lost_answer_sends_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let schedule = p.scheduled(json!({})).await;
    p.room.lock().unwrap().down = 1;
    let run = p.send(schedule).await;
    p.until("SELECT attempts = 1 AND prepared AND not_before > now() FROM report_delivery WHERE tenant_id = $1 AND run_id = $2",
        run, "a try failed").await;
    // What is said was decided before, whatever happened since.
    p.w.visit(p.w.h.b.uuid()).await;
    p.hurry().await;
    p.over(run).await;
    assert_eq!(p.room.lock().unwrap().calls, 2);
    let sent = p.posted();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(figure(&sent[0]), "10", "{sent:?}");
    assert_eq!(p.rows(run).await[0]["status"], "sent");
    // It is down for good: three tries, and the run failed.
    p.room.lock().unwrap().down = 10;
    let run = p.send(schedule).await;
    for _ in 0..3 {
        p.until(
            "SELECT not_before > now() OR status = 'failed' FROM report_delivery WHERE tenant_id = $1 AND run_id = $2",
            run,
            "a try failed",
        )
        .await;
        p.hurry().await;
    }
    p.over(run).await;
    assert_eq!(p.room.lock().unwrap().calls, 5);
    let rows = p.rows(run).await;
    assert_eq!(
        (&rows[0]["status"], &rows[0]["reason"]),
        (&json!("failed"), &json!("broken")),
        "{rows:?}"
    );
}

/// R11, R15: a mail that came back is a failure; its owner hears of the first, and the fifth in a row
/// stops the schedule.
#[sqlx::test(migrations = false)]
async fn refused_mail_stops_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let w = &p.w;
    let schedule = p.scheduled(json!({"attach": [{"format": "csv"}]})).await;
    let parts = "SELECT count(*) FROM report_delivery_part WHERE tenant_id = $1 AND run_id = $2";
    // One that arrives counts for nothing before.
    let run = p.sent(schedule).await;
    assert_eq!(p.one::<i64>(parts, run).await, 2, "the message and its file");
    p.settles(run).await;
    assert_eq!(p.one::<i64>(parts, run).await, 0, "gone once it arrived");
    assert_eq!(p.rows(run).await[0]["status"], "sent");
    p.posted();
    p.room
        .lock()
        .unwrap()
        .became
        .insert(w.owner.to_string(), ("BOUNCED".into(), json!("no such mailbox")));
    for time in 1..=5 {
        let run = p.sent(schedule).await;
        assert_eq!(p.run(run).await["status"], "done", "{time}");
        p.settles(run).await;
        let rows = p.rows(run).await;
        assert_eq!(
            (&rows[0]["status"], &rows[0]["reason"]),
            (&json!("failed"), &json!("mailRefused")),
            "{rows:?}"
        );
        assert_eq!(p.run(run).await["status"], "failed", "{time}");
        let about = p.noticed(if time < 5 { 1 } else { 2 }).await;
        assert_eq!(about[0], "failed", "{about:?}");
        let served = p.schedule(schedule).await;
        assert_eq!(served["active"], json!(time < 5), "{served}");
    }
    assert_eq!(p.noticed(2).await, ["failed", "failing"]);
    assert_eq!(p.schedule(schedule).await["pausedReason"], "failing");
    let events = audited(&w.h, &w.h.b, "report.delivery-failed", 1).await;
    assert_eq!(events, [json!({"failures": 5, "copy": false})]);
    // Paused: nothing is sent until it is started again, and then it counts anew.
    let (status, body) = p.start(schedule).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, body) = p.change(schedule, json!({"active": true})).await;
    assert_eq!(
        (status, &body["data"]["attributes"]["pausedReason"]),
        (StatusCode::OK, &Value::Null),
        "{body}"
    );
}

/// R7, R10, R13: a condition is judged on each reader's figures; who sees less hears nothing, and the
/// owner cannot tell.
#[sqlx::test(migrations = false)]
async fn conditions_are_each_readers(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let w = &p.w;
    let above = json!({"dataset": "visits", "value": "count", "of": "total", "is": "above", "amount": "5", "repeat": "onChange"});
    let schedule = p
        .scheduled(json!({"condition": above, "recipients": [user(w.owner), node(w.tree.north), user(w.portal)]}))
        .await;
    let run = p.sent(schedule).await;
    let sent = p.posted();
    assert_eq!(sent.len(), 1, "ten at the root, five at north: {sent:?}");
    let because = to(&sent, w.owner)["variables"]["because"].as_str().unwrap();
    assert!(because.contains('5'), "{because}");
    let first = p.rows(run).await;
    assert_eq!(p.run(run).await["conditional"], true);

    // It still holds for the owner, and begins to for the one at north.
    w.visit(w.tree.north).await;
    let run = p.sent(schedule).await;
    let sent = p.posted();
    let people: BTreeSet<&str> = sent.iter().filter_map(|one| one["recipient"].as_str()).collect();
    assert_eq!(
        people,
        BTreeSet::from([w.reader.to_string().as_str(), w.portal.to_string().as_str()]),
        "{sent:?}"
    );
    let second = p.rows(run).await;
    assert_eq!(
        (&second[0]["status"], &second[0]["reason"]),
        (&json!("notSent"), &json!("conditionNotMet")),
        "{second:?}"
    );
    assert_eq!(first[1..], second[1..], "what others got cannot be told from this");
    assert_eq!(p.run(run).await["status"], "done");

    // No longer so for anybody; then so again.
    let (status, body) = p
        .change(schedule, json!({"condition": {"dataset": "visits", "value": "count", "of": "total", "is": "above", "amount": "100", "repeat": "onChange"}}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    p.sent(schedule).await;
    assert!(p.posted().is_empty());
    // A condition the report cannot answer.
    let (status, body) = p
        .change(schedule, json!({"condition": {"dataset": "none", "is": "notEmpty"}}))
        .await;
    assert_eq!(
        (status, &body["errors"][0]["code"]),
        (StatusCode::BAD_REQUEST, &json!("reportScheduleCondition")),
        "{body}"
    );
}

/// R20, R32: over the hour's budget a message waits, and no try is lost; too late, it is not sent.
#[sqlx::test(migrations = false)]
async fn waits_at_the_budget_then_late(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let schedule = p.scheduled(json!({})).await;
    p.room.lock().unwrap().spent = 1;
    let run = p.send(schedule).await;
    let waits = "SELECT attempts = 0 AND not_before > now() FROM report_delivery WHERE tenant_id = $1 AND run_id = $2";
    p.until(waits, run, "it waits").await;
    p.hurry().await;
    p.over(run).await;
    assert_eq!(p.posted().len(), 1);

    p.room.lock().unwrap().spent = 1;
    let run = p.send(schedule).await;
    p.until(waits, run, "it waits again").await;
    p.h()
        .execute(
            "UPDATE report_schedule_run SET created_at = now() - interval '3 hours' WHERE tenant_id = $1 AND id = $2",
            p.h().b.uuid(),
            run,
        )
        .await;
    p.hurry().await;
    p.over(run).await;
    assert!(p.posted().is_empty());
    let rows = p.rows(run).await;
    assert_eq!(
        (&rows[0]["status"], &rows[0]["reason"]),
        (&json!("failed"), &json!("late")),
        "{rows:?}"
    );
    p.settles(run).await;
    assert_eq!(p.noticed(0).await, Vec::<String>::new(), "no fault of the schedule");
}

/// R16, R24: what its owner may no longer do stops it, and what an administrator stopped stays so.
#[sqlx::test(migrations = false)]
async fn a_schedule_pauses_itself(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let (w, t) = (&p.w, &p.w.h.b);
    let schedule = p
        .scheduled(json!({"recipients": [user(w.owner), user(w.reader)]}))
        .await;
    let alone = p.scheduled(json!({})).await;
    // They may no longer share, so no longer send to others.
    w.h.execute(
        "DELETE FROM profile_system_permission WHERE tenant_id = $1 AND permission_name = 'SHARE_REPORTS' AND $2 = $2 \
         AND profile_id IN (SELECT id FROM profile WHERE name = 'Report authors')",
        t.uuid(),
        schedule,
    )
    .await;
    // A change through the API, so that the bundle is compiled again.
    w.grant("Report readers", "CREATE_REPORTS").await;
    w.holds(w.owner, "SHARE_REPORTS", false).await;
    let run = p.sent(schedule).await;
    assert_eq!(p.run(run).await["status"], "skipped");
    assert_eq!(p.schedule(schedule).await["pausedReason"], "noPermission");
    let is_report = |one: &Value| one["templateKey"] == "report.delivery";
    assert!(!p.room.lock().unwrap().sent.iter().any(is_report));
    p.sent(alone).await;
    assert_eq!(p.noticed(1).await, ["noPermission"]);

    // Whoever looks after the reports stops one, and its owner cannot start it.
    let list = "admin/report-schedule-registrations";
    let (status, body) = w.call(w.owner, None, Method::GET, list, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = w.call(t.admin, None, Method::GET, list, None).await;
    assert_eq!(
        (status, body["data"].as_array().unwrap().len()),
        (StatusCode::OK, 2),
        "{body}"
    );
    let stop = json!({"data": {"type": "report-schedule-registrations", "id": alone, "attributes": {"active": false}}});
    let (status, body) = w
        .call(t.admin, None, Method::PATCH, &format!("{list}/{alone}"), Some(stop))
        .await;
    assert_eq!(
        (status, &body["data"]["attributes"]["pausedReason"]),
        (StatusCode::OK, &json!("stoppedByAdmin")),
        "{body}"
    );
    for (status, body) in [p.change(alone, json!({"active": true})).await, p.start(alone).await] {
        assert_eq!(
            (status, &body["errors"][0]["code"]),
            (StatusCode::CONFLICT, &json!("REPORT_SCHEDULE_STOPPED")),
            "{body}"
        );
    }
    assert_eq!(p.noticed(2).await, ["noPermission", "stoppedByAdmin"]);
}

/// R19: who gets it stops this one alone, by the mail's link or on the page; the stop outlives it.
#[sqlx::test(migrations = false)]
async fn a_stop_is_of_one_schedule(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let w = &p.w;
    let both = json!({"recipients": [user(w.owner), user(w.reader)]});
    let (first, second) = (p.scheduled(both.clone()).await, p.scheduled(both.clone()).await);
    let listed = async || {
        let (status, body) = w.call(w.reader, None, Method::GET, SUBSCRIPTIONS, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let rows = body["data"].as_array().unwrap().iter();
        rows.map(|row| {
            (
                row["id"].as_str().unwrap().parse::<Uuid>().unwrap(),
                row["attributes"]["stopped"] == true,
            )
        })
        .collect::<BTreeMap<_, _>>()
    };
    assert_eq!(listed().await, BTreeMap::from([(first, false), (second, false)]));
    for (token, body, expected) in [
        (
            None,
            json!({"tenantId": w.h.b.uuid(), "scheduleId": first, "userId": w.reader}),
            401,
        ),
        (Some(TOKEN), json!({"tenantId": w.h.b.uuid(), "scheduleId": first}), 400),
        (
            Some(TOKEN),
            json!({"tenantId": w.h.b.uuid(), "scheduleId": first, "userId": w.reader}),
            204,
        ),
        (
            Some(TOKEN),
            json!({"tenantId": w.h.b.uuid(), "scheduleId": first, "userId": w.reader}),
            204,
        ),
        (
            Some(TOKEN),
            json!({"tenantId": w.h.b.uuid(), "scheduleId": Uuid::now_v7(), "userId": w.reader}),
            204,
        ),
    ] {
        assert_eq!(p.stop(token, body.clone()).await.as_u16(), expected, "{body}");
    }
    assert_eq!(listed().await, BTreeMap::from([(first, true), (second, false)]));
    let run = p.sent(first).await;
    assert_eq!(p.posted().len(), 1);
    assert_eq!(p.rows(run).await[1]["reason"], "stopped");
    let served = p.schedule(first).await;
    assert_eq!(served["recipients"][1]["stopped"], true, "{served}");
    p.sent(second).await;
    assert_eq!(p.posted().len(), 2);

    // The same again, made anew by the same person: still stopped.
    let (status, _) = w
        .call(w.owner, None, Method::DELETE, &format!("{SCHEDULES}/{first}"), None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let again = p.scheduled(both).await;
    p.sent(again).await;
    assert_eq!(p.posted().len(), 1);
    // But not one that stood beside it, which they let go on.
    p.sent(second).await;
    assert_eq!(p.posted().len(), 2);
    // Until they want it again; only they say so.
    let want = |id: Uuid, stopped: bool| json!({"data": {"type": SUBSCRIPTIONS, "id": id, "attributes": {"stopped": stopped}}});
    let path = format!("{SUBSCRIPTIONS}/{again}");
    let (status, body) = w
        .call(w.editor, None, Method::PATCH, &path, Some(want(again, false)))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = w
        .call(w.reader, None, Method::PATCH, &path, Some(want(again, false)))
        .await;
    assert_eq!(
        (status, &body["data"]["attributes"]["stopped"]),
        (StatusCode::OK, &json!(false)),
        "{body}"
    );
    p.sent(again).await;
    assert_eq!(p.posted().len(), 2);

    // The link of a mail whose schedule is gone holds for the one made since.
    let (status, _) = w
        .call(w.owner, None, Method::DELETE, &format!("{SCHEDULES}/{again}"), None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let last = p
        .scheduled(json!({"recipients": [user(w.owner), user(w.reader)]}))
        .await;
    let link = json!({"tenantId": w.h.b.uuid(), "scheduleId": again, "userId": w.reader});
    assert_eq!(p.stop(Some(TOKEN), link).await, StatusCode::NO_CONTENT);
    assert_eq!(listed().await, BTreeMap::from([(second, false), (last, true)]));

    // And one that comes while a message is made is heeded.
    let stops = format!(
        "CREATE FUNCTION stop_it() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
           INSERT INTO report_delivery_stop (id, tenant_id, schedule_id, report_id, owner_id, user_id) \
           SELECT gen_random_uuid(), s.tenant_id, s.id, s.report_id, s.owner_id, '{}' FROM report_schedule s \
           WHERE s.id = '{second}' ON CONFLICT DO NOTHING; RETURN NEW; END $$; \
         CREATE TRIGGER stop_it AFTER INSERT ON report_delivery_part FOR EACH ROW EXECUTE FUNCTION stop_it();",
        w.reader
    );
    w.h.tdb.try_as_superuser(&stops).await.unwrap();
    p.sent(second).await;
    let sent = p.posted();
    assert_eq!(sent.len(), 1, "{sent:?}");
    to(&sent, w.owner);
}

/// R9, K5: a file is asked for at each try of its mail, and everything is asked again then.
#[sqlx::test(migrations = false)]
async fn files_follow_their_reader(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let (w, t) = (&p.w, &p.w.h.b);
    let attach = json!([{"format": "pdf"}, {"format": "xlsx"}, {"format": "csv"}]);
    let both = json!({"attach": attach, "recipients": [user(w.owner), user(w.reader)]});
    let schedule = p.scheduled(both).await;
    let delivered = async || {
        p.sent(schedule).await;
        let sent = p.posted();
        let one = to(&sent, w.reader).clone();
        let parts: Vec<String> = one["attachments"]
            .as_array()
            .unwrap_or_else(|| panic!("{one}"))
            .iter()
            .map(|part| part["part"].as_str().unwrap().to_owned())
            .collect();
        (one["idempotencyKey"].as_str().unwrap().parse::<Uuid>().unwrap(), parts)
    };
    let (id, parts) = delivered().await;
    assert_eq!(parts, ["pdf", "xlsx", "csv"]);
    for (part, kind) in [
        ("pdf", "application/pdf"),
        (
            "xlsx",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        ),
        ("csv", "text/csv; charset=utf-8"),
    ] {
        let (status, media_type, bytes) = p.file(Some(TOKEN), id, part, Some(w.reader)).await;
        assert_eq!((status, media_type.as_str()), (StatusCode::OK, kind), "{part}");
        assert!(!bytes.is_empty(), "{part}");
    }
    let csv = p.file(Some(TOKEN), id, "csv", Some(w.reader)).await.2;
    assert!(
        String::from_utf8_lossy(&csv).contains("\"5\""),
        "read at north, where they work: {}",
        String::from_utf8_lossy(&csv)
    );
    for (token, part, who, expected) in [
        (None, "csv", Some(w.reader), 401),
        (Some(TOKEN), "csv", Some(w.owner), 404),
        (Some(TOKEN), "csv", None, 404),
        (Some(TOKEN), "chart", Some(w.reader), 404),
        (Some(TOKEN), "message", Some(w.reader), 404),
    ] {
        assert_eq!(
            p.file(token, id, part, who).await.0.as_u16(),
            expected,
            "{part} {who:?}"
        );
    }
    // Who stopped it gets nothing of it any more.
    let stop = json!({"tenantId": t.uuid(), "scheduleId": schedule, "userId": w.reader});
    assert_eq!(p.stop(Some(TOKEN), stop).await, StatusCode::NO_CONTENT);
    assert_eq!(
        p.file(Some(TOKEN), id, "csv", Some(w.reader)).await.0,
        StatusCode::NOT_FOUND
    );
    w.h.execute(
        "DELETE FROM report_delivery_stop WHERE tenant_id = $1 AND schedule_id = $2",
        t.uuid(),
        schedule,
    )
    .await;
    assert_eq!(p.file(Some(TOKEN), id, "csv", Some(w.reader)).await.0, StatusCode::OK);
    // Nor who can no longer open the report.
    w.unshare(&p.report).await;
    assert_eq!(
        p.file(Some(TOKEN), id, "csv", Some(w.reader)).await.0,
        StatusCode::NOT_FOUND
    );
    let (status, body) = w
        .share(w.owner, &p.report, ("user", "users", w.reader), json!({}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(p.file(Some(TOKEN), id, "csv", Some(w.reader)).await.0, StatusCode::OK);
    // Nor what was made while they saw more.
    w.h.execute(
        "UPDATE report_delivery SET fingerprint = sha256('before') WHERE tenant_id = $1 AND id = $2",
        t.uuid(),
        id,
    )
    .await;
    assert_eq!(
        p.file(Some(TOKEN), id, "csv", Some(w.reader)).await.0,
        StatusCode::NOT_FOUND
    );
    // One who leaves.
    let (id, _) = delivered().await;
    p.status_of(w.reader, "INACTIVE").await;
    assert_eq!(
        p.file(Some(TOKEN), id, "csv", Some(w.reader)).await.0,
        StatusCode::NOT_FOUND
    );
    // What was taken out was written down, without a word of who got what.
    let events = audited(&w.h, t, "report.files-scheduled", 2).await;
    assert_eq!(
        (&events[0]["formats"], &events[0]["recipients"]),
        (&json!(["pdf", "xlsx", "csv"]), &json!(2)),
        "{events:?}"
    );
}

/// R18: where mail is to hold no figures, it has the title and the button.
#[sqlx::test(migrations = false)]
async fn mail_without_figures(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::with(pool, connect, &[("reports.deliveries.figures-in-mail", "false")]).await;
    // What was crossed is a figure too.
    let crossed = json!({"dataset": "visits", "value": "count", "of": "total", "is": "above", "amount": "5"});
    let schedule = p
        .scheduled(json!({"attach": [{"format": "csv"}], "condition": crossed}))
        .await;
    p.sent(schedule).await;
    let sent = p.posted();
    let variables = sent[0]["variables"].as_object().unwrap();
    assert_eq!(
        variables.keys().collect::<BTreeSet<_>>(),
        BTreeSet::from([&"address".to_owned(), &"report".to_owned()]),
        "{sent:?}"
    );
    assert!(sent[0].get("attachments").is_none(), "{sent:?}");
}

/// R17, K5: rows of records are in a file or nowhere, and only for who may export records; who may
/// not export at all gets the title and the button.
#[sqlx::test(migrations = false)]
async fn what_one_may_take_away(pool: PgPoolOptions, connect: PgConnectOptions) {
    let mut p = Post::new(pool, connect).await;
    let (status, body) =
        p.w.h
            .post(
                &p.w.h.b,
                p.w.h.b.admin,
                super::super::JOBS,
                json!({"title": "Paint the fence"}),
            )
            .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    p.report = p.w.saved("both", super::super::files::totals_and_list()).await;
    let attach = json!([{"format": "pdf"}, {"format": "csv", "dataset": "each"}]);
    let schedule = p.scheduled(json!({"attach": attach})).await;
    let parts = async || {
        p.sent(schedule).await;
        let sent = p.posted().remove(0);
        assert!(!sent.to_string().contains("Paint the fence"), "{sent}");
        let parts: Vec<String> = sent["attachments"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|part| part["part"].as_str().unwrap().to_owned())
            .collect();
        (sent, parts)
    };
    let (sent, without) = parts().await;
    assert!(
        sent["variables"]["figures"].is_array() && !without.contains(&"csv".to_owned()),
        "{sent}"
    );
    p.w.exporters(&["EXPORT_RECORDS"]).await;
    let (sent, with) = parts().await;
    assert!(with.contains(&"csv".to_owned()), "{sent}");

    let t = &p.w.h.b;
    let held: Uuid = sqlx::query_scalar(
        "SELECT id FROM profile_system_permission WHERE tenant_id = $1 AND permission_name = 'EXPORT_REPORTS' \
         AND profile_id = (SELECT profile_id FROM platform_user WHERE id = $2)",
    )
    .bind(t.uuid())
    .bind(p.w.owner)
    .fetch_one(&mut p.w.h.tdb.admin().await)
    .await
    .unwrap();
    let (status, body) =
        p.w.h
            .delete(t, t.admin, "profile-system-permissions", &held.to_string())
            .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    p.w.holds(p.w.owner, "EXPORT_REPORTS", false).await;
    let (sent, none) = parts().await;
    let variables = sent["variables"].as_object().unwrap();
    assert!(
        none.is_empty() && !variables.contains_key("figures") && !variables.contains_key("chart"),
        "{sent}"
    );
}

/// R28, R29, R32: a test goes to the one who asks, whatever its condition says; each way to send has
/// its limit.
#[sqlx::test(migrations = false)]
async fn tests_and_limits(pool: PgPoolOptions, connect: PgConnectOptions) {
    let limits = [
        ("reports.schedules.max-tests-per-hour", "2"),
        ("reports.schedules.max-per-user", "2"),
        ("reports.schedules.max-runs-per-day", "1"),
    ];
    let p = Post::with(pool, connect, &limits).await;
    let w = &p.w;
    let test = async |attributes: Value| {
        let body = json!({"data": {"type": RUNS, "attributes": attributes, "relationships": {
            "report": {"data": {"type": REPORTS, "id": p.report}}}}});
        w.call(w.reader, None, Method::POST, RUNS, Some(body)).await
    };
    let above = json!({"dataset": "visits", "value": "count", "of": "total", "is": "above", "amount": "500"});
    let asked = json!({"timeZone": "Europe/Zurich", "channels": ["email"], "summary": false, "condition": above});
    let (status, body) = test(asked.clone()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["data"]["attributes"]["test"], true, "{body}");
    p.over(id_in(&body).parse().unwrap()).await;
    let sent = p.posted();
    assert_eq!((sent.len(), &sent[0]["recipient"]), (1, &json!(w.reader)), "{sent:?}");
    assert_eq!(sent[0]["variables"]["test"], true, "{sent:?}");
    assert!(
        sent[0]["variables"]["because"]
            .as_str()
            .unwrap()
            .contains("would send nothing"),
        "{sent:?}"
    );
    assert!(sent[0].get("stop").is_none(), "{sent:?}");
    assert_eq!(test(asked.clone()).await.0, StatusCode::ACCEPTED);
    let (status, body) = test(asked).await;
    assert_eq!(
        (status, &body["errors"][0]["code"]),
        (StatusCode::TOO_MANY_REQUESTS, &json!("REPORT_TEST_LIMIT")),
        "{body}"
    );

    // While it goes and after it, the same answer: when it ended is not told (R13).
    let schedule = p.scheduled(json!({})).await;
    p.room.lock().unwrap().spent = 1;
    let run = p.send(schedule).await;
    let (status, going) = p.start(schedule).await;
    assert_eq!(
        (status, &going["errors"][0]["code"]),
        (StatusCode::TOO_MANY_REQUESTS, &json!("REPORT_SCHEDULE_TOO_SOON")),
        "{going}"
    );
    for _ in 0..100 {
        p.hurry().await;
        if !p.posted().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    p.over(run).await;
    let (status, over) = p.start(schedule).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(going["errors"][0]["detail"], over["errors"][0]["detail"]);
    let (status, body) = p.create(w.owner, json!({"cron": "* * * * *"})).await;
    assert_eq!(
        (status, &body["errors"][0]["code"]),
        (StatusCode::BAD_REQUEST, &json!("reportScheduleTooOften")),
        "{body}"
    );
    p.scheduled(json!({})).await;
    let (status, body) = p.create(w.owner, json!({})).await;
    assert_eq!(
        (status, &body["errors"][0]["code"]),
        (StatusCode::CONFLICT, &json!("QUOTA_EXCEEDED")),
        "{body}"
    );
    // The clock starts one that is due. This person has had their run of the day.
    w.h.execute(
        "UPDATE report_schedule SET next_run_at = now() - interval '1 second' WHERE tenant_id = $1 AND id = $2",
        w.h.b.uuid(),
        schedule,
    )
    .await;
    p.until(
        "SELECT EXISTS (SELECT 1 FROM report_schedule_run WHERE tenant_id = $1 AND schedule_id = $2 \
        AND slot IS NOT NULL AND reason = 'limitReached')",
        schedule,
        "the clock writes it down",
    )
    .await;
}

/// R5, R6: the clock runs what is due, once, and sets the next time.
#[sqlx::test(migrations = false)]
async fn the_clock_runs_what_is_due(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let schedule = p.scheduled(json!({})).await;
    p.h()
        .execute(
            "UPDATE report_schedule SET next_run_at = now() - interval '1 second' WHERE tenant_id = $1 AND id = $2",
            p.h().b.uuid(),
            schedule,
        )
        .await;
    p.until(
        "SELECT EXISTS (SELECT 1 FROM report_schedule_run WHERE tenant_id = $1 AND schedule_id = $2 \
        AND slot IS NOT NULL AND status = 'done' AND NOT going)",
        schedule,
        "the slot ran",
    )
    .await;
    assert_eq!(p.posted().len(), 1);
    assert!(
        p.one::<bool>(
            "SELECT next_run_at > now() + interval '1 hour' FROM report_schedule WHERE tenant_id = $1 AND id = $2",
            schedule
        )
        .await
    );
    // A run whose job was lost goes on.
    p.room.lock().unwrap().spent = 1;
    let run = p.send(schedule).await;
    p.until(
        "SELECT not_before > now() FROM report_delivery WHERE tenant_id = $1 AND run_id = $2",
        run,
        "it waits",
    )
    .await;
    p.h()
        .execute(
            "DELETE FROM job_queue WHERE tenant_id = $1 AND kind = 'core.report.deliver' AND $2 = $2",
            p.h().b.uuid(),
            run,
        )
        .await;
    p.h()
        .execute(
            "UPDATE report_delivery SET not_before = NULL WHERE tenant_id = $1 AND run_id = $2",
            p.h().b.uuid(),
            run,
        )
        .await;
    p.over(run).await;
    assert_eq!(p.posted().len(), 1);
}

/// R33: an erasure takes every message and what conditions are remembered by; who leaves for good
/// takes their schedules along.
#[sqlx::test(migrations = false)]
async fn what_is_erased(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Post::new(pool, connect).await;
    let (w, t) = (&p.w, &p.w.h.b);
    let held = json!({"dataset": "visits", "value": "count", "of": "total", "is": "above", "amount": "1"});
    let both = json!({"attach": [{"format": "csv"}], "condition": held, "recipients": [user(w.owner), user(w.reader)]});
    let schedule = p.scheduled(both).await;
    p.sent(schedule).await;
    let count = async |sql: &'static str| p.one::<i64>(sql, schedule).await;
    let parts = "SELECT count(*) FROM report_delivery_part WHERE tenant_id = $1 AND $2 = $2";
    let states = "SELECT count(*) FROM report_condition_state WHERE tenant_id = $1 AND schedule_id = $2";
    assert_eq!((count(parts).await, count(states).await), (4, 2));
    let scope = w.h.scope(t).await;
    let binding = kn_db::NodeBinding::root("test");
    let mut tx = w.h.db.begin_tenant(&scope, binding).await.unwrap();
    crate::reports::runs::forget_results(&mut tx).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!((count(parts).await, count(states).await), (0, 0));
    assert_eq!(p.schedule(schedule).await["active"], true);

    p.sent(schedule).await;
    let stop = json!({"tenantId": t.uuid(), "scheduleId": schedule, "userId": w.reader});
    assert_eq!(p.stop(Some(TOKEN), stop).await, StatusCode::NO_CONTENT);
    p.status_of(w.reader, "INACTIVE").await;
    p.status_of(w.reader, "ANONYMIZED").await;
    let named = "SELECT count(*) FROM report_schedule_recipient WHERE tenant_id = $1 AND schedule_id = $2";
    assert_eq!((count(named).await, count(states).await, count(parts).await), (1, 1, 2));
    assert_eq!(
        count("SELECT count(*) FROM report_delivery_stop WHERE tenant_id = $1 AND schedule_id = $2").await,
        0
    );
    p.status_of(w.owner, "INACTIVE").await;
    p.status_of(w.owner, "ANONYMIZED").await;
    assert_eq!(
        count("SELECT count(*) FROM report_schedule WHERE tenant_id = $1 AND $2 = $2").await,
        0
    );
    assert_eq!(count(parts).await, 0);
}

impl Post {
    /// Brings forward what waits for its next try.
    pub(super) async fn hurry(&self) {
        for sql in [
            "UPDATE report_delivery SET not_before = NULL WHERE tenant_id = $1 AND $2 = $2",
            "UPDATE report_schedule_run SET not_before = NULL WHERE tenant_id = $1 AND $2 = $2",
            "UPDATE job_queue SET run_at = now() WHERE tenant_id = $1 AND kind = 'core.report.deliver' AND $2 = $2",
        ] {
            self.h().execute(sql, self.h().b.uuid(), Uuid::nil()).await;
        }
    }

    /// What the owner was told about their schedules, once there are `count` of it.
    async fn noticed(&self, count: usize) -> Vec<String> {
        let mut last = Vec::new();
        for _ in 0..50 {
            last = {
                let room = self.room.lock().unwrap();
                let about = room
                    .sent
                    .iter()
                    .filter(|one| one["templateKey"] == "report.schedule_problem");
                about
                    .map(|one| one["variables"]["problem"].as_str().unwrap().to_owned())
                    .collect()
            };
            if count > 0 && last.len() >= count {
                break;
            }
            tokio::time::sleep(Duration::from_millis(if count == 0 { 10 } else { 100 })).await;
        }
        last
    }

    pub(super) async fn stop(&self, token: Option<&str>, body: Value) -> StatusCode {
        let mut request = self
            .h()
            .http
            .post(self.h().running.url("/internal/report-schedule-stops"))
            .header("content-type", "application/json")
            .body(body.to_string());
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        request.send().await.unwrap().status()
    }

    /// kn-notify's read of a file: its status, media type and bytes.
    pub(super) async fn file(
        &self,
        token: Option<&str>,
        id: Uuid,
        part: &str,
        who: Option<Uuid>,
    ) -> (StatusCode, String, Vec<u8>) {
        let mut path = format!("/internal/report-deliveries/{}/{id}/files/{part}", self.h().b.uuid());
        if let Some(who) = who {
            path.push_str(&format!("?recipient={who}"));
        }
        let mut request = self.h().http.get(self.h().running.url(&path));
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        let response = request.send().await.unwrap();
        let media_type = response
            .headers()
            .get("content-type")
            .map(|kind| kind.to_str().unwrap().to_owned());
        (
            response.status(),
            media_type.unwrap_or_default(),
            response.bytes().await.unwrap().to_vec(),
        )
    }
}
