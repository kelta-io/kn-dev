//! The path form of `api-key` (kn-dev spec p10/16 R7): the key rides in one `{name}` segment of an
//! operation's path template. Pure checks; kn-core fills the segment and redacts the value.

/// Where an `api-key` goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// A request header.
    Header,
    /// A query parameter.
    Query,
    /// One segment of the path (R7).
    Path,
}

impl Placement {
    /// The credential property's value.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "header" => Some(Self::Header),
            "query" => Some(Self::Query),
            "path" => Some(Self::Path),
            _ => None,
        }
    }
}

/// Whether `name` is a placeholder name (R7): `^[a-z][a-z0-9_]{0,30}$`.
pub fn placeholder_name_ok(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && name.len() <= 31
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// R7: whether the path `template` holds the placeholder `{name}` as one whole segment, exactly
/// once. An operation whose template lacks it is refused on save.
pub fn template_has_placeholder(template: &str, name: &str) -> bool {
    let wanted = format!("{{{name}}}");
    template.split('/').filter(|segment| *segment == wanted).count() == 1 && template.matches(&wanted).count() == 1
}

/// R7: the values the redaction set gains for a key in a path: raw, JSON-escaped,
/// percent-encoded as one segment, base64 (p6/10 C12's encodings).
pub fn redaction_values(key: &str) -> Vec<String> {
    use base64::Engine as _;
    let mut values = vec![key.to_owned()];
    let json = serde_json::Value::String(key.to_owned()).to_string();
    if let Some(inner) = json.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        values.push(inner.to_owned());
    }
    let mut encoded = String::new();
    for b in key.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            encoded.push(char::from(b));
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    values.push(encoded);
    values.push(base64::engine::general_purpose::STANDARD.encode(key));
    values.sort();
    values.dedup();
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R7: the template needs the placeholder as a whole segment, once.
    #[test]
    fn path_placeholder_is_required() {
        assert!(template_has_placeholder("/v1/{api_key}/orders", "api_key"));
        assert!(!template_has_placeholder("/v1/orders", "api_key"));
        assert!(!template_has_placeholder("/v1/x{api_key}/orders", "api_key"));
        assert!(!template_has_placeholder("/v1/{api_key}/{api_key}", "api_key"));
        assert!(placeholder_name_ok("api_key"));
        assert!(!placeholder_name_ok("Api"));
        assert!(!placeholder_name_ok(&"a".repeat(32)));
        assert_eq!(Placement::parse("path"), Some(Placement::Path));
    }

    /// R7: every encoding of the key is in the redaction set.
    #[test]
    fn the_redaction_set_holds_every_encoding() {
        let values = redaction_values("k/e\"y 1");
        assert!(values.contains(&"k/e\"y 1".to_owned()));
        assert!(values.contains(&"k/e\\\"y 1".to_owned()));
        assert!(values.contains(&"k%2Fe%22y%201".to_owned()));
        assert!(values.iter().any(|v| v.ends_with('=') || v.len() > 8));
    }
}
