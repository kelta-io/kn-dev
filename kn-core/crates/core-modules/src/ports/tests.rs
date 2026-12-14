#![allow(clippy::unwrap_used, clippy::expect_used)]

use http::HeaderMap;
use kn_egress::{Blocked, Response as Sent};

use super::*;
use crate::installs::store::Install;
use crate::manifest::Tier;
use crate::store::Partition;

/// kn-protocol `schemas/modules/port-call-vectors.json`, vendored (9083502).
fn vectors() -> Value {
    serde_json::from_str(include_str!("../../tests/fixtures/port-call-vectors.json")).unwrap()
}

fn manifest(module_id: &str, port: &str, version: u64, runtime: &str) -> Value {
    json!({
        "id": module_id,
        "provides": [{"port": port, "version": version, "operations": [
            {"op": "send", "runtime": runtime, "timeoutMs": 5000},
            {"op": "peek"},
        ]}],
    })
}

fn install_of(module_id: &str, status: &str, manifest: Value) -> InstallCall {
    let install = Install {
        id: Uuid::now_v7(),
        module_id: module_id.to_owned(),
        tenant_version_id: Some(Uuid::now_v7()),
        registry_version_id: None,
        name: "Example".to_owned(),
        version: "1.0.0".to_owned(),
        source: "tenant".to_owned(),
        origin: "fetched".to_owned(),
        url: None,
        base_url: Some("https://provider.example.com".to_owned()),
        enabled: status != "disabled",
        principal_id: Uuid::now_v7(),
        grants: json!({}),
        delegated_grants: None,
        delegation_profile_id: None,
        acknowledged_version: Some("1.0.0".to_owned()),
        last_error: None,
        notice_sequence: 1,
        delivered_sequence: 1,
        status: status.to_owned(),
        last_apply_id: None,
        settings: json!({}),
        setting_defaults: json!({}),
    };
    let mut version = version_of(module_id, Origin::Fetched, manifest);
    version.base_url = install.base_url.clone();
    InstallCall {
        install,
        health: None,
        version,
        settings: json!({}),
    }
}

fn version_of(module_id: &str, origin: Origin, manifest: Value) -> Version {
    Version {
        id: Uuid::now_v7(),
        partition: if origin == Origin::Distribution {
            Partition::Platform
        } else {
            Partition::Tenant
        },
        module_id: module_id.to_owned(),
        version: "2.0.0".to_owned(),
        tier: if origin == Origin::Distribution {
            Tier::Platform
        } else {
            Tier::Tenant
        },
        origin,
        url: None,
        base_url: None,
        name: module_id.to_owned(),
        description: None,
        author: None,
        manifest: Some(manifest),
        manifest_sha256: "0".repeat(64),
        package_sha256: "0".repeat(64),
        ui_sha256: None,
        bytes: 0,
        files: Vec::new(),
        withdrawn: false,
        created_at: jiff::Timestamp::UNIX_EPOCH,
    }
}

fn reason(result: Result<Provider, PortError>) -> &'static str {
    match result {
        Ok(provider) => match provider.transport {
            Transport::Http(_) => "http",
            Transport::Native { .. } => "native",
        },
        Err(error) => error.outcome(),
    }
}

/// C11: the call id is kn-protocol's UUIDv5 of the tenant, the caller, the port, the op and the
/// key; every vector differs from every other; without a key each call is new.
#[test]
fn call_id_is_scoped_by_tenant_caller_port_op_and_key() {
    let all = vectors();
    assert_eq!(
        all["namespace"].as_str().unwrap(),
        CALL_ID_NAMESPACE.to_string(),
        "the namespace is kn-protocol's"
    );
    let mut seen = std::collections::BTreeSet::new();
    for vector in all["vectors"].as_array().unwrap() {
        let s = |member: &str| vector[member].as_str().unwrap();
        let tenant = Uuid::parse_str(s("tenantId")).unwrap();
        let id = call_id(tenant, s("caller"), s("port"), s("op"), Some(s("key")));
        assert_eq!(id.to_string(), s("callId"), "{}", s("description"));
        assert!(seen.insert(id), "{} is unique", s("description"));
    }
    assert!(seen.len() >= 7);
    let install = Requester::Install {
        id: Uuid::parse_str("0193f5a2-7000-7000-8000-000000000a01").unwrap(),
        principal: Uuid::now_v7(),
        module_id: "acc-shop".to_owned(),
        binding: None,
    };
    assert_eq!(install.key(), "tenant-module:0193f5a2-7000-7000-8000-000000000a01");
    let system = Requester::System {
        module_id: "kn-identity".to_owned(),
    };
    assert_eq!(system.key(), "module:kn-identity");
    let tenant = Uuid::now_v7();
    let one = call_id(tenant, &install.key(), "acc-crm.lookup", "find", None);
    let two = call_id(tenant, &install.key(), "acc-crm.lookup", "find", None);
    assert_ne!(one, two, "no key: a new UUIDv7 per call");
    assert_eq!(one.get_version_num(), 7);
}

/// C4, C10 and kn-dev spec p4/13 C8: a module the seed holds resolves only to its non-withdrawn
/// distribution version, never to an install, even one of that id; a distribution provider goes
/// through the native transport. Any other module resolves only to the tenant's install of it.
#[test]
fn a_seeded_namespace_resolves_only_to_the_distribution_version() {
    assert_eq!(provider_of("kn-notify.send"), "kn-notify");
    assert_eq!(provider_of("acc-crm.v2.lookup"), "acc-crm");
    assert_eq!(Source::of(true), Source::Distribution);
    assert_eq!(Source::of(false), Source::Install);

    let port = "kn-notify.send";
    let provided = manifest("kn-notify", port, 1, "native");
    // An install named after the distribution module: never looked at.
    let squatter = install_of("kn-notify", "active", provided.clone());
    assert_eq!(
        reason(choose(port, 1, "send", true, Some(squatter), None)),
        "no-provider"
    );
    let distribution = version_of("kn-notify", Origin::Distribution, provided.clone());
    let squatter = install_of("kn-notify", "active", provided.clone());
    let chosen = choose(port, 1, "send", true, Some(squatter), Some(&distribution)).unwrap();
    assert_eq!(chosen.module_id, "kn-notify");
    assert!(matches!(&chosen.transport, Transport::Native { module_id } if module_id == "kn-notify"));
    assert_eq!(chosen.operation.timeout_ms, 5000);

    // A registered (not seeded) or withdrawn version, or another module's, is no provider.
    let registered = version_of("kn-notify", Origin::Registered, provided.clone());
    assert_eq!(
        reason(choose(port, 1, "send", true, None, Some(&registered))),
        "no-provider"
    );
    let mut withdrawn = distribution.clone();
    withdrawn.withdrawn = true;
    assert_eq!(
        reason(choose(port, 1, "send", true, None, Some(&withdrawn))),
        "no-provider"
    );
    let other = version_of("kn-identity", Origin::Distribution, provided.clone());
    assert_eq!(reason(choose(port, 1, "send", true, None, Some(&other))), "no-provider");
    // Below the caller's version; an operation it does not offer.
    assert_eq!(
        reason(choose(port, 2, "send", true, None, Some(&distribution))),
        "no-provider"
    );
    assert_eq!(
        reason(choose(port, 1, "nope", true, None, Some(&distribution))),
        "unknown-op"
    );
    // A distribution operation that is not native cannot be reached: it has no install.
    let http = version_of(
        "kn-notify",
        Origin::Distribution,
        manifest("kn-notify", port, 1, "http"),
    );
    assert_eq!(reason(choose(port, 1, "send", true, None, Some(&http))), "not-deployed");

    // A tenant namespace: only the tenant's install, never a distribution version.
    let port = "acc-crm.lookup";
    let crm = manifest("acc-crm", port, 3, "http");
    let seeded = version_of("acc-crm", Origin::Distribution, crm.clone());
    assert_eq!(
        reason(choose(port, 1, "send", false, None, Some(&seeded))),
        "no-provider"
    );
    let active = install_of("acc-crm", "active", crm.clone());
    assert_eq!(reason(choose(port, 3, "send", false, Some(active), None)), "http");
    let disabled = install_of("acc-crm", "disabled", crm.clone());
    assert_eq!(
        reason(choose(port, 1, "send", false, Some(disabled), None)),
        "not-active"
    );
    let other = install_of("acc-shop", "active", crm);
    assert_eq!(reason(choose(port, 1, "send", false, Some(other), None)), "no-provider");
}

/// Kn-dev spec p4/13 C8: a `kn-` id that is not the seed's (kn-billing: registered by the
/// operator, installed by a tenant) resolves to the tenant's install, whatever its prefix.
#[test]
fn a_registered_kn_namespace_resolves_to_the_install() {
    let port = "kn-billing.entitlements";
    assert_eq!(provider_of(port), "kn-billing");
    let provided = manifest("kn-billing", port, 1, "http");
    let active = install_of("kn-billing", "active", provided.clone());
    assert_eq!(reason(choose(port, 1, "send", false, Some(active), None)), "http");
    // A distribution row of another origin is not looked at; no install, no provider.
    let registered = version_of("kn-billing", Origin::Registered, provided.clone());
    assert_eq!(
        reason(choose(port, 1, "send", false, None, Some(&registered))),
        "no-provider"
    );
    let disabled = install_of("kn-billing", "disabled", provided);
    assert_eq!(
        reason(choose(port, 1, "send", false, Some(disabled), None)),
        "not-active"
    );
}

/// Kn-dev spec p4/13 C8: a module the seed ever held keeps its namespace when every one of its
/// versions is withdrawn: nothing serves its ports, and no install of that id is ever looked at.
#[test]
fn a_withdrawn_seed_namespace_never_resolves_to_an_install() {
    let port = "kn-notify.send";
    let provided = manifest("kn-notify", port, 1, "native");
    let mut withdrawn = version_of("kn-notify", Origin::Distribution, provided.clone());
    withdrawn.withdrawn = true;
    let install = install_of("kn-notify", "active", provided.clone());
    assert_eq!(
        reason(choose(port, 1, "send", true, Some(install), Some(&withdrawn))),
        "no-provider"
    );
    let install = install_of("kn-notify", "active", provided);
    assert_eq!(
        reason(choose(port, 1, "send", true, Some(install), None)),
        "no-provider"
    );
}

/// C1, C12: an operation's deadline defaults to 10 s; the call's is the least of it and the
/// caller's.
#[test]
fn the_deadline_is_the_least_of_the_operation_and_the_caller() {
    let op = operation(
        &manifest("acc-crm", "acc-crm.lookup", 1, "http"),
        "acc-crm.lookup",
        1,
        "peek",
    )
    .unwrap();
    assert_eq!((op.runtime, op.timeout_ms), (Runtime::Http, DEFAULT_TIMEOUT_MS));
    assert_eq!(deadline(10_000, None), Duration::from_millis(10_000));
    assert_eq!(deadline(10_000, Some(500)), Duration::from_millis(500));
    assert_eq!(deadline(2_000, Some(30_000)), Duration::from_millis(2_000));
}

fn attributes(members: Value) -> Vec<u8> {
    json!({"data": {"type": PORT_CALLS, "attributes": members}})
        .to_string()
        .into_bytes()
}

fn problem(bytes: &[u8], max: u64) -> (StatusCode, String, String) {
    let Err(error) = parse(bytes, max) else {
        panic!("accepted");
    };
    (
        error.status(),
        error.code().to_owned(),
        error.errors()[0]["source"]["pointer"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    )
}

/// C8 (3): a missing, ill-typed or unknown member is `400` at its pointer, checked in order;
/// `input` over the cap is `maxBytes`; the input's bytes are kept as sent.
#[test]
fn the_body_is_checked_at_its_pointers() {
    let bad = |code: &str, pointer: &str| (StatusCode::BAD_REQUEST, code.to_owned(), pointer.to_owned());
    assert_eq!(problem(b"[]", 1024), bad("INVALID_PAYLOAD", ""));
    assert_eq!(
        problem(br#"{"data": {"type": "x", "attributes": {}}}"#, 1024),
        bad("INVALID_PAYLOAD", "/data/type")
    );
    assert_eq!(
        problem(
            br#"{"data": {"type": "port-calls", "id": "x", "attributes": {}}}"#,
            1024
        ),
        bad("INVALID_PAYLOAD", "/data/id")
    );
    assert_eq!(
        problem(&attributes(json!({"op": "find", "input": {}})), 1024),
        bad("INVALID_PAYLOAD", "/data/attributes/port")
    );
    assert_eq!(
        problem(&attributes(json!({"port": "crm", "op": "find", "input": {}})), 1024),
        bad("pattern", "/data/attributes/port")
    );
    assert_eq!(
        problem(
            &attributes(json!({"port": "acc-crm.lookup", "op": 7, "input": {}})),
            1024
        ),
        bad("INVALID_PAYLOAD", "/data/attributes/op")
    );
    assert_eq!(
        problem(
            &attributes(json!({"port": "acc-crm.lookup", "op": "find", "input": [1]})),
            1024
        ),
        bad("INVALID_PAYLOAD", "/data/attributes/input")
    );
    let big = json!({"port": "acc-crm.lookup", "op": "find", "input": {"x": "y".repeat(5000)}});
    let error = parse(&attributes(big), 1024).err().unwrap();
    assert_eq!(error.code(), "maxBytes");
    assert_eq!(error.errors()[0]["meta"]["maxBytes"], 1024);
    assert_eq!(
        problem(
            &attributes(json!({"port": "acc-crm.lookup", "op": "find", "input": {}, "idempotencyKey": "a b"})),
            1024
        ),
        bad("pattern", "/data/attributes/idempotencyKey")
    );
    assert_eq!(
        problem(
            &attributes(json!({"port": "acc-crm.lookup", "op": "find", "input": {}, "timeoutMs": 99})),
            1024
        ),
        bad("minValue", "/data/attributes/timeoutMs")
    );
    assert_eq!(
        problem(
            &attributes(json!({"port": "acc-crm.lookup", "op": "find", "input": {}, "timeoutMs": 30001})),
            1024
        ),
        bad("maxValue", "/data/attributes/timeoutMs")
    );
    assert_eq!(
        problem(
            &attributes(json!({"port": "acc-crm.lookup", "op": "find", "input": {}, "module": "kn-identity"})),
            1024
        ),
        bad("INVALID_PAYLOAD", "/data/attributes/module")
    );

    let body = br#"{"data": {"type": "port-calls", "attributes": {"port": "acc-crm.lookup", "op": "find",
        "input": {"email" : "ada@example.com"}, "idempotencyKey": "A-z_0.9:x", "timeoutMs": 500}}}"#;
    let ok = parse(body, 1024).unwrap();
    assert_eq!((ok.port.as_str(), ok.op.as_str()), ("acc-crm.lookup", "find"));
    assert_eq!(ok.input.expose().as_ref(), br#"{"email" : "ada@example.com"}"#);
    assert_eq!(ok.idempotency_key.as_deref(), Some("A-z_0.9:x"));
    assert_eq!(ok.timeout_ms, Some(500));
}

/// C7: the provider's body carries the caller's input bytes as sent, the caller and the deadline.
#[test]
fn the_providers_body_is_port_call_v1() {
    let request = parse(
        &attributes(json!({"port": "acc-crm.lookup", "op": "find", "input": {"email": "ada@example.com"}})),
        1024,
    )
    .unwrap();
    let id = Uuid::parse_str("0193f5a2-7000-7000-8000-000000000a01").unwrap();
    let (node, assignment) = (Uuid::now_v7(), Uuid::now_v7());
    let requester = Requester::Install {
        id,
        principal: Uuid::now_v7(),
        module_id: "acc-shop".to_owned(),
        binding: Some((node, assignment)),
    };
    let call = Uuid::now_v7();
    let bytes = body(call, &request, 1, &requester, Duration::from_millis(10_000));
    let sent: Value = serde_json::from_slice(bytes.expose()).unwrap();
    assert_eq!(
        sent,
        json!({"callId": call, "port": "acc-crm.lookup", "version": 1, "op": "find",
            "input": {"email": "ada@example.com"},
            "caller": {"module": "acc-shop", "tier": "tenant", "tenantModule": id},
            "timeoutMs": 10000})
    );
    let claim = serde_json::to_value(requester.claim()).unwrap();
    assert_eq!(claim["user_type"], "SERVICE");
    assert_eq!(claim["source"], "port");
    // Kn-dev spec p9/06 R43: a port call names the principal's binding.
    assert_eq!(claim["nid"], node.to_string());
    assert_eq!(claim["aid"], assignment.to_string());
    let system = Requester::System {
        module_id: "kn-identity".to_owned(),
    };
    assert_eq!(
        system.body(),
        json!({"module": "kn-identity", "tier": "system", "tenantModule": null})
    );
    let claim = serde_json::to_value(system.claim()).unwrap();
    assert_eq!(
        claim,
        json!({"sub": "kn-identity", "user_type": "SYSTEM", "source": "port"})
    );
}

fn answered(status: u16, body: &str) -> Result<Sent, CallError> {
    Ok(Sent {
        status: StatusCode::from_u16(status).unwrap(),
        headers: HeaderMap::new(),
        body: Bytes::copy_from_slice(body.as_bytes()),
    })
}

fn mapped(sent: &Result<Sent, CallError>) -> String {
    match answer(sent, 4096) {
        Ok(answer) => answer.outcome().to_owned(),
        Err(PortError::AnswerInvalid(Invalid::Status(status))) => format!("status {status}"),
        Err(PortError::AnswerInvalid(Invalid::Shape)) => "shape".to_owned(),
        Err(PortError::AnswerInvalid(Invalid::TooLarge)) => "too-large".to_owned(),
        Err(error) => error.outcome().to_owned(),
    }
}

/// C12, each row: an output, a named error, the deadline, a transport failure, the provider's
/// `502`–`504`, any other status, a body of neither shape, a platform error name, an answer over
/// the cap.
#[test]
fn every_answer_maps() {
    assert_eq!(mapped(&answered(200, r#"{"output": {"customerId": "C-9"}}"#)), "output");
    assert_eq!(
        mapped(&answered(200, r#"{"error": {"name": "Crm.NotFound"}}"#)),
        "error"
    );
    assert_eq!(
        mapped(&answered(
            200,
            r#"{"error": {"name": "Notify.LimitExceeded", "cause": "1180"}}"#
        )),
        "error"
    );
    assert_eq!(mapped(&Err(CallError::Egress(EgressError::Timeout))), "timeout");
    for error in [
        CallError::Egress(EgressError::Unreachable),
        CallError::Egress(EgressError::Tls),
        CallError::Egress(EgressError::Blocked(Blocked::Address)),
        CallError::Token,
        CallError::Signing,
    ] {
        assert_eq!(mapped(&Err(error)), "unreachable", "{error:?}");
    }
    for status in [502, 503, 504] {
        assert_eq!(mapped(&answered(status, "{}")), "unreachable", "{status}");
    }
    for status in [201, 204, 400, 404, 500] {
        assert_eq!(mapped(&answered(status, "{}")), format!("status {status}"));
    }
    for body in [
        "",
        "[]",
        "{}",
        r#"{"output": 7}"#,
        r#"{"output": null}"#,
        r#"{"output": {}, "error": {"name": "Crm.NotFound"}}"#,
        r#"{"output": {}, "extra": 1}"#,
        r#"{"error": {"name": "notdotted"}}"#,
        r#"{"error": {"name": "Module.Unavailable"}}"#,
        r#"{"error": {"name": "States.Timeout"}}"#,
        r#"{"error": {"name": "Crm.NotFound", "detail": "x"}}"#,
    ] {
        assert_eq!(mapped(&answered(200, body)), "shape", "{body}");
    }
    let cause = "x".repeat(1001);
    let long = json!({"error": {"name": "Crm.NotFound", "cause": cause}}).to_string();
    assert_eq!(mapped(&answered(200, &long)), "shape");
    let large = json!({"output": {"x": "y".repeat(5000)}}).to_string();
    assert_eq!(mapped(&answered(200, &large)), "too-large");
    assert_eq!(mapped(&Err(CallError::Egress(EgressError::TooLarge))), "too-large");
    assert_eq!(mapped(&Err(CallError::Egress(EgressError::Protocol))), "shape");
}

/// C8, C12: the result carries the provider's output bytes and named error as sent, and the
/// error documents name the port, the reason or status, and no body.
#[test]
fn the_result_and_the_errors() {
    let outcome = Outcome {
        call_id: Uuid::now_v7(),
        port: "acc-crm.lookup".to_owned(),
        op: "find".to_owned(),
        version: 1,
        provider: "acc-crm".to_owned(),
        answer: Answer::Output(Sensitive::new(Bytes::from_static(br#"{"customerId":"C-9"}"#))),
        duration: Duration::from_millis(87),
    };
    let result: Value = serde_json::from_slice(&outcome.result()).unwrap();
    assert_eq!(
        result,
        json!({"port": "acc-crm.lookup", "op": "find", "version": 1, "provider": "acc-crm",
            "outcome": "output", "output": {"customerId": "C-9"}, "error": null, "durationMs": 87})
    );
    let failed = Outcome {
        answer: Answer::Error {
            name: "Crm.NotFound".to_owned(),
            cause: Some(Sensitive::new("no \"C-9\"".to_owned())),
        },
        ..outcome
    };
    let result: Value = serde_json::from_slice(&failed.result()).unwrap();
    assert_eq!(result["outcome"], "error");
    assert_eq!(result["output"], Value::Null);
    assert_eq!(result["error"], json!({"name": "Crm.NotFound", "cause": "no \"C-9\""}));

    let error = PortError::Unavailable(Unavailable::Degraded { retry_after: Some(12) }).api("acc-crm.lookup", "find");
    assert_eq!(
        (error.status(), error.code()),
        (StatusCode::SERVICE_UNAVAILABLE, PROVIDER_UNAVAILABLE)
    );
    assert_eq!(
        error.errors()[0]["meta"],
        json!({"port": "acc-crm.lookup", "reason": "degraded"})
    );
    let error = PortError::UnknownOperation.api("acc-crm.lookup", "find");
    assert_eq!(
        (error.status(), error.code()),
        (StatusCode::UNPROCESSABLE_ENTITY, OPERATION_UNKNOWN)
    );
    assert_eq!(
        error.errors()[0]["meta"],
        json!({"port": "acc-crm.lookup", "op": "find"})
    );
    let error = PortError::AnswerInvalid(Invalid::Status(418)).api("acc-crm.lookup", "find");
    assert_eq!(
        (error.status(), error.code()),
        (StatusCode::BAD_GATEWAY, ANSWER_INVALID)
    );
    assert_eq!(
        error.errors()[0]["meta"],
        json!({"port": "acc-crm.lookup", "status": 418})
    );
    let error = PortError::Timeout.api("acc-crm.lookup", "find");
    assert_eq!((error.status(), error.code()), (StatusCode::GATEWAY_TIMEOUT, TIMEOUT));
}

/// C1, C8, C12: the name rules.
#[test]
fn names() {
    for port in ["acc-crm.lookup", "kn-notify.send", "a.b.c", "a1-.b"] {
        assert!(is_port(port), "{port}");
    }
    for port in ["crm", "Acc.lookup", "acc..lookup", ".a", "a.", "1a.b", "a.b_c"] {
        assert!(!is_port(port), "{port}");
    }
    assert!(!is_port(&format!("a.{}", "b".repeat(99))));
    assert!(is_op("find-many") && is_op("a") && !is_op("Find") && !is_op(&"a".repeat(64)));
    assert!(is_key("A-z_0.9:x") && !is_key("") && !is_key("a/b") && !is_key(&"a".repeat(201)));
    assert!(is_error_name("Crm.NotFound") && is_error_name("Notify.Invalid2.X"));
    for name in [
        "Crm",
        "crm.NotFound",
        "Crm.notFound",
        "Flow.X",
        "Port.Failed",
        "Crm.Not-Found",
    ] {
        assert!(!is_error_name(name), "{name}");
    }
    let mut headers = HeaderMap::new();
    assert_eq!(traceparent(&headers), None);
    headers.insert(
        "traceparent",
        HeaderValue::from_static("00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01"),
    );
    assert!(traceparent(&headers).is_some());
    headers.insert("traceparent", HeaderValue::from_static("00-xyz-1-01"));
    assert_eq!(traceparent(&headers), None);
}

/// C8 (4): the consent decides, at its version.
#[test]
fn the_consent_declares_the_port() {
    let requires = vec![("acc-crm.lookup".to_owned(), 2), ("kn-notify.send".to_owned(), 1)];
    assert_eq!(declared(&requires, "acc-crm.lookup"), Some(2));
    assert_eq!(declared(&requires, "acc-crm.contacts"), None);
}
