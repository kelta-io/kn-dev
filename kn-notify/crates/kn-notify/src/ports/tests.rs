//! `kn-notify.send` version 2 (kn-dev spec p6/06 C13): the header members, the From rule, the
//! Message-ID fixed when queued, and version 1 calls served as before. Version 3 (kn-dev spec
//! p6/08 C14): `statuses`, the calling module's own messages only.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use crate::admission::{AutoSubmitted, Headers};
use crate::api::tests::{Native, Stack, service_caller, system_caller};
use crate::settings::Values;
use crate::template::Rendered;
use axum::http::StatusCode;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

/// A version `version` call's input checked as the port checks it: the headers, or the cause
/// of the `Notify.Invalid` answer.
fn checked(version: u64, input: Value) -> Result<Headers, String> {
    match admission::port(&input, 65536, version) {
        Ok((_, headers)) => Ok(headers),
        Err(error) => match tools::refusal(error) {
            Ok(tools::ToolError::Invalid(cause)) => Err(cause),
            _ => panic!("not Notify.Invalid"),
        },
    }
}

fn with(member: &str, value: Value) -> Value {
    let mut input = json!({"to": "ada@example.com", "templateKey": "kn_support.reply"});
    input[member] = value;
    input
}

#[test]
fn send_v2_members_checked_against_their_grammar() {
    let good = checked(
        2,
        json!({
            "to": "ada@example.com", "templateKey": "kn_support.reply",
            "record": {"type": "kn_support_threads", "id": kn_wire_id::encode(kn_wire_id::Prefix::parse("thr").unwrap(), Uuid::now_v7())},
            "replyTo": "support+r.k1@reply.example.com", "fromName": "Example Support",
            "inReplyTo": "<CAF1x2y3@mail.example.net>",
            "references": ["<0a1b@mail.example.net>", "<CAF1x2y3@mail.example.net>"],
            "autoSubmitted": "auto-replied"
        }),
    )
    .unwrap();
    assert_eq!(
        good.reply_to.as_deref(),
        Some("support+r.k1@reply.example.com")
    );
    assert_eq!(good.from_name.as_deref(), Some("Example Support"));
    assert_eq!(
        good.references.as_deref(),
        Some("<0a1b@mail.example.net> <CAF1x2y3@mail.example.net>")
    );
    assert_eq!(good.auto_submitted, AutoSubmitted::Replied);
    let defaults = checked(2, with("locale", json!("en"))).unwrap();
    assert_eq!(defaults.auto_submitted, AutoSubmitted::Generated);
    assert!(defaults.reply_to.is_none() && defaults.references.is_none());
    let long = format!("<{}@{}>", "a".repeat(250), "b".repeat(250));
    assert!(checked(2, with("inReplyTo", json!(long))).is_ok());
    for (member, value, cause) in [
        (
            "replyTo",
            json!("Ada <ada@example.com>"),
            "format at /replyTo",
        ),
        (
            "replyTo",
            json!("ada@example.com\r\nBcc: x@example.com"),
            "format at /replyTo",
        ),
        ("replyTo", json!(7), "type at /replyTo"),
        ("fromName", json!(""), "format at /fromName"),
        ("fromName", json!("x".repeat(101)), "format at /fromName"),
        (
            "fromName",
            json!("Evil\r\nBcc: x@example.com"),
            "format at /fromName",
        ),
        ("fromName", json!("Tab\there"), "format at /fromName"),
        (
            "fromAddress",
            json!("not an address"),
            "format at /fromAddress",
        ),
        ("inReplyTo", json!("a@b"), "format at /inReplyTo"),
        ("inReplyTo", json!("<ab>"), "format at /inReplyTo"),
        ("inReplyTo", json!("<a b@c>"), "format at /inReplyTo"),
        ("inReplyTo", json!("<a<b@c>"), "format at /inReplyTo"),
        (
            "inReplyTo",
            json!(format!("<{}@b>", "a".repeat(251))),
            "format at /inReplyTo",
        ),
        (
            "inReplyTo",
            json!("<a@b>\r\nBcc: x@example.com"),
            "format at /inReplyTo",
        ),
        ("references", json!([]), "size at /references"),
        (
            "references",
            json!(["<a@b>", "x", "<c@d>"]),
            "format at /references/1",
        ),
        (
            "references",
            json!((0..21).map(|n| format!("<{n}@b>")).collect::<Vec<_>>()),
            "size at /references",
        ),
        (
            "references",
            json!(
                (0..20)
                    .map(|n| format!("<{n}{}@b>", "a".repeat(60)))
                    .collect::<Vec<_>>()
            ),
            "maxLength at /references",
        ),
        ("references", json!("<a@b>"), "type at /references"),
        (
            "autoSubmitted",
            json!("auto-notified"),
            "enum at /autoSubmitted",
        ),
    ] {
        assert_eq!(
            checked(2, with(member, value.clone())).err().as_deref(),
            Some(cause),
            "{member} {value}"
        );
    }
    // A record of a tenant collection with underscores is a valid linkage (kn-protocol
    // `email-message.v1` `$defs/recordIdentifier`), in version 1 too; another grammar is not.
    let record = |kind: &str| {
        let mut input = with("locale", json!("en"));
        input["record"] = json!({"type": kind, "id": kn_wire_id::encode(kn_wire_id::Prefix::parse("thr").unwrap(), Uuid::now_v7())});
        input
    };
    assert!(checked(1, record("kn_support_threads")).is_ok());
    assert_eq!(
        checked(1, record("Threads")).err().as_deref(),
        Some("type at /record/type")
    );
}

/// The values of a tenant whose own relay is `relay_host` (none: the platform relay) with
/// `notify.relay.from-address` `relay_from`.
fn values(relay_host: Option<&str>, relay_from: Option<&str>) -> Values {
    let mut tenant = vec![("notify.relay.port", json!(587))];
    if let Some(host) = relay_host {
        tenant.push(("notify.relay.host", json!(host)));
    }
    if let Some(from) = relay_from {
        tenant.push(("notify.relay.from-address", json!(from)));
    }
    Values::testing(
        crate::test_smtp::egress_definitions(),
        &[
            ("notify.smtp.host", json!("smtp.platform.example")),
            ("notify.from.address", json!("mail@platform.example")),
        ],
        &tenant,
    )
}

#[test]
fn from_address_needs_the_tenant_relay_and_its_domain() {
    let own = values(Some("smtp.example.com"), Some("mail@example.com")).relay();
    assert!(from_address(&own, "support@example.com"));
    assert!(
        from_address(&own, "Support@EXAMPLE.com"),
        "the domain ignores case"
    );
    assert!(!from_address(&own, "support@other.example"));
    assert!(
        !from_address(&own, "support@sub.example.com"),
        "not a subdomain"
    );
    assert!(!from_address(&own, "Ada <support@example.com>"));
    // Without the tenant's own relay, even the platform's domain is refused.
    let platform = values(None, Some("mail@example.com")).relay();
    assert!(!from_address(&platform, "support@example.com"));
    assert!(!from_address(&platform, "support@platform.example"));
    // A tenant relay without a From address has no domain to send from.
    assert!(!from_address(
        &values(Some("smtp.example.com"), None).relay(),
        "a@example.com"
    ));
    // The Message-ID's domain is the From's: the caller's, else the relay's.
    let id = Uuid::nil();
    assert_eq!(
        message_id(id, Some("support@Example.com"), &own).as_deref(),
        Some("<00000000-0000-0000-0000-000000000000@Example.com>")
    );
    assert_eq!(
        message_id(id, None, &platform).as_deref(),
        Some("<00000000-0000-0000-0000-000000000000@platform.example>")
    );
    let unset = Values::testing(crate::test_smtp::egress_definitions(), &[], &[]).relay();
    assert_eq!(message_id(id, None, &unset), None);
}

#[test]
fn auto_submitted_no_sends_no_header() {
    let settings = crate::smtp::Settings {
        host: Some("127.0.0.1"),
        port: 1025,
        tls: crate::smtp::Tls::None,
        credential: None,
        from_address: Some("sender@example.com"),
        from_name: None,
        timeout: Duration::from_secs(1),
        max_bytes: 1_048_576,
    };
    let rendered = Rendered {
        subject: Secret::new("Re: Login fails".to_owned()),
        html: Secret::new("<p>Fixed</p>".to_owned()),
        text: None,
    };
    let mime = |input: Value| {
        let headers = checked(2, input).unwrap();
        let prepared = crate::smtp::prepare_with(
            &settings,
            &Secret::new("ada@example.com".to_owned()),
            &rendered,
            Uuid::nil(),
            None,
            &headers,
            None,
            &[],
        )
        .unwrap();
        // Prepared keeps its message private; its Message-ID and the formatted text are what
        // the relay receives.
        crate::smtp::tests::formatted(prepared)
    };
    let no = mime(with("autoSubmitted", json!("no")));
    assert!(!no.contains("Auto-Submitted"), "{no}");
    let default = mime(with("locale", json!("en")));
    assert!(
        default.contains("Auto-Submitted: auto-generated"),
        "{default}"
    );
    let replied = mime(with("autoSubmitted", json!("auto-replied")));
    assert!(
        replied.contains("Auto-Submitted: auto-replied"),
        "{replied}"
    );
}

/// One call of the system caller `kn-identity` at `version`; the answer.
async fn call(stack: &Stack, version: u64, call_id: Uuid, input: Value) -> Value {
    let body = json!({
        "callId": call_id, "port": PORT, "version": version, "op": OP, "input": input,
        "caller": {"module": "kn-identity", "tier": "system", "tenantModule": null},
        "timeoutMs": 5000
    });
    let key = call_id.to_string();
    let response = stack
        .native(&Native {
            idempotency_key: Some(&key),
            caller: Some(system_caller("kn-identity")),
            ..Native::post(PATH, stack.core.a, &body)
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_str(&response.text().await.unwrap()).unwrap()
}

fn invite() -> Value {
    json!({"to": "ada@example.com", "templateKey": "user.invite", "locale": "en",
        "variables": {"firstName": "Ada", "actionUrl": "https://example.com/claim#SECRET-LINK"}})
}

/// (message_id, auto_submitted, reply_to, in_reply_to, reference_ids) of message `id`.
async fn row(
    stack: &Stack,
    id: &str,
) -> (
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let mut admin = stack.store.tdb.admin().await;
    sqlx::query_as("SELECT message_id,auto_submitted,reply_to,in_reply_to,reference_ids FROM notify.email_message WHERE id=$1")
        .bind(Uuid::parse_str(id).unwrap())
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

#[sqlx::test(migrations = false)]
async fn message_id_fixed_at_queue_and_answered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let mut input = invite();
    input["replyTo"] = json!("support+r.k1@reply.example.com");
    input["inReplyTo"] = json!("<CAF1x2y3@mail.example.net>");
    input["references"] = json!(["<0a1b@mail.example.net>", "<CAF1x2y3@mail.example.net>"]);
    input["autoSubmitted"] = json!("no");
    let call_id = Uuid::now_v7();
    let answer = call(&stack, 2, call_id, input.clone()).await;
    let output = &answer["output"];
    let id = output["id"].as_str().unwrap().to_owned();
    let expected = format!("<{id}@example.com>");
    assert_eq!(output["messageId"], json!(expected), "{answer}");
    let (stored, auto_submitted, reply_to, in_reply_to, references) = row(&stack, &id).await;
    assert_eq!(stored.as_deref(), Some(expected.as_str()));
    assert_eq!(auto_submitted, "no");
    assert_eq!(reply_to.as_deref(), Some("support+r.k1@reply.example.com"));
    assert_eq!(in_reply_to.as_deref(), Some("<CAF1x2y3@mail.example.net>"));
    assert_eq!(
        references.as_deref(),
        Some("<0a1b@mail.example.net> <CAF1x2y3@mail.example.net>")
    );
    // A repeat answers the same Message-ID.
    let again = call(&stack, 2, call_id, input).await;
    assert_eq!(again["output"]["replayed"], true);
    assert_eq!(again["output"]["messageId"], json!(expected));
    // Every attempt sends with it, and with the stored headers.
    let mut tx = stack
        .store
        .db
        .begin_tenant(&stack.store.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let claim = store::claim(
        &mut tx,
        Uuid::parse_str(&id).unwrap(),
        Duration::from_secs(60),
        5,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let store::Claim::Send(attempt) = claim else {
        panic!("the message is due");
    };
    assert_eq!(attempt.message_id.as_deref(), Some(expected.as_str()));
    assert_eq!(attempt.headers.auto_submitted, AutoSubmitted::No);
    // The email log shows the readable headers.
    let response = stack
        .request(
            axum::http::Method::GET,
            &format!("/alpha/api/notify/email-messages/{id}"),
            stack.core.a,
            stack.core.user_a,
            crate::api::AUDIENCE,
        )
        .send()
        .await
        .unwrap();
    let doc = crate::api::tests::json_response(response).await;
    let attributes = &doc["data"]["attributes"];
    assert_eq!(attributes["replyTo"], "support+r.k1@reply.example.com");
    assert_eq!(attributes["fromAddress"], Value::Null);
    assert_eq!(attributes["autoSubmitted"], "no");
    let text = doc.to_string();
    assert!(
        !text.contains("CAF1x2y3") && !text.contains(&expected),
        "{text}"
    );
    // Without the tenant's own relay, a fromAddress is refused and nothing is stored.
    let mut from = invite();
    from["fromAddress"] = json!("help@example.com");
    let refused = call(&stack, 2, Uuid::now_v7(), from).await;
    assert_eq!(
        refused,
        json!({"error": {"name": "Notify.Invalid", "cause": "tenantRelay at /fromAddress"}})
    );
    let mut admin = stack.store.tdb.admin().await;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notify.email_message")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(count, 1);
    drop(admin);
    stack.stop().await;
}

/// C14: v1 and v2 calls are served as before by the version 3 provider; `statuses` needs v3.
#[sqlx::test(migrations = false)]
async fn v1_and_v2_calls_unchanged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let v2 = call(&stack, 2, Uuid::now_v7(), invite()).await;
    let mut keys: Vec<&str> = v2["output"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["id", "locale", "messageId", "replayed", "status"],
        "{v2}"
    );
    let principal = principal(&stack, stack.core.a).await;
    for version in [1, 2] {
        let (status, _) = statuses_in(
            &stack,
            stack.core.a,
            &module("acc-shop", principal),
            version,
            json!({"ids": [Uuid::now_v7()]}),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "statuses is version 3's (v{version})"
        );
    }
    let answer = call(&stack, 1, Uuid::now_v7(), invite()).await;
    let output = answer["output"].as_object().unwrap();
    let mut keys: Vec<&str> = output.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["id", "locale", "replayed", "status"], "{answer}");
    let (stored, auto_submitted, reply_to, _, _) =
        row(&stack, output["id"].as_str().unwrap()).await;
    assert_eq!(auto_submitted, "auto-generated", "today's header");
    assert!(reply_to.is_none());
    assert!(stored.is_some(), "fixed internally, not answered");
    // The header members are version 2's: a version 1 call naming one is refused.
    for member in [
        "replyTo",
        "fromName",
        "fromAddress",
        "inReplyTo",
        "references",
        "autoSubmitted",
    ] {
        let mut input = invite();
        input[member] = json!("x");
        let refused = call(&stack, 1, Uuid::now_v7(), input).await;
        assert_eq!(refused["error"]["name"], "Notify.Invalid", "{member}");
        assert_eq!(
            refused["error"]["cause"],
            format!("unknown at /{member}"),
            "{member}"
        );
    }
    stack.stop().await;
}

/// A caller: the signed claim and the body's `caller`.
struct From {
    claim: kn_jose::call::Caller,
    module: &'static str,
    tier: &'static str,
}

fn module(id: &'static str, principal: Uuid) -> From {
    From {
        claim: service_caller(principal),
        module: id,
        tier: "tenant",
    }
}

fn identity() -> From {
    From {
        claim: system_caller("kn-identity"),
        module: "kn-identity",
        tier: "system",
    }
}

/// An install principal of `tenant`: a `SERVICE` user.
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

/// One call of `op` at `version` in `tenant` as `from`; the status and the answer.
async fn op_in(
    stack: &Stack,
    tenant: Uuid,
    from: &From,
    op: &str,
    version: u64,
    input: Value,
) -> (StatusCode, Value) {
    let call_id = Uuid::now_v7();
    let body = json!({
        "callId": call_id, "port": PORT, "version": version, "op": op, "input": input,
        "caller": {"module": from.module, "tier": from.tier, "tenantModule": null},
        "timeoutMs": 5000
    });
    let key = call_id.to_string();
    let path = if op == OP { PATH } else { STATUSES_PATH };
    let response = stack
        .native(&Native {
            idempotency_key: Some(&key),
            caller: Some(from.claim.clone()),
            ..Native::post(path, tenant, &body)
        })
        .send()
        .await
        .unwrap();
    let status = response.status();
    let text = response.text().await.unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

async fn statuses_in(
    stack: &Stack,
    tenant: Uuid,
    from: &From,
    version: u64,
    input: Value,
) -> (StatusCode, Value) {
    op_in(stack, tenant, from, OP_STATUSES, version, input).await
}

/// `from` sends `case.opened` in `tenant` at v3; the message id.
async fn sent(stack: &Stack, tenant: Uuid, from: &From) -> String {
    let input = json!({"to": "bob@example.com", "templateKey": "case.opened", "variables": {"number": "7"}});
    let (status, answer) = op_in(stack, tenant, from, OP, 3, input).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer["output"]["id"]
        .as_str()
        .expect("a queued message")
        .to_owned()
}

/// C14: `statuses` answers the calling module's own messages in the call's tenant, with the
/// stored error's code only; another module's, a system message and an unknown id are absent,
/// and a system caller is answered none.
#[sqlx::test(migrations = false)]
async fn statuses_answer_only_the_calling_modules_messages(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = Stack::new(pool, connect).await;
    let a = stack.core.a;
    let shop = module("acc-shop", principal(&stack, a).await);
    let other = module("acc-other", principal(&stack, a).await);
    let own = sent(&stack, a, &shop).await;
    let theirs = sent(&stack, a, &other).await;
    let system = call(&stack, 3, Uuid::now_v7(), invite()).await["output"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let unknown = Uuid::now_v7().to_string();
    let ids = json!({"ids": [own, theirs, system, unknown]});
    let (status, answer) = statuses_in(&stack, a, &shop, 3, ids.clone()).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer,
        json!({"output": {"messages": [{"id": own, "status": "QUEUED", "error": null}]}})
    );
    // The error is the stored code, never its text.
    let mut admin = stack.store.tdb.admin().await;
    sqlx::query("UPDATE notify.email_message SET status='FAILED',body_html=NULL,body_text=NULL,last_error='RELAY_REJECTED (535)' WHERE id=$1")
        .bind(Uuid::parse_str(&own).unwrap())
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let (_, answer) = statuses_in(&stack, a, &shop, 3, ids.clone()).await;
    assert_eq!(
        answer,
        json!({"output": {"messages": [{"id": own, "status": "FAILED", "error": "RELAY_REJECTED"}]}})
    );
    let (_, answer) = statuses_in(&stack, a, &other, 3, ids.clone()).await;
    assert_eq!(
        answer["output"]["messages"],
        json!([{"id": theirs, "status": "QUEUED", "error": null}])
    );
    let (status, answer) = statuses_in(&stack, a, &identity(), 3, ids).await;
    assert_eq!(
        (status, answer),
        (StatusCode::OK, json!({"output": {"messages": []}}))
    );
    stack.stop().await;
}

/// C14, C21: a module's message in another tenant is absent from this tenant's answer, though the
/// same module sent it.
#[sqlx::test(migrations = false)]
async fn statuses_of_another_tenant_are_absent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let (a, b) = (stack.core.a, stack.core.b);
    let in_a = module("acc-shop", principal(&stack, a).await);
    let in_b = module("acc-shop", principal(&stack, b).await);
    let of_b = sent(&stack, b, &in_b).await;
    let (status, answer) = statuses_in(&stack, a, &in_a, 3, json!({"ids": [of_b]})).await;
    assert_eq!(
        (status, answer),
        (StatusCode::OK, json!({"output": {"messages": []}}))
    );
    let (_, answer) = statuses_in(&stack, b, &in_b, 3, json!({"ids": [of_b]})).await;
    assert_eq!(answer["output"]["messages"][0]["id"], json!(of_b));
    stack.stop().await;
}

/// C14: the input's rules, each a `Notify.Invalid` cause at its pointer.
#[test]
fn statuses_input_rules() {
    let id = |n: u128| Uuid::from_u128(n).to_string();
    assert_eq!(
        status_ids(&json!({"ids": [id(1), id(2)]})).unwrap().len(),
        2
    );
    let ids: Vec<String> = (0..200).map(id).collect();
    assert!(status_ids(&json!({"ids": ids})).is_ok());
    let cases = [
        (json!([]), "type at /"),
        (json!({}), "required at /ids"),
        (json!({"ids": "x"}), "type at /ids"),
        (json!({"ids": []}), "size at /ids"),
        (
            json!({"ids": (0..201).map(id).collect::<Vec<_>>()}),
            "size at /ids",
        ),
        (json!({"ids": [id(1), id(1)]}), "unique at /ids"),
        (json!({"ids": [id(1), "x"]}), "format at /ids/1"),
        (
            json!({"ids": [Uuid::from_u128(1).simple().to_string()]}),
            "format at /ids/0",
        ),
        (
            json!({"ids": [id(1)], "module": "acc-other"}),
            "unknown at /module",
        ),
    ];
    for (input, cause) in cases {
        assert_eq!(status_ids(&input).unwrap_err(), cause, "{input}");
    }
    assert_eq!(
        error_code("RELAY_REJECTED (535)").as_deref(),
        Some("RELAY_REJECTED")
    );
    assert_eq!(
        error_code("CREDENTIAL_UNAVAILABLE: The vault did not answer").as_deref(),
        Some("CREDENTIAL_UNAVAILABLE")
    );
    assert_eq!(error_code("relay said no"), None);
    assert_eq!(error_code(""), None);
}
