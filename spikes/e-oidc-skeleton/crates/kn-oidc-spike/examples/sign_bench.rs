//! Signing and verification cost per operation, release build, one thread.
//! `cargo run --release --example sign_bench -- [out.json]`

use std::time::Instant;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{self, EcdsaKeyPair, KeyPair, UnparsedPublicKey};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation};
use kn_oidc_spike::keys::SigningKeys;
use serde_json::{Value, json};

fn per_op_us(n: u32, mut f: impl FnMut()) -> f64 {
    for _ in 0..(n / 10).max(1) {
        f(); // warm-up
    }
    let t = Instant::now();
    for _ in 0..n {
        f();
    }
    t.elapsed().as_secs_f64() * 1e6 / f64::from(n)
}

fn main() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/jwk_set.json");
    let keys = SigningKeys::from_jwk_set(&std::fs::read_to_string(path).unwrap()).unwrap();
    let claims = json!({
        "iss": "https://op.example.test", "sub": "00000000-0000-7000-8000-000000000001",
        "aud": ["client-a"], "azp": "client-a", "iat": 1_793_440_000, "exp": 1_793_441_800,
        "auth_time": 1_793_440_000, "nonce": "n-0S6_WzA2Mj", "email": "user@example.com",
        "tenant_id": "00000000-0000-7000-8000-0000000000aa"
    });
    let token = keys.sign(&claims);
    let input = token.rsplit_once('.').unwrap().0.to_owned();

    let mut results = Vec::new();
    let mut record = |name: &str, us: f64| {
        println!("{name:<58} {us:>9.1} µs/op");
        results.push(json!({ "case": name, "us_per_op": (us * 10.0).round() / 10.0 }));
    };

    record(
        "RS256 sign, aws-lc, key parsed once (skeleton)",
        per_op_us(2000, || {
            std::hint::black_box(keys.sign_raw(input.as_bytes()));
        }),
    );
    record(
        "RS256 sign + JWT build, aws-lc (skeleton keys.sign)",
        per_op_us(2000, || {
            std::hint::black_box(keys.sign(&claims));
        }),
    );
    let enc = EncodingKey::from_rsa_der(keys.pkcs1_der().expose());
    let header = {
        let mut h = Header::new(Algorithm::RS256);
        h.kid = Some(keys.kid().to_owned());
        h
    };
    record(
        "RS256 encode, jsonwebtoken 11 aws_lc_rs (re-parses DER)",
        per_op_us(500, || {
            std::hint::black_box(jsonwebtoken::encode(&header, &claims, &enc).unwrap());
        }),
    );
    record(
        "RS256 verify, aws-lc (skeleton keys.verify)",
        per_op_us(20000, || {
            std::hint::black_box(keys.verify(&token).unwrap());
        }),
    );
    let jwk = &keys.jwks()["keys"][0];
    let dec =
        DecodingKey::from_rsa_components(jwk["n"].as_str().unwrap(), jwk["e"].as_str().unwrap())
            .unwrap();
    let mut v = Validation::new(Algorithm::RS256);
    v.validate_exp = false;
    v.validate_aud = false;
    v.required_spec_claims.clear();
    record(
        "RS256 decode, jsonwebtoken 11 aws_lc_rs",
        per_op_us(20000, || {
            std::hint::black_box(jsonwebtoken::decode::<Value>(&token, &dec, &v).unwrap());
        }),
    );

    let rng = SystemRandom::new();
    let pkcs8 =
        EcdsaKeyPair::generate_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let ec = EcdsaKeyPair::from_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref())
        .unwrap();
    let ec_sig = ec.sign(&rng, input.as_bytes()).unwrap();
    let ec_pub = UnparsedPublicKey::new(
        &signature::ECDSA_P256_SHA256_FIXED,
        ec.public_key().as_ref().to_vec(),
    );
    record(
        "ES256 sign, aws-lc",
        per_op_us(20000, || {
            std::hint::black_box(ec.sign(&rng, input.as_bytes()).unwrap());
        }),
    );
    record(
        "ES256 verify, aws-lc",
        per_op_us(20000, || {
            ec_pub.verify(input.as_bytes(), ec_sig.as_ref()).unwrap();
        }),
    );
    println!(
        "RS256 token {} bytes; ES256 signature 64 bytes vs RS256 256 bytes",
        token.len()
    );

    if let Some(out) = std::env::args().nth(1) {
        let doc = json!({ "host_note": "shared host, one thread, release build", "rs256_token_bytes": token.len(), "results": results });
        std::fs::write(out, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    }
}
