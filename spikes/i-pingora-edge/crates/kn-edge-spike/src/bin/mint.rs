//! `mint <HS256|ES256> <kid> <key-file> <claims-json>` — prints a JWT for the load scripts.
//! HS256 key file: raw secret bytes; ES256 key file: PKCS#8 PEM private key.

use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    assert!(a.len() == 5, "usage: mint <HS256|ES256> <kid> <key-file> <claims-json>");
    let key = std::fs::read(&a[3]).expect("key file");
    let claims: serde_json::Value = serde_json::from_str(&a[4]).expect("claims json");
    let (alg, k) = match a[1].as_str() {
        "HS256" => (Algorithm::HS256, EncodingKey::from_secret(&key)),
        "ES256" => (Algorithm::ES256, EncodingKey::from_ec_pem(&key).expect("ec pem")),
        o => panic!("alg {o}"),
    };
    let mut h = Header::new(alg);
    h.kid = Some(a[2].clone());
    println!("{}", encode(&h, &claims, &k).expect("encode"));
}
