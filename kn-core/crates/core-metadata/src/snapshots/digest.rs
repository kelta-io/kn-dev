//! The digest of an item and of a snapshot (kn-dev spec p10/07 R13) and `_verify` (R18).
//!
//! An item's digest is the SHA-256 of the RFC 8785 form of `{kind, <key members>, version, value}`.
//! The snapshot's is the SHA-256 of the form of `{algorithm, spec, items: [{kind, <key>, digest}]}`
//! with the items sorted by kind and then by their key as a string. Neither holds who or when
//! (C4), so two captures of identical inputs share a digest.

use kn_service::operation_plan::jcs;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

/// The algorithm every snapshot written now names. A change is a new value; old snapshots keep
/// verifying under theirs (R13).
pub const ALGORITHM: &str = "sha256-jcs-v1";

/// What an item pins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// A setting's effective value.
    Setting,
    /// A config item.
    Config,
    /// A record.
    Record,
}

impl Kind {
    /// The name stored and served.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Setting => "setting",
            Self::Config => "config",
            Self::Record => "record",
        }
    }

    /// The kind named `name`.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "setting" => Some(Self::Setting),
            "config" => Some(Self::Config),
            "record" => Some(Self::Record),
            _ => None,
        }
    }
}

/// One pinned thing.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// What it is.
    pub kind: Kind,
    /// Its key members: `{key}`, `{type, name}` or `{collection, id}`.
    pub key: Map<String, Value>,
    /// The config history number, or the data version number; `null` where there is none.
    pub version: Option<i64>,
    /// The resolved value, as served.
    pub value: Value,
    /// The names of the fields the capturer could not read (never values).
    pub fields_omitted: Vec<String>,
    /// Erasure took the value out (R27); the key and the digest stay.
    pub redacted: bool,
    /// `sha256:<hex>` over [`Item::content`].
    pub digest: String,
}

impl Item {
    /// An item with its digest computed (R13).
    pub fn new(
        kind: Kind,
        key: Map<String, Value>,
        version: Option<i64>,
        value: Value,
        fields_omitted: Vec<String>,
    ) -> Self {
        let mut item = Self {
            kind,
            key,
            version,
            value,
            fields_omitted,
            redacted: false,
            digest: String::new(),
        };
        item.digest = item.computed();
        item
    }

    /// What the digest covers: `{kind, <key members>, version, value}`.
    pub fn content(&self) -> Value {
        let mut members = self.key.clone();
        members.insert("kind".to_owned(), json!(self.kind.as_str()));
        members.insert("version".to_owned(), json!(self.version));
        members.insert("value".to_owned(), self.value.clone());
        Value::Object(members)
    }

    /// The digest of the content as it is now.
    pub fn computed(&self) -> String {
        sha256(&jcs(&self.content()))
    }

    /// The key as one string, the sort key and the match key of a diff.
    pub fn key_string(&self) -> String {
        jcs(&Value::Object(self.key.clone()))
    }

    /// The item with its value taken out and its digest kept (R27).
    pub fn redact(&mut self) {
        self.value = Value::Null;
        self.fields_omitted.clear();
        self.redacted = true;
    }
}

/// `sha256:` and the lowercase hex of the SHA-256 of `text`.
pub fn sha256(text: &str) -> String {
    let hash = Sha256::digest(text.as_bytes());
    let mut out = String::with_capacity(7 + 64);
    out.push_str("sha256:");
    for byte in hash {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn ordered(items: &[Item]) -> Vec<&Item> {
    let mut sorted: Vec<&Item> = items.iter().collect();
    sorted.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.key_string().cmp(&b.key_string())));
    sorted
}

/// The snapshot's digest over `items` (each item's *stored* digest), for the spec named `spec`
/// (R13).
pub fn snapshot_digest(spec: &str, items: &[Item]) -> String {
    let list: Vec<Value> = ordered(items)
        .into_iter()
        .map(|item| {
            let mut members = item.key.clone();
            members.insert("kind".to_owned(), json!(item.kind.as_str()));
            members.insert("digest".to_owned(), json!(item.digest));
            Value::Object(members)
        })
        .collect();
    sha256(&jcs(&json!({"algorithm": ALGORITHM, "spec": spec, "items": list})))
}

/// `_verify`'s answer (R18).
#[derive(Clone, Debug, PartialEq)]
pub struct Verification {
    /// Every item's digest and the snapshot's agree with the stored content.
    pub matches: bool,
    /// The algorithm the snapshot was made under.
    pub algorithm: String,
    /// The items whose content no longer gives their digest.
    pub failing: Vec<(Kind, Map<String, Value>)>,
    /// How many items were redacted (they verify as `ok`, flagged).
    pub redacted: usize,
}

/// Recomputes every item digest and the snapshot digest from the **stored** content (R18). A
/// redacted item is `ok` (its stored digest stands, R27). An unknown `algorithm` fails.
pub fn verify(spec: &str, algorithm: &str, stored_digest: &str, items: &[Item]) -> Verification {
    let mut failing = Vec::new();
    let mut redacted = 0;
    for item in items {
        if item.redacted {
            redacted += 1;
        } else if item.computed() != item.digest {
            failing.push((item.kind, item.key.clone()));
        }
    }
    let whole = algorithm == ALGORITHM && snapshot_digest(spec, items) == stored_digest;
    Verification {
        matches: failing.is_empty() && whole,
        algorithm: algorithm.to_owned(),
        failing,
        redacted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(pairs: &[(&str, &str)]) -> Map<String, Value> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), json!(v))).collect()
    }

    fn setting(name: &str, value: Value) -> Item {
        Item::new(Kind::Setting, key(&[("key", name)]), None, value, Vec::new())
    }

    #[test]
    fn same_inputs_same_digest() {
        let a = vec![setting("a.b", json!(1)), setting("a.c", json!("x"))];
        let b = vec![setting("a.c", json!("x")), setting("a.b", json!(1))];
        assert_eq!(snapshot_digest("rates", &a), snapshot_digest("rates", &b));
        assert_ne!(snapshot_digest("rates", &a), snapshot_digest("other", &a));
    }

    #[test]
    fn who_and_when_are_excluded() {
        // The item carries neither; `fields_omitted` is not content either (R13).
        let a = Item::new(
            Kind::Record,
            key(&[("collection", "c"), ("id", "1")]),
            Some(3),
            json!({"n": 1}),
            vec![],
        );
        let b = Item::new(
            Kind::Record,
            key(&[("collection", "c"), ("id", "1")]),
            Some(3),
            json!({"n": 1}),
            vec!["secret".to_owned()],
        );
        assert_eq!(a.digest, b.digest);
        assert!(a.digest.starts_with("sha256:") && a.digest.len() == 71);
    }

    #[test]
    fn key_order_is_canonical() {
        let a = Item::new(
            Kind::Config,
            key(&[("type", "flows"), ("name", "x")]),
            Some(2),
            json!({"b": 1, "a": 2}),
            vec![],
        );
        let b = Item::new(
            Kind::Config,
            key(&[("name", "x"), ("type", "flows")]),
            Some(2),
            json!({"a": 2, "b": 1}),
            vec![],
        );
        assert_eq!(a.digest, b.digest);
    }

    #[test]
    fn vectors() {
        // Pinned by hand: the form the digest covers is `{"kind":..,"key":..,"value":..,"version":..}`
        // sorted, so a change of algorithm shows here first.
        let item = setting("k", json!(true));
        assert_eq!(
            jcs(&item.content()),
            r#"{"key":"k","kind":"setting","value":true,"version":null}"#
        );
        assert_eq!(
            item.digest,
            sha256(r#"{"key":"k","kind":"setting","value":true,"version":null}"#)
        );
        let whole = snapshot_digest("s", std::slice::from_ref(&item));
        let form = format!(
            r#"{{"algorithm":"sha256-jcs-v1","items":[{{"digest":"{}","key":"k","kind":"setting"}}],"spec":"s"}}"#,
            item.digest
        );
        assert_eq!(whole, sha256(&form));
    }

    #[test]
    fn verify_recomputes_from_stored_content() {
        let mut items = vec![setting("a", json!(1)), setting("b", json!(2))];
        let stored = snapshot_digest("s", &items);
        assert!(verify("s", ALGORITHM, &stored, &items).matches);
        items[1].value = json!(3);
        let bad = verify("s", ALGORITHM, &stored, &items);
        assert!(!bad.matches);
        assert_eq!(bad.failing.len(), 1);
        assert_eq!(bad.failing[0].1["key"], json!("b"));
        assert!(!verify("s", "sha256-jcs-v9", &stored, &items).matches);
    }

    #[test]
    fn redact_keeps_key_and_digest() {
        let mut items = vec![Item::new(
            Kind::Record,
            key(&[("collection", "people"), ("id", "7")]),
            Some(1),
            json!({"name": "A"}),
            vec![],
        )];
        let stored = snapshot_digest("s", &items);
        let before = items[0].digest.clone();
        items[0].redact();
        assert_eq!(items[0].digest, before);
        assert_eq!(items[0].value, Value::Null);
        assert_eq!(items[0].key["id"], json!("7"));
        let verdict = verify("s", ALGORITHM, &stored, &items);
        assert!(verdict.matches);
        assert_eq!(verdict.redacted, 1);
    }
}
