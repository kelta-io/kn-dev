//! Ask and summaries on the core process (kn-dev spec p11/03): a local HTTPS model behind the
//! process's own job workers (the harness of [`super::apis`]). What a person sees is the black-box
//! suites'; here are the rows, the seals and the switches.

use super::apis::{Answer, Fixture, HOST, as_amr, pat_consent};
use super::module_installs::Version;
use super::*;
use kn_telemetry::testing::Traced;

const MODELS: &str = "llm-models";
const PROMPTS: &str = "llm-prompts";
const DRAFTS: &str = "report-drafts";
const SUMMARIES: &str = "report-summaries";
const RUNS: &str = "report-runs";
/// The collection the questions are about.
const JOBS: &str = "ai_jobs";
/// Words that may be nowhere in the open columns.
const QUESTION: &str = "How many jobs has Quillfeather done?";

struct World {
    f: Fixture,
    /// `API_ACCESS` and `CREATE_REPORTS`.
    asker: Uuid,
    askers: Uuid,
}

fn said(text: &Value) -> Answer {
    Answer::json(
        200,
        json!({"choices": [{"message": {"content": text.to_string()}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5}}),
    )
}

fn by_region() -> Value {
    json!({"schemaVersion": 1, "datasets": [{"key": "jobs", "title": "Jobs", "collection": JOBS,
        "rows": [{"key": "region", "field": "region"}], "totals": ["rows"], "values": [{"key": "n", "fn": "count"}]}]})
}

fn drafted() -> Answer {
    said(
        &json!({"title": "Jobs by region", "definition": by_region(), "assumptions": [], "questions": [],
        "suggestions": ["How has this changed?"]}),
    )
}

fn summed_up() -> Answer {
    said(&json!({"sentences": [{"text": "There are {f1.value} in all.", "claims": []}]}))
}

impl World {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions, settings: &[(&str, &str)]) -> World {
        let mut all = vec![("llm.enabled", "true")];
        all.extend_from_slice(settings);
        let f = Fixture::new(pool, connect, &all).await;
        f.approve(HOST).await;
        let base = format!("https://{HOST}:{}", f.api.port);
        let secret = json!({"token": "secret-model-key"});
        f.credential("llm-key", "bearer-token", &base, json!({}), secret).await;
        let t = f.tenant();
        let model = json!({"name": "m", "displayName": "M", "protocol": "chat-completions", "baseUrl": base,
            "model": "provider-model", "credential": "llm-key", "limits": {"maxOutputTokens": 16000}});
        let (status, body) = f.h.post(t, t.admin, MODELS, model).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let fields = json!([{"name": "title", "type": "STRING"}, {"name": "region", "type": "STRING"}]);
        let (status, body) =
            f.h.call(
                Method::POST,
                &definitions_path(t, None),
                t,
                Some(t.admin),
                Some(definition(JOBS, fields)),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let jobs = f.h.collection_id(t, JOBS).await;
        for n in 0..12 {
            let region = ["north", "south"][n % 2];
            let (status, body) =
                f.h.post(t, t.admin, JOBS, json!({"title": format!("Job {n}"), "region": region}))
                    .await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
        let (status, body) = f.h.post(t, t.admin, "profiles", json!({"name": "Askers"})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let askers = crate::testing::parse_any(&resource_id(&body)).unwrap();
        for permission in ["API_ACCESS", "CREATE_REPORTS"] {
            let grant = json!({"profileId": askers, "permissionName": permission});
            let (status, body) = f.h.post(t, t.admin, "profile-system-permissions", grant).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
        let grant = json!({"profileId": askers, "collectionId": jobs, "canRead": true});
        let (status, body) = f.h.post(t, t.admin, "profile-object-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let asker = f.h.user(t, "asker@tenant-a.example.com", "Askers").await;
        let w = World { f, asker, askers };
        for (key, value) in [
            ("reports.ai.model", json!("m")),
            ("reports.ai.drafts", json!(true)),
            ("reports.ai.summaries", json!(true)),
        ] {
            let (status, body) = w.set(w.f.tenant().admin, "oidc", key, value).await;
            assert_eq!(status, StatusCode::CREATED, "{key}: {body}");
        }
        // The grants and the settings take a moment to arrive.
        for n in 0..=200 {
            let (status, body) = w.call(Method::GET, "report-options", None).await;
            let options = &body["data"]["attributes"];
            if status == StatusCode::OK && options["ask"] == true && options["summaries"] == true {
                break;
            }
            assert!(n < 200, "never converged: {body}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        w
    }

    /// The tenant's own value of the setting `key`, written by `user`.
    async fn set(&self, user: Uuid, amr: &str, key: &str, value: Value) -> (StatusCode, Value) {
        let t = self.f.tenant();
        let path = format!("/{}/api/admin/setting-values", t.slug);
        let body = create_body(
            "setting-values",
            json!({"key": key, "scope": "tenant", "value": value.clone()}),
        );
        let (status, body) = as_amr(&self.f.h, Method::POST, &path, t, user, amr, Some(body)).await;
        if (status, code(&body)) != (StatusCode::CONFLICT, "CONFLICT") {
            return (status, body);
        }
        let id = body["errors"][0]["meta"]["id"].as_str().unwrap().to_owned();
        let body = json!({"data": {"type": "setting-values", "id": id, "attributes": {"value": value}}});
        as_amr(
            &self.f.h,
            Method::PATCH,
            &format!("{path}/{id}"),
            t,
            user,
            amr,
            Some(body),
        )
        .await
    }

    /// The asker's request.
    async fn call(&self, method: Method, rest: &str, body: Option<Value>) -> (StatusCode, Value) {
        let t = self.f.tenant();
        self.f
            .h
            .call(method, &api_path(t, rest), t, Some(self.asker), body)
            .await
    }

    /// The request of a member of staff who acts as the asker.
    async fn staff(&self, method: Method, rest: &str, body: Option<Value>) -> (StatusCode, Value) {
        let (h, t) = (&self.f.h, self.f.tenant());
        let path = &crate::testing::wire_path(h.registry.prefixes(), &api_path(t, rest));
        let now = jiff::Timestamp::now().as_second();
        let assertion = h.running.sign_bound(&json!({
            "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now, "exp": now + 30,
            "tid": t.uuid(), "sub": self.asker, "amr": "impersonation", "act": t.admin,
            "htm": method.as_str(), "htu": path,
        }));
        let mut request = h
            .http
            .request(method, h.running.url(path))
            .header(kn_service::assertion::HEADER, assertion);
        if let Some(body) = body {
            let body = crate::testing::wire_body(h.registry.prefixes(), &body);
            request = request
                .header("content-type", "application/vnd.api+json")
                .body(body.to_string());
        }
        read(request.send().await.unwrap()).await
    }

    fn answers(&self, answer: Answer) {
        self.f.api.answer("/v1/chat/completions", answer);
    }

    async fn asked(&self) -> String {
        let body = create_body(DRAFTS, json!({"question": QUESTION}));
        let (status, body) = self.call(Method::POST, DRAFTS, Some(body)).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        resource_id(&body)
    }

    /// The draft or summary at `rest` once it ended.
    async fn ended(&self, rest: &str) -> Value {
        let mut last = Value::Null;
        for _ in 0..300 {
            let (status, body) = self.call(Method::GET, rest, None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            last = body["data"]["attributes"].clone();
            if !["queued", "running"].contains(&last["status"].as_str().unwrap()) {
                return last;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("never ended: {last}");
    }

    async fn saved(&self) -> String {
        let mut definition = by_region();
        definition["summary"] = json!({"enabled": true});
        let body = json!({"name": "jobs", "displayName": "Jobs", "definition": definition});
        let (status, body) = self
            .call(Method::POST, "reports", Some(create_body("reports", body)))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    /// Runs `report` with a summary: the summary's id.
    async fn summary(&self, report: &str) -> Option<String> {
        let body = json!({"data": {"type": RUNS, "attributes": {"summary": true}, "relationships": {
            "report": {"data": {"type": "reports", "id": report}}}}});
        let (status, body) = self.call(Method::POST, RUNS, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let summary = &body["data"]["relationships"]["summary"]["data"]["id"];
        summary.as_str().map(str::to_owned)
    }

    async fn rows(&self, sql: &'static str) -> i64 {
        self.f.h.count(sql, self.f.tenant()).await
    }

    async fn sql(&self, sql: &'static str) {
        let mut admin = self.f.h.tdb.admin().await;
        sqlx::query(sql)
            .bind(self.f.tenant().uuid())
            .execute(&mut admin)
            .await
            .unwrap();
    }

    /// Every open column of a call, a draft and a summary, as text.
    async fn open_columns(&self) -> String {
        let mut admin = self.f.h.tdb.admin().await;
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT to_jsonb(c)::text FROM llm_call c WHERE tenant_id = $1 \
             UNION ALL SELECT (to_jsonb(d) - 'content')::text FROM report_draft d WHERE tenant_id = $1 \
             UNION ALL SELECT (to_jsonb(s) - 'content')::text FROM report_summary s WHERE tenant_id = $1 \
             UNION ALL SELECT to_jsonb(q)::text FROM job_queue q WHERE tenant_id = $1",
        )
        .bind(self.f.tenant().uuid())
        .fetch_all(&mut admin)
        .await
        .unwrap();
        rows.join("\n")
    }
}

/// R12, R13: a call names its purpose and its person, and holds nothing of what was asked or said,
/// even in a workspace that keeps the content of calls.
#[sqlx::test(migrations = false)]
async fn a_report_call_keeps_no_content(pool: PgPoolOptions, connect: PgConnectOptions) {
    let kept = [
        ("llm.calls.record-content", "\"full\""),
        ("llm.replay.mode", "\"record\""),
    ];
    let w = World::new(pool, connect, &kept).await;
    w.answers(drafted());
    let draft = w.asked().await;
    let ended = w.ended(&format!("{DRAFTS}/{draft}")).await;
    assert_eq!(ended["status"], "completed", "{ended}");
    w.answers(summed_up());
    let summary = w.summary(&w.saved().await).await.expect("a summary");
    let ended = w.ended(&format!("{SUMMARIES}/{summary}")).await;
    assert_eq!(ended["status"], "completed", "{ended}");
    let mut admin = w.f.h.tdb.admin().await;
    let calls: Vec<Value> =
        sqlx::query_scalar("SELECT to_jsonb(c) FROM llm_call c WHERE tenant_id = $1 ORDER BY created_at, id")
            .bind(w.f.tenant().uuid())
            .fetch_all(&mut admin)
            .await
            .unwrap();
    assert_eq!(calls.len(), 2, "{calls:?}");
    for (call, purpose) in calls.iter().zip(["report-draft", "report-summary"]) {
        assert_eq!(call["purpose"], purpose, "{call}");
        assert_eq!(call["status"], "SUCCEEDED", "{call}");
        assert_eq!(call["actor_id"], json!(w.asker), "{call}");
        for member in ["input", "output", "request_hash", "response_hash", "run_id", "flow_id"] {
            assert!(call.get(member).is_none_or(Value::is_null), "{member} of {call}");
        }
    }
    let open = w.open_columns().await;
    for word in ["Quillfeather", "Jobs by region", "in all", "north"] {
        assert!(!open.contains(word), "{word} in {open}");
    }
    assert_eq!(
        w.rows("SELECT count(*) FROM llm_recording WHERE tenant_id = $1").await,
        0
    );
}

/// R14: a workspace reads the platform's prompts and changes none of them.
#[sqlx::test(migrations = false)]
async fn packaged_prompts_are_read_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let (status, body) = h.get(&api_path(t, "llm-prompts?sort=name"), t, t.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let prompts = body["data"].as_array().unwrap();
    let names: Vec<&str> = prompts
        .iter()
        .map(|prompt| prompt["attributes"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["core-report-draft", "core-report-pick", "core-report-summary"]);
    for prompt in prompts {
        assert_eq!(prompt["attributes"]["status"], "PUBLISHED", "{prompt}");
        let id = prompt["id"].as_str().unwrap();
        for change in [json!({"status": "RETIRED"}), json!({"description": "Mine"})] {
            let (status, body) = h.patch(t, t.admin, PROMPTS, id, change).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(code(&body), "immutable", "{body}");
        }
        let (status, body) = h.delete(t, t.admin, PROMPTS, id).await;
        assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    }
}

/// R14: nor adds one under their names.
#[sqlx::test(migrations = false)]
async fn core_prefix_is_reserved(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    for (name, expected) in [
        ("core-report-draft", StatusCode::BAD_REQUEST),
        ("core-mine", StatusCode::BAD_REQUEST),
        ("score-mine", StatusCode::CREATED),
    ] {
        let prompt = json!({"name": name, "status": "DRAFT", "user": "Hello",
            "outputSchema": {"type": "object"}, "variables": {"type": "object", "properties": {}}});
        let (status, body) = h.post(t, t.admin, PROMPTS, prompt).await;
        assert_eq!(status, expected, "{name}: {body}");
    }
}

/// R18, R28: what is switched off between the question and the call stops the call.
#[sqlx::test(migrations = false)]
async fn a_switch_stops_a_waiting_job(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, &[("llm.max-calls-per-minute", "1")]).await;
    w.answers(drafted());
    let first = w.asked().await;
    let ended = w.ended(&format!("{DRAFTS}/{first}")).await;
    assert_eq!(ended["status"], "completed", "{ended}");
    // The minute's one call is spent, so this one waits its turn.
    let waiting = w.asked().await;
    for n in 0..=200 {
        if w.rows("SELECT count(*) FROM job_queue WHERE tenant_id = $1 AND kind = 'core.report.draft' AND run_at > now() + interval '2 seconds'").await == 1 {
            break;
        }
        assert!(n < 200, "it never waited");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (_, body) = w.call(Method::GET, &format!("{DRAFTS}/{waiting}"), None).await;
    assert_eq!(body["data"]["attributes"]["status"], "queued", "{body}");
    let (status, body) = w
        .set(w.f.tenant().admin, "oidc", "reports.ai.drafts", json!(false))
        .await;
    assert!(status.is_success(), "{body}");
    for _ in 0..200 {
        let (_, body) = w.call(Method::GET, "report-options", None).await;
        if body["data"]["attributes"]["ask"] == json!(false) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    w.sql("UPDATE llm_call_budget SET window_started_at = now() - interval '61 seconds' WHERE tenant_id = $1")
        .await;
    w.sql("UPDATE job_queue SET run_at = now() WHERE tenant_id = $1 AND kind = 'core.report.draft'")
        .await;
    let ended = w.ended(&format!("{DRAFTS}/{waiting}")).await;
    assert_eq!(
        (&ended["status"], &ended["reason"]),
        (&json!("failed"), &json!("AI_OFF")),
        "{ended}"
    );
    assert_eq!(w.f.api.seen().len(), 1);
}

/// R15: the model reports use is not deleted under them.
#[sqlx::test(migrations = false)]
async fn the_model_is_in_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, &[]).await;
    let t = w.f.tenant();
    let (_, body) = w.f.h.get(&api_path(t, MODELS), t, t.admin).await;
    let id = body["data"][0]["id"].as_str().unwrap().to_owned();
    let (status, body) = w.f.h.delete(t, t.admin, MODELS, &id).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    assert_eq!(body["errors"][0]["meta"]["setting"], "reports.ai.model", "{body}");
    let (status, body) = w.set(t.admin, "oidc", "reports.ai.model", Value::Null).await;
    assert!(status.is_success(), "{body}");
    let (status, body) = w.f.h.delete(t, t.admin, MODELS, &id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// R15 to R17: what an admin decides about the model needs `MANAGE_LLM_MODELS` and a session.
#[sqlx::test(migrations = false)]
async fn ai_settings_need_the_permission_and_a_session(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, &[]).await;
    let t = w.f.tenant();
    let grant = json!({"profileId": w.askers, "permissionName": "MANAGE_TENANTS"});
    let _ = w.f.h.post(t, t.admin, "profile-system-permissions", grant).await;
    for (key, value) in [
        ("reports.ai.drafts", json!(false)),
        ("reports.ai.summaries", json!(false)),
        ("reports.ai.model", Value::Null),
        ("reports.ai.leave-out-personal", json!(false)),
        ("reports.ai.instructions", json!("Bookings are won deals.")),
        ("reports.ai.min-group-records", json!(9)),
    ] {
        let (status, body) = w.set(w.asker, "oidc", key, value.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{key}: {body}");
        let (status, body) = w.set(t.admin, "pat", key, value.clone()).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::FORBIDDEN, "DESTRUCTIVE_NEEDS_SESSION"),
            "{key}"
        );
        let (status, body) = w.set(t.admin, "oidc", key, value).await;
        assert!(status.is_success(), "{key}: {body}");
    }
    let (status, body) = w.set(t.admin, "oidc", "reports.ai.min-group-records", json!(4)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a floor is only raised: {body}");
    // Not even where the workspace lets its tokens remove things.
    pat_consent(&w.f.h, t).await;
    let (status, body) = w.set(t.admin, "pat", "reports.ai.instructions", json!("")).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, "DESTRUCTIVE_NEEDS_SESSION"),
        "{body}"
    );
}

/// R27, R37: a question, its report, the facts of a run and the words about them are sealed, each
/// for its own row, and are gone when their time is.
#[sqlx::test(migrations = false)]
async fn drafts_and_summaries_are_sealed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, &[]).await;
    w.answers(drafted());
    let draft = w.asked().await;
    let ended = w.ended(&format!("{DRAFTS}/{draft}")).await;
    assert_eq!(ended["question"], QUESTION, "{ended}");
    assert_eq!(ended["page"]["title"], "Jobs by region", "{ended}");
    w.answers(summed_up());
    let summary = w.summary(&w.saved().await).await.expect("a summary");
    let ended = w.ended(&format!("{SUMMARIES}/{summary}")).await;
    assert_eq!(ended["parts"][1]["value"], "12", "{ended}");
    let mut admin = w.f.h.tdb.admin().await;
    let sealed: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT content FROM report_draft WHERE tenant_id = $1 UNION ALL SELECT content FROM report_summary WHERE tenant_id = $1",
    )
    .bind(w.f.tenant().uuid())
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(sealed.len(), 2);
    for content in &sealed {
        let text = String::from_utf8_lossy(content);
        for word in ["Quillfeather", "region", "north", "{f1"] {
            assert!(!text.contains(word), "{word} is readable");
        }
    }
    // One row's bytes are nothing in another's place.
    w.sql("UPDATE report_draft SET content = (SELECT content FROM report_summary s WHERE s.tenant_id = $1) WHERE tenant_id = $1")
        .await;
    let (status, body) = w.call(Method::GET, &format!("{DRAFTS}/{draft}"), None).await;
    assert!(!status.is_success(), "{body}");
    for (table, rest) in [
        (
            "UPDATE report_draft SET expires_at = now() WHERE tenant_id = $1",
            format!("{DRAFTS}/{draft}"),
        ),
        (
            "UPDATE report_summary SET expires_at = now() WHERE tenant_id = $1",
            format!("{SUMMARIES}/{summary}"),
        ),
    ] {
        w.sql(table).await;
        let (status, body) = w.call(Method::GET, &rest, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    }
}

/// R27, R37: an executed erasure takes every draft and summary, an anonymized person's go with
/// them, and a job whose row is gone stores nothing and asks nobody.
#[sqlx::test(migrations = false)]
async fn erasure_and_anonymizing_delete_them(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, &[]).await;
    let h = &w.f.h;
    let t = w.f.tenant();
    w.answers(drafted());
    let report = w.saved().await;
    let both = async || {
        w.answers(drafted());
        let draft = w.asked().await;
        w.ended(&format!("{DRAFTS}/{draft}")).await;
        w.answers(summed_up());
        let summary = w.summary(&report).await.expect("a summary");
        w.ended(&format!("{SUMMARIES}/{summary}")).await;
    };
    let kept = async || {
        w.rows("SELECT (SELECT count(*) FROM report_draft WHERE tenant_id = $1) + (SELECT count(*) FROM report_summary WHERE tenant_id = $1)")
            .await
    };
    both().await;
    assert_eq!(kept().await, 2);
    let scope = h.scope(t).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    crate::reports::runs::forget_results(&mut tx).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(kept().await, 0);
    both().await;
    assert_eq!(kept().await, 2);
    let calls = w.f.api.seen().len();
    // Erased while the model was thinking.
    w.answers(drafted().after(Duration::from_secs(2)));
    let draft = w.asked().await;
    w.f.api.seen_at_least(calls + 1).await;
    h.write_user(t, &PLATFORM, Some(w.asker), json!({"status": "ANONYMIZED"}))
        .await
        .unwrap();
    assert_eq!(kept().await, 0);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(kept().await, 0, "{draft} came back");
}

/// R27, R37: neither outlives the access it was made with.
#[sqlx::test(migrations = false)]
async fn outdated_access(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, &[]).await;
    let h = &w.f.h;
    let t = w.f.tenant();
    w.answers(drafted());
    let draft = format!("{DRAFTS}/{}", w.asked().await);
    w.ended(&draft).await;
    w.answers(summed_up());
    let summary = format!("{SUMMARIES}/{}", w.summary(&w.saved().await).await.expect("a summary"));
    w.ended(&summary).await;
    let title: Uuid = sqlx::query_scalar(
        "SELECT f.id FROM field f JOIN collection c ON c.id = f.collection_id \
         WHERE f.tenant_id = $1 AND c.name = $2 AND f.name = 'title'",
    )
    .bind(t.uuid())
    .bind(JOBS)
    .fetch_one(&mut h.tdb.admin().await)
    .await
    .unwrap();
    let hide = json!({"profileId": w.askers, "fieldId": title, "visibility": "HIDDEN"});
    let (status, body) = h.post(t, t.admin, "profile-field-permissions", hide).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    for rest in [draft, summary] {
        let (mut status, mut body) = (StatusCode::OK, Value::Null);
        for _ in 0..200 {
            (status, body) = w.call(Method::GET, &rest, None).await;
            if status != StatusCode::OK {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(
            (status, code(&body)),
            (StatusCode::CONFLICT, "REPORT_RESULT_OUTDATED"),
            "{rest}: {body}"
        );
    }
}

/// R37: the same figures are not written about twice; others are.
#[sqlx::test(migrations = false)]
async fn equal_facts_make_one_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, &[]).await;
    let t = w.f.tenant();
    w.answers(summed_up());
    let report = w.saved().await;
    let first = w.summary(&report).await.expect("a summary");
    // Also while the first is still being written.
    assert_eq!(w.summary(&report).await.as_ref(), Some(&first));
    w.ended(&format!("{SUMMARIES}/{first}")).await;
    assert_eq!(w.summary(&report).await.as_ref(), Some(&first));
    assert_eq!(w.f.api.seen().len(), 1);
    let (status, body) =
        w.f.h
            .post(t, t.admin, JOBS, json!({"title": "One more", "region": "north"}))
            .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let other = w.summary(&report).await.expect("another summary");
    assert_ne!(other, first);
    w.ended(&format!("{SUMMARIES}/{other}")).await;
    assert_eq!(w.f.api.seen().len(), 2);
}

/// Kn-dev spec p11/07 R8: a question on a record's page names the collection, and a report that does
/// not begin with that record is sent back. Nobody is told which record it was.
#[sqlx::test(migrations = false)]
async fn a_question_about_a_record(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, &[]).await;
    let ask = async |about: Value, more: Value| {
        let mut attributes = json!({"question": QUESTION, "about": about});
        attributes
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        w.call(Method::POST, DRAFTS, Some(create_body(DRAFTS, attributes)))
            .await
    };
    for (about, more) in [
        (json!({"collection": "no_such_things"}), json!({})),
        (json!({"collection": "users"}), json!({})),
        (json!({"collection": JOBS, "record": "x"}), json!({})),
        (json!({"collection": JOBS}), json!({"definition": by_region()})),
    ] {
        let (status, body) = ask(about, more).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(
            body["errors"][0]["source"]["pointer"], "/data/attributes/about",
            "{body}"
        );
    }
    let mut own = by_region();
    own["parameters"] =
        json!([{"key": "job", "type": "reference", "collection": JOBS, "required": true, "label": "Job"}]);
    own["datasets"][0]["filter"] = json!({"all": [{"field": "id", "op": "eq", "value": {"param": "job"}}]});
    // A report of everyone's records is asked for again, and then refused.
    w.answers(drafted());
    let (status, body) = ask(json!({"collection": JOBS}), json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let ended = w.ended(&format!("{DRAFTS}/{}", resource_id(&body))).await;
    assert_ne!(ended["status"], "completed", "{ended}");
    assert_eq!(ended["definition"], Value::Null, "{ended}");
    let seen = w.f.api.seen();
    assert!(seen.len() > 1, "it was not asked again");
    assert!(seen[0].body.contains(JOBS), "{}", seen[0].body);
    w.answers(said(
        &json!({"title": "This job", "definition": own, "assumptions": [], "questions": [], "suggestions": []}),
    ));
    let (status, body) = ask(json!({"collection": JOBS}), json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let ended = w.ended(&format!("{DRAFTS}/{}", resource_id(&body))).await;
    assert_eq!(ended["status"], "completed", "{ended}");
    assert_eq!(ended["definition"]["parameters"][0]["collection"], JOBS, "{ended}");

    // A report that came with a question: the answer to it is about the same record still.
    w.answers(said(
        &json!({"title": "This job", "definition": own, "assumptions": [], "questions": [{"question": "Open ones only?", "answers": ["Yes", "All of them"]}], "suggestions": []}),
    ));
    let (status, body) = ask(json!({"collection": JOBS}), json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let first = resource_id(&body);
    let ended = w.ended(&format!("{DRAFTS}/{first}")).await;
    assert_eq!(ended["status"], "needsAnswer", "{ended}");
    w.answers(drafted());
    let mut next = create_body(DRAFTS, json!({"question": "Yes"}));
    next["data"]["relationships"] = json!({"previous": {"data": {"type": DRAFTS, "id": first}}});
    let (status, body) = w.call(Method::POST, DRAFTS, Some(next)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let ended = w.ended(&format!("{DRAFTS}/{}", resource_id(&body))).await;
    assert_ne!(ended["status"], "completed", "everyone's figures: {ended}");
}

/// R19, R30: only the person themself asks, stops and reads: not an assistant, nor staff as them.
#[sqlx::test(migrations = false)]
async fn a_stand_in_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, &[]).await;
    w.answers(drafted());
    let draft = format!("{DRAFTS}/{}", w.asked().await);
    w.ended(&draft).await;
    w.answers(summed_up());
    let report = w.saved().await;
    let summary = format!("{SUMMARIES}/{}", w.summary(&report).await.expect("a summary"));
    w.ended(&summary).await;
    let run = json!({"data": {"type": RUNS, "attributes": {"summary": true},
        "relationships": {"report": {"data": {"type": "reports", "id": report}}}}});
    let question = create_body(DRAFTS, json!({"question": QUESTION}));
    let cancelled = json!({"data": {"type": DRAFTS, "id": draft.split_once('/').unwrap().1,
        "attributes": {"status": "cancelled"}}});
    let asks = [
        (Method::POST, DRAFTS.to_owned(), Some(question)),
        (Method::GET, draft.clone(), None),
        (Method::PATCH, draft, Some(cancelled)),
        (Method::GET, summary, None),
        (Method::POST, RUNS.to_owned(), Some(run.clone())),
        // Kn-dev spec p11/04 R7: what the person took out of their report is theirs too.
        (Method::GET, format!("report-versions?filter[report]={report}"), None),
        (Method::GET, format!("report-versions/{}", Uuid::now_v7()), None),
    ];
    for (method, rest, body) in asks {
        let (status, body) = w.staff(method.clone(), &rest, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {rest}: {body}");
        assert!(body.to_string().contains("Only the person themself"), "{body}");
    }
    let (status, body) = w.staff(Method::GET, "report-options", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["ask"], false, "{body}");
    assert_eq!(body["data"]["attributes"]["summaries"], false, "{body}");
    // The report itself runs for them, without words about it.
    let mut plain = run;
    plain["data"]["attributes"] = json!({});
    let (status, body) = w.staff(Method::POST, RUNS, Some(plain)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["relationships"]["summary"], Value::Null, "{body}");

    assert_eq!(w.f.api.seen().len(), 2);
}

/// Kn-dev spec p11/07 R10: whether the page their Home opens draws the reports they add.
#[sqlx::test(migrations = false)]
async fn options_say_whether_home_draws_reports(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, &[]).await;
    let home = async || {
        let (status, body) = w.call(Method::GET, "report-options", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"]["attributes"]["home"].clone()
    };
    assert_eq!(home().await, true, "the Home every workspace starts with");
    let admin = w.f.tenant().admin;
    let (status, body) = w.set(admin, "oidc", "ui.home.route", json!("core.app.reports")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    for n in 0..=200 {
        if home().await == false {
            break;
        }
        assert!(n < 200, "the workspace's own Home draws none");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// R19, R30: an assistant, through an app the workspace lets build reports, asks in its own words
/// and reads the figures itself.
#[sqlx::test(migrations = false)]
async fn an_assistant_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = super::module_installs::Fixture::new(pool, connect, &[]).await;
    let (_, via) = f
        .acting_install(&Version {
            id: "ask-acting",
            version: "1.0.0",
            files: vec![],
            permissions: json!({"system": [], "objects": [], "delegated": {
                "system": ["CREATE_REPORTS"], "objects": []}}),
        })
        .await;
    let (b, id) = (&f.h.b, Uuid::now_v7());
    let run = json!({"data": {"type": RUNS, "attributes": {"summary": true},
        "relationships": {"report": {"data": {"type": "reports", "id": id}}}}});
    let cancelled = json!({"data": {"type": DRAFTS, "id": id, "attributes": {"status": "cancelled"}}});
    for (method, rest, body) in [
        (
            Method::POST,
            DRAFTS.to_owned(),
            Some(create_body(DRAFTS, json!({"question": QUESTION}))),
        ),
        (Method::GET, format!("{DRAFTS}/{id}"), None),
        (Method::PATCH, format!("{DRAFTS}/{id}"), Some(cancelled)),
        (Method::GET, format!("{SUMMARIES}/{id}"), None),
        (Method::POST, RUNS.to_owned(), Some(run)),
        (Method::GET, format!("report-versions?filter[report]={id}"), None),
        (Method::GET, format!("report-versions/{id}"), None),
    ] {
        let (status, body) = f
            .delegated(b.admin, via, method.clone(), &api_path(b, &rest), body)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {rest}: {body}");
        assert!(body.to_string().contains("Only the person themself"), "{body}");
    }
}

/// R30: a portal user's run has no summary, though the report and the workspace have them on.
#[sqlx::test(migrations = false)]
async fn a_portal_user_gets_no_summary(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, &[]).await;
    let report = w.saved().await;
    w.f.h
        .execute(
            "UPDATE platform_user SET user_type = 'PORTAL' WHERE tenant_id = $1 AND id = $2",
            w.f.tenant().uuid(),
            w.asker,
        )
        .await;
    assert_eq!(w.summary(&report).await, None);
    assert_eq!(
        w.rows("SELECT count(*) FROM report_summary WHERE tenant_id = $1").await,
        0
    );
    assert_eq!(w.f.api.seen().len(), 0);
}

/// R38: who may not build reports explains a figure of one they may open, but neither chooses the
/// fields nor sends a definition.
#[sqlx::test(migrations = false)]
async fn drivers_need_the_permission_to_build(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, &[]).await;
    let (h, t) = (&w.f.h, w.f.tenant());
    let report = w.saved().await;
    let named = json!({"report": {"data": {"type": "reports", "id": report}}});
    let asked = |attributes: Value, relationships: Value| {
        let mut all = json!({"dataset": "jobs", "value": "n", "compare": "previous-year"});
        all.as_object_mut()
            .unwrap()
            .extend(attributes.as_object().unwrap().clone());
        json!({"data": {"type": "report-drivers", "attributes": all, "relationships": relationships}})
    };
    let grant: Uuid = sqlx::query_scalar(
        "SELECT id FROM profile_system_permission WHERE tenant_id = $1 AND profile_id = $2 \
         AND permission_name = 'CREATE_REPORTS'",
    )
    .bind(t.uuid())
    .bind(w.askers)
    .fetch_one(&mut h.tdb.admin().await)
    .await
    .unwrap();
    let by = asked(json!({"by": ["region"]}), named.clone());
    let given = asked(json!({"definition": by_region()}), json!({}));
    for body in [&by, &given] {
        let (status, body) = w.call(Method::POST, "report-drivers", Some(body.clone())).await;
        assert_ne!(status, StatusCode::FORBIDDEN, "{body}");
    }
    let (status, body) = h
        .delete(t, t.admin, "profile-system-permissions", &grant.to_string())
        .await;
    assert!(status.is_success(), "{body}");
    for n in 0..=200 {
        let (_, body) = w.call(Method::GET, "report-options", None).await;
        if body["data"]["attributes"]["ask"] == json!(false) {
            break;
        }
        assert!(n < 200, "never converged: {body}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for body in [by, given] {
        let (status, body) = w.call(Method::POST, "report-drivers", Some(body)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    }
    let (status, body) = w
        .call(Method::POST, "report-drivers", Some(asked(json!({}), named)))
        .await;
    assert_ne!(status, StatusCode::FORBIDDEN, "{body}");
}

/// R48: a draft's and a summary's job carry their tenant, and no span holds a word of either.
pub(crate) async fn a_report_ai_job_is_stamped(pool: PgPoolOptions, connect: PgConnectOptions) {
    let traced = Traced::new();
    let _default = tracing::dispatcher::set_default(traced.dispatch());
    let w = World::new(pool, connect, &[]).await;
    w.answers(drafted());
    let draft = w.asked().await;
    w.ended(&format!("{DRAFTS}/{draft}")).await;
    w.answers(summed_up());
    let summary = w.summary(&w.saved().await).await.expect("a summary");
    let ended = w.ended(&format!("{SUMMARIES}/{summary}")).await;
    assert_eq!(ended["status"], "completed", "{ended}");
    let jobs = async || {
        for _ in 0..100 {
            let spans: Vec<_> = traced
                .spans()
                .into_iter()
                .filter(|span| span.name == crate::reports::ai::SPAN)
                .collect();
            if spans.len() >= 2 {
                return spans;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the jobs' spans never ended");
    };
    let tenant = w.f.tenant().uuid().to_string();
    for span in jobs().await {
        let of = span
            .attributes
            .iter()
            .find(|kv| kv.key.as_str() == kn_telemetry::tenant::ATTRIBUTE);
        assert_eq!(of.map(|kv| kv.value.to_string()), Some(tenant.clone()));
    }
    for span in traced.spans() {
        let written = format!("{:?} {:?}", span.attributes, span.events);
        for word in [
            "Quillfeather",
            "Jobs by region",
            "in all",
            "secret-model-key",
            "How has this changed",
        ] {
            assert!(!written.contains(word), "{word} in {}: {written}", span.name);
        }
    }
}
