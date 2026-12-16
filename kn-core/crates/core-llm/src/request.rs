//! The canonical request and its hash (R32): the SHA-256 of the RFC 8785 form of
//! `{protocol, providerModel, messages, parameters, outputSchemaHash}`; nothing of the
//! credential, run, step or tenant.

use kn_service::operation_plan::jcs;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The SHA-256 of the canonical form of `value`, lowercase hex.
#[must_use]
pub fn digest(value: &Value) -> String {
    hex(&Sha256::digest(jcs(value).as_bytes()))
}

/// The request hash of a call.
#[must_use]
pub fn hash(
    protocol: &str,
    provider_model: &str,
    messages: &[(String, String)],
    parameters: &Value,
    output_schema: &Value,
) -> String {
    let messages: Vec<Value> = messages
        .iter()
        .map(|(role, content)| json!({"role": role, "content": content}))
        .collect();
    digest(&json!({
        "protocol": protocol,
        "providerModel": provider_model,
        "messages": messages,
        "parameters": parameters,
        "outputSchemaHash": digest(output_schema),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_hash_vectors() {
        let file: Value = serde_json::from_str(include_str!(
            "../../../../kn-protocol/schemas/llm/request-hash-vectors.json"
        ))
        .unwrap();
        for case in file["cases"].as_array().unwrap() {
            let messages: Vec<(String, String)> = case["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| {
                    (
                        m["role"].as_str().unwrap().into(),
                        m["content"].as_str().unwrap().into(),
                    )
                })
                .collect();
            let got = hash(
                case["protocol"].as_str().unwrap(),
                case["providerModel"].as_str().unwrap(),
                &messages,
                &case["parameters"],
                &case["outputSchema"],
            );
            assert_eq!(got, case["hash"].as_str().unwrap(), "{}", case["name"]);
        }
    }

    #[test]
    fn key_order_does_not_matter() {
        let a = hash("messages", "m", &[], &json!({"a": 1, "b": 2}), &json!({}));
        let b = hash("messages", "m", &[], &json!({"b": 2, "a": 1}), &json!({}));
        assert_eq!(a, b);
    }
}
