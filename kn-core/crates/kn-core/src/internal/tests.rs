#![allow(clippy::unwrap_used)]

use super::*;

/// C9 (3): the body is a plain object of C8's members; a `module` or `tenantId` member is refused,
/// so the body can never name the caller or the tenant.
#[test]
fn the_body_never_names_the_caller() {
    let ok = plain(
        br#"{"port": "kn-notify.send", "op": "send", "input": {}, "idempotencyKey": "k"}"#,
        1024,
    )
    .unwrap();
    assert_eq!((ok.port.as_str(), ok.op.as_str()), ("kn-notify.send", "send"));
    for body in [
        r#"{"port": "kn-notify.send", "op": "send", "input": {}, "module": "kn-identity"}"#,
        r#"{"port": "kn-notify.send", "op": "send", "input": {}, "tenantId": "019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0701"}"#,
        r#"{"data": {"type": "port-calls"}}"#,
        "[]",
        "not json",
    ] {
        let Err(error) = plain(body.as_bytes(), 1024) else {
            panic!("{body} is accepted")
        };
        assert_eq!(error.status(), StatusCode::BAD_REQUEST, "{body}");
    }
}

/// C9 (4): what a seeded manifest requires, by port and version.
#[test]
fn requires_reads_the_manifest() {
    let manifest = json!({"requires": [
        {"port": "kn-notify.send", "version": 1, "optional": true},
        {"port": "broken"},
    ]});
    assert_eq!(requires(&manifest), [("kn-notify.send".to_owned(), 1)]);
    assert!(requires(&json!({})).is_empty());
}
