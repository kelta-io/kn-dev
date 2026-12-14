#![allow(clippy::unwrap_used)]

use super::*;
use serde_json::json;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}
fn generation() -> String {
    let mut bytes = vec![1];
    for uuid in [id(1), id(2), id(3)] {
        bytes.extend_from_slice(uuid.as_bytes());
    }
    bytes.extend_from_slice(&1_u64.to_be_bytes());
    bytes.extend_from_slice(&1_u64.to_be_bytes());
    bytes.extend_from_slice(id(4).as_bytes());
    bytes.extend_from_slice(&1_u64.to_be_bytes());
    bytes.extend_from_slice(&1_u64.to_be_bytes());
    crate::util::b64url(&bytes)
}
fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(30)
}
pub(super) fn request() -> AdmissionRequest {
    AdmissionRequest {
        schema_version: 1,
        request_id: id(10),
        actor: Actor {
            tenant_id: id(2),
            user_id: id(3),
            org_assignment_id: id(6),
            credential_kind: Kind::Oidc,
        },
        action: Action::InviteFirstPassword,
        target: Target {
            tenant_id: id(2),
            resource: Resource::User { user_id: id(5) },
        },
    }
}
fn admitted() -> Value {
    let request = request();
    json!({"schemaVersion":1,"requestId":request.request_id,"actor":request.actor,"action":request.action,"target":request.target,
    "admissionId":id(11),"admittedAt":"2026-11-03T00:00:00Z","expiresAt":"2026-11-03T00:00:30Z",
    "caller":{"tenantActive":true,"userActiveInternal":true,"profileId":id(4),"manageUsers":true,"platformAdmin":false,
    "coordination":{"incarnation":id(1),"revision":"1"},"authorization":{"revision":"0","inputHash":"a".repeat(64)}}})
}

#[test]
fn strict_admission_has_no_missing_default_or_mismatched_echo() {
    let original = admitted();
    assert!(admission(&serde_json::to_vec(&original).unwrap(), request(), deadline()).is_ok());
    for name in [
        "schemaVersion",
        "admissionId",
        "admittedAt",
        "expiresAt",
        "caller",
        "target",
    ] {
        let mut bad = original.clone();
        bad.as_object_mut().unwrap().remove(name);
        assert!(admission(&serde_json::to_vec(&bad).unwrap(), request(), deadline()).is_err());
    }
    for (pointer, value) in [
        ("/schemaVersion", json!(2)),
        ("/requestId", json!(id(99))),
        ("/caller/tenantActive", json!(false)),
        ("/caller/userActiveInternal", json!(false)),
        ("/caller/manageUsers", json!(false)),
        ("/caller/coordination/revision", json!("0")),
        ("/caller/coordination/revision", json!("01")),
        ("/caller/coordination/revision", json!("1\n")),
        ("/caller/coordination/revision", json!("1 ")),
        ("/caller/authorization/revision", json!("0\n")),
        ("/caller/authorization/revision", json!("9007199254740992")),
        ("/caller/authorization/inputHash", json!("A".repeat(64))),
        ("/target/resource/userId", json!(id(99))),
        ("/expiresAt", json!("2026-11-03T00:00:31Z")),
    ] {
        let mut bad = original.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        assert!(
            admission(&serde_json::to_vec(&bad).unwrap(), request(), deadline()).is_err(),
            "{pointer}"
        );
    }
    let bytes = serde_json::to_string(&original)
        .unwrap()
        .replace("\"manageUsers\":true", "\"manageUsers\":true,\"manageUsers\":true");
    assert!(admission(bytes.as_bytes(), request(), deadline()).is_err());
    let mut bad = original;
    bad["caller"]["legacyPermissionBag"] = json!(["MANAGE_USERS"]);
    assert!(admission(&serde_json::to_vec(&bad).unwrap(), request(), deadline()).is_err());
    assert!(admission(&serde_json::to_vec(&admitted()).unwrap(), request(), Instant::now()).is_err());
}

#[test]
fn subject_generation_is_exact_canonical_and_target_bound() {
    let good = generation();
    let parsed = Generation::parse(&good, id(2), id(3)).unwrap();
    assert_eq!(parsed.profile(), Some(id(4)));
    assert_eq!(parsed.target(), (id(2), id(3)));
    assert!(Generation::parse(&good, id(99), id(3)).is_err());
    assert!(Generation::parse(&(good.clone() + "="), id(2), id(3)).is_err());
    for (start, length) in [
        (0, 1),
        (1, 16),
        (17, 16),
        (33, 16),
        (49, 8),
        (57, 8),
        (65, 16),
        (81, 8),
        (89, 8),
    ] {
        let mut bad = crate::util::b64url_decode(&good).unwrap();
        bad[start..start + length].fill(0);
        assert!(Generation::parse(&crate::util::b64url(&bad), id(2), id(3)).is_err());
    }
    let mut absent = crate::util::b64url_decode(&good).unwrap();
    absent[65..81].fill(0);
    absent[81..89].fill(0);
    let profileless = Generation::parse(&crate::util::b64url(&absent), id(2), id(3)).unwrap();
    assert_eq!(profileless.profile(), None);
    let mut bad = crate::util::b64url_decode(&good).unwrap();
    bad[49..57].copy_from_slice(&u64::MAX.to_be_bytes());
    assert!(Generation::parse(&crate::util::b64url(&bad), id(2), id(3)).is_err());
}

#[test]
fn subject_expiry_and_coordination_are_checked_after_lock_wait() {
    let request = SubjectRequest {
        schema_version: 1,
        request_id: id(8),
        tenant_id: id(2),
        user_id: id(3),
    };
    let raw = json!({"schemaVersion":1,"requestId":id(8),"tenantId":id(2),"userId":id(3),"coordination":{"incarnation":id(1),"revision":"1"},
        "subjectGeneration":generation(),"platformAdmin":false,"observedAt":"2026-11-03T00:00:00Z","expiresAt":"2026-11-03T00:00:30Z"});
    let observation = subject(&serde_json::to_vec(&raw).unwrap(), &request, deadline()).unwrap();
    let coord = Coordination {
        incarnation: id(1),
        revision: "1".into(),
    };
    assert!(observation.current(
        id(2),
        id(3),
        &coord,
        &generation(),
        "2026-11-03T00:00:29Z".parse().unwrap()
    ));
    assert!(!observation.current(
        id(2),
        id(3),
        &coord,
        &generation(),
        "2026-11-03T00:00:30Z".parse().unwrap()
    ));
    assert!(!observation.current(
        id(2),
        id(3),
        &Coordination {
            incarnation: id(1),
            revision: "2".into()
        },
        &generation(),
        "2026-11-03T00:00:01Z".parse().unwrap()
    ));
    let mut missing = raw;
    missing.as_object_mut().unwrap().remove("platformAdmin");
    assert!(subject(&serde_json::to_vec(&missing).unwrap(), &request, deadline()).is_err());
}

#[test]
fn automatic_policy_requires_actual_strong_source_and_independent_first_admin() {
    let request = PolicyRequest {
        schema_version: 1,
        request_id: id(8),
        tenant_id: id(2),
        origin: Some(Origin::RuntimeUser),
    };
    let raw = json!({"schemaVersion":1,"requestId":id(8),"tenantId":id(2),"origin":"RUNTIME_USER","value":false,
        "source":{"kind":"TENANT","id":id(7),"etag":"\"revision1\""},"observedAt":"2026-11-03T00:00:00Z","expiresAt":"2026-11-03T00:00:30Z"});
    let admitted = automatic(&serde_json::to_vec(&raw).unwrap(), &request, deadline()).unwrap();
    assert!(!admitted.value());
    assert_eq!(admitted.public_receipt().unwrap()["etag"], "\"revision1\"");
    let mut bad = raw.clone();
    bad["source"]["etag"] = json!("W/\"revision1\"");
    assert!(automatic(&serde_json::to_vec(&bad).unwrap(), &request, deadline()).is_err());
    let mut independent = raw;
    independent["origin"] = json!("RUNTIME_FIRST_ADMIN");
    independent["value"] = json!(true);
    independent["source"] = json!({"kind":"FIRST_ADMIN_INDEPENDENT","policyVersion":1,"value":true});
    assert!(automatic(&serde_json::to_vec(&independent).unwrap(), &request, deadline()).is_err());
    let first = PolicyRequest {
        origin: Some(Origin::RuntimeFirstAdmin),
        ..request
    };
    assert!(automatic(&serde_json::to_vec(&independent).unwrap(), &first, deadline()).is_ok());
}

#[test]
fn authoritative_password_policy_has_exact_keys_bounds_and_source_values() {
    let request = PolicyRequest {
        schema_version: 2,
        request_id: id(8),
        tenant_id: id(2),
        origin: None,
    };
    let values = json!({"identity.password.min-length":15,"identity.password.max-length":128,"identity.password.dictionary-check":true,
        "identity.password.personal-data-check":true,"identity.password.argon2":{"memoryKib":19456,"iterations":2,"parallelism":1},
        "identity.password.history-depth":3,"identity.password.history-refusal-limit":5,"identity.password.required-character-classes":[]});
    let sources=values.as_object().unwrap().iter().map(|(key,value)| (key.clone(),json!({"kind":"PACKAGED_DEFAULT","key":key,"catalogVersion":"1.0.0","definitionHash":"a".repeat(64),"value":value}))).collect::<serde_json::Map<_,_>>();
    let raw = json!({"schemaVersion":2,"requestId":id(8),"tenantId":id(2),"values":values,"sources":sources,"observedAt":"2026-11-03T00:00:00Z","expiresAt":"2026-11-03T00:00:30Z"});
    let policy = password(&serde_json::to_vec(&raw).unwrap(), &request, deadline()).unwrap();
    assert_eq!(policy.rules().min_length, 15);
    for member in ["values", "sources"] {
        let mut bad = raw.clone();
        bad[member]
            .as_object_mut()
            .unwrap()
            .remove("identity.password.min-length");
        assert!(password(&serde_json::to_vec(&bad).unwrap(), &request, deadline()).is_err());
    }
    let mut bad = raw.clone();
    bad["sources"]["identity.password.min-length"]["value"] = json!(12);
    assert!(password(&serde_json::to_vec(&bad).unwrap(), &request, deadline()).is_err());
    let mut bad = raw;
    bad["sources"]["identity.password.argon2"] = json!({"kind":"TIER","id":id(7),"scopeId":id(9),"etag":"\"1\""});
    assert!(password(&serde_json::to_vec(&bad).unwrap(), &request, deadline()).is_err());
}

#[test]
fn creation_receipt_binds_causal_source_and_retains_short_request_deadline() {
    let request = CreationRequest {
        schema_version: 1,
        request_id: id(10),
        tenant_id: id(2),
        user_id: id(3),
        operation_id: id(20),
    };
    let source = json!({
        "schemaVersion":1,"requestId":id(10),"tenantId":id(2),"userId":id(3),
        "operationId":id(20),"subjectGeneration":generation(),"origin":"RUNTIME_USER",
        "initiator":{"credentialKind":"OIDC","tenantId":id(2),"userId":id(5)},
        "observedAt":"2026-11-03T00:00:00Z","expiresAt":"2026-11-03T00:00:30Z"
    });
    // Core's ordinary 30-second TTL is valid even when the caller has less budget.
    let original_deadline = Instant::now() + Duration::from_secs(20);
    let proof = creation(&serde_json::to_vec(&source).unwrap(), &request, original_deadline).unwrap();
    assert_eq!(proof.deadline, original_deadline);
    assert!(proof.current("2026-11-03T00:00:29Z".parse().unwrap()));
    assert!(!proof.current("2026-11-03T00:00:30Z".parse().unwrap()));
    let actor = Initiator::Oidc {
        tenant_id: id(2),
        user_id: id(5),
    };
    assert!(proof.matches(id(2), id(3), id(20), &generation(), Origin::RuntimeUser, &actor));
    assert!(!proof.matches(id(2), id(3), id(21), &generation(), Origin::RuntimeUser, &actor));
    assert!(!proof.matches(id(2), id(3), id(20), &generation(), Origin::RuntimeFirstAdmin, &actor));
    assert!(!proof.matches(
        id(2),
        id(3),
        id(20),
        &generation(),
        Origin::RuntimeUser,
        &Initiator::Pat {
            tenant_id: id(2),
            user_id: id(5)
        }
    ));
    for (key, value) in [
        ("requestId", json!(id(99))),
        ("userId", json!(id(99))),
        ("operationId", json!(id(99))),
        ("producer", json!("kn-core")),
    ] {
        let mut altered = source.clone();
        altered[key] = value;
        assert!(creation(&serde_json::to_vec(&altered).unwrap(), &request, deadline()).is_err());
    }
    assert!(creation(&serde_json::to_vec(&source).unwrap(), &request, Instant::now()).is_err());
    let mut expired = proof;
    expired.deadline = Instant::now();
    assert!(!expired.current("2026-11-03T00:00:01Z".parse().unwrap()));
}

#[test]
fn broker_candidate_needs_exact_core_receipt_not_claimed_producer() {
    use crate::delivery::trigger::Candidate;
    let request = CreationRequest {
        schema_version: 1,
        request_id: id(10),
        tenant_id: id(2),
        user_id: id(3),
        operation_id: id(20),
    };
    let mut event = json!({"schemaVersion":1,"tenantId":id(2),"userId":id(3),"operationId":id(20),
        "subjectGeneration":generation(),"origin":"RUNTIME_USER",
        "initiator":{"credentialKind":"OIDC","tenantId":id(2),"userId":id(5)}});
    let mut receipt = event.clone();
    receipt["requestId"] = json!(id(10));
    receipt["observedAt"] = json!("2026-11-03T00:00:00Z");
    receipt["expiresAt"] = json!("2026-11-03T00:00:30Z");
    let parse = |value: &Value| {
        Candidate::parse(
            &serde_json::to_vec(value).unwrap(),
            4096,
            "identity.invitation-requested",
            id(2),
            id(2),
            &format!("kn.identity.invitation-requested.{}", id(2)),
        )
    };
    assert!(
        parse(&event)
            .unwrap()
            .verify(creation(&serde_json::to_vec(&receipt).unwrap(), &request, deadline()).unwrap())
            .is_ok()
    );
    event["initiator"]["credentialKind"] = json!("PAT");
    assert!(
        parse(&event)
            .unwrap()
            .verify(creation(&serde_json::to_vec(&receipt).unwrap(), &request, deadline()).unwrap())
            .is_err()
    );
    event["producer"] = json!("kn-core");
    assert!(parse(&event).is_err());
    assert!(
        Candidate::parse(
            &serde_json::to_vec(&receipt).unwrap(),
            4096,
            "identity.invitation-requested",
            id(2),
            id(99),
            &format!("kn.identity.invitation-requested.{}", id(2))
        )
        .is_err()
    );
}

#[test]
fn coarse_collection_admission_never_authorizes_a_work_lookup_or_issuance() {
    let mut request = request();
    request.action = Action::ViewDeliveryWork;
    request.target.resource = Resource::DeliveryWorkCollection {};
    let mut raw = admitted();
    raw["action"] = json!(request.action);
    raw["target"] = json!(request.target);
    let proof = admission(&serde_json::to_vec(&raw).unwrap(), request, deadline()).unwrap();
    let now = "2026-11-03T00:00:01Z".parse().unwrap();
    assert!(proof.current(
        Action::ViewDeliveryWork,
        id(2),
        Resource::DeliveryWorkCollection {},
        now
    ));
    assert!(!proof.current(
        Action::ViewDeliveryWork,
        id(2),
        Resource::DeliveryWork {
            work_id: id(20),
            user_id: None,
        },
        now
    ));
    assert!(!proof.current(
        Action::InviteFirstPassword,
        id(2),
        Resource::User { user_id: id(5) },
        now
    ));
    assert!(serde_json::from_value::<Resource>(json!({"kind":"DELIVERY_WORK_COLLECTION","workId":id(20)})).is_err());
    assert!(serde_json::from_value::<Resource>(json!({"kind":"DELIVERY_WORK_COLLECTION","workId":null})).is_err());
}

/// The version-2 observation's three values (kn-dev spec p5/04 C16).
fn policy_v2(values: serde_json::Value, version: u8) -> (Vec<u8>, PolicyRequest) {
    let request = PolicyRequest {
        schema_version: 2,
        request_id: id(8),
        tenant_id: id(2),
        origin: None,
    };
    let sources = values.as_object().unwrap().iter().map(|(key, value)| (key.clone(), json!({"kind":"PACKAGED_DEFAULT","key":key,"catalogVersion":"1.0.0","definitionHash":"a".repeat(64),"value":value}))).collect::<serde_json::Map<_, _>>();
    let raw = json!({"schemaVersion":version,"requestId":id(8),"tenantId":id(2),"values":values,"sources":sources,"observedAt":"2026-11-03T00:00:00Z","expiresAt":"2026-11-03T00:00:30Z"});
    (serde_json::to_vec(&raw).unwrap(), request)
}

fn v2_values() -> serde_json::Value {
    json!({"identity.password.min-length":15,"identity.password.max-length":128,"identity.password.dictionary-check":true,
        "identity.password.personal-data-check":true,"identity.password.argon2":{"memoryKib":19456,"iterations":2,"parallelism":1},
        "identity.password.history-depth":7,"identity.password.history-refusal-limit":4,"identity.password.required-character-classes":["digit","uppercase"]})
}

#[test]
fn password_policy_v2_reads_depth_and_classes() {
    use crate::password::policy::{CharacterClass, Classes};
    let (bytes, request) = policy_v2(v2_values(), 2);
    let policy = password(&bytes, &request, deadline()).unwrap();
    assert_eq!(policy.history_depth(), 7);
    assert_eq!(policy.refusal_limit(), 4);
    assert_eq!(
        policy.rules().classes,
        Classes::of(&[CharacterClass::Digit, CharacterClass::Uppercase])
    );
    for (key, value) in [
        ("identity.password.history-depth", json!(0)),
        ("identity.password.history-depth", json!(25)),
        ("identity.password.history-refusal-limit", json!(2)),
        (
            "identity.password.required-character-classes",
            json!(["digit", "digit"]),
        ),
        ("identity.password.required-character-classes", json!(["emoji"])),
    ] {
        let mut values = v2_values();
        values[key] = value;
        let (bytes, request) = policy_v2(values, 2);
        assert!(password(&bytes, &request, deadline()).is_err(), "{key}");
    }
}

#[test]
fn an_old_core_fails_closed_never_defaults() {
    // An old core answers version 1 with version 1's five keys: kn-identity never fills the three
    // new values with defaults, it answers 503.
    let mut values = v2_values();
    for key in [
        "identity.password.history-depth",
        "identity.password.history-refusal-limit",
        "identity.password.required-character-classes",
    ] {
        values.as_object_mut().unwrap().remove(key);
    }
    let (bytes, request) = policy_v2(values.clone(), 1);
    assert!(matches!(
        password(&bytes, &request, deadline()),
        Err(Error::Unavailable)
    ));
    let (bytes, request) = policy_v2(values, 2);
    assert!(matches!(
        password(&bytes, &request, deadline()),
        Err(Error::Unavailable)
    ));
    let (bytes, request) = policy_v2(v2_values(), 1);
    assert!(matches!(
        password(&bytes, &request, deadline()),
        Err(Error::Unavailable)
    ));
}

/// Kn-dev spec p9/07 R22: the contract's example invitation is a receipt, bound to its tenant and
/// id; another id, another origin or an initiator without a credential kind is refused.
#[test]
fn node_invitation_receipt_binds_its_id_and_origin() {
    let schema: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../../kn-protocol/schemas/internal/org-node-invitation.v1.schema.json"
    ))
    .unwrap();
    let mut example = schema["examples"][0].clone();
    // The example with a decodable generation of tenant id(2) and user id(3).
    let (tenant, user) = (self::id(2), self::id(3));
    example["tenantId"] = json!(tenant);
    example["userId"] = json!(user);
    example["initiator"]["tenantId"] = json!(tenant);
    example["subjectGeneration"] = json!(generation());
    example["orgNodeId"] = json!(self::id(4));
    let id: Uuid = example["id"].as_str().unwrap().parse().unwrap();
    let now = Timestamp::now();
    example["observedAt"] = serde_json::json!(now.to_string());
    example["expiresAt"] = serde_json::json!((now + Duration::from_secs(30)).to_string());
    let deadline = Instant::now() + Duration::from_secs(30);
    let bytes = |value: &serde_json::Value| serde_json::to_vec(value).unwrap();
    let receipt = invitation(&bytes(&example), tenant, id, deadline).unwrap();
    assert_eq!(receipt.node_name(), Some("North region"));
    assert_eq!(receipt.invited_node(), Some(self::id(4)));
    assert!(
        receipt.created_user(),
        "existingUser false: the invitation created the user"
    );
    // The root is never a mail's node.
    let mut at_root = example.clone();
    at_root["orgNodeId"] = json!(tenant);
    assert_eq!(
        invitation(&bytes(&at_root), tenant, id, deadline)
            .unwrap()
            .invited_node(),
        None
    );
    let mut found = example.clone();
    found["existingUser"] = json!(true);
    assert!(!invitation(&bytes(&found), tenant, id, deadline).unwrap().created_user());
    // `existingUser` is required.
    let mut missing = example.clone();
    missing.as_object_mut().unwrap().remove("existingUser");
    assert_eq!(
        invitation(&bytes(&missing), tenant, id, deadline).err(),
        Some(Error::Unavailable)
    );
    let initiator: Initiator = serde_json::from_value(example["initiator"].clone()).unwrap();
    assert!(receipt.matches(tenant, user, id, &generation(), Origin::NodeInvitation, &initiator));
    assert!(!receipt.matches(tenant, user, id, &generation(), Origin::RuntimeUser, &initiator));
    assert_eq!(
        invitation(&bytes(&example), tenant, Uuid::now_v7(), deadline).err(),
        Some(Error::Unavailable)
    );
    assert_eq!(
        invitation(&bytes(&example), Uuid::now_v7(), id, deadline).err(),
        Some(Error::Unavailable)
    );
    let mut other = example.clone();
    other["origin"] = serde_json::json!("RUNTIME_USER");
    assert_eq!(
        invitation(&bytes(&other), tenant, id, deadline).err(),
        Some(Error::Unavailable)
    );
    let mut other = example.clone();
    other["initiator"] = serde_json::json!({"tenantId": tenant, "userId": id});
    assert_eq!(
        invitation(&bytes(&other), tenant, id, deadline).err(),
        Some(Error::Unavailable)
    );
}
