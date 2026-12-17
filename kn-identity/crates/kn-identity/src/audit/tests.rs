#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use kn_audit::catalog;
use kn_audit::details::problems_for;

use super::*;

/// C1: every detail type kn-identity writes conforms to the kn-protocol schema of its entry.
#[test]
fn details_schemas_match_catalog() {
    assert_eq!(problems_for(PRODUCER), Vec::<String>::new());
}

/// B2: the subjects cover exactly this producer's entries.
#[test]
fn publish_subjects_cover_exactly_its_entries() {
    let prefixes: BTreeSet<String> = catalog::ENTRIES
        .iter()
        .filter(|e| e.produced_by(PRODUCER))
        .map(|e| {
            let (head, _) = e.name.split_once('.').unwrap();
            format!("kn.audit.*.{head}.>")
        })
        .collect();
    let granted: BTreeSet<String> = PUBLISH_SUBJECTS.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(prefixes, granted);
    assert!(!PUBLISH_SUBJECTS.contains(&"kn.audit.>"));
}

/// R7: API-token activity is never a sign-in: the entry's methods are the sign-in paths alone
/// (the password, direct login and, spec p5/06, federation).
#[test]
fn service_api_token_has_no_sign_in_succeeded_event() {
    use crate::oidc::signin::{DIRECT_LOGIN, FEDERATION, PASSWORD};
    assert_eq!(
        [PASSWORD, DIRECT_LOGIN, FEDERATION],
        ["password", "direct-login", "federation"]
    );
    let entries = kn_audit::catalog::file_entries().unwrap();
    let entry = entries
        .iter()
        .find(|entry| entry.event_type == "sign-in.succeeded")
        .unwrap();
    let schema = entry.details_schema.as_ref().unwrap();
    assert_eq!(
        schema["properties"]["method"]["enum"],
        serde_json::json!([
            PASSWORD,
            DIRECT_LOGIN,
            FEDERATION,
            crate::core_client::sign_in::MAGIC_LINK_KIND
        ])
    );
}

/// C11: a platform admin's ids stay out of the tenant's event, in the header only.
#[test]
fn platform_admin_actor_has_no_ids_in_tenant_event() {
    let (tenant, home, admin, user) = (
        uuid::Uuid::now_v7(),
        uuid::Uuid::now_v7(),
        uuid::Uuid::now_v7(),
        uuid::Uuid::now_v7(),
    );
    let acting = links::Acting::caller(tenant, (home, admin));
    let event = acting
        .on(events::claim_link_created(
            user,
            uuid::Uuid::now_v7(),
            "2026-11-07T00:00:00Z".to_owned(),
            "FIRST_PASSWORD",
        ))
        .build()
        .unwrap();
    let payload = serde_json::to_value(event.payload()).unwrap();
    assert_eq!(payload["actor"]["type"], "platform-admin");
    assert!(!payload.to_string().contains(&admin.to_string()));
    assert!(!payload.to_string().contains(&home.to_string()));
}

/// R6: a caller of the event's tenant is a user.
#[test]
fn a_tenant_caller_is_a_user() {
    let (tenant, user) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
    let event = links::Acting::caller(tenant, (tenant, user))
        .on(events::claim_link_revoked(
            user,
            uuid::Uuid::now_v7(),
            "superseded",
            "FIRST_PASSWORD",
            None,
        ))
        .build()
        .unwrap();
    let payload = serde_json::to_value(event.payload()).unwrap();
    assert_eq!(payload["actor"]["type"], "user");
}

/// kn-dev spec p5/06 C17, rule 5: the federation entries hold no subject, token, code, state,
/// nonce, secret or IdP text: their details schemas are closed and name none, and the built
/// entries carry only ids, names and closed codes.
#[test]
fn federation_entries_hold_no_secret_or_subject() {
    let entries = kn_audit::catalog::file_entries().unwrap();
    let forbidden = [
        "sub",
        "subject",
        "idToken",
        "accessToken",
        "refreshToken",
        "code",
        "state",
        "nonce",
        "codeVerifier",
        "clientSecret",
        "errorDescription",
        "email",
        "emailAtLink",
    ];
    for name in [
        "sign-in.failed",
        "sign-in.succeeded",
        "federated-identity.linked",
        "federated-identity.unlinked",
    ] {
        let entry = entries.iter().find(|entry| entry.event_type == name).unwrap();
        let schema = entry.details_schema.as_ref().unwrap();
        assert_eq!(schema["additionalProperties"], serde_json::json!(false), "{name}");
        let properties = schema["properties"].as_object().unwrap();
        for key in forbidden {
            // Kn-dev spec p5/07: `sign-in.failed`'s `code` is core's error code, a closed enum;
            // never the authorization code.
            if key == "code" && name == "sign-in.failed" {
                assert!(properties[key]["enum"].is_array(), "{name}: code is not closed");
                continue;
            }
            assert!(!properties.contains_key(key), "{name} names {key}");
        }
    }
    let (user, identity) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
    for event in [
        events::federated_identity_linked(user, identity, "corp", "verified-email"),
        events::federated_identity_unlinked(user, user, identity, "corp", 2),
    ] {
        let built = event.build().unwrap();
        let details: serde_json::Value = serde_json::from_str(built.payload().details.get()).unwrap();
        let keys: BTreeSet<&str> = details.as_object().unwrap().keys().map(String::as_str).collect();
        assert!(keys.iter().all(|k| !forbidden.contains(k)), "{keys:?}");
    }
}

/// Kn-dev spec p5/07 C14: the provisioning entries kn-identity writes hold no claim value, `sub`,
/// its hash or an email: `code` is a closed enum of core's error codes and `claim` a pointer.
#[test]
fn provisioning_entries_hold_no_claim_or_subject() {
    let entries = kn_audit::catalog::file_entries().unwrap();
    let failed = entries.iter().find(|e| e.event_type == "sign-in.failed").unwrap();
    let schema = failed.details_schema.as_ref().unwrap();
    let codes: Vec<&str> = schema["properties"]["code"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap())
        .collect();
    assert!(
        codes
            .iter()
            .all(|c| c.chars().all(|ch| ch.is_ascii_uppercase() || ch == '_'))
    );
    assert_eq!(
        schema["properties"]["claim"]["pattern"],
        serde_json::json!("^(/([^/~]|~[01])*)+$")
    );
    let extra = coalesce::Extra {
        provider: Some("corp".to_owned()),
        auth_method: Some("corp".to_owned()),
        code: Some("PROVISIONING_CONDITION".to_owned()),
        claim: Some("/groups".to_owned()),
        ..coalesce::Extra::default()
    };
    let text = serde_json::to_string(&extra).unwrap();
    assert_eq!(
        text,
        r#"{"provider":"corp","authMethod":"corp","code":"PROVISIONING_CONDITION","claim":"/groups"}"#
    );
    let (user, identity) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
    for event in [
        events::federated_identity_linked(user, identity, "corp", "jit"),
        events::federated_sign_in_succeeded(user, "client", "corp", "corp", Some("created"), (None, None), false),
    ] {
        let built = event.build().unwrap();
        let details: serde_json::Value = serde_json::from_str(built.payload().details.get()).unwrap();
        let keys: BTreeSet<&str> = details.as_object().unwrap().keys().map(String::as_str).collect();
        for forbidden in [
            "sub",
            "subject",
            "subjectSha256",
            "email",
            "claims",
            "firstName",
            "lastName",
        ] {
            assert!(!keys.contains(forbidden), "{keys:?}");
        }
    }
}

/// kn-dev spec p5/11 C11: a headless sign-in names its app and `headless`, a completed signup is
/// the system's on the user, and a coalesced signup refusal or challenge failure repeats the app
/// and the route from the window's details, never more.
#[test]
fn headless_entries_name_the_app() {
    let (user, link) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
    let client = "kca_01j9z3k4m5n6p7q8r9s0t1v2w3";
    let succeeded = events::headless_sign_in_succeeded(user, client, "magic-link", "PORTAL_SIGNUP")
        .build()
        .unwrap();
    let details = &serde_json::to_value(succeeded.payload()).unwrap()["details"];
    assert_eq!(details["clientId"], client);
    assert_eq!(details["headless"], true);
    assert_eq!(details["purpose"], "PORTAL_SIGNUP");

    let completed = events::portal_signup_completed(user, client).build().unwrap();
    let payload = serde_json::to_value(completed.payload()).unwrap();
    assert_eq!(payload["actor"]["type"], "system");
    assert_eq!(payload["target"]["id"], user.to_string());
    assert_eq!(payload["details"], serde_json::json!({"clientId": client}));

    let created = links::Acting::caller(uuid::Uuid::now_v7(), (uuid::Uuid::now_v7(), user))
        .on(events::claim_link_created_for(
            user,
            link,
            "2026-11-07T00:00:00Z".to_owned(),
            "MAGIC_LINK",
            Some(client),
        ))
        .build()
        .unwrap();
    assert_eq!(
        serde_json::to_value(created.payload()).unwrap()["details"]["clientId"],
        client
    );

    let window = kn_audit::details::Coalescing::first(uuid::Uuid::now_v7(), "2026-11-07T00:05:00Z".to_owned(), false);
    let extra = coalesce::Extra {
        client_id: Some(client.to_owned()),
        route: Some("portal-signups".to_owned()),
        ..coalesce::Extra::default()
    };
    let failed = coalesce::phase(
        coalesce::CHALLENGE_FAILED,
        "replayed",
        window.clone(),
        None,
        None,
        &extra,
    )
    .unwrap()
    .build()
    .unwrap();
    let details = &serde_json::to_value(failed.payload()).unwrap()["details"];
    assert_eq!(details["route"], "portal-signups");
    assert_eq!(details["clientId"], client);
    let refused = coalesce::phase(
        coalesce::SIGNUP_REFUSED,
        "staff-account",
        window.clone(),
        None,
        Some("someone@example.com"),
        &extra,
    )
    .unwrap()
    .build()
    .unwrap();
    let payload = serde_json::to_value(refused.payload()).unwrap();
    assert_eq!(payload["actor"]["login"], "someone@example.com");
    assert_eq!(payload["details"]["clientId"], client);
    assert!(payload["details"].get("route").is_none());
    // A challenge window without its route is a bug, never an entry with a guessed one.
    let no_route = coalesce::Extra { route: None, ..extra };
    assert!(coalesce::phase(coalesce::CHALLENGE_FAILED, "missing", window, None, None, &no_route).is_err());
}

/// Kn-dev spec p10/14 R17: `sign-in.succeeded` says whether the broker's `acr` was accepted
/// (`idpAcrMatched`, a boolean, present only when true) and never holds the value: the details
/// schema names no `acr`, and no tracing call in the federation code names one.
#[test]
fn acr_value_is_never_logged() {
    let entries = kn_audit::catalog::file_entries().unwrap();
    let entry = entries.iter().find(|e| e.event_type == "sign-in.succeeded").unwrap();
    let properties = entry.details_schema.as_ref().unwrap()["properties"]
        .as_object()
        .unwrap();
    assert_eq!(properties["idpAcrMatched"]["type"], "boolean");
    assert!(
        properties
            .keys()
            .all(|key| key != "acr" && key != "idpAcr" && key != "acrValue"),
        "the entry holds an acr value"
    );
    for matched in [true, false] {
        let event = events::federated_sign_in_succeeded(
            uuid::Uuid::now_v7(),
            "kn-shell",
            "corp",
            "corp",
            None,
            (None, None),
            matched,
        )
        .build()
        .unwrap();
        let details: serde_json::Value = serde_json::from_str(event.payload().details.get()).unwrap();
        assert_eq!(details.get("idpAcrMatched"), matched.then(|| &serde_json::json!(true)));
        assert!(!details.to_string().contains("acr\":\""), "{details}");
    }
    let sources = [
        ("federation/flow.rs", include_str!("../federation/flow.rs")),
        ("federation/idtoken.rs", include_str!("../federation/idtoken.rs")),
        ("federation/link.rs", include_str!("../federation/link.rs")),
        (
            "federation/backchannel.rs",
            include_str!("../federation/backchannel.rs"),
        ),
    ];
    for (name, source) in sources {
        let code = source.split("#[cfg(test)]").next().unwrap_or_default();
        let mut rest = code;
        while let Some(at) = rest.find("tracing::") {
            rest = &rest[at..];
            let end = rest.find(");").map_or(rest.len(), |e| e + 2);
            let call = &rest[..end];
            assert!(!call.to_ascii_lowercase().contains("acr"), "{name} logs an acr: {call}");
            rest = &rest[end.min(rest.len())..];
        }
    }
}
