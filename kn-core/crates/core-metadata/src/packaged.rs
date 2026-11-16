//! A row's packaged content (spec p2/41 → Package upgrades, Recovery; spec p2/31 R23): what the
//! embedded package of this binary holds for one config item, read by natural key. The
//! `packaged-config-items` read, `packageUpdate`, the reset engine and safe mode all read it here.

use core_model::{Collection, Package, SystemCollectionRegistry};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::graph::NodeId;
use crate::loader;
use crate::natural_key::natural_key;
use crate::provenance::{content_hash, package_provenance};
use crate::store::Record;

/// One item's packaged content.
#[derive(Clone, Debug, PartialEq)]
pub struct Packaged {
    /// The package record as the package file holds it: references by natural key.
    pub record: Map<String, Value>,
    /// The item form ([`loader::packaged_form`]).
    pub form: Map<String, Value>,
    /// The package's key (`core`, a module id).
    pub package: String,
    /// The package's version.
    pub version: String,
}

/// The packages of `registry` whose records a tenant holds: the originals, then the merged one.
fn packages(registry: &SystemCollectionRegistry) -> impl Iterator<Item = &Package> {
    registry
        .content_packages()
        .iter()
        .chain(std::iter::once(registry.package()))
}

/// The package record of `collection` keyed `key` in `package`.
fn record_in<'p>(package: &'p Package, collection: &Collection, key: &str) -> Option<&'p Map<String, Value>> {
    package.records_of(collection.name())?.records.iter().find(|record| {
        natural_key(collection, record, &mut |_, value| value.as_str().map(str::to_owned)).as_deref() == Some(key)
    })
}

/// The packaged content of `node` in the package `provenance` names (`core`, `module:<id>`);
/// `None` when this binary holds none: an `ADOPTED` row's package never wrote it, a
/// `bundle:<name>` row came from a bundle, and a `tenant` row has no package.
pub fn embedded(registry: &SystemCollectionRegistry, provenance: &str, node: &NodeId) -> Option<Packaged> {
    let collection = registry.get(&node.kind)?;
    let package = packages(registry).find(|p| package_provenance(p.key()) == provenance)?;
    let record = record_in(package, collection, &node.key)?;
    Some(Packaged {
        record: record.clone(),
        form: loader::packaged_form(collection, record),
        package: package.key().to_owned(),
        version: package.version.clone(),
    })
}

/// Every packaged row of `collection`, by natural key, in the stored form `migrate` writes
/// (defaults filled, served form), references still by natural key, with a deterministic `id`
/// ([`packaged_id`]). Safe mode reads these instead of the tenant's rows (spec p2/41 R23).
pub fn rows(registry: &SystemCollectionRegistry, collection: &Collection) -> Vec<Record> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for package in packages(registry) {
        let Some(file) = package.records_of(collection.name()) else {
            continue;
        };
        for record in &file.records {
            let Some(key) = natural_key(collection, record, &mut |_, value| value.as_str().map(str::to_owned)) else {
                continue;
            };
            if !seen.insert(key.clone()) {
                continue;
            }
            let mut row = loader::desired(collection, record);
            row.insert("id".into(), json!(packaged_id(collection.name(), &key).to_string()));
            out.push(row);
        }
    }
    out
}

/// A stable id for packaged row `key` of `collection` (UUIDv8 of its SHA-256): resources built
/// from package content need an id, and no tenant row may lend one.
pub fn packaged_id(collection: &str, key: &str) -> Uuid {
    let digest = core_model::canonical::sha256_hex(format!("kn.packaged/{collection}/{key}").as_bytes());
    let mut bytes = [0u8; 16];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digest[i * 2..i * 2 + 2], 16).unwrap_or(0);
    }
    uuid::Builder::from_custom_bytes(bytes).into_uuid()
}

impl Packaged {
    /// The record as the tenant would store it: each reference's natural key resolved through
    /// `id_of(target, key)`. `Err(field)` names the first reference that resolves to nothing.
    pub fn stored(
        &self,
        collection: &Collection,
        id_of: &dyn Fn(&str, &str) -> Option<Uuid>,
    ) -> Result<Record, String> {
        let mut resolved = self.record.clone();
        for field in collection.fields.iter().filter(|f| f.column != "tenant_id") {
            let (Some(target), Some(Value::String(key))) = (field.target(), self.record.get(field.name())) else {
                continue;
            };
            let id = id_of(target, key).ok_or_else(|| field.name().to_owned())?;
            resolved.insert(field.name().to_owned(), json!(id.to_string()));
        }
        Ok(loader::desired(collection, &resolved))
    }

    /// The content hash the loader would record for this content in the tenant whose references
    /// `id_of` resolves; `None` when one does not resolve.
    pub fn stored_hash(&self, collection: &Collection, id_of: &dyn Fn(&str, &str) -> Option<Uuid>) -> Option<String> {
        self.stored(collection, id_of)
            .ok()
            .map(|r| content_hash(collection, &r))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn registry() -> SystemCollectionRegistry {
        crate::testing::registry_with(&[], Vec::new())
    }

    #[test]
    fn a_seeded_route_has_packaged_content() {
        let registry = registry();
        let node = NodeId::new("ui-routes", "core.setup");
        let packaged = embedded(&registry, "core", &node).unwrap();
        assert_eq!(packaged.package, "core");
        assert_eq!(packaged.form["name"], json!("core.setup"));
        assert!(embedded(&registry, "tenant", &node).is_none());
        assert!(embedded(&registry, "bundle:x", &node).is_none());
        assert!(embedded(&registry, "core", &NodeId::new("ui-routes", "tenant.mine")).is_none());
    }

    #[test]
    fn packaged_rows_have_stable_ids_and_defaults() {
        let registry = registry();
        let collection = registry.get("ui-routes").unwrap();
        let found = rows(&registry, collection);
        assert!(!found.is_empty());
        let hub = found.iter().find(|r| r["name"] == json!("core.setup")).unwrap();
        assert_eq!(hub["id"], json!(packaged_id("ui-routes", "core.setup").to_string()));
        assert_eq!(rows(&registry, collection), found, "deterministic");
        assert!(hub.contains_key("enabled"), "defaults are filled");
    }
}
