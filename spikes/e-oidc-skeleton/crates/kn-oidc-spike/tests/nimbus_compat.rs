//! Compatibility with today's signer: the skeleton loads today's `JWK_SET` shape and produces
//! the same RS256 signature as Nimbus `RSASSASigner` (the signer behind `NimbusJwtEncoder`).

use std::path::PathBuf;

use kn_oidc_spike::keys::SigningKeys;
use kn_oidc_spike::util::b64url;
use serde_json::Value;

fn fixture(name: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name);
    std::fs::read_to_string(p).unwrap()
}

#[test]
fn signature_is_byte_identical_to_nimbus() {
    let keys = SigningKeys::from_jwk_set(&fixture("jwk_set.json")).unwrap();
    let v: Value = serde_json::from_str(&fixture("nimbus_token.json")).unwrap();
    let token = v["token"].as_str().unwrap();
    let (input, sig) = token.rsplit_once('.').unwrap();
    assert_eq!(b64url(&keys.sign_raw(input.as_bytes())), sig);
    // And our verifier accepts Nimbus's token.
    let claims = keys.verify(token).unwrap();
    assert_eq!(claims["iss"], v["issuer"]);
}

#[test]
fn jwks_keeps_kid_and_metadata_and_drops_private_members() {
    let keys = SigningKeys::from_jwk_set(&fixture("jwk_set.json")).unwrap();
    let jwk = &keys.jwks()["keys"][0];
    assert_eq!(jwk["kid"], "spike-rs256");
    assert_eq!(jwk["use"], "sig");
    assert_eq!(jwk["alg"], "RS256");
    for private in ["d", "p", "q", "dp", "dq", "qi"] {
        assert!(jwk.get(private).is_none(), "{private} leaked into the JWKS");
    }
}

#[test]
fn tampered_tokens_are_refused() {
    let keys = SigningKeys::from_jwk_set(&fixture("jwk_set.json")).unwrap();
    let token = keys.sign(&serde_json::json!({"sub": "x"}));
    let (input, sig) = token.rsplit_once('.').unwrap();
    let mut bytes = kn_oidc_spike::util::b64url_decode(sig).unwrap();
    bytes[0] ^= 1;
    assert!(keys.verify(&format!("{input}.{}", b64url(&bytes))).is_err());
    // alg confusion: an HS256 or none header is refused before any key is used.
    let none = format!(
        "{}.{}.",
        b64url(br#"{"alg":"none","kid":"spike-rs256"}"#),
        input.split('.').nth(1).unwrap()
    );
    assert!(keys.verify(&none).is_err());
}
