//! A tenant's wire id prefixes (kn-dev spec p10/09 R7-R10): every collection's `idPrefix`, in both
//! directions. Built where the registries are built, so it changes only when they do (CLAUDE.md
//! rule 3); a collection carries the table it was resolved with.

use std::collections::BTreeMap;

use kn_wire_id::{Prefix, WireIdError};
use uuid::Uuid;

/// The platform's register of non-collection resources that serve an id (kn-dev spec p10/09 R11;
/// `kn-protocol/ids.yaml` is the source and `register_matches_ids_yaml` keeps this table equal).
/// Every prefix here is reserved platform-wide: no collection may take one (R8).
pub const REGISTER: &[(&str, &str)] = &[
    ("record-versions", "rvn"),
    ("personal-access-tokens", "pat"),
    ("config-plans", "cpl"),
    ("search-indexes", "six"),
    ("search-reindexes", "sri"),
    ("metadata-diffs", "mdf"),
    ("audit-verifications", "avf"),
    ("audit-exports", "aex"),
    ("audit-signing-keys", "ask"),
    ("calendar-evaluations", "cev"),
    ("decision-table-evaluations", "dev"),
    ("flow-script-evaluations", "fse"),
    ("defined-value-revalidations", "dvj"),
    ("operations", "opn"),
    ("launchable-flows", "lfl"),
    ("agent-views", "avw"),
    ("platform-admins", "pad"),
    ("attachments", "att"),
    ("attachment-download-links", "adl"),
    ("claim-links", "cln"),
    ("account-unlocks", "aun"),
    ("device-sessions", "dss"),
    ("user-sign-outs", "uso"),
    ("password-changes", "pwc"),
    ("module-versions", "mvr"),
    ("documents", "gdo"),
    ("document-previews", "dpv"),
    ("form-documents", "fdo"),
    ("form-reviews", "frv"),
    ("form-signatures", "fsg"),
    ("form-template-inspections", "fti"),
    ("form-template-previews", "ftp"),
    ("message-template-previews", "mtp"),
    ("event", "evt"),
    ("audit-entry", "aud"),
];

/// The register as a table: the resources that are no collection.
pub fn register() -> &'static Prefixes {
    static TABLE: std::sync::OnceLock<Prefixes> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| Prefixes::of(REGISTER.iter().copied()))
}

/// A stored id of the register resource `kind` as its wire id (R11, R12); text that is no UUID
/// and a kind the register lacks keep their text.
pub fn register_wire(kind: &str, stored: impl std::fmt::Display) -> String {
    register().wire(kind, &stored.to_string())
}

/// Collection name to prefix and back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prefixes {
    by_name: BTreeMap<String, Prefix>,
    by_prefix: BTreeMap<Prefix, String>,
}

impl Prefixes {
    /// The table of `(collection name, prefix)` pairs; a pair whose prefix is not three lowercase
    /// letters is left out (the collection's own definition check refuses it).
    pub fn of<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut table = Self::default();
        for (name, prefix) in pairs {
            table.insert(name, prefix);
        }
        table
    }

    /// Adds one collection.
    pub fn insert(&mut self, name: &str, prefix: &str) {
        if let Some(prefix) = Prefix::parse(prefix) {
            self.by_name.insert(name.to_owned(), prefix);
            self.by_prefix.insert(prefix, name.to_owned());
        }
    }

    /// The prefix of `collection` (R9, R10).
    pub fn prefix_of(&self, collection: &str) -> Option<Prefix> {
        self.by_name.get(collection).copied()
    }

    /// The collection a prefix names, in O(log n) (R10).
    pub fn collection_of(&self, prefix: Prefix) -> Option<&str> {
        self.by_prefix.get(&prefix).map(String::as_str)
    }

    /// The collection a wire id names by its prefix (R10): `None` for text that is no wire id and
    /// for a prefix the table lacks.
    pub fn collection_of_id(&self, wire: &str) -> Option<&str> {
        let (prefix, _) = kn_wire_id::decode(wire).ok()?;
        self.collection_of(prefix)
    }

    /// Whether the table holds no collection.
    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }

    /// A stored id of `collection` as its wire id (R14, R15). An id that is no UUID (a unit test's
    /// placeholder; a stored id is always a UUID) and a collection with no prefix keep their text.
    pub fn wire(&self, collection: &str, stored: &str) -> String {
        match (self.prefix_of(collection), Uuid::try_parse(stored)) {
            (Some(prefix), Ok(uuid)) => kn_wire_id::encode(prefix, uuid),
            _ => stored.to_owned(),
        }
    }

    /// A hand-built resource object served with wire ids (kn-dev spec p10/09 R14, R33): its `id` by
    /// its `type`, every occurrence of that id in its `links`, and each of `attributes` (an
    /// attribute name and the collection its UUID value names) in `attributes`. An id that is no
    /// UUID, or a type with no prefix, stays.
    pub fn wire_resource(&self, resource: &mut serde_json::Value, attributes: &[(&str, &str)]) {
        let Some(kind) = resource
            .get("type")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
        else {
            return;
        };
        if let Some(stored) = resource
            .get("id")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
        {
            let wire = self.wire(&kind, &stored);
            if wire != stored {
                if let Some(links) = resource.get_mut("links").and_then(serde_json::Value::as_object_mut) {
                    for link in links.values_mut() {
                        if let Some(text) = link.as_str() {
                            *link = serde_json::Value::String(text.replace(&stored, &wire));
                        }
                    }
                }
                resource["id"] = serde_json::Value::String(wire);
            }
        }
        for (name, target) in attributes {
            if let Some(value) = resource.pointer_mut(&format!("/attributes/{name}"))
                && let Some(text) = value.as_str()
            {
                *value = serde_json::Value::String(self.wire(target, text));
            }
        }
    }

    /// A wire id that must name a record of `collection`, as the stored UUID (R21, R22, R23).
    pub fn stored(&self, collection: &str, wire: &str) -> Result<Uuid, IdProblem> {
        let expected = self.prefix_of(collection).ok_or(IdProblem::NoPrefix)?;
        kn_wire_id::decode_as(expected, wire).map_err(|error| IdProblem::Wire { expected, error })
    }

    /// [`Self::stored`] for a collection that may have no prefix in the table (a package fixture
    /// that sets none; every collection a tenant or the platform serves has one, R7, R9): such a
    /// collection reads a bare UUID as before.
    pub fn stored_or_bare(&self, collection: &str, wire: &str) -> Result<Uuid, IdProblem> {
        match self.stored(collection, wire) {
            Err(IdProblem::NoPrefix) => Uuid::try_parse(wire).map_err(|_| IdProblem::NoPrefix),
            other => other,
        }
    }
}

/// Why an id was refused, with the prefix the position expected (R29).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdProblem {
    /// The collection has no prefix in the table (a defect, never a client's).
    NoPrefix,
    /// The id is not the wire id of `expected`.
    Wire {
        /// The prefix the position takes.
        expected: Prefix,
        /// What is wrong.
        error: WireIdError,
    },
}

impl IdProblem {
    /// The `meta.reason`.
    pub fn reason(&self) -> &'static str {
        match self {
            Self::NoPrefix => "malformed",
            Self::Wire { error, .. } => error.reason(),
        }
    }

    /// The `meta.expectedPrefix`, when known.
    pub fn expected(&self) -> Option<Prefix> {
        match self {
            Self::NoPrefix => None,
            Self::Wire { expected, .. } => Some(*expected),
        }
    }
}

#[cfg(test)]
mod tests {
    /// R11: the table above is `kn-protocol/ids.yaml`.
    #[test]
    fn register_matches_ids_yaml() {
        let text =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../kn-protocol/ids.yaml")).unwrap();
        let mut file = std::collections::BTreeMap::new();
        for line in text.lines().filter(|l| l.trim_start().starts_with("- {")) {
            let field = |key: &str| {
                line.split(key).nth(1).map(|r| {
                    r.trim_start_matches(':')
                        .trim()
                        .split([',', '}'])
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .to_owned()
                })
            };
            let name = field("type").or_else(|| field("name")).unwrap();
            file.insert(name, field("prefix").unwrap());
        }
        let table: std::collections::BTreeMap<String, String> = super::REGISTER
            .iter()
            .map(|(k, p)| ((*k).to_owned(), (*p).to_owned()))
            .collect();
        assert_eq!(table, file);
    }

    use super::*;

    #[test]
    fn a_table_goes_both_ways() {
        let table = Prefixes::of([("users", "usr"), ("invoices", "inv")]);
        let id = Uuid::now_v7();
        let wire = table.wire("invoices", &id.to_string());
        assert!(wire.starts_with("inv_"));
        assert_eq!(table.stored("invoices", &wire), Ok(id));
        let wrong = table.stored("users", &wire).unwrap_err();
        assert_eq!(wrong.reason(), "wrongIdPrefix");
        assert_eq!(wrong.expected().map(|p| p.to_string()), Some("usr".into()));
        assert_eq!(table.stored("users", &id.to_string()).unwrap_err().reason(), "bareUuid");
        assert_eq!(table.collection_of(Prefix::parse("inv").unwrap()), Some("invoices"));
        assert_eq!(table.collection_of_id(&wire), Some("invoices"));
        assert_eq!(table.collection_of_id(&id.to_string()), None);
    }
}
