#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;
use crate::manifest::Tier;
use crate::store::Partition;

/// kn-protocol `schemas/modules/module-call-vectors.json`, vendored (2ef7a47).
fn fixture() -> Value {
    serde_json::from_str(include_str!("../../tests/fixtures/module-call-vectors.json")).unwrap()
}

fn claims_of(assertion: &str) -> Value {
    let payload = assertion.split('.').nth(1).unwrap();
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap()
}

fn post<'a>(module_id: &'a str, scope: Scope<'a>, path: &'a str) -> NativeRequest<'a> {
    NativeRequest {
        module_id,
        scope,
        method: Method::POST,
        path,
        query: None,
        body: Some(Body {
            content_type: "application/json",
            bytes: Bytes::from_static(b"{}"),
        }),
        idempotency_key: Some("k-1"),
        caller: None,
        traceparent: None,
        route: None,
        headers: Vec::new(),
    }
}

fn tenant() -> Scope<'static> {
    Scope::Tenant {
        id: Uuid::nil(),
        slug: "acme",
    }
}

/// C16: the address list parses and refuses as the bootstrap variable says.
#[test]
fn addresses_parse_and_refuse() {
    let parsed =
        NativeAddresses::parse(" kn-notify=http://127.0.0.1:8081/modules/kn-notify/ , acc-x=https://x.test").unwrap();
    assert_eq!(parsed.get("kn-notify"), Some("http://127.0.0.1:8081/modules/kn-notify"));
    assert_eq!(parsed.get("acc-x"), Some("https://x.test"));
    assert_eq!(parsed.ids().collect::<Vec<_>>(), ["acc-x", "kn-notify"]);
    assert!(NativeAddresses::parse("").unwrap().is_empty());
    for (value, error) in [
        ("kn-notify", AddressesError::Entry(1)),
        ("acc-a=http://a.test,", AddressesError::Entry(2)),
        ("Bad=http://a.test", AddressesError::ModuleId(1)),
        ("acc-a=http://a.test,acc-a=http://b.test", AddressesError::Duplicate(2)),
        ("acc-a=ftp://a.test", AddressesError::Url(1)),
        ("acc-a=http://u:p@a.test", AddressesError::Url(1)),
        ("acc-a=http://a.test/?x=1", AddressesError::Url(1)),
        ("acc-a=http://a.test/#f", AddressesError::Url(1)),
        ("acc-a=/relative", AddressesError::Url(1)),
    ] {
        assert_eq!(NativeAddresses::parse(value), Err(error), "{value}");
    }
}

/// C15 (M6, M9, M13): every native vector a module must accept is bound by core to the same
/// claims, and goes to the URL the listener saw.
#[test]
fn aud_htu_and_sub_use_the_native_base() {
    let all = fixture();
    let issuer = all["issuer"].as_str().unwrap();
    let address = all["native"]["address"].as_str().unwrap();
    let mut checked = 0;
    for vector in all["vectors"].as_array().unwrap() {
        let Some(audience) = vector["audience"].as_str() else {
            continue;
        };
        if vector["expect"]["ok"] != Value::Bool(true) || !audience.starts_with("kn-native://") {
            continue;
        }
        let module_id = kn_jose::call::native_module_id(audience).unwrap();
        let request = &vector["request"];
        let headers = &request["headers"];
        let header = |name: &str| headers.get(name).and_then(Value::as_str);
        let expected = claims_of(header("authorization").unwrap().strip_prefix("Bearer ").unwrap());
        // An installed native version's route call (kn-dev spec p5/14 C2: `sub` the install id,
        // with a token) is the module routes' call, not this native call's.
        if expected["sub"].as_str() != Some(module_id) {
            continue;
        }
        assert_eq!(header("kn-access-token"), None, "{}", vector["name"]);
        let rest = request["url"].as_str().unwrap().strip_prefix(audience).unwrap();
        let (path, query) = match rest.split_once('?') {
            Some((path, query)) => (path, Some(query)),
            None => (rest, None),
        };
        let bytes = request
            .get("body")
            .and_then(Value::as_str)
            .map(|b| STANDARD.decode(b).unwrap())
            .unwrap_or_default();
        let tenant_id = expected
            .get("tenant_id")
            .and_then(Value::as_str)
            .map(|t| Uuid::parse_str(t).unwrap());
        let scope = match (tenant_id, expected.get("tenant_slug").and_then(Value::as_str)) {
            (Some(id), Some(slug)) => Scope::Tenant { id, slug },
            _ => Scope::Platform,
        };
        let call = NativeRequest {
            module_id,
            scope,
            method: Method::from_bytes(request["method"].as_str().unwrap().as_bytes()).unwrap(),
            path,
            query,
            body: header("content-type").map(|content_type| Body {
                content_type,
                bytes: Bytes::from(bytes.clone()),
            }),
            idempotency_key: header("idempotency-key"),
            caller: expected
                .get("caller")
                .map(|c| serde_json::from_value(c.clone()).unwrap()),
            traceparent: None,
            route: None,
            headers: Vec::new(),
        };
        assert_eq!(
            target(address, path, query),
            vector["receivedUrl"].as_str().unwrap(),
            "{}",
            vector["name"]
        );
        let iat = expected["iat"].as_i64().unwrap();
        let bound = bind(
            issuer,
            &call,
            iat,
            expected["exp"].as_i64().unwrap() - iat,
            expected["jti"].as_str().unwrap().to_owned(),
        )
        .unwrap();
        assert_eq!(bound.aud, audience);
        assert_eq!(bound.sub, module_id);
        let mut bound = serde_json::to_value(bound).unwrap();
        let mut expected = expected;
        bound.as_object_mut().unwrap().sort_keys();
        expected.as_object_mut().unwrap().sort_keys();
        assert_eq!(bound, expected, "{}", vector["name"]);
        checked += 1;
    }
    assert!(checked >= 4, "{checked}");
}

/// C15: a native call never carries an access token, so its claims have no `ath`; its `aud` is
/// never an `https` URL.
#[test]
fn no_access_token() {
    let claims = bind(
        "https://p.example.test/api/modules",
        &post("kn-notify", tenant(), "/actions/email"),
        0,
        30,
        "j".to_owned(),
    )
    .unwrap();
    assert_eq!(claims.ath, None);
    assert_eq!(claims.aud, "kn-native://kn-notify");
    assert_eq!(claims.htu, "kn-native://kn-notify/actions/email");
    assert_eq!(claims.sub, "kn-notify");
    assert_eq!(claims.tenant_slug.as_deref(), Some("acme"));
    assert_eq!(claims.idk.as_deref(), Some("k-1"));
    // A path that escapes the address is refused.
    assert!(matches!(
        bind("i", &post("kn-notify", tenant(), "/a/../b"), 0, 30, String::new()),
        Err(CallError::Invalid)
    ));
    assert!(matches!(
        bind("i", &post("Not-A-Module", tenant(), "/a"), 0, 30, String::new()),
        Err(CallError::Invalid)
    ));
}

/// C15: the platform scope binds only a credential test, with no tenant claim.
#[test]
fn a_platform_credential_test_has_no_tenant_claim() {
    let claims = bind(
        "i",
        &post("kn-notify", Scope::Platform, "/credential-tests/smtp-login"),
        0,
        30,
        "j".to_owned(),
    )
    .unwrap();
    assert_eq!(claims.tenant_id, None);
    assert_eq!(claims.tenant_slug, None);
    assert_eq!(claims.scope.as_deref(), Some("platform"));
    let tenant_claims = bind(
        "i",
        &post("kn-notify", tenant(), "/credential-tests/smtp-login"),
        0,
        30,
        "j".to_owned(),
    )
    .unwrap();
    assert_eq!(tenant_claims.scope, None);
    assert!(tenant_claims.tenant_id.is_some());
    for path in ["/ports/kn-notify.send/send", "/actions/email", "/jobs/x"] {
        assert!(
            matches!(
                bind("i", &post("kn-notify", Scope::Platform, path), 0, 30, String::new()),
                Err(CallError::Invalid)
            ),
            "{path}"
        );
    }
}

/// A loopback listener answering each request with `answer` after `delay`; the requests' heads.
async fn listener(answer: &'static str, delay: Duration) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let kept = kept.clone();
            tokio::spawn(async move {
                let mut read = Vec::new();
                let mut buf = [0u8; 4096];
                while !String::from_utf8_lossy(&read).contains("\r\n\r\n") {
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    read.extend_from_slice(&buf[..n]);
                }
                kept.lock().unwrap().push(String::from_utf8_lossy(&read).into_owned());
                tokio::time::sleep(delay).await;
                let _ = socket.write_all(answer.as_bytes()).await;
            });
        }
    });
    (address, seen)
}

fn limits(total_ms: u64, max_body: usize) -> Limits {
    Limits {
        connect: Duration::from_secs(1),
        total: Duration::from_millis(total_ms),
        max_body,
    }
}

/// C15: a native call follows no redirect, ends at its deadline and reads at most its cap; it
/// sends only the headers core set (no `Kn-Access-Token`).
#[tokio::test]
async fn no_redirect_and_the_deadline() {
    let http = client(Duration::from_secs(1)).unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer x"));

    let (address, seen) = listener(
        "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:9/\r\ncontent-length: 0\r\n\r\n",
        Duration::ZERO,
    )
    .await;
    let url = target(&address, "/actions/email", None);
    let answer = exchange(&http, Method::POST, &url, headers.clone(), None, limits(5_000, 1024))
        .await
        .unwrap();
    assert_eq!(answer.status, http::StatusCode::FOUND, "the redirect is the answer");
    let head = seen.lock().unwrap().remove(0).to_ascii_lowercase();
    assert!(head.starts_with("post /actions/email http/1.1"), "{head}");
    assert!(head.contains("authorization: bearer x"), "{head}");
    assert!(!head.contains("kn-access-token"), "{head}");

    let (address, _) = listener(
        "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}",
        Duration::from_millis(2_000),
    )
    .await;
    let url = target(&address, "/jobs/x", None);
    let started = std::time::Instant::now();
    let answer = exchange(&http, Method::POST, &url, headers.clone(), None, limits(200, 1024)).await;
    assert!(
        matches!(answer, Err(CallError::Egress(EgressError::Timeout))),
        "{answer:?}"
    );
    assert!(started.elapsed() < Duration::from_millis(1_500));

    let (address, _) = listener(
        "HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\n0123456789",
        Duration::ZERO,
    )
    .await;
    let url = target(&address, "/jobs/x", None);
    let answer = exchange(&http, Method::POST, &url, headers, None, limits(5_000, 4)).await;
    assert!(
        matches!(answer, Err(CallError::Egress(EgressError::TooLarge))),
        "{answer:?}"
    );
}

fn version(module_id: &str, origin: Origin, withdrawn: bool, manifest: Value) -> Version {
    Version {
        id: Uuid::now_v7(),
        partition: Partition::Platform,
        module_id: module_id.to_owned(),
        version: "2.0.0".to_owned(),
        tier: Tier::Platform,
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
        withdrawn,
        created_at: jiff::Timestamp::UNIX_EPOCH,
    }
}

/// C17: a native call is admitted only with a non-withdrawn distribution version that declares
/// the capability natively and an address in this process.
#[test]
fn admission_needs_a_version_and_an_address() {
    let manifest = json!({
        "actions": [{"key": "email", "runtime": "native"}, {"key": "other", "runtime": "http"}],
        "jobs": [{"key": "email-log.retention", "runtime": "native"}],
    });
    let addresses = NativeAddresses::parse("kn-notify=http://127.0.0.1:1/modules/kn-notify").unwrap();
    let client = &addresses;
    let ok = version("kn-notify", Origin::Distribution, false, manifest.clone());
    assert_eq!(
        admit_at(Some(client), Some(&ok), "kn-notify", Capability::Action("email")),
        Ok(())
    );
    assert_eq!(
        admit_at(
            Some(client),
            Some(&ok),
            "kn-notify",
            Capability::Job("email-log.retention")
        ),
        Ok(())
    );
    assert_eq!(admit_at(Some(client), Some(&ok), "kn-notify", Capability::Any), Ok(()));
    for (client, version, capability) in [
        (None, Some(&ok), Capability::Action("email")),
        (Some(client), None, Capability::Action("email")),
        (Some(client), Some(&ok), Capability::Action("other")),
        (Some(client), Some(&ok), Capability::Job("missing")),
    ] {
        assert_eq!(admit_at(client, version, "kn-notify", capability), Err(NotDeployed));
    }
    let withdrawn = version("kn-notify", Origin::Distribution, true, manifest.clone());
    let registered = version("kn-notify", Origin::Registered, false, manifest.clone());
    let other = version("acc-x", Origin::Distribution, false, manifest);
    for version in [&withdrawn, &registered, &other] {
        assert_eq!(
            admit_at(Some(client), Some(version), "kn-notify", Capability::Action("email")),
            Err(NotDeployed)
        );
    }
    assert!(!declares(&json!({"actions": [{"key": "a"}]}), Capability::Any));
    assert!(declares(
        &json!({"provides": [{"port": "x.y", "operations": [{"op": "send", "runtime": "native"}]}]}),
        Capability::Any
    ));
}

/// Kn-dev spec p5/14 C2: an installed native version's route call is an `http` install's route
/// call with the native base as its base URL: `aud` `kn-native://<id>`, `htu` that base and the
/// path, `sub` the install id, the tenant claims, `ath` for the token, the `route` claim, and no
/// other new claim; it goes to the native address with the same path and query.
#[test]
fn installed_route_call_claims() {
    let all = fixture();
    let issuer = all["issuer"].as_str().unwrap();
    let address = all["native"]["address"].as_str().unwrap();
    let vector = all["vectors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|vector| vector["name"] == "native-installed-route-call")
        .unwrap();
    let audience = vector["audience"].as_str().unwrap();
    let module_id = kn_jose::call::native_module_id(audience).unwrap();
    let request = &vector["request"];
    let headers = &request["headers"];
    let header = |name: &str| headers.get(name).and_then(Value::as_str);
    let expected = claims_of(header("authorization").unwrap().strip_prefix("Bearer ").unwrap());
    let rest = request["url"].as_str().unwrap().strip_prefix(audience).unwrap();
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (rest, None),
    };
    assert_eq!(target(address, path, query), vector["receivedUrl"].as_str().unwrap());
    let base = native_base(module_id).unwrap();
    let install = crate::call::Install {
        id: Uuid::parse_str(expected["sub"].as_str().unwrap()).unwrap(),
        principal: Uuid::nil(),
        tenant_id: Uuid::parse_str(expected["tenant_id"].as_str().unwrap()).unwrap(),
        tenant_slug: expected["tenant_slug"].as_str().unwrap(),
        base_url: &base,
    };
    let body = STANDARD.decode(request["body"].as_str().unwrap()).unwrap();
    let call = crate::call::RouteCall {
        socket: false,
        method: Method::from_bytes(request["method"].as_str().unwrap().as_bytes()).unwrap(),
        path,
        query,
        body: Bytes::from(body),
        content_type: header("content-type"),
        idempotency_key: header("idempotency-key"),
        caller: expected
            .get("caller")
            .map(|c| serde_json::from_value(c.clone()).unwrap()),
        route: serde_json::from_value(expected["route"].clone()).unwrap(),
        delegation: None,
        headers: Vec::new(),
        traceparent: None,
    };
    let iat = expected["iat"].as_i64().unwrap();
    let bound = crate::call::bind_route(
        issuer,
        &install,
        &call,
        header("kn-access-token"),
        iat,
        expected["exp"].as_i64().unwrap() - iat,
        expected["jti"].as_str().unwrap().to_owned(),
    );
    let mut bound = serde_json::to_value(bound).unwrap();
    let mut expected = expected;
    bound.as_object_mut().unwrap().sort_keys();
    expected.as_object_mut().unwrap().sort_keys();
    assert_eq!(bound, expected);
    assert_eq!(bound["aud"], audience);
    assert!(bound["htu"].as_str().unwrap().starts_with(audience));
    assert!(bound.get("ath").is_some() && bound.get("scope").is_none());
}
