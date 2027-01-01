//! The port `kn-notify.send` against Postgres and the core stand-in of `api::tests` (kn-dev spec
//! p4/07 C6, C22), as core's broker calls it.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use crate::api::tests::{Native, Stack, json_response, service_caller, system_caller};
use axum::http::{Method, StatusCode};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::sync::{Arc, Mutex, atomic::Ordering};

/// A caller of the call: the signed claim and the body's `caller`.
struct From {
    claim: kn_jose::call::Caller,
    module: &'static str,
    tier: &'static str,
    install: Option<Uuid>,
}

fn identity() -> From {
    From {
        claim: system_caller("kn-identity"),
        module: "kn-identity",
        tier: "system",
        install: None,
    }
}

fn shop(principal: Uuid) -> From {
    From {
        claim: service_caller(principal),
        module: "acc-shop",
        tier: "tenant",
        install: Some(Uuid::now_v7()),
    }
}

/// An install principal of `tenant`: a `SERVICE` user, as core's spec p4/02 principals are.
async fn principal(stack: &Stack, tenant: Uuid) -> Uuid {
    let id = Uuid::now_v7();
    let mut admin = stack.store.tdb.admin().await;
    sqlx::query("INSERT INTO public.platform_user(id,tenant_id,email,user_type,status,updated_at) VALUES($1,$2,NULL,'SERVICE','ACTIVE',now())")
        .bind(id)
        .bind(tenant)
        .execute(&mut admin)
        .await
        .unwrap();
    id
}

fn body(from: &From, call_id: Uuid, input: Value) -> Value {
    json!({
        "callId": call_id, "port": PORT, "version": 1, "op": OP, "input": input,
        "caller": {"module": from.module, "tier": from.tier, "tenantModule": from.install},
        "timeoutMs": 5000
    })
}

fn invite() -> Value {
    json!({"to": "ada@example.com", "templateKey": "user.invite", "locale": "en",
        "variables": {"firstName": "Ada", "actionUrl": "https://example.com/claim#SECRET-LINK"},
        "record": {"type": "users", "id": kn_wire_id::encode(kn_wire_id::Prefix::parse("usr").unwrap(), Uuid::now_v7())}})
}

fn case(to: &str) -> Value {
    json!({"to": to, "templateKey": "case.opened", "variables": {"number": "SECRET-NUMBER"}})
}

/// One call in `tenant`; the answer's status and body.
async fn send_in(
    stack: &Stack,
    tenant: Uuid,
    from: &From,
    call_id: Uuid,
    input: Value,
) -> (StatusCode, Value) {
    let body = body(from, call_id, input);
    let key = call_id.to_string();
    let response = stack
        .native(&Native {
            idempotency_key: Some(&key),
            caller: Some(from.claim.clone()),
            ..Native::post(PATH, tenant, &body)
        })
        .send()
        .await
        .unwrap();
    let status = response.status();
    let text = response.text().await.unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

async fn send(stack: &Stack, from: &From, call_id: Uuid, input: Value) -> Value {
    let (status, answer) = send_in(stack, stack.core.a, from, call_id, input).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

/// (source, module, sent_by, idempotency key) of tenant a's mail, oldest first.
async fn rows(stack: &Stack) -> Vec<(String, Option<String>, Option<Uuid>, Option<String>)> {
    let mut admin = stack.store.tdb.admin().await;
    sqlx::query_as("SELECT source,module,sent_by,idempotency_key FROM notify.email_message WHERE tenant_id=$1 ORDER BY created_at,id")
        .bind(stack.core.a)
        .fetch_all(&mut admin)
        .await
        .unwrap()
}

/// C22: a system caller sends as its module id (secrets allowed, no user); another module sends as
/// `module` with its id, as its principal; the log shows both, and `filter[module]` finds one.
#[sqlx::test(migrations = false)]
async fn source_is_the_callers(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    stack
        .core
        .permissions
        .lock()
        .unwrap()
        .retain(|p| p == "VIEW_EMAIL_LOG");
    let first = send(&stack, &identity(), Uuid::now_v7(), invite()).await;
    assert_eq!(first["output"]["status"], "QUEUED");
    assert_eq!(first["output"]["locale"], "en");
    assert_eq!(first["output"]["replayed"], false);
    let principal = principal(&stack, stack.core.a).await;
    let second = send(
        &stack,
        &shop(principal),
        Uuid::now_v7(),
        case("bob@example.com"),
    )
    .await;
    assert!(second["output"]["id"].is_string(), "{second}");
    let sent = rows(&stack).await;
    assert_eq!(sent.len(), 2);
    assert_eq!(
        (sent[0].0.as_str(), sent[0].1.as_deref(), sent[0].2),
        ("kn-identity", None, None)
    );
    assert_eq!(
        (sent[1].0.as_str(), sent[1].1.as_deref(), sent[1].2),
        ("module", Some("acc-shop"), Some(principal))
    );
    let response = stack
        .request(
            Method::GET,
            "/alpha/api/notify/email-messages?filter[module]=acc-shop",
            stack.core.a,
            stack.core.user_a,
            crate::api::AUDIENCE,
        )
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let doc = json_response(response).await;
    assert_eq!(doc["meta"]["page"]["total"], 1);
    assert_eq!(doc["data"][0]["attributes"]["source"], "module");
    assert_eq!(doc["data"][0]["attributes"]["module"], "acc-shop");
    assert_eq!(
        doc["data"][0]["relationships"]["sentBy"]["data"]["id"],
        principal.to_string()
    );
    // A tier the signed claim contradicts is refused: a module cannot send as a system module.
    let forged = From {
        claim: service_caller(principal),
        ..identity()
    };
    let (status, _) = send_in(&stack, stack.core.a, &forged, Uuid::now_v7(), invite()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let forged = From {
        claim: system_caller("acc-shop"),
        ..identity()
    };
    let (status, _) = send_in(&stack, stack.core.a, &forged, Uuid::now_v7(), invite()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(rows(&stack).await.len(), 2);
    stack.stop().await;
}

/// C22, R9: a caller that is not a system module cannot send a template with a secret variable;
/// nothing renders or queues.
#[sqlx::test(migrations = false)]
async fn a_tenant_caller_cannot_send_a_secret_variable(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = Stack::new(pool, connect).await;
    let refused = send(
        &stack,
        &shop(principal(&stack, stack.core.a).await),
        Uuid::now_v7(),
        invite(),
    )
    .await;
    assert_eq!(
        refused,
        json!({"error": {"name": "Notify.Invalid", "cause": "secretVariable at /templateKey"}})
    );
    assert!(rows(&stack).await.is_empty());
    let unknown = send(
        &stack,
        &shop(principal(&stack, stack.core.a).await),
        Uuid::now_v7(),
        json!({"to": "ada@example.com", "templateKey": "missing.key"}),
    )
    .await;
    assert_eq!(unknown["error"]["name"], "Notify.UnknownTemplate");
    let invalid = send(
        &stack,
        &shop(principal(&stack, stack.core.a).await),
        Uuid::now_v7(),
        json!({"to": "ada@example.com", "templateKey": "case.opened", "tenantId": stack.core.b}),
    )
    .await;
    assert_eq!(invalid["error"]["name"], "Notify.Invalid");
    assert!(!invalid.to_string().contains(&stack.core.b.to_string()));
    stack.stop().await;
}

/// C22: the tenant's module mail (2 an hour in the stand-in), every module together, is capped;
/// past it `Notify.LimitExceeded` with the seconds; a replay is not counted; a system caller and
/// another tenant are not capped by it.
#[sqlx::test(migrations = false)]
async fn module_mail_is_capped_per_tenant_and_a_replay_is_not_counted(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = Stack::new(pool, connect).await;
    let first = Uuid::now_v7();
    let queued = send(
        &stack,
        &shop(principal(&stack, stack.core.a).await),
        first,
        case("a@example.com"),
    )
    .await;
    for _ in 0..3 {
        let replay = send(
            &stack,
            &shop(principal(&stack, stack.core.a).await),
            first,
            case("a@example.com"),
        )
        .await;
        assert_eq!(replay["output"]["id"], queued["output"]["id"]);
        assert_eq!(replay["output"]["replayed"], true);
    }
    let other = From {
        module: "acc-crm",
        ..shop(principal(&stack, stack.core.a).await)
    };
    assert!(
        send(&stack, &other, Uuid::now_v7(), case("b@example.com"))
            .await
            .get("output")
            .is_some()
    );
    let refused = send(
        &stack,
        &shop(principal(&stack, stack.core.a).await),
        Uuid::now_v7(),
        case("c@example.com"),
    )
    .await;
    assert_eq!(refused["error"]["name"], "Notify.LimitExceeded");
    let seconds: u64 = refused["error"]["cause"].as_str().unwrap().parse().unwrap();
    assert!((1..=3600).contains(&seconds));
    let replay = send(
        &stack,
        &shop(principal(&stack, stack.core.a).await),
        first,
        case("a@example.com"),
    )
    .await;
    assert_eq!(replay["output"]["replayed"], true, "a replay past the cap");
    assert!(
        send(&stack, &identity(), Uuid::now_v7(), invite())
            .await
            .get("output")
            .is_some()
    );
    let (status, other_tenant) = send_in(
        &stack,
        stack.core.b,
        &shop(principal(&stack, stack.core.b).await),
        Uuid::now_v7(),
        case("d@example.com"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        other_tenant.get("output").is_some(),
        "another tenant has its own hour"
    );
    stack.stop().await;
}

/// C22, R4: a repeated `Idempotency-Key` answers the first message, renders nothing and queues
/// nothing; another key is another mail. The key must be the body's `callId`.
#[sqlx::test(migrations = false)]
async fn dedupe_on_the_idempotency_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let call_id = Uuid::now_v7();
    let first = send(&stack, &identity(), call_id, invite()).await;
    stack.core.templates.store(false, Ordering::SeqCst);
    let reads = stack.core.template_reads.load(Ordering::SeqCst);
    let again = send(&stack, &identity(), call_id, invite()).await;
    assert_eq!(again["output"]["id"], first["output"]["id"]);
    assert_eq!(again["output"]["replayed"], true);
    assert_eq!(
        stack.core.template_reads.load(Ordering::SeqCst),
        reads,
        "no render"
    );
    stack.core.templates.store(true, Ordering::SeqCst);
    let mut admin = stack.store.tdb.admin().await;
    let outbox: i64 = sqlx::query_scalar("SELECT count(*) FROM notify.outbox")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(outbox, 1);
    assert_eq!(rows(&stack).await[0].3, Some(call_id.to_string()));
    // The body's callId must be the signed Idempotency-Key.
    let body = body(&identity(), Uuid::now_v7(), invite());
    let response = stack
        .native(&Native {
            idempotency_key: Some(&call_id.to_string()),
            caller: Some(system_caller("kn-identity")),
            ..Native::post(PATH, stack.core.a, &body)
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    stack.stop().await;
}

/// A tracing writer into one buffer.
#[derive(Clone, Default)]
pub(crate) struct Captured(pub(crate) Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Self;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// C6: a port call's input (a secret-marked variable), output and error cause reach no log line
/// or span at any level.
#[sqlx::test(migrations = false)]
async fn bodies_are_never_logged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let captured = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_span_events(tracing_subscriber::fmt::format::FmtSpan::FULL)
        .with_writer(captured.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let stack = Stack::new(pool, connect).await;
    let sent = send(&stack, &identity(), Uuid::now_v7(), invite()).await;
    let refused = send(&stack, &shop(principal(&stack, stack.core.a).await), Uuid::now_v7(), json!({"to": "ada@example.com", "templateKey": "case.opened", "variables": {"number": 7, "SECRET-MEMBER": "SECRET-VALUE"}})).await;
    assert_eq!(refused["error"]["name"], "Notify.Invalid");
    assert!(!refused.to_string().contains("SECRET-VALUE"));
    let id = sent["output"]["id"].as_str().unwrap().to_owned();
    stack.stop().await;
    let text = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    for secret in [
        "SECRET-LINK",
        "SECRET-VALUE",
        "ada@example.com",
        "Ada",
        id.as_str(),
    ] {
        assert!(!text.contains(secret), "{secret} was logged");
    }
}

/// Kn-dev spec p5/13 C3: a suppressed port send counts toward the module cap like any created
/// message, so the cap is no probe of the list.
#[sqlx::test(migrations = false)]
async fn suppressed_sends_count_toward_the_module_cap(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = Stack::new(pool, connect).await;
    {
        let mut list = stack.core.suppressions.lock().unwrap();
        for address in ["a@example.com", "b@example.com"] {
            list.insert((stack.core.a, address.to_owned()), "BOUNCE".to_owned());
        }
    }
    let from = shop(principal(&stack, stack.core.a).await);
    for address in ["a@example.com", "b@example.com"] {
        let answer = send(&stack, &from, Uuid::now_v7(), case(address)).await;
        assert_eq!(answer["output"]["status"], "SUPPRESSED", "{answer}");
    }
    let refused = send(&stack, &from, Uuid::now_v7(), case("c@example.com")).await;
    assert_eq!(
        refused["error"]["name"], "Notify.LimitExceeded",
        "{refused}"
    );
    stack.stop().await;
}

/// A send of `node.notice` (its subject the brand's name at the node) naming `org_node`.
fn notice(org_node: Value) -> Value {
    json!({"to": "ada@example.com", "templateKey": "node.notice", "orgNode": org_node})
}

/// Kn-dev spec p9/08 R18, R19: kn-identity's system call names the recipient's node as `orgNode`
/// (port v1 and v2): the message stores it, and the template read names it for the brand. The
/// tenant's own id is the root: stored `NULL`, no node named.
#[sqlx::test(migrations = false)]
async fn identity_port_call_takes_its_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let node = Uuid::now_v7();
    let answer = send(&stack, &identity(), Uuid::now_v7(), notice(json!(node))).await;
    assert_eq!(answer["output"]["status"], "QUEUED", "{answer}");
    let mut v2 = body(&identity(), Uuid::now_v7(), notice(json!(node)));
    v2["version"] = 2.into();
    let key = v2["callId"].as_str().unwrap().to_owned();
    let response = stack
        .native(&Native {
            idempotency_key: Some(&key),
            caller: Some(identity().claim),
            ..Native::post(PATH, stack.core.a, &v2)
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let answer = json_response(response).await;
    assert_eq!(answer["output"]["status"], "QUEUED", "{answer}");
    let root = send(
        &stack,
        &identity(),
        Uuid::now_v7(),
        notice(json!(stack.core.a)),
    )
    .await;
    assert_eq!(root["output"]["status"], "QUEUED", "{root}");
    assert_eq!(
        crate::api::tests::stored_nodes(&stack, stack.core.a).await,
        [Some(node), Some(node), None]
    );
    let queries = stack.core.template_queries.lock().unwrap().clone();
    assert_eq!(queries.len(), 3);
    assert!(queries[0].contains(&format!("orgNode={node}")));
    assert!(queries[1].contains(&format!("orgNode={node}")));
    assert!(!queries[2].contains("orgNode"));
    stack.stop().await;
}

/// Kn-dev spec p9/08 R19: the node is stored as given, with no existence check (core answers an
/// unknown node as the root); a value that is not a UUID is the port's validation error.
#[sqlx::test(migrations = false)]
async fn stores_the_node_as_given(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let unknown = Uuid::from_u128(0x0123_4567_89ab_7def_8123_4567_89ab_cdef);
    let answer = send(&stack, &identity(), Uuid::now_v7(), notice(json!(unknown))).await;
    assert_eq!(answer["output"]["status"], "QUEUED", "{answer}");
    for bad in [json!("not-a-node"), json!(7), json!(null)] {
        let refused = send(&stack, &identity(), Uuid::now_v7(), notice(bad.clone())).await;
        assert_eq!(
            refused,
            json!({"error": {"name": "Notify.Invalid", "cause": "format at /orgNode"}}),
            "{bad}"
        );
    }
    assert_eq!(
        crate::api::tests::stored_nodes(&stack, stack.core.a).await,
        [Some(unknown)]
    );
    stack.stop().await;
}

/// Kn-dev spec p9/08 R19: only kn-identity's system call names a node until slice 06 gives
/// module calls theirs. Any other caller, a module or another system module, naming `orgNode`
/// is `Notify.Invalid` at `/orgNode`, and nothing is stored or rendered.
#[sqlx::test(migrations = false)]
async fn a_module_port_call_cannot_name_a_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let node = Uuid::now_v7();
    let principal = principal(&stack, stack.core.a).await;
    let other = From {
        claim: system_caller("kn-other"),
        module: "kn-other",
        tier: "system",
        install: None,
    };
    for from in [shop(principal), other] {
        let mut input = case("bob@example.com");
        input["orgNode"] = json!(node);
        let refused = send(&stack, &from, Uuid::now_v7(), input).await;
        assert_eq!(
            refused,
            json!({"error": {"name": "Notify.Invalid", "cause": "unknown at /orgNode"}}),
            "{}",
            from.module
        );
    }
    assert_eq!(stack.core.template_reads.load(Ordering::SeqCst), 0);
    assert!(
        crate::api::tests::stored_nodes(&stack, stack.core.a)
            .await
            .is_empty()
    );
    stack.stop().await;
}

/// Kn-dev spec p11/05 R20, R21, R23: only core names files, from version 5, for one person. They are
/// kept with the mail and nowhere else: not in the inbox, the log or an answer.
#[sqlx::test(migrations = false)]
async fn files_are_cores_alone_to_name(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let tenant = stack.core.a;
    let mut admin = stack.store.tdb.admin().await;
    sqlx::query(
        "WITH channels AS (INSERT INTO public.notification_channel(id,tenant_id,key,display_name,addressing,parts,updated_at) \
         VALUES(gen_random_uuid(),$1,'email','Email','user','[\"subject\",\"html\",\"text\"]',now())) \
         INSERT INTO public.channel_provider(id,tenant_id,name,channel,kind,native,updated_at) \
         VALUES(gen_random_uuid(),$1,'smtp','email','native','smtp',now())",
    )
    .bind(tenant)
    .execute(&mut admin)
    .await
    .unwrap();
    let person = Uuid::now_v7();
    sqlx::query("INSERT INTO public.platform_user(id,tenant_id,email,user_type,status,updated_at) VALUES($1,$2,'ada@example.com','INTERNAL','ACTIVE',now())")
        .bind(person)
        .bind(tenant)
        .execute(&mut admin)
        .await
        .unwrap();
    let core = || From {
        claim: system_caller("kn-core"),
        module: "kn-core",
        ..identity()
    };
    let file = json!({"kind": "report-file", "id": Uuid::now_v7(), "name": "Won deals.pdf"});
    let input = |extra: Value| {
        let mut input = json!({"recipient": person, "templateKey": "case.opened",
            "variables": {"number": "7"}, "attachments": [file]});
        for (key, value) in extra.as_object().unwrap() {
            input[key] = value.clone();
        }
        input
    };
    let notify = async |from: From, version: u64, input: Value| {
        let call_id = Uuid::now_v7();
        let mut body = body(&from, call_id, input);
        body["op"] = json!(OP_NOTIFY);
        body["version"] = json!(version);
        let response = stack
            .native(&Native {
                idempotency_key: Some(&call_id.to_string()),
                caller: Some(from.claim.clone()),
                ..Native::post(NOTIFY_PATH, tenant, &body)
            })
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        serde_json::from_slice::<Value>(&response.bytes().await.unwrap()).unwrap()
    };
    let shopkeeper = principal(&stack, tenant).await;
    let refused = |cause: &str| json!({"error": {"name": "Notify.Invalid", "cause": cause}});
    let not_allowed = refused("not allowed at /attachments");
    assert_eq!(notify(identity(), 5, input(json!({}))).await, not_allowed);
    assert_eq!(
        notify(shop(shopkeeper), 5, input(json!({}))).await,
        not_allowed
    );
    assert_eq!(notify(core(), 4, input(json!({}))).await, not_allowed);
    let six = Value::Array(vec![file.clone(); 6]);
    assert_eq!(
        notify(core(), 5, input(json!({"attachments": six}))).await,
        refused("size at /attachments")
    );
    let with_bytes =
        json!([{"kind": "report-file", "id": Uuid::now_v7(), "name": "a.pdf", "content": "AAAA"}]);
    assert_eq!(
        notify(core(), 5, input(json!({"attachments": with_bytes}))).await,
        refused("format at /attachments/0")
    );
    assert!(rows(&stack).await.is_empty());

    let sent = notify(core(), 5, input(json!({}))).await;
    assert_eq!(
        sent["output"]["deliveries"][0]["status"], "QUEUED",
        "{sent}"
    );
    assert!(!sent.to_string().contains("Won deals"), "{sent}");
    let (kept, user): (Value, Uuid) =
        sqlx::query_as("SELECT attachments, user_id FROM notify.email_message WHERE tenant_id=$1")
            .bind(tenant)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!((kept, user), (json!([file]), person));
    stack
        .core
        .permissions
        .lock()
        .unwrap()
        .retain(|p| p == "VIEW_EMAIL_LOG");
    let response = stack
        .request(
            Method::GET,
            "/alpha/api/notify/email-messages",
            tenant,
            stack.core.user_a,
            crate::api::AUDIENCE,
        )
        .send()
        .await
        .unwrap();
    let log = json_response(response).await;
    assert_eq!(log["meta"]["page"]["total"], 1, "{log}");
    assert!(
        !log.to_string().contains("Won deals") && !log.to_string().contains("ttachment"),
        "{log}"
    );
    drop(admin);
    stack.stop().await;
}

/// What a notification to a person by mail needs in `tenant`: the `email` channel and its relay.
async fn mail_channel(stack: &Stack, tenant: Uuid) {
    let mut admin = stack.store.tdb.admin().await;
    sqlx::query(
        "WITH channels AS (INSERT INTO public.notification_channel(id,tenant_id,key,display_name,addressing,parts,updated_at) \
         VALUES(gen_random_uuid(),$1,'email','Email','user','[\"subject\",\"html\",\"text\"]',now())) \
         INSERT INTO public.channel_provider(id,tenant_id,name,channel,kind,native,updated_at) \
         VALUES(gen_random_uuid(),$1,'smtp','email','native','smtp',now())",
    )
    .bind(tenant)
    .execute(&mut admin)
    .await
    .unwrap();
}

async fn person(stack: &Stack, tenant: Uuid, email: &str) -> Uuid {
    let id = Uuid::now_v7();
    let mut admin = stack.store.tdb.admin().await;
    sqlx::query("INSERT INTO public.platform_user(id,tenant_id,email,user_type,status,updated_at) VALUES($1,$2,$3,'INTERNAL','ACTIVE',now())")
        .bind(id)
        .bind(tenant)
        .bind(email)
        .execute(&mut admin)
        .await
        .unwrap();
    id
}

fn core_caller() -> From {
    From {
        claim: system_caller("kn-core"),
        module: "kn-core",
        ..identity()
    }
}

/// One call of `op` in tenant a with `call_id` as its key; the answer.
async fn op_as(
    stack: &Stack,
    from: &From,
    (op, path): (&str, &str),
    version: u64,
    call_id: Uuid,
    input: Value,
) -> Value {
    let mut body = body(from, call_id, input);
    body["op"] = json!(op);
    body["version"] = json!(version);
    let response = stack
        .native(&Native {
            idempotency_key: Some(&call_id.to_string()),
            caller: Some(from.claim.clone()),
            ..Native::post(path, stack.core.a, &body)
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&response.bytes().await.unwrap()).unwrap()
}

const NOTIFY: (&str, &str) = (OP_NOTIFY, NOTIFY_PATH);
const STATUSES: (&str, &str) = (OP_STATUSES, STATUSES_PATH);

async fn notify_as(stack: &Stack, from: &From, version: u64, input: Value) -> Value {
    op_as(stack, from, NOTIFY, version, Uuid::now_v7(), input).await
}

fn refused(cause: &str) -> Value {
    json!({"error": {"name": "Notify.Invalid", "cause": cause}})
}

/// A delivery of a report to `to`, as core sends one.
fn delivery(to: Value) -> Value {
    let id = Uuid::now_v7();
    let mut input = json!({
        "templateKey": "report.delivery",
        "variables": {"report": "Won deals", "figures": [{"label": "Revenue", "value": "1,204"}],
            "chart": true, "files": 1},
        "stop": {"kind": "report-schedule", "id": Uuid::now_v7()},
        "purpose": "report-delivery",
        "unlisted": true,
        "attachments": [
            {"kind": "report-delivery", "id": id, "part": "chart", "name": "Chart"},
            {"kind": "report-delivery", "id": id, "part": "pdf", "name": "Won deals.pdf"},
        ],
    });
    for (key, value) in to.as_object().unwrap() {
        input[key] = value.clone();
    }
    input
}

/// Kn-dev spec p11/06 R14, R19, R20, R25: what a delivery says is core's alone to say, from version 6,
/// and each member has one shape.
#[sqlx::test(migrations = false)]
async fn a_deliverys_members_are_cores_alone(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let tenant = stack.core.a;
    mail_channel(&stack, tenant).await;
    let to = json!({"recipient": person(&stack, tenant, "ada@example.com").await});
    let shopkeeper = principal(&stack, tenant).await;
    let whole = delivery(to.clone());
    for member in ["stop", "purpose", "unlisted", "address"] {
        let mut input =
            json!({"templateKey": "report.delivery", "variables": {"report": "Won deals"}});
        if member == "address" {
            input["address"] = json!("someone@example.com");
        } else {
            input["recipient"] = to["recipient"].clone();
            input[member] = whole[member].clone();
        }
        let not_allowed = refused(&format!("not allowed at /{member}"));
        for (from, version) in [(core_caller(), 5), (identity(), 6), (shop(shopkeeper), 6)] {
            let answer = notify_as(&stack, &from, version, input.clone()).await;
            assert_eq!(answer, not_allowed, "{} {version}", from.module);
        }
    }
    let mut early = json!({"attachments": whole["attachments"]});
    early["recipient"] = to["recipient"].clone();
    early["templateKey"] = json!("report.delivery");
    assert_eq!(
        notify_as(&stack, &core_caller(), 5, early).await,
        refused("format at /attachments/0")
    );
    let report_file = json!([{"kind": "report-file", "id": Uuid::now_v7(), "name": "a.pdf"}]);
    for (change, cause) in [
        (json!({"address": "nobody"}), "format at /address"),
        (json!({"address": 7}), "type at /address"),
        (json!({"stop": {"kind": "report"}}), "format at /stop"),
        (json!({"stop": true}), "type at /stop"),
        (json!({"purpose": "news"}), "format at /purpose"),
        (json!({"unlisted": "yes"}), "type at /unlisted"),
        (
            json!({"attachments": report_file}),
            "required at /recipient",
        ),
    ] {
        let mut input = delivery(json!({"address": "someone@example.com"}));
        for (key, value) in change.as_object().unwrap() {
            input[key] = value.clone();
        }
        let answer = notify_as(&stack, &core_caller(), 6, input).await;
        assert_eq!(answer, refused(cause), "{change}");
    }
    // Exactly one of a recipient, a target and an address, and only mail goes to an address.
    for both in [
        json!({"address": "someone@example.com", "recipient": to["recipient"]}),
        json!({}),
        json!({"address": "someone@example.com", "channels": ["push"]}),
    ] {
        let answer = notify_as(&stack, &core_caller(), 6, delivery(both.clone())).await;
        assert_eq!(
            answer["error"]["name"], "Notify.Invalid",
            "{both}: {answer}"
        );
    }
    assert!(rows(&stack).await.is_empty());
    stack.stop().await;
}

/// Kn-dev spec p11/06 R14, R20: a mail to an address names no user, keeps its files and its stop, and
/// is bulk mail: whatever suppression the address has, it gets none. To a person the mail is their
/// own, so an opt-out from news does not stop it.
#[sqlx::test(migrations = false)]
async fn mail_to_an_address_is_suppressed_as_news_is(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = Stack::new(pool, connect).await;
    let tenant = stack.core.a;
    mail_channel(&stack, tenant).await;
    let input = delivery(json!({"address": "someone@example.com"}));
    let call = Uuid::now_v7();
    let sent = op_as(&stack, &core_caller(), NOTIFY, 6, call, input.clone()).await;
    assert_eq!(
        sent["output"]["deliveries"][0]["status"], "QUEUED",
        "{sent}"
    );
    assert!(!sent.to_string().contains("someone@"), "{sent}");
    // R28 of p10/13: the call's id is its key, for an address as for a person.
    let again = op_as(&stack, &core_caller(), NOTIFY, 6, call, input.clone()).await;
    assert_eq!(again["output"]["id"], sent["output"]["id"], "{again}");
    let mut admin = stack.store.tdb.admin().await;
    type Row = (
        Option<Uuid>,
        bool,
        bool,
        Option<Value>,
        Option<Uuid>,
        String,
    );
    let kept: Vec<Row> = sqlx::query_as("SELECT user_id, bulk, unlisted, attachments, stop_schedule_id, convert_from(body_html,'UTF8') FROM notify.email_message WHERE tenant_id=$1")
        .bind(tenant)
        .fetch_all(&mut admin)
        .await
        .unwrap();
    assert_eq!(kept.len(), 1, "a replay stores nothing");
    let (user, bulk, unlisted, files, stop, html) = &kept[0];
    assert_eq!((*user, *bulk, *unlisted), (None, true, true));
    assert_eq!(files.as_ref(), Some(&input["attachments"]));
    assert_eq!(json!(stop.unwrap()), input["stop"]["id"]);
    // The link is minted for each attempt: only what stands for it is stored.
    assert!(
        html.contains(&format!("href=\"kn-stop-{}\"", stop.unwrap())),
        "{html}"
    );

    let ada = person(&stack, tenant, "ada@example.com").await;
    for (reason, address, to_person) in [
        ("UNSUBSCRIBE", "SKIPPED", "QUEUED"),
        ("COMPLAINT", "SKIPPED", "SKIPPED"),
        ("BOUNCE", "SKIPPED", "SKIPPED"),
    ] {
        for email in ["someone@example.com", "ada@example.com"] {
            let key = (tenant, email.to_owned());
            let mut all = stack.core.suppressions.lock().unwrap();
            all.insert(key, reason.to_owned());
        }
        for (to, expected) in [
            (json!({"address": "Someone@Example.com"}), address),
            (json!({"recipient": ada}), to_person),
        ] {
            let sent = notify_as(&stack, &core_caller(), 6, delivery(to.clone())).await;
            let first = &sent["output"]["deliveries"][0];
            assert_eq!(first["status"], expected, "{reason} {to}: {sent}");
            let id = &sent["output"]["id"];
            let input = json!({"notifications": [id]});
            let states = op_as(&stack, &core_caller(), STATUSES, 6, Uuid::now_v7(), input).await;
            let error = (expected == "SKIPPED").then_some("SUPPRESSED");
            assert_eq!(
                states["output"]["notifications"],
                json!([{"id": id, "channels": [
                    {"channel": "email", "status": expected, "error": error}]}]),
                "{reason} {to}"
            );
        }
    }
    // One that goes out by no relay is a skipped row that names nobody.
    sqlx::query("DELETE FROM public.channel_provider WHERE tenant_id=$1")
        .bind(tenant)
        .execute(&mut admin)
        .await
        .unwrap();
    let nobody = delivery(json!({"address": "other@example.com"}));
    let sent = notify_as(&stack, &core_caller(), 6, nobody).await;
    let first = &sent["output"]["deliveries"][0];
    assert_eq!(first["skipReason"], "NO_PROVIDER", "{sent}");
    drop(admin);
    stack.stop().await;
}

/// Kn-dev spec p11/06 R11: a caller reads how its own notifications went, a system caller too, and
/// nobody reads another's or an address.
#[sqlx::test(migrations = false)]
async fn statuses_of_my_notifications_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let tenant = stack.core.a;
    mail_channel(&stack, tenant).await;
    let ada = person(&stack, tenant, "ada@example.com").await;
    let (mine, other) = (
        shop(principal(&stack, tenant).await),
        From {
            module: "acc-other",
            ..shop(principal(&stack, tenant).await)
        },
    );
    let input =
        json!({"recipient": ada, "templateKey": "case.opened", "variables": {"number": "7"}});
    let mut ids = Vec::new();
    for from in [&core_caller(), &mine, &identity()] {
        let sent = notify_as(&stack, from, 4, input.clone()).await;
        ids.push(sent["output"]["id"].clone());
    }
    let ask = json!({"notifications": ids});
    let asked = async |from: &From| {
        let answer = op_as(&stack, from, STATUSES, 6, Uuid::now_v7(), ask.clone()).await;
        answer["output"]["notifications"].clone()
    };
    let one = |id: &Value, status: &str, error: Value| json!([{"id": id, "channels": [{"channel": "email", "status": status, "error": error}]}]);
    assert_eq!(
        asked(&core_caller()).await,
        one(&ids[0], "QUEUED", json!(null))
    );
    assert_eq!(asked(&mine).await, one(&ids[1], "QUEUED", json!(null)));
    assert_eq!(asked(&other).await, json!([]));

    // What a relay said stays kn-notify's: the code alone is answered.
    let mut admin = stack.store.tdb.admin().await;
    sqlx::query("UPDATE notify.email_message SET status='FAILED', body_html=NULL, body_text=NULL, last_error='SMTP_PERMANENT: 550 ada@example.com unknown' WHERE notification_id=$1")
        .bind(ids[0].as_str().unwrap().parse::<Uuid>().unwrap())
        .execute(&mut admin)
        .await
        .unwrap();
    assert_eq!(
        asked(&core_caller()).await,
        one(&ids[0], "FAILED", json!("SMTP_PERMANENT"))
    );

    for (version, input, cause) in [
        (5, ask.clone(), "unknown at /notifications"),
        (6, json!({"notifications": []}), "size at /notifications"),
        (
            6,
            json!({"notifications": ["x"]}),
            "format at /notifications/0",
        ),
        (
            6,
            json!({"notifications": [ids[0], ids[0]]}),
            "unique at /notifications",
        ),
        (
            6,
            json!({"notifications": [ids[0]], "ids": [ids[0]]}),
            "unknown at /ids",
        ),
    ] {
        let answer = op_as(
            &stack,
            &core_caller(),
            STATUSES,
            version,
            Uuid::now_v7(),
            input,
        )
        .await;
        assert_eq!(answer, refused(cause));
    }
    drop(admin);
    stack.stop().await;
}

/// Kn-dev spec p11/06 R25: a delivery counts in its own budget and in no other, and nothing else
/// counts in it. One past it stores nothing.
#[sqlx::test(migrations = false)]
async fn reports_have_their_own_budget(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new_configured(pool, connect, |layers| {
        layers.values.push(kn_settings::PlatformValue {
            scope: kn_settings::Scope::Platform,
            tier_id: None,
            key: "notify.reports.max-sends-per-hour".to_owned(),
            value: 2.into(),
        });
    })
    .await;
    let tenant = stack.core.a;
    mail_channel(&stack, tenant).await;
    let ada = person(&stack, tenant, "ada@example.com").await;
    let shopkeeper = shop(principal(&stack, tenant).await);
    let case =
        json!({"recipient": ada, "templateKey": "case.opened", "variables": {"number": "7"}});
    // Core's other mail is in no budget, a module's in the modules' (2 here).
    for _ in 0..3 {
        let sent = notify_as(&stack, &core_caller(), 6, case.clone()).await;
        assert!(sent["output"]["id"].is_string(), "{sent}");
    }
    for _ in 0..2 {
        let sent = notify_as(&stack, &shopkeeper, 6, case.clone()).await;
        assert!(sent["output"]["id"].is_string(), "{sent}");
    }
    let call = Uuid::now_v7();
    let input = delivery(json!({"recipient": ada}));
    let first = op_as(&stack, &core_caller(), NOTIFY, 6, call, input.clone()).await;
    assert!(first["output"]["id"].is_string(), "{first}");
    let second = delivery(json!({"address": "someone@example.com"}));
    let second = notify_as(&stack, &core_caller(), 6, second).await;
    assert!(second["output"]["id"].is_string(), "{second}");
    let before = rows(&stack).await.len();
    let third = notify_as(
        &stack,
        &core_caller(),
        6,
        delivery(json!({"recipient": ada})),
    )
    .await;
    assert_eq!(third["error"]["name"], "Notify.LimitExceeded", "{third}");
    assert_eq!(rows(&stack).await.len(), before);
    // A repeat of one that was sent is answered, and the other mail goes on.
    let again = op_as(&stack, &core_caller(), NOTIFY, 6, call, input).await;
    assert_eq!(again["output"]["id"], first["output"]["id"], "{again}");
    let other = notify_as(&stack, &core_caller(), 6, case).await;
    assert!(other["output"]["id"].is_string(), "{other}");
    stack.stop().await;
}

/// Kn-dev spec p11/06 R14: that a delivery was sent at all can say what its recipient's records are, so
/// neither admin log has it, in a list, a count or by its id. Its own recipient's inbox has it.
#[sqlx::test(migrations = false)]
async fn an_unlisted_message_is_in_no_log(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let tenant = stack.core.a;
    mail_channel(&stack, tenant).await;
    let mut admin = stack.store.tdb.admin().await;
    sqlx::query(
        "WITH channels AS (INSERT INTO public.notification_channel(id,tenant_id,key,display_name,addressing,parts,updated_at) \
         VALUES(gen_random_uuid(),$1,'in-app','In-app','user','[\"title\",\"body\",\"route\"]',now())) \
         INSERT INTO public.channel_provider(id,tenant_id,name,channel,kind,native,updated_at) \
         VALUES(gen_random_uuid(),$1,'inbox','in-app','native','inbox',now())",
    )
    .bind(tenant)
    .execute(&mut admin)
    .await
    .unwrap();
    let reader = stack.core.user_a;
    let mut ids = Vec::new();
    for unlisted in [true, false] {
        let mut input = delivery(json!({"recipient": reader}));
        input["unlisted"] = json!(unlisted);
        let sent = notify_as(&stack, &core_caller(), 6, input).await;
        let notification: Uuid = sent["output"]["id"].as_str().unwrap().parse().unwrap();
        let of = async |sql: &'static str| -> Uuid {
            let mut admin = stack.store.tdb.admin().await;
            sqlx::query_scalar(sql)
                .bind(notification)
                .fetch_one(&mut admin)
                .await
                .unwrap()
        };
        ids.push((
            of("SELECT id FROM notify.email_message WHERE notification_id=$1").await,
            of("SELECT id FROM notify.channel_message WHERE notification_id=$1").await,
        ));
    }
    *stack.core.permissions.lock().unwrap() = vec![
        "VIEW_EMAIL_LOG".to_owned(),
        "VIEW_NOTIFICATION_LOG".to_owned(),
    ];
    let get = async |path: String| {
        let response = stack
            .request(Method::GET, &path, tenant, reader, crate::api::AUDIENCE)
            .send()
            .await
            .unwrap();
        (response.status(), response.text().await.unwrap())
    };
    let [(hidden_mail, hidden_inbox), (mail, inbox)] = ids[..] else {
        panic!("two notifications");
    };
    let (status, log) = get("/alpha/api/notify/email-messages".to_owned()).await;
    assert_eq!(status, StatusCode::OK, "{log}");
    let log: Value = serde_json::from_str(&log).unwrap();
    assert_eq!(log["meta"]["page"]["total"], 1, "{log}");
    assert_eq!(log["data"].as_array().unwrap().len(), 1);
    let (status, log) = get("/alpha/api/notify/deliveries".to_owned()).await;
    assert_eq!(status, StatusCode::OK, "{log}");
    let log: Value = serde_json::from_str(&log).unwrap();
    assert_eq!(log["data"].as_array().unwrap().len(), 2, "{log}");
    for (kind, hidden, shown) in [
        ("email-messages", hidden_mail, mail),
        ("deliveries", hidden_mail, mail),
        ("deliveries", hidden_inbox, inbox),
    ] {
        let one = |id: Uuid| format!("/alpha/api/notify/{kind}/{id}");
        assert_eq!(get(one(shown)).await.0, StatusCode::OK, "{kind}");
        assert_eq!(get(one(hidden)).await.0, StatusCode::NOT_FOUND, "{kind}");
    }
    let listed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM public.notification WHERE tenant_id=$1 AND recipient_id=$2",
    )
    .bind(tenant)
    .bind(reader)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(listed, 2, "both are in the person's own inbox");
    drop(admin);
    stack.stop().await;
}
