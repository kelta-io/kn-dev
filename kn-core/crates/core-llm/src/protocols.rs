//! The two wire shapes core ships (R3): the adapter builds a request body and reads an answer.
//! The choice of provider is data (an `llm-models` item); the byte-level shape is this code.
//! A credential is never here: the vault capability applies it by the credential's type.

use serde_json::{Value, json};

/// The protocol keys core ships.
pub const KEYS: [&str; 2] = ["messages", "chat-completions"];

/// What an adapter needs to build a request.
#[derive(Clone, Debug)]
pub struct Call<'a> {
    /// The provider's model id.
    pub model: &'a str,
    /// The static system text.
    pub system: &'a str,
    /// The conversation: `(role, content)`, `user` and `assistant` only.
    pub messages: &'a [(String, String)],
    /// Sampling temperature, sent only when set: some models refuse the member.
    pub temperature: Option<f64>,
    /// The cap on output tokens.
    pub max_output_tokens: u64,
    /// Nucleus sampling, when set.
    pub top_p: Option<f64>,
    /// The output schema, passed natively where the protocol supports it.
    pub output_schema: &'a Value,
}

/// A request: a path under the model's base URL, extra headers and a JSON body.
#[derive(Clone, Debug, PartialEq)]
pub struct Wire {
    /// The path appended to the base URL.
    pub path: &'static str,
    /// Extra headers (never an Authorization).
    pub headers: Vec<(&'static str, &'static str)>,
    /// The JSON body.
    pub body: Value,
}

/// Why a finished answer ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finish {
    /// The model stopped.
    Stop,
    /// The output cap was reached.
    Length,
    /// The provider's filter withheld it.
    ContentFilter,
    /// Anything else.
    Other,
}

impl Finish {
    /// The normalized name stored on a call row.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Length => "length",
            Self::ContentFilter => "content-filter",
            Self::Other => "other",
        }
    }
}

/// A provider's answer, normalized.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    /// The answer's text.
    pub text: String,
    /// Why it ended.
    pub finish: Finish,
    /// The provider's input token count, when it sent one.
    pub input_tokens: Option<u64>,
    /// The provider's output token count, when it sent one.
    pub output_tokens: Option<u64>,
}

/// The answer is not the protocol's shape (`Llm.InvalidResponse`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the answer is not the protocol's shape")]
pub struct InvalidResponse;

/// Whether the protocol takes the output schema natively.
#[must_use]
pub fn supports_output_schema(protocol: &str) -> bool {
    protocol == "chat-completions"
}

/// Build the request for `protocol`; `None` for a protocol this code has no adapter for.
#[must_use]
pub fn build(protocol: &str, call: &Call<'_>) -> Option<Wire> {
    let messages: Vec<Value> = call
        .messages
        .iter()
        .map(|(role, content)| json!({"role": role, "content": content}))
        .collect();
    match protocol {
        "messages" => {
            let mut body = json!({
                "model": call.model,
                "max_tokens": call.max_output_tokens,
                "system": call.system,
                "messages": messages,
            });
            if let Some(t) = call.temperature {
                body["temperature"] = json!(t);
            }
            if let Some(p) = call.top_p {
                body["top_p"] = json!(p);
            }
            Some(Wire {
                path: "/v1/messages",
                headers: vec![("anthropic-version", "2023-06-01")],
                body,
            })
        }
        "chat-completions" => {
            let mut all = vec![json!({"role": "system", "content": call.system})];
            all.extend(messages);
            let mut body = json!({
                "model": call.model,
                "max_tokens": call.max_output_tokens,
                "messages": all,
                "response_format": {
                    "type": "json_schema",
                    "json_schema": {"name": "answer", "schema": call.output_schema},
                },
            });
            if let Some(t) = call.temperature {
                body["temperature"] = json!(t);
            }
            if let Some(p) = call.top_p {
                body["top_p"] = json!(p);
            }
            Some(Wire {
                path: "/v1/chat/completions",
                headers: vec![],
                body,
            })
        }
        _ => None,
    }
}

fn count(v: &Value) -> Option<u64> {
    v.as_u64()
}

/// Read a provider's answer.
pub fn parse(protocol: &str, body: &Value) -> Result<Answer, InvalidResponse> {
    match protocol {
        "messages" => {
            let blocks = body.get("content").and_then(Value::as_array).ok_or(InvalidResponse)?;
            let text: String = blocks
                .iter()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect();
            let finish = match body.get("stop_reason").and_then(Value::as_str) {
                Some("end_turn" | "stop_sequence") => Finish::Stop,
                Some("max_tokens") => Finish::Length,
                Some("refusal") => Finish::ContentFilter,
                _ => Finish::Other,
            };
            let usage = body.get("usage");
            Ok(Answer {
                text,
                finish,
                input_tokens: usage.and_then(|u| u.get("input_tokens")).and_then(count),
                output_tokens: usage.and_then(|u| u.get("output_tokens")).and_then(count),
            })
        }
        "chat-completions" => {
            let choice = body
                .get("choices")
                .and_then(Value::as_array)
                .and_then(|c| c.first())
                .ok_or(InvalidResponse)?;
            let text = choice
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(Value::as_str)
                .ok_or(InvalidResponse)?
                .to_owned();
            let finish = match choice.get("finish_reason").and_then(Value::as_str) {
                Some("stop") => Finish::Stop,
                Some("length") => Finish::Length,
                Some("content_filter") => Finish::ContentFilter,
                _ => Finish::Other,
            };
            let usage = body.get("usage");
            Ok(Answer {
                text,
                finish,
                input_tokens: usage.and_then(|u| u.get("prompt_tokens")).and_then(count),
                output_tokens: usage.and_then(|u| u.get("completion_tokens")).and_then(count),
            })
        }
        _ => Err(InvalidResponse),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_and_response_shapes() {
        let schema = json!({"type": "object"});
        let messages = vec![("user".to_owned(), "hi".to_owned())];
        let call = Call {
            model: "m",
            system: "sys",
            messages: &messages,
            temperature: None,
            max_output_tokens: 100,
            top_p: None,
            output_schema: &schema,
        };
        let w = build("messages", &call).unwrap();
        assert_eq!(w.body["system"], "sys");
        assert_eq!(w.body["messages"][0]["content"], "hi");
        let w = build("chat-completions", &call).unwrap();
        assert_eq!(w.body["messages"][0]["role"], "system");
        assert_eq!(w.body["response_format"]["json_schema"]["schema"], schema);
        assert!(build("other", &call).is_none());
        assert!(supports_output_schema("chat-completions") && !supports_output_schema("messages"));

        let a = parse(
            "messages",
            &json!({"content": [{"type": "text", "text": "{}"}], "stop_reason": "max_tokens", "usage": {"input_tokens": 3, "output_tokens": 4}}),
        )
        .unwrap();
        assert_eq!(
            (a.text.as_str(), a.finish, a.input_tokens, a.output_tokens),
            ("{}", Finish::Length, Some(3), Some(4))
        );
        let a = parse(
            "chat-completions",
            &json!({"choices": [{"message": {"content": "x"}, "finish_reason": "content_filter"}]}),
        )
        .unwrap();
        assert_eq!((a.finish, a.input_tokens), (Finish::ContentFilter, None));
        assert_eq!(parse("chat-completions", &json!({"choices": []})), Err(InvalidResponse));
        assert_eq!(Finish::ContentFilter.name(), "content-filter");
    }

    #[test]
    fn no_temperature_unless_set() {
        let schema = json!({"type": "object"});
        let mut call = Call {
            model: "m",
            system: "sys",
            messages: &[],
            temperature: None,
            max_output_tokens: 100,
            top_p: None,
            output_schema: &schema,
        };
        for protocol in ["messages", "chat-completions"] {
            call.temperature = None;
            assert!(build(protocol, &call).unwrap().body.get("temperature").is_none());
            call.temperature = Some(0.0);
            assert_eq!(build(protocol, &call).unwrap().body["temperature"], json!(0.0));
        }
    }
}
