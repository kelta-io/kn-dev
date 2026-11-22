//! Taking every injected value out of an api tool's result (kn-dev spec p6/10 C12): before the
//! answer becomes the result, each occurrence of the key, the prefixed key, the bearer token, the
//! password or the `Basic` token, in its raw, JSON-escaped, percent-encoded (RFC 3986 and form)
//! and base64 forms, is replaced with [`REDACTED`] in every string member, every object key and
//! each kept header value. The `basic-auth` username alone is kept: a common word would mangle
//! answers, and secrets under 8 bytes are refused on save.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use kn_config::Secret;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Map, Value};

/// What an injected value becomes.
pub const REDACTED: &str = "[REDACTED]";

/// The values a credential added to one request, in every form an answer may echo them. Its
/// `Debug` shows only how many there are.
#[derive(Default)]
pub struct Injected {
    forms: Vec<Secret<String>>,
}

impl fmt::Debug for Injected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Injected").field("forms", &self.forms.len()).finish()
    }
}

impl Injected {
    /// An `api-key` credential's: the key and, with a prefix, the prefixed key.
    pub fn api_key(value: &Secret<String>, prefix: Option<&str>) -> Self {
        let mut injected = Self::default();
        injected.add(value.expose());
        if let Some(prefix) = prefix.filter(|p| !p.is_empty()) {
            injected.add(&format!("{prefix}{}", value.expose()));
        }
        injected
    }

    /// A `bearer-token` credential's: the token and the header value `Bearer <token>`.
    pub fn bearer(token: &Secret<String>) -> Self {
        let mut injected = Self::default();
        injected.add(token.expose());
        injected.add(&format!("Bearer {}", token.expose()));
        injected
    }

    /// A `basic-auth` credential's: the password, the `Basic` token and its header value; not the
    /// username alone.
    pub fn basic(username: &str, password: &Secret<String>) -> Self {
        let mut injected = Self::default();
        injected.add(password.expose());
        let token = STANDARD.encode(format!("{username}:{}", password.expose()));
        injected.add(&format!("Basic {token}"));
        injected.add(&token);
        injected
    }

    /// The `Authorization` value of [`Injected::basic`]'s credential, for the request.
    pub fn basic_header(username: &str, password: &Secret<String>) -> Secret<String> {
        Secret::new(format!(
            "Basic {}",
            STANDARD.encode(format!("{username}:{}", password.expose()))
        ))
    }

    /// Adds `value` in each of its forms.
    fn add(&mut self, value: &str) {
        if value.is_empty() {
            return;
        }
        for form in forms(value) {
            if !self.forms.iter().any(|f| f.expose() == &form) {
                self.forms.push(Secret::new(form));
            }
        }
        self.forms.sort_by(|a, b| {
            b.expose()
                .len()
                .cmp(&a.expose().len())
                .then_with(|| a.expose().cmp(b.expose()))
        });
    }

    /// `text` with every form of every injected value replaced, longest first.
    pub fn redact_str(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for form in &self.forms {
            let form = form.expose().as_str();
            if out.contains(form) {
                out = out.replace(form, REDACTED);
            }
        }
        out
    }

    /// `value` with every string member and every object key redacted.
    pub fn redact_value(&self, value: Value) -> Value {
        match value {
            Value::String(s) => Value::String(self.redact_str(&s)),
            Value::Array(items) => Value::Array(items.into_iter().map(|v| self.redact_value(v)).collect()),
            Value::Object(members) => {
                let mut out = Map::with_capacity(members.len());
                for (key, member) in members {
                    out.insert(self.redact_str(&key), self.redact_value(member));
                }
                Value::Object(out)
            }
            other => other,
        }
    }

    /// The kept headers (C10) with each value redacted.
    pub fn redact_headers(&self, headers: Map<String, Value>) -> Map<String, Value> {
        match self.redact_value(Value::Object(headers)) {
            Value::Object(members) => members,
            _ => Map::new(),
        }
    }
}

/// The forms an answer may echo `value` in (C12): raw, JSON-escaped, RFC 3986 percent-encoded
/// (upper and lower hex), form-encoded, and base64 (standard and URL-safe, padded or not).
fn forms(value: &str) -> Vec<String> {
    let mut out = vec![value.to_owned()];
    if let Ok(quoted) = serde_json::to_string(value) {
        out.push(quoted[1..quoted.len() - 1].to_owned());
    }
    let percent = utf8_percent_encode(value, &RFC3986_RESERVED).to_string();
    out.push(lower_hex(&percent));
    out.push(percent);
    out.push(url::form_urlencoded::byte_serialize(value.as_bytes()).collect());
    for engine in [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD] {
        out.push(engine.encode(value));
    }
    out.retain(|f| !f.is_empty());
    out
}

/// Everything but RFC 3986's unreserved characters (`A-Z a-z 0-9 - . _ ~`).
const RFC3986_RESERVED: percent_encoding::AsciiSet =
    NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

/// `encoded` with each `%XX` escape's hex digits in lower case.
fn lower_hex(encoded: &str) -> String {
    let mut out = String::with_capacity(encoded.len());
    let mut chars = encoded.chars();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == '%' {
            for _ in 0..2 {
                if let Some(h) = chars.next() {
                    out.push(h.to_ascii_lowercase());
                }
            }
        }
    }
    out
}
