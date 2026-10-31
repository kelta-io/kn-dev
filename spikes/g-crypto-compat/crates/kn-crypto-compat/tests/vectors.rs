//! Every vector the Java harness (`java/gen-vectors.sh`) wrote, read back by the Rust crate.
//! Each file's values were produced by the reference Kelta classes at the pinned commit and
//! self-checked against them before being written.

use std::path::PathBuf;

use kn_crypto_compat::canonical_json::{Canonical, to_canonical_json};
use kn_crypto_compat::envelope::{self, EnvelopeKey};
use kn_crypto_compat::field::FieldMasterKey;
use kn_crypto_compat::module_jar::{self, JarAlgorithm};
use kn_crypto_compat::password::{self, Verdict};
use kn_crypto_compat::signed_tokens::{
    AltchaResult, TrackingTokens, VerpTokens, VisitTokens, altcha_verify,
};
use kn_crypto_compat::{digest, java, jose, saml, totp, webhooks, webpush};
use serde_json::{Value, json};

fn vectors(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../vectors")
        .join(format!("{name}.json"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let v: Value = serde_json::from_str(&text).expect("vector file is JSON");
    assert_eq!(
        v["_reference_commit"], "ef88109646df22b979fea913a0791732a4f6e0df",
        "{name}: stale vectors"
    );
    v
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key]
        .as_str()
        .unwrap_or_else(|| panic!("missing string {key}"))
}

fn n(v: &Value, key: &str) -> i64 {
    v[key]
        .as_i64()
        .unwrap_or_else(|| panic!("missing number {key}"))
}

fn arr<'a>(v: &'a Value, key: &str) -> &'a Vec<Value> {
    v[key]
        .as_array()
        .unwrap_or_else(|| panic!("missing array {key}"))
}

// ── 1. enc:v1 envelope ──────────────────────────────────────────────────────────────────────

#[test]
fn encryption_service_envelope() {
    let v = vectors("encryption_service");
    let key = EnvelopeKey::from_base64(s(&v, "key_b64")).unwrap();
    for case in arr(&v, "cases") {
        let stored = s(case, "stored");
        assert!(envelope::is_encrypted(stored));
        assert_eq!(
            key.decrypt(stored).unwrap(),
            s(case, "plaintext"),
            "decrypt Java ciphertext"
        );
        // Rust-written values have the Java shape: 12-byte IV, padded base64, and decrypt back.
        let ours = key.encrypt(s(case, "plaintext")).unwrap();
        let mut parts = ours.strip_prefix(envelope::PREFIX).unwrap().split(':');
        assert_eq!(java::b64_decode(parts.next().unwrap()).unwrap().len(), 12);
        assert_eq!(key.decrypt(&ours).unwrap(), s(case, "plaintext"));
    }
    for case in arr(&v, "java_lenient_inputs") {
        assert_eq!(
            key.decrypt(s(case, "stored")).unwrap(),
            s(case, "java_plaintext"),
            "{}",
            s(case, "note")
        );
    }
    for case in arr(&v, "invalid") {
        assert!(
            key.decrypt(s(case, "stored")).is_err(),
            "must reject: {}",
            s(case, "why")
        );
    }
    assert!(
        EnvelopeKey::from_base64("c2hvcnQ=").is_err(),
        "a key that is not 32 bytes is refused"
    );
}

// ── 2. FieldEncryptionService (dormant) ─────────────────────────────────────────────────────

#[test]
fn field_encryption_per_tenant() {
    let v = vectors("field_encryption");
    for set in arr(&v, "sets") {
        let master = FieldMasterKey::from_base64(s(set, "master_key_b64")).unwrap();
        for case in arr(set, "cases") {
            let blob = hex::decode(s(case, "blob_hex")).unwrap();
            let tenant = s(case, "tenant_id");
            assert_eq!(master.decrypt(&blob, tenant).unwrap(), s(case, "plaintext"));
            assert!(
                master.decrypt(&blob, "another-tenant").is_err(),
                "per-tenant key"
            );
            let ours = master.encrypt(s(case, "plaintext"), tenant).unwrap();
            assert_eq!(master.decrypt(&ours, tenant).unwrap(), s(case, "plaintext"));
        }
    }
}

// ── 3. Password / secret hashes ─────────────────────────────────────────────────────────────

#[test]
fn delegating_password_encoder_hashes() {
    let v = vectors("password_hashes");
    for case in arr(&v, "cases") {
        let verdict = password::verify(s(case, "password"), s(case, "presented_to_encoder"));
        let java = case["java_matches"].as_bool().unwrap();
        if s(case, "presented_to_encoder").starts_with("{noop}") {
            // The one deliberate divergence: Spring accepts {noop}; Kelta never wrote it, Rust refuses it.
            assert!(java);
            assert_eq!(verdict, Verdict::RefusedScheme);
        } else {
            assert_eq!(verdict.matched(), java, "{}", s(case, "source"));
        }
        // The stored column itself, read without the auth-side "{bcrypt}" prefixing, also matches.
        if java && !s(case, "stored").starts_with("{noop}") && !s(case, "stored").is_empty() {
            assert!(
                password::verify(s(case, "password"), s(case, "stored")).matched(),
                "{}",
                s(case, "source")
            );
        }
    }
    let rc = &v["recovery_code_normalization"];
    assert_eq!(
        password::normalize_recovery_code(s(rc, "presented")),
        s(rc, "normalized")
    );
    let normalized = password::normalize_recovery_code(s(rc, "presented"));
    assert!(password::verify(&normalized, s(rc, "hash")).matched());
    assert!(
        !password::verify(s(rc, "presented"), s(rc, "hash")).matched(),
        "un-normalised code does not match"
    );

    // Kelta Next writes argon2id and still reads every legacy row.
    use argon2::PasswordHasher;
    let phc = argon2::Argon2::default().hash_password(b"new-pw").unwrap();
    assert!(password::verify("new-pw", &format!("{{argon2}}{phc}")).matched());
    assert!(!password::verify("old-pw", &format!("{{argon2}}{phc}")).matched());
}

// ── 4. Unkeyed SHA-256 token digests ────────────────────────────────────────────────────────

#[test]
fn sha256_token_digests() {
    let v = vectors("sha256_tokens");
    for case in arr(&v["pat"], "cases") {
        let token = s(case, "token");
        assert!(digest::is_pat(token));
        assert_eq!(token.len(), 44);
        assert!(token[4..].bytes().all(|b| b.is_ascii_alphanumeric()));
        assert_eq!(digest::sha256_hex(token), s(case, "token_hash"));
        assert_eq!(digest::pat_display_prefix(token), s(case, "token_prefix"));
    }
    for case in arr(&v["portal_login_token"], "cases") {
        assert_eq!(s(case, "token").len(), 64);
        assert_eq!(digest::sha256_hex(s(case, "token")), s(case, "token_hash"));
    }
    assert_eq!(
        digest::sha256_hex(s(&v["scim_client"], "token")),
        s(&v["scim_client"], "token_hash")
    );
    assert_eq!(
        digest::sha256_hex(s(&v["connected_app_token"], "jti")),
        s(&v["connected_app_token"], "token_hash")
    );
    assert_eq!(
        digest::sha256_hex(s(&v["sms_verification"], "code")),
        s(&v["sms_verification"], "code_hash")
    );
    assert_eq!(
        digest::sha256_hex(s(&v["push_device_web_token"], "endpoint")),
        s(&v["push_device_web_token"], "device_token")
    );
    let m = &v["module_body_sha256"];
    assert_eq!(
        digest::body_sha256_b64url(&java::b64_decode(s(m, "body_b64")).unwrap()),
        s(m, "digest")
    );
    assert_eq!(digest::body_sha256_b64url(b""), s(m, "empty_digest"));
    let l = &v["livekit_body_sha256"];
    assert_eq!(
        digest::body_sha256_b64(&java::b64_decode(s(l, "body_b64")).unwrap()),
        s(l, "digest")
    );
}

// ── 5. HMAC tokens in links and headers ─────────────────────────────────────────────────────

#[test]
fn hmac_link_tokens() {
    let v = vectors("hmac_tokens");

    let c = &v["campaign_tracking"];
    let tracking = TrackingTokens::new(s(c, "secret")).unwrap();
    let r = &c["recipient_token"];
    assert_eq!(tracking.sign(s(r, "recipient_id")), s(r, "token"));
    assert_eq!(
        tracking.verify(s(r, "token")).as_deref(),
        Some(s(r, "recipient_id"))
    );
    let a = &c["address_token"];
    assert_eq!(
        tracking
            .sign_address(s(a, "tenant_id"), s(a, "email_in"))
            .unwrap(),
        s(a, "token")
    );
    assert_eq!(
        tracking.verify_address(s(a, "token")),
        Some((s(a, "tenant_out").to_owned(), s(a, "email_out").to_owned()))
    );
    assert_eq!(
        tracking.verify_address(s(r, "token")),
        None,
        "domain separation: recipient token is not an address token"
    );
    assert_eq!(tracking.verify(s(a, "token")), None, "and vice versa");
    let tampered = s(r, "token").replacen('O', "P", 1);
    assert_eq!(tracking.verify(&tampered), None);
    assert_eq!(
        TrackingTokens::new("other").unwrap().verify(s(r, "token")),
        None
    );

    let t = &v["telehealth_visit"];
    let visits = VisitTokens::new(s(t, "secret")).unwrap();
    let exp = n(t, "exp");
    assert_eq!(
        visits.sign(
            s(t, "tenant_id"),
            s(t, "appointment_id"),
            s(t, "portal_user_id"),
            exp
        ),
        s(t, "token")
    );
    let claim = visits.verify(s(t, "token"), n(t, "valid_at")).unwrap();
    assert_eq!(
        (claim.tenant_id.as_str(), claim.appointment_id.as_str()),
        (s(t, "tenant_id"), s(t, "appointment_id"))
    );
    assert_eq!(claim.portal_user_id, s(t, "portal_user_id"));
    assert!(
        visits.verify(s(t, "token"), exp).is_some(),
        "now == exp is still valid"
    );
    assert!(visits.verify(s(t, "token"), n(t, "expired_at")).is_none());

    let m = &v["mailbox_verp"];
    let verp = VerpTokens::new(s(m, "secret")).unwrap();
    assert_eq!(
        verp.reply_to(s(m, "local_part"), s(m, "verp_domain"), s(m, "thread_id"))
            .as_deref(),
        Some(s(m, "reply_to"))
    );
    assert_eq!(
        verp.thread_id_from(s(m, "inbound_header")).as_deref(),
        Some(s(m, "thread_id")),
        "case-insensitive"
    );
    assert_eq!(verp.thread_id_from(s(m, "forged")), None);

    let al = &v["altcha"];
    let now = n(al, "now");
    assert_eq!(
        altcha_verify(s(al, "hmac_key"), s(al, "payload"), now),
        AltchaResult::Valid
    );
    assert_eq!(
        altcha_verify(s(al, "hmac_key"), s(al, "payload"), 1_793_448_601),
        AltchaResult::Invalid,
        "salt expired"
    );
    assert_eq!(
        altcha_verify("other-key", s(al, "payload"), now),
        AltchaResult::Invalid
    );
    assert_eq!(
        digest::sha256_hex(&format!("{}{}", s(al, "salt"), n(al, "number"))),
        s(al, "challenge")
    );
}

// ── 6. Inbound webhook signatures ───────────────────────────────────────────────────────────

#[test]
fn webhook_signatures() {
    let v = vectors("webhooks");

    let st = &v["stripe"];
    let (header, body, secret, tol, now) = (
        s(st, "header"),
        s(st, "body"),
        s(st, "signing_secret"),
        n(st, "tolerance_seconds"),
        n(st, "now"),
    );
    assert_eq!(tol, webhooks::STRIPE_DEFAULT_TOLERANCE_SECONDS);
    assert!(webhooks::stripe_verify(header, body, secret, tol, now));
    assert!(
        webhooks::stripe_verify(header, body, secret, tol, now - tol),
        "edge of the window"
    );
    assert!(
        !webhooks::stripe_verify(header, body, secret, tol, now + tol + 1),
        "replay window"
    );
    assert!(!webhooks::stripe_verify(
        header,
        body,
        "whsec_other",
        tol,
        now
    ));
    assert!(
        !webhooks::stripe_verify(header, &format!("{body} "), secret, tol, now),
        "body bytes are signed"
    );
    assert!(!webhooks::stripe_verify(
        "t=1793448000,v0=deadbeef",
        body,
        secret,
        tol,
        now
    ));

    let g = &v["generic_hmac_mail"];
    let raw = java::b64_decode(s(g, "body_b64")).unwrap();
    let (h, cur, prev, now) = (
        s(g, "header"),
        s(g, "current_secret"),
        s(g, "previous_secret"),
        n(g, "now"),
    );
    assert_eq!(s(g, "header_name"), webhooks::GENERIC_SIGNATURE_HEADER);
    assert!(
        webhooks::generic_hmac_verify(Some(h), &raw, Some(cur), Some(prev), now),
        "previous secret, upper-case hex"
    );
    assert!(
        !webhooks::generic_hmac_verify(Some(h), &raw, Some(cur), None, now),
        "signed with the previous secret"
    );
    assert!(!webhooks::generic_hmac_verify(
        Some(h),
        &raw,
        Some(cur),
        Some(prev),
        now + 301
    ));
    assert!(!webhooks::generic_hmac_verify(
        None,
        &raw,
        Some(cur),
        Some(prev),
        now
    ));

    let f = &v["flow_webhook"];
    let params = webhooks::decode_parameters(s(f, "raw_query")).unwrap();
    assert_eq!(
        webhooks::canonical_query(&params),
        s(f, "canonical"),
        "UTF-16 key order, decoded values"
    );
    assert_eq!(
        webhooks::flow_sign(s(f, "secret"), s(f, "canonical")),
        s(f, "sig")
    );
    let secret = Some(s(f, "secret"));
    let signed = webhooks::decode_parameters(&format!(
        "{}&sig={}",
        s(f, "raw_query"),
        s(f, "sig").to_uppercase()
    ))
    .unwrap();
    assert!(webhooks::flow_authenticates(secret, None, &signed));
    assert!(
        webhooks::flow_authenticates(secret, Some(s(f, "secret")), &params),
        "header secret"
    );
    assert!(!webhooks::flow_authenticates(
        secret,
        Some("wrong"),
        &params
    ));
    assert!(
        webhooks::flow_authenticates(None, None, &params),
        "no secret configured = open"
    );
    let twice = webhooks::decode_parameters(&format!("{}&sig={0}&sig={0}", s(f, "sig"))).unwrap();
    assert!(!webhooks::flow_authenticates(secret, None, &twice));
    assert!(webhooks::decode_parameters("a=%zz").is_err());
}

// ── 7. JWTs ─────────────────────────────────────────────────────────────────────────────────

#[test]
fn oidc_rs256_access_token() {
    let v = vectors("jwt");
    let o = &v["oidc_rs256"];
    let keys = jose::parse_oidc_jwk_set(s(o, "jwk_set_json")).unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].kid, "spike-rs256");
    let token = s(o, "token");
    let jws = jose::Jws::parse(token).unwrap();
    assert_eq!(
        jose::rs256_sign(&keys[0].private, jws.signing_input.as_bytes()),
        jws.signature,
        "Rust re-signs Nimbus' signing input byte-for-byte"
    );
    let now = n(o, "now");
    let claims =
        jose::verify_oidc_token(token, &keys, s(o, "issuer"), s(o, "audience"), now).unwrap();
    assert_eq!(claims["aud"], s(o, "audience"));
    assert!(jose::verify_oidc_token(token, &keys, s(o, "issuer"), "other-client", now).is_err());
    assert!(
        jose::verify_oidc_token(token, &keys, "https://evil.test", s(o, "audience"), now).is_err()
    );
    let exp = n(&claims, "exp");
    assert!(
        jose::verify_oidc_token(token, &keys, s(o, "issuer"), s(o, "audience"), exp + 61).is_err()
    );
    // The public JWK Rust would serve matches the key Nimbus signed with.
    let set: Value = serde_json::from_str(s(o, "jwk_set_json")).unwrap();
    assert_eq!(keys[0].public_jwk()["n"], set["keys"][0]["n"]);
}

#[test]
fn module_assertion_es256() {
    let v = vectors("jwt");
    let m = &v["module_assertion_es256"];
    let env_value = s(m, "signing_key_env_value");
    assert!(
        env_value.contains("\\n"),
        "vector carries literal \\n sequences"
    );
    let keys = jose::parse_module_signing_keys(env_value).unwrap();
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0].kid, s(m, "current_kid"), "RFC 7638 thumbprint kid");
    let java_jwks: Value = serde_json::from_str(s(m, "jwks_json")).unwrap();
    assert_eq!(jose::module_jwks(&keys), java_jwks);

    let token = s(m, "token");
    let java_claims = jose::Jws::parse(token).unwrap().claims().unwrap();
    let header = jose::Jws::parse(token).unwrap().header().unwrap();
    assert_eq!(
        header,
        json!({"kid": s(m, "current_kid"), "typ": "JWT", "alg": "ES256"})
    );
    let aud = s(&java_claims, "aud");
    let htu = s(&java_claims, "htu");
    assert_eq!(htu, "https://module.example.test/hooks/record-created?x=1");
    let body = java::b64_decode(s(m, "body_b64")).unwrap();
    let now = n(m, "now");
    let url_with_fragment = format!("{htu}#section");
    jose::verify_module_assertion(
        token,
        s(m, "jwks_json"),
        aud,
        "post",
        &url_with_fragment,
        &body,
        now,
    )
    .unwrap();
    assert!(
        jose::verify_module_assertion(token, s(m, "jwks_json"), aud, "POST", htu, b"{}", now)
            .is_err(),
        "body bound"
    );
    assert!(
        jose::verify_module_assertion(
            token,
            s(m, "jwks_json"),
            "com.other",
            "POST",
            htu,
            &body,
            now
        )
        .is_err()
    );
    assert!(
        jose::verify_module_assertion(token, s(m, "jwks_json"), aud, "POST", htu, &body, now + 61)
            .is_err()
    );

    // Rust signs an assertion a module verifying against today's JWKS accepts.
    let mut claims = java_claims.clone();
    claims["jti"] = json!("rust-signed");
    let ours = jose::sign_module_assertion(&keys[0], &claims).unwrap();
    jose::verify_module_assertion(&ours, s(m, "jwks_json"), aud, "POST", htu, &body, now).unwrap();

    let sec1 = "-----BEGIN EC PRIVATE KEY-----\nAAAA\n-----END EC PRIVATE KEY-----";
    assert!(
        jose::parse_module_signing_keys(sec1).is_err(),
        "SEC1 PEM is refused like the reference"
    );
    assert!(jose::parse_module_signing_keys("").unwrap().is_empty());
}

#[test]
fn apns_fcm_vapid_tokens() {
    let v = vectors("jwt");

    let a = &v["apns_es256"];
    let key = jose::ec_key_from_pkcs8_pem(s(a, "auth_key_pem")).unwrap();
    let jws = jose::Jws::parse(s(a, "token")).unwrap();
    let claims = jws.claims().unwrap();
    let kid = jws.header().unwrap()["kid"].as_str().unwrap().to_owned();
    assert_eq!(
        jose::apns_signing_input(s(&claims, "iss"), &kid, n(&claims, "iat")),
        jws.signing_input
    );
    let public = key.public_key();
    assert!(jose::es256_verify(
        &public,
        jws.signing_input.as_bytes(),
        &jws.signature
    ));
    let pub_from_vector = [
        vec![0x04],
        java::b64url_decode(s(a, "public_x_b64url")).unwrap(),
        java::b64url_decode(s(a, "public_y_b64url")).unwrap(),
    ]
    .concat();
    assert_eq!(
        jose::public_key_from_point(&pub_from_vector).unwrap(),
        public
    );
    let ours = jose::apns_token(s(&claims, "iss"), &kid, n(&claims, "iat"), &key);
    jose::verify_es256_jws(&ours, &public).unwrap();

    let f = &v["fcm_rs256"];
    let rsa = jose::rsa_key_from_pkcs8_pem(s(f, "private_key_pem")).unwrap();
    let fcm_claims = jose::Jws::parse(s(f, "token")).unwrap().claims().unwrap();
    assert_eq!(
        jose::fcm_token(s(&fcm_claims, "iss"), n(&fcm_claims, "iat"), &rsa),
        s(f, "token"),
        "byte-identical FCM assertion"
    );

    let p = &v["vapid_es256"];
    let vapid = jose::vapid_key_from_d(s(p, "private_d_b64url")).unwrap();
    assert_eq!(
        jose::vapid_public_point_b64url(&vapid),
        s(p, "public_point_b64url")
    );
    let vapid_claims = jose::verify_es256_jws(s(p, "token"), &vapid.public_key()).unwrap();
    assert_eq!(vapid_claims["aud"], "https://fcm.googleapis.com");
    assert_eq!(
        jose::Jws::parse(s(p, "token")).unwrap().header().unwrap(),
        json!({"alg": "ES256"})
    );
    assert_eq!(
        jose::vapid_audience("https://fcm.googleapis.com/fcm/send/abc:def").unwrap(),
        "https://fcm.googleapis.com"
    );
    assert_eq!(
        jose::vapid_audience("https://push.example.test:8443/x").unwrap(),
        "https://push.example.test:8443"
    );
    let ours = jose::vapid_token(
        &vapid,
        "https://fcm.googleapis.com",
        "mailto:admin@example.test",
        1_793_491_200,
    )
    .unwrap();
    jose::verify_es256_jws(&ours, &vapid.public_key()).unwrap();
    // A scalar with a leading zero byte, written as 31 bytes, still loads (BigInteger semantics).
    let mut d = [7u8; 32];
    d[0] = 0;
    let full = p256::SecretKey::from_slice(&d).unwrap();
    assert_eq!(
        jose::vapid_key_from_d(&java::b64url_encode(&d[1..])).unwrap(),
        full
    );
}

#[test]
fn livekit_hs256_and_pkce() {
    let v = vectors("jwt");
    let l = &v["livekit_hs256"];
    let (key, secret) = (s(l, "api_key"), s(l, "api_secret"));
    let claims = jose::livekit_verify(s(l, "access_token"), secret).unwrap();
    assert_eq!(claims["iss"], key);
    assert_eq!(claims["video"]["room"], "visit-123");
    assert_eq!(
        n(&claims, "exp") - n(&claims, "nbf"),
        3600 + 10,
        "nbf = now - 10, exp = now + 1h"
    );
    assert!(jose::livekit_verify(s(l, "access_token"), "other-secret").is_err());

    let auth = s(l, "webhook_authorization");
    let body = s(l, "webhook_body");
    let exp = n(&jose::Jws::parse(auth).unwrap().claims().unwrap(), "exp");
    assert_eq!(
        jose::livekit_verify_webhook(auth, body, secret, exp - 1).as_deref(),
        Some(key)
    );
    assert_eq!(
        jose::livekit_verify_webhook(&format!("Bearer {auth}"), body, secret, exp).as_deref(),
        Some(key)
    );
    assert_eq!(
        jose::livekit_verify_webhook(auth, body, secret, exp + 1),
        None,
        "expired"
    );
    assert_eq!(
        jose::livekit_verify_webhook(auth, "{}", secret, exp - 1),
        None,
        "body hash bound"
    );

    let ours = jose::livekit_mint(
        key,
        secret,
        "user-2",
        None,
        "visit-9",
        "jti-1",
        1_793_448_000,
        1_793_455_200,
    )
    .unwrap();
    let mine = jose::livekit_verify(&ours, secret).unwrap();
    assert_eq!(mine["name"], "user-2");

    let p = &v["pkce_s256"];
    assert_eq!(
        jose::pkce_s256(s(p, "code_verifier")),
        s(p, "code_challenge")
    );
}

// ── 8. TOTP ─────────────────────────────────────────────────────────────────────────────────

#[test]
fn totp_codes_and_window() {
    let v = vectors("totp");
    assert_eq!(
        v["params"],
        json!({"algorithm": "SHA1", "digits": 6, "period": 30, "allowed_discrepancy": 1})
    );
    let key = EnvelopeKey::from_base64(s(&v, "encryption_key_b64")).unwrap();
    for secret in arr(&v, "secrets") {
        let b32 = s(secret, "secret_base32");
        assert_eq!(
            totp::decrypt_stored_secret(&key, s(secret, "stored_secret")).unwrap(),
            b32
        );
        for c in arr(secret, "codes") {
            assert_eq!(
                totp::code_at(b32, n(c, "time") as u64).unwrap(),
                s(c, "code"),
                "t={}",
                n(c, "time")
            );
        }
        for c in arr(secret, "verify") {
            let ok = totp::verify(b32, s(c, "code"), n(c, "verify_at") as u64);
            assert_eq!(
                ok,
                c["java_valid"].as_bool().unwrap(),
                "code from t={}",
                n(c, "code_from_time")
            );
        }
        assert_eq!(
            totp::code_at(&b32.to_lowercase(), 59).unwrap(),
            totp::code_at(b32, 59).unwrap()
        );
    }
}

// ── 9. Web Push aes128gcm ───────────────────────────────────────────────────────────────────

#[test]
fn webpush_rfc8291_body() {
    let v = vectors("webpush");
    let d = |k: &str| java::b64url_decode(s(&v, k)).unwrap();
    let ephemeral = jose::vapid_key_from_d(s(&v, "as_private")).unwrap();
    assert_eq!(
        jose::vapid_public_point_b64url(&ephemeral),
        s(&v, "as_public")
    );
    let body = webpush::encrypt_with(
        s(&v, "plaintext").as_bytes(),
        &d("ua_public"),
        &d("auth_secret"),
        &d("salt"),
        &ephemeral,
        n(&v, "record_size") as u32,
    )
    .unwrap();
    assert_eq!(
        java::b64url_encode(&body),
        s(&v, "body_b64url"),
        "byte-identical to Java and RFC 8291 §5"
    );

    // RFC 8291 §5 user-agent private key: decrypt Java's body as a browser would.
    let ua = jose::vapid_key_from_d("q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94").unwrap();
    assert_eq!(jose::vapid_public_point_b64url(&ua), s(&v, "ua_public"));
    let java_body = d("body_b64url");
    assert_eq!(
        webpush::decrypt(&java_body, &ua, &d("auth_secret")).unwrap(),
        s(&v, "plaintext").as_bytes()
    );
    let random = webpush::encrypt(b"hello", &d("ua_public"), &d("auth_secret")).unwrap();
    assert_eq!(
        webpush::decrypt(&random, &ua, &d("auth_secret")).unwrap(),
        b"hello"
    );
}

// ── 10. SNS ─────────────────────────────────────────────────────────────────────────────────

#[test]
fn sns_message_signatures() {
    let v = vectors("sns");
    assert!(webhooks::is_real_sns_cert_url(s(&v, "cert_url")));
    let topic = s(&v, "topic_arn");
    for m in arr(&v, "messages") {
        let ok = webhooks::sns_verify(s(m, "json"), s(&v, "cert_pem"), Some(topic));
        assert_eq!(
            ok,
            m["java_valid"].as_bool().unwrap(),
            "{}",
            &s(m, "json")[..60]
        );
    }
    let first = s(&arr(&v, "messages")[0], "json");
    assert!(!webhooks::sns_verify(
        first,
        s(&v, "cert_pem"),
        Some("arn:aws:sns:eu-west-1:000000000000:other")
    ));
    assert!(webhooks::sns_verify(first, s(&v, "cert_pem"), None));
}

// ── 11. Module JAR signatures ───────────────────────────────────────────────────────────────

#[test]
fn module_jar_detached_signatures() {
    let v = vectors("module_jar_signatures");
    let jar = java::b64_decode(s(&v, "jar_b64")).unwrap();
    let mut tampered = jar.clone();
    tampered[0] ^= 1;
    for case in arr(&v, "cases") {
        let alg = JarAlgorithm::from_jca(s(case, "algorithm")).unwrap();
        let pem = s(case, "public_key_pem");
        assert_eq!(
            module_jar::fingerprint(pem, alg).unwrap(),
            s(case, "fingerprint")
        );
        assert!(
            module_jar::verify(alg, pem, &jar, s(case, "signature_b64")).unwrap(),
            "{alg:?}"
        );
        assert!(
            !module_jar::verify(alg, pem, &tampered, s(case, "signature_b64")).unwrap(),
            "{alg:?}"
        );
    }
}

// ── 12. SAML key material ───────────────────────────────────────────────────────────────────

#[test]
fn saml_sp_key_material() {
    let v = vectors("saml");
    let cert_pem = s(&v, "sp_signing_certificate_pem");
    saml::parse_certificate(cert_pem).unwrap();
    let key = saml::parse_private_key(s(&v, "sp_signing_private_key_pem")).unwrap();
    assert_eq!(
        saml::certificate_rsa_key(cert_pem).unwrap(),
        key.to_public_key(),
        "cert and key pair up"
    );
    assert_eq!(
        java::b64_encode(&saml::sign_rsa_sha256(&key, s(&v, "probe").as_bytes())),
        s(&v, "probe_signature_b64"),
        "byte-identical RSA-SHA256"
    );
}

// ── 13. Telehealth archive canonical JSON ───────────────────────────────────────────────────

#[test]
fn archive_canonical_json() {
    let v = vectors("canonical_json");
    let value = Canonical::Map(vec![
        ("schemaVersion".into(), Canonical::Int(1)),
        ("sourceType".into(), Canonical::Str("CONVERSATION".into())),
        ("durationSeconds".into(), Canonical::Int(1234)),
        ("recordingConsent".into(), Canonical::Bool(true)),
        (
            "participants".into(),
            Canonical::from_json(&json!([{"userId": "u1", "role": "PROVIDER", "joinedAt": "2026-10-31T11:59:00Z"}])).unwrap(),
        ),
        (
            "messages".into(),
            Canonical::from_json(&json!([{
                "id": "m1",
                "senderId": null,
                "body": "Line 1\nTab\there \"quoted\" back\\slash \u{0001} ctrl / slash \u{2028} sep é 😀",
                "sentAt": "2026-10-31T12:00:00Z",
            }]))
            .unwrap(),
        ),
        ("attachments".into(), Canonical::List(vec![])),
        ("statusHistory".into(), Canonical::from_json(&json!({"closedAt": "2026-10-31T12:30:00Z"})).unwrap()),
        (
            "zOrdering".into(),
            Canonical::Map(vec![
                ("\u{FB01}".into(), Canonical::Str("fi-ligature".into())),
                ("😀".into(), Canonical::Str("emoji".into())),
                ("Z".into(), Canonical::Str("upper".into())),
                ("a".into(), Canonical::Str("lower".into())),
            ]),
        ),
    ]);
    let canonical = to_canonical_json(&value);
    assert_eq!(canonical, s(&v, "canonical"));
    assert_eq!(digest::sha256_hex(&canonical), s(&v, "sha256"));
    let emoji = canonical.find("\"\u{1F600}\":\"emoji\"").unwrap();
    let ligature = canonical.find("\"\u{FB01}\":\"fi-ligature\"").unwrap();
    assert!(emoji < ligature, "UTF-16, not code-point, key order");
}
