//! A system field's display name in words (kn-dev spec p8/43 R9, R10): the definition's own, else
//! one made from its API name by one rule, applied once when the collection is registered. A
//! tenant's own field keeps what its author gave it (R13).

use crate::spec::FieldSpec;

/// The words written in capitals, by their lower-case form.
const INITIALISMS: [(&str, &str); 25] = [
    ("acr", "ACR"),
    ("amr", "AMR"),
    ("api", "API"),
    ("apis", "APIs"),
    ("csv", "CSV"),
    ("dpop", "DPoP"),
    ("html", "HTML"),
    ("http", "HTTP"),
    ("id", "ID"),
    ("ids", "IDs"),
    ("ip", "IP"),
    ("json", "JSON"),
    ("jwks", "JWKS"),
    ("llm", "LLM"),
    ("mfa", "MFA"),
    ("oidc", "OIDC"),
    ("pdf", "PDF"),
    ("sms", "SMS"),
    ("sql", "SQL"),
    ("ttl", "TTL"),
    ("ui", "UI"),
    ("uri", "URI"),
    ("uris", "URIs"),
    ("url", "URL"),
    ("urls", "URLs"),
];

/// The words of an API name: split at capitals, a run of capitals kept together (`userIP`).
fn split(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    for (i, &c) in chars.iter().enumerate() {
        let starts = c == '_'
            || (c.is_ascii_uppercase()
                && i > 0
                && (!chars[i - 1].is_ascii_uppercase() || chars.get(i + 1).is_some_and(char::is_ascii_lowercase)));
        if starts && !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        if c != '_' {
            word.push(c.to_ascii_lowercase());
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// An API name in words: `recordEditability` is "Record editability", and a reference loses its
/// last `Id` (`collectionId` is "Collection").
pub fn words(name: &str, reference: bool) -> String {
    let mut words = split(name);
    if reference && words.len() > 1 && words.last().is_some_and(|last| last == "id") {
        words.pop();
    }
    let mut out = String::with_capacity(name.len() + 4);
    for (i, word) in words.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        if let Some((_, capital)) = INITIALISMS.iter().find(|(lower, _)| lower == word) {
            out.push_str(capital);
        } else if i == 0 {
            let mut chars = word.chars();
            out.extend(chars.next().map(|c| c.to_ascii_uppercase()));
            out.push_str(chars.as_str());
        } else {
            out.push_str(word);
        }
    }
    out
}

/// The display name `field` is served with: its definition's, else its name in words.
pub fn label_of(field: &FieldSpec) -> String {
    field
        .display_name
        .clone()
        .unwrap_or_else(|| words(&field.name, field.reference.is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::ReferenceSpec;

    #[test]
    fn words_from_an_api_name() {
        for (name, label) in [
            ("recordEditability", "Record editability"),
            ("createdAt", "Created at"),
            ("name", "Name"),
            ("maxItems2", "Max items2"),
            ("stage_name", "Stage name"),
        ] {
            assert_eq!(words(name, false), label);
        }
    }

    #[test]
    fn initialisms_stay_capital() {
        for (name, label) in [
            ("redirectUris", "Redirect URIs"),
            ("apiBaseUrl", "API base URL"),
            ("accessTokenTtlSeconds", "Access token TTL seconds"),
            ("ipAddress", "IP address"),
            ("userIP", "User IP"),
            ("IPAddress", "IP address"),
            ("mfa", "MFA"),
            ("recordIds", "Record IDs"),
            // Only whole words: these only start like one.
            ("idea", "Idea"),
            ("apiary", "Apiary"),
        ] {
            assert_eq!(words(name, false), label);
        }
    }

    #[test]
    fn a_reference_loses_its_id() {
        assert_eq!(words("collectionId", true), "Collection");
        assert_eq!(words("parentTenantId", true), "Parent tenant");
        assert_eq!(words("collectionId", false), "Collection ID");
        assert_eq!(words("createdBy", true), "Created by");
        assert_eq!(words("id", true), "ID");
    }

    #[test]
    fn a_display_name_wins() {
        let mut field = FieldSpec {
            reference: Some(ReferenceSpec::to_collection("users")),
            ..FieldSpec::new("managerId", "LOOKUP")
        };
        assert_eq!(label_of(&field), "Manager");
        field.display_name = Some("Reports to".to_owned());
        assert_eq!(label_of(&field), "Reports to");
    }
}
