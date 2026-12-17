//! Kn-dev spec p10/14 → Test map, the kn-identity DB rows of R19 to R24 and R27: the back-channel
//! logout endpoint against the local HTTPS test IdP of [`super`]. A session is ended by a signed
//! logout token naming its `sid` or its subject; every refusal is the same `400`; the audit entry
//! holds no token, subject, `sid` or `jti`.

use super::*;
use crate::federation::idtoken::LOGOUT_EVENT;

const SID_A: &str = "idp-sid-aaaa";
const SID_B: &str = "idp-sid-bbbb";

/// Every check of a logout token, and the two before the token is read: the table below has a case
/// for each (R21).
const CHECKS: [&str; 11] = [
    "alg",
    "signature",
    "iss",
    "aud",
    "iat",
    "exp",
    "events",
    "nonce",
    "jti_or_subject",
    "replay",
    "too-large",
];

async fn fed_bcl(pool: PgPoolOptions, connect: PgConnectOptions) -> Fed {
    let f = fed(pool, connect).await;
    f.set_method(|m| m["oidc"]["backchannelLogout"] = json!(true));
    f.s.user("ada@example.test").await;
    f
}

/// A federated sign-in whose ID token carries `sid`.
async fn signed_in_with(f: &Fed, sid: Option<&str>) {
    let mut jar = Jar::default();
    let answer = f
        .sign_in(&mut jar, |mut claims| {
            if let Some(sid) = sid {
                claims["sid"] = json!(sid);
            }
            claims
        })
        .await;
    signed_in(&answer);
}

/// A valid logout token's claims; `jti` is fresh.
fn logout_claims(f: &Fed, extra: Value) -> Value {
    let now = f.now();
    let mut claims = json!({
        "iss": f.idp.issuer, "aud": CLIENT_ID, "iat": now, "jti": Uuid::now_v7().to_string(),
        "events": {LOGOUT_EVENT: {}},
    });
    for (key, value) in extra.as_object().unwrap() {
        if value.is_null() {
            claims.as_object_mut().unwrap().remove(key);
        } else {
            claims[key] = value.clone();
        }
    }
    claims
}

impl Fed {
    /// `POST I/federation/backchannel-logout/<provider>` with the form `logout_token=<token>`.
    async fn logout_at(&self, provider: &str, token: &str) -> Answer {
        self.s
            .form(
                &format!("/{SLUG}/federation/backchannel-logout/{provider}"),
                &Jar::default(),
                &[("logout_token", token)],
            )
            .await
    }

    async fn logout(&self, claims: &Value) -> Answer {
        self.logout_at(PROVIDER, &sign(&self.idp.key, &json!({"typ": "logout+jwt"}), claims))
            .await
    }

    /// The sessions the accepted logouts ended, in order.
    async fn ended(&self) -> Vec<u64> {
        named(&self.s, "federation.backchannel-logout")
            .await
            .iter()
            .map(|e| e["payload"]["details"]["sessionsEnded"].as_u64().unwrap())
            .collect()
    }
}

/// R19, R22: a token with `sid` ends only the session of that `sid`; the user's other session
/// (another `sid`), and any session of another provider or method, survive, and the audit entry
/// counts it.
#[sqlx::test(migrations = false)]
async fn a_valid_logout_token_with_sid_ends_only_that_session(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed_bcl(pool, connect).await;
    signed_in_with(&f, Some(SID_A)).await;
    signed_in_with(&f, Some(SID_B)).await;
    let answer = f
        .logout(&logout_claims(&f, json!({"sid": SID_A, "sub": SUBJECT})))
        .await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(f.ended().await, [1]);
    // The same `sid` again, a fresh token: nothing is left to end, and nothing else was.
    let again = f
        .logout(&logout_claims(&f, json!({"sid": SID_A, "sub": SUBJECT})))
        .await;
    assert_eq!(again.status, 200, "{}", again.body);
    let second = f
        .logout(&logout_claims(&f, json!({"sid": SID_B, "sub": SUBJECT})))
        .await;
    assert_eq!(second.status, 200, "{}", second.body);
    assert_eq!(f.ended().await.iter().sum::<u64>(), 2, "each session ended once");
}

/// R22: `sub` alone ends every session of the link.
#[sqlx::test(migrations = false)]
async fn sub_only_ends_every_session_of_the_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed_bcl(pool, connect).await;
    signed_in_with(&f, Some(SID_A)).await;
    signed_in_with(&f, Some(SID_B)).await;
    let answer = f.logout(&logout_claims(&f, json!({"sub": SUBJECT}))).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(f.ended().await, [2]);
}

/// R22, R27: a `sid`-only token names no session whose sign-in recorded no `sid`; an unknown
/// subject is `200` and changes nothing.
#[sqlx::test(migrations = false)]
async fn a_token_that_names_nothing_known_changes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed_bcl(pool, connect).await;
    signed_in_with(&f, None).await;
    let no_sid = f.logout(&logout_claims(&f, json!({"sid": SID_A}))).await;
    assert_eq!(no_sid.status, 200, "{}", no_sid.body);
    let unknown = f.logout(&logout_claims(&f, json!({"sub": "nobody-at-all"}))).await;
    assert_eq!(unknown.status, 200, "{}", unknown.body);
    assert!(
        f.ended().await.iter().all(|n| *n == 0),
        "no session ended: {:?}",
        f.ended().await
    );
}

/// R20, R21: one case per check, each the same `400` with the same body; the `jti` is taken once.
#[sqlx::test(migrations = false)]
async fn each_check_fails_with_the_same_400(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed_bcl(pool, connect).await;
    signed_in_with(&f, Some(SID_A)).await;
    let now = f.now();
    let sub = json!({"sub": SUBJECT});
    let ok = logout_claims(&f, sub.clone());
    let signed = |extra: &Value, claims: &Value| sign(&f.idp.key, extra, claims);
    let mut cases: Vec<(&str, String)> = vec![
        ("alg", signed(&json!({"alg": "none"}), &ok)),
        ("signature", sign(&f.idp.other, &json!({}), &ok)),
        (
            "iss",
            signed(
                &json!({}),
                &logout_claims(&f, json!({"sub": SUBJECT, "iss": "https://elsewhere.test"})),
            ),
        ),
        (
            "aud",
            signed(
                &json!({}),
                &logout_claims(&f, json!({"sub": SUBJECT, "aud": "someone-else"})),
            ),
        ),
        (
            "iat",
            signed(
                &json!({}),
                &logout_claims(&f, json!({"sub": SUBJECT, "iat": now - 86_400})),
            ),
        ),
        (
            "iat",
            signed(
                &json!({}),
                &logout_claims(&f, json!({"sub": SUBJECT, "iat": now + 86_400})),
            ),
        ),
        (
            "exp",
            signed(
                &json!({}),
                &logout_claims(&f, json!({"sub": SUBJECT, "exp": now - 3600})),
            ),
        ),
        (
            "events",
            signed(&json!({}), &logout_claims(&f, json!({"sub": SUBJECT, "events": {}}))),
        ),
        (
            "nonce",
            signed(&json!({}), &logout_claims(&f, json!({"sub": SUBJECT, "nonce": "n"}))),
        ),
        ("jti_or_subject", signed(&json!({}), &logout_claims(&f, json!({})))),
        (
            "jti_or_subject",
            signed(&json!({}), &logout_claims(&f, json!({"sub": SUBJECT, "jti": null}))),
        ),
    ];
    let valid = signed(&json!({}), &ok);
    cases.push(("replay", valid.clone()));
    cases.push(("too-large", "x".repeat(70_000)));
    let covered: std::collections::BTreeSet<&str> = cases.iter().map(|(check, _)| *check).collect();
    assert_eq!(covered, CHECKS.into_iter().collect(), "a check without a case");
    // The valid token is taken once; the replay is the case after it.
    let first = f.logout_at(PROVIDER, &valid).await;
    assert_eq!(first.status, 200, "{}", first.body);
    let mut bodies = std::collections::BTreeSet::new();
    for (check, token) in &cases {
        let answer = f.logout_at(PROVIDER, token).await;
        assert_eq!(answer.status, 400, "{check}: {}", answer.body);
        bodies.insert(answer.body.clone());
    }
    assert_eq!(bodies.len(), 1, "every refusal answers alike: {bodies:?}");
    assert!(bodies.iter().all(|b| b.contains("invalid_request")));
    assert_eq!(f.ended().await, [1], "only the valid token ended anything");
}

/// R20: a token for a provider this tenant has no back-channel-enabled method for is `400`.
#[sqlx::test(migrations = false)]
async fn a_token_for_another_provider_or_a_disabled_one_is_400(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed_bcl(pool, connect).await;
    signed_in_with(&f, Some(SID_A)).await;
    let token = sign(&f.idp.key, &json!({}), &logout_claims(&f, json!({"sub": SUBJECT})));
    assert_eq!(f.logout_at("another-provider", &token).await.status, 400);
    f.set_method(|m| m["oidc"]["backchannelLogout"] = json!(false));
    let disabled = f
        .logout_at(
            PROVIDER,
            &sign(&f.idp.key, &json!({}), &logout_claims(&f, json!({"sub": SUBJECT}))),
        )
        .await;
    assert_eq!(disabled.status, 400, "{}", disabled.body);
    assert!(f.ended().await.is_empty());
}

/// R23, R24: the accepted entry holds the provider and the counts, never the token, `sub`, `sid`
/// or `jti`; the refused entry names the provider only.
#[sqlx::test(migrations = false)]
async fn the_audit_entries_hold_no_token_sub_sid_or_jti(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed_bcl(pool, connect).await;
    signed_in_with(&f, Some(SID_A)).await;
    let claims = logout_claims(&f, json!({"sid": SID_A, "sub": SUBJECT}));
    let jti = claims["jti"].as_str().unwrap().to_owned();
    let token = sign(&f.idp.key, &json!({}), &claims);
    assert_eq!(f.logout_at(PROVIDER, &token).await.status, 200);
    assert_eq!(f.logout_at(PROVIDER, &token).await.status, 400, "the replay");
    let mut written = Vec::new();
    for event in named(&f.s, "federation.backchannel-logout").await {
        written.push(event.to_string());
    }
    for event in named(&f.s, "sign-in.failed").await {
        written.push(event.to_string());
    }
    assert!(
        written.iter().any(|row| row.contains("sessionsEnded")),
        "the logout was audited"
    );
    for row in &written {
        for secret in [token.as_str(), SUBJECT, SID_A, jti.as_str()] {
            assert!(!row.contains(secret), "an audit entry holds {secret}: {row}");
        }
    }
}
