//! Unit tests of the plan module (kn-dev spec p8/06 R8–R12). The database rules are
//! `plans_it`'s.
#![allow(clippy::unwrap_used)]

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

use super::api::{Draft, check_draft, digest_of, gate_of, parse_create, parse_withdraw};
use super::catalog::CATALOG;
use super::consume::{Mismatch, clamp_codes, codes_of, operation_of, parameters_of, received_digest};

const TENANT: &str = "0193a0b4-1111-7000-8000-000000000001";
const ID: &str = "0193a0b4-2222-7000-8000-000000000002";
/// [`ID`] as a setting value's wire id, the only form its path takes (kn-dev spec p10/09 R21).
const VALUE: &str = "sva_02ySQ4lBm7eISW9rdw64yQ";
const CAP: usize = 65_536;

fn tenant() -> Uuid {
    crate::testing::parse_any(TENANT).unwrap()
}

fn draft(operation: &str, parameters: Value, body: Value) -> Draft {
    Draft {
        operation: operation.to_owned(),
        parameters: parameters.as_object().cloned().unwrap_or_default(),
        body,
        basis: None,
        note: String::new(),
    }
}

fn code_and_pointer(error: &core_authz::error::ApiError) -> (StatusCode, String, String) {
    let first = &error.errors()[0];
    (
        error.status(),
        first["code"].as_str().unwrap_or_default().to_owned(),
        first
            .pointer("/source/pointer")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    )
}

fn sandbox_update() -> Value {
    json!({"data": {"type": "sandboxes", "id": ID, "attributes": {"description": "Q3"}}})
}

#[test]
fn the_contract_parses() {
    assert!(CATALOG.len() > 100, "agent-tools.json lists the operations");
}

#[test]
fn a_create_document_is_checked_member_by_member() {
    let body = |attributes: Value| {
        serde_json::to_vec(&json!({"data": {"type": "operation-plans", "attributes": attributes}})).unwrap()
    };
    let parsed = parse_create(&body(
        json!({"operation": "deleteSettingValue", "parameters": {"id": VALUE}, "note": "old"}),
    ))
    .unwrap();
    assert_eq!(parsed.operation, "deleteSettingValue");
    assert_eq!(parsed.body, Value::Null);
    assert_eq!(parsed.note, "old");
    for (attributes, pointer) in [
        (json!({}), "/data/attributes/operation"),
        (json!({"operation": ""}), "/data/attributes/operation"),
        (json!({"operation": "x", "state": "applied"}), "/data/attributes/state"),
        (
            json!({"operation": "x", "parameters": {"id": {"a": 1}}}),
            "/data/attributes/parameters/id",
        ),
        (json!({"operation": "x", "body": []}), "/data/attributes/body"),
        (
            json!({"operation": "x", "basis": {"kind": "other", "digest": "0"}}),
            "/data/attributes/basis/kind",
        ),
        (
            json!({"operation": "x", "note": "n".repeat(2001)}),
            "/data/attributes/note",
        ),
    ] {
        let error = parse_create(&body(attributes)).unwrap_err();
        assert_eq!(code_and_pointer(&error).2, pointer);
    }
}

/// R9: anything but a plan-tier operation, or a records write of a plan collection, is
/// `422 OPERATION_NOT_PLANNABLE`.
#[test]
fn not_plannable_operation_is_422() {
    for (operation, parameters) in [
        ("noSuchOperation", json!({})),
        ("listConfigApplies", json!({})),
        ("createOperationPlan", json!({})),
        ("createRecord", json!({"collection": "credentials"})),
        ("createRecord", json!({})),
    ] {
        let error = check_draft(&draft(operation, parameters, Value::Null), tenant(), CAP).unwrap_err();
        let (status, code, pointer) = code_and_pointer(&error);
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{operation}");
        assert_eq!(code, super::OPERATION_NOT_PLANNABLE);
        assert_eq!(pointer, "/data/attributes/operation");
    }
}

/// R11: only the person can plan a sandbox refresh, so its draft leaves `planDigest` out; the rest
/// of the body is still held to the schema, and an apply's draft still needs its digest.
#[test]
fn a_refresh_is_drafted_without_a_digest() {
    let refresh = |attributes: Value| {
        draft(
            "refreshSandbox",
            json!({"id": ID}),
            json!({"data": {"type": "sandbox-refreshes", "attributes": attributes}}),
        )
    };
    for attributes in [
        json!({}),
        json!({"allowDestructive": true}),
        json!({"planDigest": "a".repeat(64)}),
    ] {
        assert!(
            check_draft(&refresh(attributes.clone()), tenant(), CAP).is_ok(),
            "{attributes}"
        );
    }
    for attributes in [
        json!({"allowDestructive": "yes"}),
        json!({"planDigest": "short"}),
        json!({"other": 1}),
    ] {
        assert!(
            check_draft(&refresh(attributes.clone()), tenant(), CAP).is_err(),
            "{attributes}"
        );
    }
    let apply = draft(
        "applyTenantModulePlan",
        json!({}),
        json!({"data": {"type": "tenant-module-applies", "attributes": {}}}),
    );
    assert!(check_draft(&apply, tenant(), CAP).is_err());
}

/// R9: the parameters and the body against the contract's schemas, under the body cap.
#[test]
fn a_body_against_the_schema() {
    assert!(
        check_draft(
            &draft("updateSandbox", json!({"id": ID}), sandbox_update()),
            tenant(),
            CAP
        )
        .is_ok()
    );
    let cases = [
        (
            draft("updateSandbox", json!({}), sandbox_update()),
            "/data/attributes/parameters/id",
        ),
        (
            draft(
                "deleteRecord",
                json!({"collection": "users", "id": ID, "confirmDestructive": "maybe"}),
                Value::Null,
            ),
            "/data/attributes/parameters/confirmDestructive",
        ),
        (
            draft("updateSandbox", json!({"id": ID, "extra": "1"}), sandbox_update()),
            "/data/attributes/parameters/extra",
        ),
        (
            draft("updateSandbox", json!({"id": ID}), Value::Null),
            "/data/attributes/body",
        ),
        (
            draft(
                "updateSandbox",
                json!({"id": ID}),
                json!({"data": {"type": "sandboxes", "id": ID, "attributes": {"name": "x"}}}),
            ),
            "/data/attributes/body/data/attributes",
        ),
        (
            draft("deleteSettingValue", json!({"id": VALUE}), json!({"data": {}})),
            "/data/attributes/body",
        ),
    ];
    for (draft, pointer) in cases {
        let Err(error) = check_draft(&draft, tenant(), CAP) else {
            panic!("{pointer}: accepted");
        };
        let (status, _, found) = code_and_pointer(&error);
        assert_eq!(status, StatusCode::BAD_REQUEST, "{pointer}");
        assert!(found.starts_with(pointer), "{found} under {pointer}");
    }
    let error = check_draft(
        &draft("updateSandbox", json!({"id": ID}), sandbox_update()),
        tenant(),
        16,
    )
    .unwrap_err();
    assert_eq!(code_and_pointer(&error).2, "/data/attributes/body");
}

/// R9: `slug` or a foreign `tenantId` is `422 CROSS_TENANT_PLAN` at its pointer.
#[test]
fn cross_tenant_plan_is_422() {
    let error = check_draft(
        &draft("deleteSettingValue", json!({"id": VALUE, "slug": "other"}), Value::Null),
        tenant(),
        CAP,
    )
    .unwrap_err();
    assert_eq!(
        code_and_pointer(&error),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            super::CROSS_TENANT_PLAN.to_owned(),
            "/data/attributes/parameters/slug".to_owned()
        )
    );
}

/// R11: a basis exactly for the two plan applies, its digest the body's `planDigest`.
#[test]
fn basis_required_for_config_and_module_applies() {
    let digest = "a".repeat(64);
    let body = json!({"data": {"type": "config-applies", "attributes": {"planDigest": digest, "files": []}}});
    let mut apply = draft("applyConfigTree", json!({}), body);
    let error = check_draft(&apply, tenant(), CAP).unwrap_err();
    assert_eq!(code_and_pointer(&error).2, "/data/attributes/basis");
    apply.basis = Some(("tenant-module".to_owned(), digest.clone()));
    assert_eq!(
        code_and_pointer(&check_draft(&apply, tenant(), CAP).unwrap_err()).2,
        "/data/attributes/basis/kind"
    );
    apply.basis = Some(("config".to_owned(), "b".repeat(64)));
    assert_eq!(
        code_and_pointer(&check_draft(&apply, tenant(), CAP).unwrap_err()).2,
        "/data/attributes/basis/digest"
    );
    apply.basis = Some(("config".to_owned(), digest.clone()));
    assert!(check_draft(&apply, tenant(), CAP).is_ok());
    let mut other = draft("deleteSettingValue", json!({"id": VALUE}), Value::Null);
    other.basis = Some(("config".to_owned(), digest));
    assert_eq!(
        code_and_pointer(&check_draft(&other, tenant(), CAP).unwrap_err()).2,
        "/data/attributes/basis"
    );
}

/// R9: the gate is the operation's `system` permission, or for a records write the plan
/// collection's `writePermission`.
#[test]
fn the_gate_comes_from_the_contract_or_the_collection() {
    let delete = draft("deleteSettingValue", json!({"id": VALUE}), Value::Null);
    let operation = CATALOG.operation("deleteSettingValue").unwrap();
    assert_eq!(gate_of(&delete, operation), vec!["CUSTOMIZE_APPLICATION".to_owned()]);
    let users = draft("createRecord", json!({"collection": "users"}), Value::Null);
    let operation = CATALOG.operation("createRecord").unwrap();
    assert_eq!(
        gate_of(&users, operation),
        core_authz::agent_tier::plan_collection_write_permission("users")
            .unwrap()
            .to_vec()
    );
}

/// R9, R12: the digest at drafting equals the digest of the received request, which the CLI builds
/// from the same contract; the basis digest member is left out, and any change moves it.
#[test]
fn digest_is_canonical() {
    let plan = draft("updateSandbox", json!({"id": ID}), sandbox_update());
    let operation = CATALOG.operation("updateSandbox").unwrap();
    let drafted = digest_of(&plan, tenant(), operation);
    let path = format!("/api/admin/sandboxes/{ID}");
    let sent = serde_json::to_vec(&sandbox_update()).unwrap();
    assert_eq!(
        received_digest(tenant(), "updateSandbox", &path, None, &sent),
        Some(drafted.clone())
    );
    // Member order and whitespace do not matter (RFC 8785).
    let reordered = br#"{ "data": {"attributes": {"description": "Q3"}, "id": "0193a0b4-2222-7000-8000-000000000002", "type": "sandboxes"} }"#;
    assert_eq!(
        received_digest(tenant(), "updateSandbox", &path, None, reordered),
        Some(drafted.clone())
    );
    let edited =
        serde_json::to_vec(&json!({"data": {"type": "sandboxes", "id": ID, "attributes": {"description": "Q4"}}}))
            .unwrap();
    assert_ne!(
        received_digest(tenant(), "updateSandbox", &path, None, &edited),
        Some(drafted.clone())
    );
    let other_tenant = Uuid::now_v7();
    assert_ne!(
        received_digest(other_tenant, "updateSandbox", &path, None, &sent),
        Some(drafted)
    );
    // A query parameter is a parameter.
    let delete = draft("deleteSettingValue", json!({"id": VALUE}), Value::Null);
    let operation = CATALOG.operation("deleteSettingValue").unwrap();
    let path = format!("/api/admin/setting-values/{VALUE}");
    assert_eq!(
        received_digest(tenant(), "deleteSettingValue", &path, None, b""),
        Some(digest_of(&delete, tenant(), operation))
    );
    assert_ne!(
        received_digest(tenant(), "deleteSettingValue", &path, Some("x=1"), b""),
        Some(digest_of(&delete, tenant(), operation))
    );
}

#[test]
fn parameters_come_from_the_operations_own_template() {
    let found = parameters_of("/api/credentials/{id}", "/api/credentials/a%20b", Some("q=1")).unwrap();
    assert_eq!(Value::Object(found), json!({"id": "a b", "q": "1"}));
    assert!(parameters_of("/api/credentials/{id}", "/api/users/1", None).is_none());
}

/// R8, D10: which routes the layer gates, and which of them it refuses to a delegated caller.
#[test]
fn the_layer_finds_the_operation() {
    let sandbox = format!("/api/admin/sandboxes/{ID}");
    assert_eq!(
        operation_of(&Method::PATCH, "/api/admin/sandboxes/{id}", &sandbox),
        Some(("updateSandbox", true))
    );
    // A config route keeps p5/15's rules: consumed, never refused here.
    assert_eq!(
        operation_of(&Method::POST, "/api/admin/config/applies", "/api/admin/config/applies"),
        Some(("applyConfigTree", false))
    );
    // A literal entry served by the records route.
    assert_eq!(
        operation_of(
            &Method::DELETE,
            "/api/{collection}/{id}",
            &format!("/api/credentials/{ID}")
        ),
        Some(("deleteCredential", true))
    );
    // A records write of a plan collection: the records gate refuses it, the layer consumes it.
    assert_eq!(
        operation_of(&Method::POST, "/api/{collection}", "/api/users"),
        Some(("createRecord", false))
    );
    assert_eq!(
        operation_of(&Method::PATCH, "/api/{collection}/{id}", &format!("/api/users/{ID}")),
        Some(("patchRecord", false))
    );
    assert_eq!(operation_of(&Method::GET, "/api/{collection}", "/api/users"), None);
    assert_eq!(operation_of(&Method::POST, "/api/{collection}", "/api/accounts"), None);
    assert_eq!(operation_of(&Method::GET, "/api/admin/sandboxes/{id}", &sandbox), None);
    assert_eq!(
        operation_of(&Method::POST, "/api/operation-plans", "/api/operation-plans"),
        None
    );
}

#[test]
fn an_outcome_keeps_twenty_short_codes() {
    let body = json!({"errors": [{"code": "A"}, {"code": "x".repeat(80)}, {"status": "500"}]});
    assert_eq!(
        codes_of(&serde_json::to_vec(&body).unwrap()),
        vec!["A".to_owned(), "x".repeat(64)]
    );
    assert_eq!(clamp_codes((0..30).map(|n| n.to_string())).len(), 20);
    assert!(codes_of(b"not json").is_empty());
}

/// R12: each mismatch is `409 PLAN_MISMATCH` with its reason.
#[test]
fn mismatch_reasons() {
    for (mismatch, reason) in [
        (Mismatch::State, "state"),
        (Mismatch::Session, "session"),
        (Mismatch::Actor, "actor"),
        (Mismatch::Operation, "operation"),
        (Mismatch::Digest, "digest"),
        (Mismatch::Binding, "binding"),
    ] {
        let error = core_authz::error::ApiError::from(mismatch.error());
        assert_eq!(error.status(), StatusCode::CONFLICT);
        assert_eq!(error.code(), super::PLAN_MISMATCH);
        assert_eq!(error.errors()[0]["meta"]["reason"], reason);
    }
}

#[test]
fn a_withdraw_takes_only_the_withdrawn_state() {
    let body = |attributes: Value| {
        serde_json::to_vec(&json!({"data": {"type": "operation-plans", "id": ID, "attributes": attributes}})).unwrap()
    };
    assert!(parse_withdraw(&body(json!({"state": "withdrawn"})), ID).is_ok());
    for attributes in [
        json!({"state": "applied"}),
        json!({}),
        json!({"state": "withdrawn", "note": "x"}),
    ] {
        assert_eq!(
            parse_withdraw(&body(attributes), ID).unwrap_err().status(),
            StatusCode::BAD_REQUEST
        );
    }
}

#[test]
fn a_plan_renders_as_operation_plan_v1() {
    let plan = super::store::Plan {
        id: crate::testing::parse_any(ID).unwrap(),
        operation: "deleteSettingValue".to_owned(),
        method: "DELETE".to_owned(),
        path_template: "/api/admin/setting-values/{id}".to_owned(),
        parameters: json!({"id": VALUE}),
        body: Value::Null,
        basis: None,
        note: String::new(),
        request_digest: "a".repeat(64),
        state: "pending".to_owned(),
        requested_by: Uuid::now_v7(),
        via: Some(Uuid::now_v7()),
        org_assignment: None,
        created_at: "2026-12-01T00:00:00.000000Z".to_owned(),
        expires_at: "2026-12-01T01:00:00.000000Z".to_owned(),
        decided_at: None,
        outcome: None,
    };
    let resource = super::resource(&plan, &kn_jsonapi::LinkBuilder::new("acme"));
    assert_eq!(resource["attributes"]["approveCommand"], format!("kelta approve {ID}"));
    assert_eq!(resource["links"]["self"], format!("/acme/api/operation-plans/{ID}"));
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../../kn-protocol/schemas/agent/operation-plan.v1.schema.json"
    ))
    .unwrap();
    let resources = core_catalogs::document_schema::Resources::new([&schema]);
    let id = schema["$id"].as_str().unwrap();
    let failures = core_catalogs::document_schema::validate(&resources, id, &json!({"$ref": id}), &resource);
    assert!(
        failures.is_empty(),
        "{:?}",
        failures.iter().map(|f| &f.path).collect::<Vec<_>>()
    );
}
