//! The data mapping of a configured target (kn-dev spec p7/03 → The mapping file): data only,
//! checked against `contracts/data-mapping.schema.json`, then against the rules a schema cannot
//! hold: the protected columns (R17), the system collections a mapping may name, and one step of
//! `parent`.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Deserializer};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::connection::protected_file_within;
use crate::report::Blocker;

const SCHEMA: &str = include_str!("../contracts/data-mapping.schema.json");
const SCHEMA_ID: &str = "https://kelta.io/schemas/migration/data-mapping.v1.schema.json";
const INVALID: &str = "MAPPING_INVALID";
/// A mapping of every table of a large tenant fits with room to spare.
const MAX_FILE: u64 = 4 * 1024 * 1024;

/// The only system collections a mapping may target.
const SYSTEM_TARGETS: &[&str] = &["email-suppressions"];

/// The tables the identity mapper owns (R15): a mapping gives them no disposition.
pub(crate) const IDENTITY_TABLES: &[&str] = &[
    "tenant",
    "platform_user",
    "user_credential",
    "password_history",
    "user_api_token",
];

/// Source tables whose rows are files: their bytes are not imported (spec §4).
const FILE_TABLES: &[&str] = &["public.file_attachment", "public.mailbox_attachment"];

/// Every credential, token, session, one-time code and push subscription of the V227 schema
/// (R17). `*` is the whole table. None is exported or may be named.
pub(crate) const PROTECTED: &[(&str, &[&str])] = &[
    ("connected_app", &["client_secret_enc", "client_secret_hash"]),
    ("connected_app_token", &["*"]),
    ("credential", &["data_enc"]),
    ("credential_oauth_token", &["*"]),
    ("mailbox", &["webhook_key", "inbound_secret_hint"]),
    ("module_async_task", &["token_hash"]),
    ("oauth2_authorization", &["*"]),
    ("oauth2_authorization_consent", &["*"]),
    ("oauth2_registered_client", &["client_secret"]),
    ("oidc_provider", &["client_secret_enc"]),
    ("password_history", &["*"]),
    (
        "platform_user",
        &["email_verification_token", "email_verification_expires_at"],
    ),
    ("portal_login_token", &["*"]),
    ("push_device", &["device_token", "web_push_subscription"]),
    ("scim_client", &["token_hash"]),
    ("sms_verification", &["*"]),
    ("tenant_custom_domain", &["verification_token"]),
    ("user_api_token", &["*"]),
    ("user_credential", &["*"]),
    ("user_recovery_code", &["*"]),
    ("user_totp_secret", &["*"]),
];

/// Whether `column` of `table` (a mapping key) is protected by the closed list. A user
/// collection's encrypted column is found by its storage type instead ([`encrypted`]).
pub(crate) fn protected(table: &str, column: &str) -> bool {
    table
        .strip_prefix("public.")
        .and_then(|name| PROTECTED.iter().find(|(table, _)| *table == name))
        .is_some_and(|(_, columns)| columns.contains(&"*") || columns.contains(&column))
}

/// A user collection's `ENCRYPTED` field is its only `bytea` column.
pub(crate) fn encrypted(sql_type: &str) -> bool {
    sql_type == "bytea"
}

/// A whole mapping, with the digest of its exact bytes.
#[derive(Debug)]
pub(crate) struct Mapping {
    pub(crate) digest: [u8; 32],
    pub(crate) profiles: BTreeMap<String, String>,
    pub(crate) tables: BTreeMap<String, Table>,
}

#[derive(Debug)]
pub(crate) enum Table {
    Import(Import),
    /// `reconfigured`, `reloaded` or `retired`: the disposition's name.
    Left(&'static str),
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Import {
    #[allow(dead_code)]
    disposition: String,
    pub(crate) target: String,
    #[serde(deserialize_with = "unique")]
    pub(crate) fields: BTreeMap<String, Source>,
    #[serde(default)]
    pub(crate) bind: Vec<String>,
    #[serde(default)]
    pub(crate) skip: Vec<Skip>,
    #[serde(default, deserialize_with = "present")]
    pub(crate) on_skipped: bool,
    #[serde(default, deserialize_with = "unique")]
    pub(crate) dropped: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Skip {
    pub(crate) column: String,
    pub(crate) equals: Value,
    #[allow(dead_code)]
    reason: String,
}

/// Where a field takes its value from.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum Source {
    #[serde(rename_all = "camelCase")]
    Column {
        column: String,
        zone: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Json {
        json: String,
        #[serde(default)]
        path: Vec<String>,
        #[serde(default)]
        encoded: bool,
        zone: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Ref {
        #[serde(rename = "ref")]
        column: String,
        table: String,
        #[serde(default, rename = "onMissing", deserialize_with = "present")]
        null_if_missing: bool,
    },
    #[serde(rename_all = "camelCase")]
    Parent {
        parent: String,
        table: String,
        value: Box<Source>,
        #[serde(default, rename = "onMissing", deserialize_with = "present")]
        null_if_missing: bool,
    },
    #[serde(rename_all = "camelCase")]
    Bind {
        bind: String,
        on: BTreeMap<String, Source>,
    },
    #[serde(rename_all = "camelCase")]
    Enum {
        #[serde(rename = "enum")]
        column: String,
        #[serde(default)]
        path: Vec<String>,
        #[serde(default)]
        encoded: bool,
        values: BTreeMap<String, Value>,
        #[serde(default)]
        omit: Vec<String>,
    },
    Constant {
        constant: Value,
    },
}

/// A member whose one legal value the schema already checked: it is there or it is not.
fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    Value::deserialize(deserializer).map(|_| true)
}

/// A JSON object whose repeated key is an error, not a silent last one wins: a table has exactly
/// one disposition (R6).
fn unique<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<BTreeMap<String, T>, D::Error> {
    struct Unique<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Unique<T> {
        type Value = BTreeMap<String, T>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object with distinct keys")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((key, value)) = map.next_entry()? {
                if out.insert(key, value).is_some() {
                    return Err(serde::de::Error::custom("repeated key"));
                }
            }
            Ok(out)
        }
    }
    deserializer.deserialize_map(Unique(std::marker::PhantomData))
}

#[derive(Deserialize)]
struct Raw<'a> {
    #[serde(default, deserialize_with = "unique")]
    profiles: BTreeMap<String, String>,
    #[serde(borrow, deserialize_with = "unique")]
    tables: BTreeMap<String, &'a serde_json::value::RawValue>,
}

fn invalid() -> Blocker {
    Blocker::new(INVALID)
}

impl Mapping {
    /// Reads the operator's private file. The tenant's collection names never leave it.
    pub(crate) fn load(path: &Path) -> Result<Self, Blocker> {
        Self::parse(protected_file_within(path, MAX_FILE, INVALID)?.expose())
    }

    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, Blocker> {
        let document: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        let schema: Value = serde_json::from_str(SCHEMA).map_err(|_| invalid())?;
        let resources = core_catalogs::document_schema::Resources::new([&schema]);
        if !core_catalogs::document_schema::is_valid(&resources, SCHEMA_ID, &schema, &document) {
            return Err(invalid());
        }
        let raw: Raw<'_> = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        let mut tables = BTreeMap::new();
        for (key, text) in raw.tables {
            let table = match document["tables"][&key]["disposition"].as_str() {
                Some("import") => {
                    let import: Import = serde_json::from_str(text.get()).map_err(|_| invalid())?;
                    import.check(&key)?;
                    Table::Import(import)
                }
                Some("reconfigured") => Table::Left("reconfigured"),
                Some("reloaded") => Table::Left("reloaded"),
                Some("retired") => Table::Left("retired"),
                _ => return Err(invalid()),
            };
            if key
                .strip_prefix("public.")
                .is_some_and(|name| IDENTITY_TABLES.contains(&name))
            {
                return Err(Blocker::table("IDENTITY_TABLE_MAPPED", key));
            }
            tables.insert(key, table);
        }
        Ok(Self {
            digest: Sha256::digest(bytes).into(),
            profiles: raw.profiles,
            tables,
        })
    }

    /// The tables to import, in key order.
    pub(crate) fn imports(&self) -> impl Iterator<Item = (&str, &Import)> {
        self.tables.iter().filter_map(|(key, table)| match table {
            Table::Import(import) => Some((key.as_str(), import)),
            Table::Left(_) => None,
        })
    }
}

impl Import {
    fn check(&self, table: &str) -> Result<(), Blocker> {
        // A name with a dash is never a user collection's, so a system collection is refused by
        // the closed list before any target is read; the plan refuses the undashed ones.
        if self.target.contains('-') && !system_target(&self.target) {
            return Err(Blocker::new("TARGET_NOT_ALLOWED"));
        }
        if protected(table, "*") {
            return Err(Blocker::new("PROTECTED_COLUMN"));
        }
        let refuse = |table: &str, column: &str| {
            if protected(table, column) {
                Err(Blocker::new("PROTECTED_COLUMN"))
            } else {
                Ok(())
            }
        };
        for column in self.skip.iter().map(|s| &s.column).chain(self.dropped.keys()) {
            refuse(table, column)?;
        }
        for source in self.fields.values() {
            source.walk(table, false, &mut |table, column| refuse(table, column))?;
        }
        if self.bind.iter().any(|field| !self.fields.contains_key(field))
            || (!self.bind.is_empty() && self.fields.len() != self.bind.len())
        {
            return Err(invalid());
        }
        Ok(())
    }
}

/// Whether a mapping may target the system collection `name`.
pub(crate) fn system_target(name: &str) -> bool {
    SYSTEM_TARGETS.contains(&name)
}

/// Whether `table` holds files (their bytes stay behind).
pub(crate) fn file_table(table: &str) -> bool {
    FILE_TABLES.contains(&table)
}

impl Source {
    /// Calls `see` for every column the source reads, with the table it belongs to.
    pub(crate) fn walk(
        &self,
        table: &str,
        inside_parent: bool,
        see: &mut dyn FnMut(&str, &str) -> Result<(), Blocker>,
    ) -> Result<(), Blocker> {
        match self {
            Self::Column { column, .. }
            | Self::Json { json: column, .. }
            | Self::Ref { column, .. }
            | Self::Enum { column, .. } => see(table, column),
            Self::Constant { .. } => Ok(()),
            Self::Bind { on, .. } => on
                .values()
                .try_for_each(|source| source.walk(table, inside_parent, &mut *see)),
            Self::Parent {
                parent,
                table: of,
                value,
                ..
            } => {
                if inside_parent {
                    return Err(invalid());
                }
                see(table, parent)?;
                value.walk(of, true, see)
            }
        }
    }

    /// The table this source's own reference names, if it writes a mapped id.
    pub(crate) fn reference(&self) -> Option<&str> {
        match self {
            Self::Ref { table, .. } => Some(table),
            Self::Parent { value, .. } => value.reference(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use serde_json::json;

    fn parse(tables: Value) -> Result<Mapping, String> {
        Mapping::parse(
            serde_json::to_vec(&json!({"version": 1, "tables": tables}))
                .unwrap()
                .as_slice(),
        )
        .map_err(|blocker| blocker.code().to_owned())
    }

    fn import(target: &str, fields: Value) -> Value {
        json!({"disposition": "import", "target": target, "fields": fields})
    }

    #[test]
    fn the_spec_example_parses() {
        let mapping = parse(json!({
            "collection:orders": {
                "disposition": "import", "target": "orders",
                "fields": {
                    "number": {"column": "order_number"},
                    "customer": {"ref": "customer_id", "table": "public.platform_user", "onMissing": null},
                    "priority": {"json": "settings", "path": ["options", "priority"]},
                    "state": {"enum": "status", "values": {"OPEN": "open", "DONE": "closed"}}
                },
                "skip": [{"column": "status", "equals": "DRAFT", "reason": "never submitted"}],
                "dropped": {"legacy_code": "not used"}
            },
            "public.page_layout": {"disposition": "reconfigured", "reason": "in the configuration tree"}
        }))
        .unwrap();
        let (_, orders) = mapping.imports().next().unwrap();
        assert!(!orders.on_skipped);
        assert!(matches!(
            orders.fields["customer"],
            Source::Ref {
                null_if_missing: true,
                ..
            }
        ));
        assert!(matches!(
            mapping.tables["public.page_layout"],
            Table::Left("reconfigured")
        ));
    }

    #[test]
    fn the_schema_refuses_what_it_does_not_name() {
        for tables in [
            json!({"public.flow": {"disposition": "retired", "reason": "old"}}),
            json!({"public.flow": {"disposition": "reconfigured"}}),
            json!({"public.flow": {"disposition": "translated", "reason": "x"}}),
            json!({"flow": {"disposition": "reconfigured", "reason": "x"}}),
            json!({"collection:orders": import("orders", json!({}))}),
            json!({"collection:orders": import("orders", json!({"a": {"column": "a", "script": "1"}}))}),
            json!({"collection:orders": import("orders", json!({"a": {"ref": "a", "table": "public.note", "onMissing": "skip"}}))}),
            json!({"collection:orders": import("orders", json!({"a": {"parent": "p", "table": "collection:p",
                "value": {"parent": "q", "table": "collection:q", "value": {"column": "x"}}}}))}),
        ] {
            assert_eq!(parse(tables.clone()).unwrap_err(), INVALID, "{tables}");
        }
        let twice = br#"{"version":1,"tables":{"public.flow":{"disposition":"reloaded","reason":"a"},"public.flow":{"disposition":"reconfigured","reason":"b"}}}"#;
        assert!(Mapping::parse(twice).is_err(), "one table has one disposition");
    }

    #[test]
    fn protected_columns_cannot_be_mapped() {
        let refused = |tables: Value| assert_eq!(parse(tables).unwrap_err(), "PROTECTED_COLUMN");
        refused(json!({"public.push_device": import("devices", json!({"a": {"column": "device_token"}}))}));
        refused(json!({"public.push_device": import("devices", json!({"a": {"json": "web_push_subscription"}}))}));
        refused(
            json!({"public.credential": import("things", json!({"a": {"enum": "data_enc", "values": {"a": "b"}}}))}),
        );
        refused(
            json!({"collection:orders": import("orders", json!({"a": {"parent": "user_id",
            "table": "public.platform_user", "value": {"column": "email_verification_token"}}}))}),
        );
        refused(
            json!({"collection:orders": import("orders", json!({"a": {"bind": "devices", "on":
            {"token": {"parent": "device", "table": "public.push_device", "value": {"column": "device_token"}}}}}))}),
        );
        let mut dropped = import("devices", json!({"a": {"column": "platform"}}));
        dropped["dropped"] = json!({"device_token": "no"});
        refused(json!({"public.push_device": dropped}));
        let mut skip = import("devices", json!({"a": {"column": "platform"}}));
        skip["skip"] = json!([{"column": "device_token", "equals": "x", "reason": "no"}]);
        refused(json!({"public.push_device": skip}));
        for (table, _) in PROTECTED.iter().filter(|(_, columns)| *columns == ["*"]) {
            assert!(protected(&format!("public.{table}"), "any"));
        }
    }

    /// Reviewed names that look like a secret and are not one: identifiers, statuses, codes a
    /// person reads, references to a credential row, digests of content.
    const INNOCUOUS: &[&str] = include!("mapping/innocuous.in");

    #[test]
    fn the_protected_list_covers_the_v227_manifest() {
        let manifest: BTreeMap<String, Value> =
            serde_json::from_str(include_str!("../contracts/source-schema-v227.json")).unwrap();
        let suspicious = [
            "token",
            "secret",
            "passw",
            "cred",
            "hash",
            "key",
            "code",
            "session",
            "otp",
            "challenge",
            "verifier",
            "nonce",
            "subscri",
            "cert",
            "private",
            "cipher",
            "encrypt",
            "auth",
            "cookie",
            "signature",
            "pin",
        ];
        let mut unreviewed = Vec::new();
        let mut names = std::collections::BTreeSet::new();
        for (table, definition) in &manifest {
            for column in definition["columns"].as_array().unwrap() {
                let column = column[0].as_str().unwrap();
                names.insert(format!("{table}.{column}"));
                if (suspicious.iter().any(|word| column.contains(word)) || column.ends_with("_enc"))
                    && !protected(&format!("public.{table}"), column)
                    && !INNOCUOUS.contains(&format!("{table}.{column}").as_str())
                {
                    unreviewed.push(format!("{table}.{column}"));
                }
            }
        }
        assert_eq!(unreviewed, Vec::<String>::new(), "protect or review each column");
        for (table, columns) in PROTECTED {
            assert!(manifest.contains_key(*table), "{table}");
            for column in columns.iter().filter(|column| **column != "*") {
                assert!(names.contains(&format!("{table}.{column}")), "{table}.{column}");
            }
        }
        for name in INNOCUOUS {
            assert!(names.contains(*name), "{name}");
        }
    }

    #[test]
    fn only_listed_system_collections_are_targets() {
        assert!(
            parse(json!({"public.email_suppression":
            import("email-suppressions", json!({"address": {"column": "email"}}))}))
            .is_ok()
        );
        for target in ["global-picklists", "flow-runs", "setting-values"] {
            assert_eq!(
                parse(json!({"public.note": import(target, json!({"a": {"column": "content"}}))})).unwrap_err(),
                "TARGET_NOT_ALLOWED"
            );
        }
        assert!(!system_target("users") && !system_target("profiles") && !system_target("fields"));
        assert_eq!(
            parse(json!({"public.platform_user": import("people", json!({"a": {"column": "email"}}))})).unwrap_err(),
            "IDENTITY_TABLE_MAPPED"
        );
    }
}
