//! Bundles (spec p2/36): a sealed config tree with a manifest and optional seed records. The
//! client unpacks the archive (R3); this module holds what the server checks of the `bundle`
//! member of a plan or apply request, the bundle digest, the seed ids and the seed decisions.
//! The plan's provenance decisions are in [`crate::plan`].

use std::collections::{BTreeMap, BTreeSet};

use core_metadata::config::Ownership;
use core_metadata::graph::NodeId;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use core_model::canonical::to_canonical_string;

const BUNDLE_DOMAIN: &[u8] = b"kn-config-bundle\0v1\0";

/// The UUIDv5 namespace of seed record ids (kn-protocol `schemas/config/README.md` → Bundles).
pub const SEED_NAMESPACE: Uuid = Uuid::from_u128(0xf826_4738_a946_42b9_87f1_c5c6_fdb2_c4e4);

/// The `package_key` of a bundle's provenance and install rows.
pub fn package_key(name: &str) -> String {
    format!("bundle:{name}")
}

/// `requires.bundles[]`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Required {
    /// The bundle.
    pub name: String,
    /// The lowest version that meets it.
    pub version: String,
}

/// `requires`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Requires {
    /// A semver requirement against the running Core package version.
    pub platform: Option<String>,
    /// Bundles that must be installed.
    #[serde(default)]
    pub bundles: Vec<Required>,
}

/// `bundle.json` (R2): closed.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    /// Always 1.
    pub format_version: u32,
    /// `^[a-z][a-z0-9-]{0,62}$`.
    pub name: String,
    /// Semver.
    pub version: String,
    /// Shown on the packages page.
    pub title: String,
    /// Shown on the packages page.
    pub description: Option<String>,
    /// What must be there first.
    pub requires: Requires,
}

/// A seed record's reference to another seed record (R13).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct SeedRef {
    /// Its collection.
    pub collection: String,
    /// Its seed key.
    pub key: String,
}

impl SeedRef {
    /// Definition sets refer to a field by its config natural key, which is independent of seeds.
    pub fn is_definition_field(&self, source: &str, relationship: &str) -> bool {
        source == "field-definition-sets" && relationship == "field" && self.collection == "fields"
    }
}

/// A seed record as the request carries it (R13).
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SeedRecord {
    /// The collection.
    pub collection: String,
    /// The seed key.
    pub key: String,
    /// The attributes, as the record API takes them.
    pub attributes: Map<String, Value>,
    /// Reference fields, by seed key.
    #[serde(default)]
    pub relationships: BTreeMap<String, SeedRef>,
}

/// The request's `bundle` member, checked.
#[derive(Clone, Debug, PartialEq)]
pub struct Bundle {
    /// The manifest, as sent (the digest's input).
    pub manifest_json: Value,
    /// The manifest.
    pub manifest: Manifest,
    /// The seed records, sorted by collection, then key.
    pub seed: Vec<SeedRecord>,
    /// The bundle digest.
    pub digest: String,
}

/// Why a `bundle` member is refused.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum BundleError {
    /// `400 INVALID_PAYLOAD`: not the closed shape.
    #[error("{0}")]
    Payload(String),
    /// `422 BUNDLE_INVALID`: seed records that are not consistent.
    #[error("the bundle's seed records are not consistent")]
    Invalid(Vec<String>),
    /// `422 BUNDLE_REQUIREMENT_UNMET`: the requirement, as text.
    #[error("{0}")]
    Unmet(String),
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && name.len() <= 63
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn valid_seed_key(key: &str) -> bool {
    let mut chars = key.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && key.len() <= 180
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// The bundle digest: SHA-256 of the domain and the canonical `{manifest, seed}`.
pub fn digest(manifest: &Value, seed: &[Value]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(BUNDLE_DOMAIN);
    hasher.update(to_canonical_string(&json!({"manifest": manifest, "seed": seed})).as_bytes());
    hex(&hasher.finalize())
}

/// A seed record's id (R17): UUIDv5 of [`SEED_NAMESPACE`] and `<bundle>\0<collection>\0<key>`.
pub fn seed_id(bundle: &str, collection: &str, key: &str) -> Uuid {
    Uuid::new_v5(&SEED_NAMESPACE, format!("{bundle}\0{collection}\0{key}").as_bytes())
}

/// Reads the request's `bundle` member (R2, R13): the closed manifest, each seed record once,
/// and every reference naming a seed record of the bundle.
///
/// # Errors
/// [`BundleError::Payload`] for the shape, [`BundleError::Invalid`] for the seed records.
pub fn parse(value: Value) -> Result<Bundle, BundleError> {
    let Value::Object(mut member) = value else {
        return Err(BundleError::Payload("The bundle is not an object".into()));
    };
    if member.keys().any(|k| k != "manifest" && k != "seed") {
        return Err(BundleError::Payload("The bundle has an unknown member".into()));
    }
    let manifest_json = member
        .remove("manifest")
        .ok_or_else(|| BundleError::Payload("The bundle has no manifest".into()))?;
    let manifest: Manifest = serde_json::from_value(manifest_json.clone())
        .map_err(|_| BundleError::Payload("The bundle manifest is not closed".into()))?;
    let semver_ok = |v: &str| semver::Version::parse(v).is_ok();
    if manifest.format_version != 1
        || !valid_name(&manifest.name)
        || !semver_ok(&manifest.version)
        || manifest.title.is_empty()
        || manifest
            .requires
            .bundles
            .iter()
            .any(|r| !valid_name(&r.name) || !semver_ok(&r.version))
        || manifest
            .requires
            .platform
            .as_deref()
            .is_some_and(|p| semver::VersionReq::parse(p).is_err())
    {
        return Err(BundleError::Payload("The bundle manifest is not valid".into()));
    }
    let raw: Vec<Value> = match member.remove("seed") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items,
        Some(_) => return Err(BundleError::Payload("The seed records are not a list".into())),
    };
    let mut seed: Vec<(SeedRecord, Value)> = Vec::with_capacity(raw.len());
    for item in raw {
        let record: SeedRecord = serde_json::from_value(item.clone())
            .map_err(|_| BundleError::Payload("A seed record is not closed".into()))?;
        seed.push((record, item));
    }
    seed.sort_by(|(a, _), (b, _)| (&a.collection, &a.key).cmp(&(&b.collection, &b.key)));
    let mut problems = Vec::new();
    let keys: BTreeSet<(&str, &str)> = seed
        .iter()
        .map(|(r, _)| (r.collection.as_str(), r.key.as_str()))
        .collect();
    if keys.len() != seed.len() {
        problems.push("a seed record appears twice".to_owned());
    }
    for (record, _) in &seed {
        if !valid_seed_key(&record.key) {
            problems.push(format!(
                "{}/{}: the seed key is not valid",
                record.collection, record.key
            ));
        }
        if record.attributes.contains_key("id") {
            problems.push(format!("{}/{}: a seed record has no id", record.collection, record.key));
        }
        for (field, target) in &record.relationships {
            if record.attributes.contains_key(field) {
                problems.push(format!(
                    "{}/{}: {field} is both an attribute and a reference",
                    record.collection, record.key
                ));
            }
            if !target.is_definition_field(&record.collection, field)
                && !keys.contains(&(target.collection.as_str(), target.key.as_str()))
            {
                problems.push(format!(
                    "{}/{}: {field} names {}/{}, which the bundle lacks",
                    record.collection, record.key, target.collection, target.key
                ));
            }
        }
    }
    if !problems.is_empty() {
        return Err(BundleError::Invalid(problems));
    }
    let hashed: Vec<Value> = seed.iter().map(|(_, v)| v.clone()).collect();
    let digest = digest(&manifest_json, &hashed);
    Ok(Bundle {
        manifest_json,
        manifest,
        seed: seed.into_iter().map(|(r, _)| r).collect(),
        digest,
    })
}

/// R10: the platform range against `platform` and each required bundle against `installs`
/// (`package_install` key to version).
///
/// # Errors
/// [`BundleError::Unmet`] naming the first requirement not met.
pub fn check_requires(
    manifest: &Manifest,
    platform: &str,
    installs: &BTreeMap<String, String>,
) -> Result<(), BundleError> {
    if let Some(range) = &manifest.requires.platform {
        let met = semver::VersionReq::parse(range)
            .ok()
            .zip(semver::Version::parse(platform).ok())
            .is_some_and(|(req, version)| req.matches(&version));
        if !met {
            return Err(BundleError::Unmet(format!(
                "The platform {platform} does not meet {range}"
            )));
        }
    }
    for required in &manifest.requires.bundles {
        let installed = installs.get(&package_key(&required.name));
        let met = installed
            .and_then(|v| semver::Version::parse(v).ok())
            .zip(semver::Version::parse(&required.version).ok())
            .is_some_and(|(have, need)| have >= need);
        if !met {
            return Err(BundleError::Unmet(format!(
                "The bundle {} {} or newer is not installed",
                required.name, required.version
            )));
        }
    }
    Ok(())
}

/// One provenance row of the bundle's key, by `(resource_type, natural_key)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProvenanceRow {
    /// `ownership`.
    pub ownership: Ownership,
    /// `content_hash`.
    pub hash: Option<String>,
}

/// What the plan reads of a bundle's install, besides the request. A module install (kn-dev
/// spec p4/03 C6) is planned the same way: `key` is `module:<id>`, `bundle` holds its version and
/// package digest and no seed records.
#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    /// The provenance key: [`package_key`] of the bundle's name, or `module:<id>`.
    pub key: String,
    /// The request.
    pub bundle: Bundle,
    /// `package_install` of the bundle before this plan: `(version, hash)`.
    pub install: Option<(String, String)>,
    /// Config provenance rows of the bundle.
    pub provenance: BTreeMap<NodeId, ProvenanceRow>,
    /// The seed decisions, read in the plan's transaction.
    pub seed: SeedPlan,
    /// Rows the new version lacks that the installer keeps whatever `provenance::removal` says
    /// (kn-dev spec p4/03 C27: `has-data`, `in-use`): orphaned, so they become the tenant's.
    pub keep: BTreeSet<NodeId>,
    /// Read-only types the installer writes as the module host (kn-dev spec p4/03 C7:
    /// `moduleWrite: host`); empty for a bundle.
    pub host_types: BTreeSet<String>,
    /// A removed row takes with it the grant rows (a `grants` collection's) that name it by a
    /// restricting reference, as cascade members (kn-dev spec p4/03 C27: a module's removed
    /// permission takes its grant rows). `false` for a bundle, whose removal such a grant keeps.
    pub grants_follow: bool,
}

impl Installed {
    /// Whether apply writes `package_install`.
    pub fn install_changes(&self) -> bool {
        self.install
            .as_ref()
            .is_none_or(|(version, hash)| version != &self.bundle.manifest.version || hash != &self.bundle.digest)
    }
}

/// One seed record's decision (R14, R17).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeedAction {
    /// Absent, no provenance: insert it.
    Create,
    /// Present with provenance: nothing.
    Keep,
    /// Provenance, absent: the tenant deleted it, never recreated.
    KeepDeleted,
    /// Present without provenance: write the provenance row.
    Record,
}

/// The seed records' decisions, in insert order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeedPlan {
    /// `(record index, id, action)`, references before their dependants.
    pub decisions: Vec<(usize, Uuid, SeedAction)>,
}

impl SeedPlan {
    /// How many records take `action`.
    pub fn count(&self, action: SeedAction) -> usize {
        self.decisions.iter().filter(|(_, _, a)| *a == action).count()
    }

    /// Whether a seed record still needs a write.
    pub fn pending(&self) -> bool {
        self.decisions
            .iter()
            .any(|(_, _, a)| matches!(a, SeedAction::Create | SeedAction::Record))
    }
}

/// The insert order of `seed` (R15): each record after the records it references. A cycle
/// cannot insert row by row.
///
/// # Errors
/// [`BundleError::Invalid`] naming a record of the cycle.
pub fn insert_order(seed: &[SeedRecord]) -> Result<Vec<usize>, BundleError> {
    let index: BTreeMap<(&str, &str), usize> = seed
        .iter()
        .enumerate()
        .map(|(i, r)| ((r.collection.as_str(), r.key.as_str()), i))
        .collect();
    let mut order = Vec::with_capacity(seed.len());
    // 0 unvisited, 1 on the path, 2 done.
    let mut state = vec![0u8; seed.len()];
    fn visit(
        at: usize,
        seed: &[SeedRecord],
        index: &BTreeMap<(&str, &str), usize>,
        state: &mut [u8],
        order: &mut Vec<usize>,
    ) -> Result<(), usize> {
        match state.get(at) {
            Some(2) => return Ok(()),
            Some(1) => return Err(at),
            _ => {}
        }
        if let Some(s) = state.get_mut(at) {
            *s = 1;
        }
        if let Some(record) = seed.get(at) {
            for (field, target) in &record.relationships {
                if !target.is_definition_field(&record.collection, field)
                    && let Some(&next) = index.get(&(target.collection.as_str(), target.key.as_str()))
                    && next != at
                {
                    visit(next, seed, index, state, order)?;
                }
            }
        }
        if let Some(s) = state.get_mut(at) {
            *s = 2;
        }
        order.push(at);
        Ok(())
    }
    for at in 0..seed.len() {
        visit(at, seed, &index, &mut state, &mut order).map_err(|i| {
            let record = seed.get(i);
            BundleError::Invalid(vec![format!(
                "{}/{}: seed references form a cycle",
                record.map_or("", |r| r.collection.as_str()),
                record.map_or("", |r| r.key.as_str())
            )])
        })?;
    }
    Ok(order)
}

/// The decisions of `seed` in `order` (R14, R17): `present` holds the ids that exist,
/// `recorded` the ids with the bundle's provenance.
pub fn decide_seed(
    bundle: &str,
    seed: &[SeedRecord],
    order: &[usize],
    present: &BTreeSet<Uuid>,
    recorded: &BTreeSet<Uuid>,
) -> SeedPlan {
    let decisions = order
        .iter()
        .filter_map(|&i| {
            let record = seed.get(i)?;
            let id = seed_id(bundle, &record.collection, &record.key);
            let action = match (present.contains(&id), recorded.contains(&id)) {
                (false, false) => SeedAction::Create,
                (true, true) => SeedAction::Keep,
                (false, true) => SeedAction::KeepDeleted,
                (true, false) => SeedAction::Record,
            };
            Some((i, id, action))
        })
        .collect();
    SeedPlan { decisions }
}

/// The attributes a seed record is inserted with: its own, and each reference as the derived
/// id of the seed record it names (R17).
pub fn seed_body(bundle: &str, record: &SeedRecord) -> Map<String, Value> {
    let mut body = record.attributes.clone();
    for (field, target) in &record.relationships {
        if target.is_definition_field(&record.collection, field) {
            continue;
        }
        body.insert(
            field.clone(),
            Value::String(seed_id(bundle, &target.collection, &target.key).to_string()),
        );
    }
    body
}

#[cfg(test)]
mod tests;
