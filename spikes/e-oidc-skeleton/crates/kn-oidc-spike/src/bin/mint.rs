//! `mint <jwk_set.json> <issuer> <out.json>`: signs one ID token and one access token with the
//! skeleton's signer and writes them with the public JWK set the provider would serve. The Java
//! harness (`java/VerifyWithNimbus.java`) then verifies them the way today's gateway does.

use kn_oidc_spike::keys::SigningKeys;
use kn_oidc_spike::util::{at_hash, now, random_token};
use serde_json::json;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let [_, jwk_path, issuer, out] = args.as_slice() else {
        return Err("usage: mint <jwk_set.json> <issuer> <out.json>".into());
    };
    let keys = SigningKeys::from_jwk_set(&std::fs::read_to_string(jwk_path)?)?;
    let t = now();
    let access = keys.sign(&json!({
        "iss": issuer, "sub": "user-0001", "aud": "client-a", "nbf": t, "iat": t,
        "exp": t + 3600, "scope": ["openid", "profile", "email"], "jti": random_token(),
        "email": "user@example.com", "preferred_username": "user@example.com",
        "tenant_id": "tenant-0001", "profile_id": "profile-0001", "profile_name": "Standard User", "user_type": "INTERNAL",
        "auth_method": "internal"
    }));
    let id = keys.sign(&json!({
        "iss": issuer, "sub": "user-0001", "aud": ["client-a"], "azp": "client-a",
        "iat": t, "exp": t + 1800, "auth_time": t, "nonce": "n-0S6_WzA2Mj",
        "at_hash": at_hash(&access), "email": "user@example.com"
    }));
    let doc =
        json!({ "issuer": issuer, "jwks": keys.jwks(), "id_token": id, "access_token": access });
    std::fs::write(out, serde_json::to_string_pretty(&doc)?)?;
    println!("wrote {out} (kid {})", keys.kid());
    Ok(())
}
