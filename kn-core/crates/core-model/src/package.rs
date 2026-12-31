//! The metadata package format, version 1 (spec p1/03 → Package format contract), and the core
//! package embedded in the binary.
//!
//! ```text
//! package.json                  {"formatVersion": 1, "id": "core", "settingNamespaces": [...]}
//! collections/<name>.json       one collection definition per file
//! records/<collection>.json     records the package seeds into a collection
//! platform/<resource>.json      platform content: rows of one platform resource
//! ```
//!
//! Parsing is package check 1: each file must be one of the four documents, with no unknown
//! key. The other checks run when a registry is built ([`crate::registry`]).
//!
//! A package directory may also hold the edge's files ([`EDGE_FILES`], spec p1/10): its
//! `routes.json` and `route-policies.cedar`. They are not metadata documents: kn-core's `edge`
//! module reads and checks them with kn-sdk-rust's `kn-routes`, so [`CORE_FILES`] leaves them out.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::canonical::content_hash;
use crate::spec::{AgentReason, AgentWrite, CollectionSpec};

/// The package format version this build reads and writes.
pub const FORMAT_VERSION: u32 = 1;

/// The key of kn-core's own package (reserved: no module may use it).
pub const CORE: &str = "core";

/// `package.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(title = "Package manifest (package.json)")]
pub struct Manifest {
    /// Always 1.
    #[schemars(range(min = 1, max = 1))]
    pub format_version: u32,
    /// The package key: `core`, or the module id.
    #[schemars(regex(pattern = r"^[a-z][a-z0-9-]*$"))]
    pub id: String,
    /// The package version; kn-core's package takes the crate version when it is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The setting-key namespaces the package owns (spec p1/04 definition check 1).
    #[serde(default)]
    pub setting_namespaces: Vec<String>,
}

/// `records/<collection>.json`: records the package seeds into a collection of every tenant
/// it is installed in. A reference value is the target record's natural key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(title = "Package record file (records/<collection>.json)")]
pub struct RecordFile {
    /// The collection name.
    pub collection: String,
    /// The records, each identified by the collection's natural key.
    pub records: Vec<Map<String, Value>>,
}

/// `platform/<resource>.json`: rows of one platform resource, applied once per deployment.
/// Without `apply`, `migrate` keeps each row equal to the package (spec p1/03 → platform
/// content). With `"apply": "seed"` the rows are seed content (kn-dev spec p2/06 → Seed
/// content): a row is created when its natural key has no provenance row, recorded with state
/// `SEEDED`, and never updated, re-created or orphaned afterwards.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(title = "Package platform file (platform/<resource>.json)")]
pub struct PlatformFile {
    /// A declared platform resource name.
    pub resource: String,
    /// `seed`: create once, then the operator owns the rows. Absent: the package owns them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apply: Option<Apply>,
    /// The rows, each identified by the resource's natural key.
    pub records: Vec<Map<String, Value>>,
}

impl PlatformFile {
    /// Whether the rows are seed content (`"apply": "seed"`).
    pub fn is_seed(&self) -> bool {
        self.apply == Some(Apply::Seed)
    }
}

/// How `migrate` applies a platform file (kn-dev spec p2/06 → Seed content).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Apply {
    /// Create once, then the operator owns the rows.
    Seed,
}

/// Any file of a package: the root of `package.v1.schema.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
#[schemars(
    title = "Kelta Next metadata package, format version 1",
    description = "One file of a metadata package (spec p1/03 → Package format contract): \
                   package.json, collections/<name>.json, records/<collection>.json or \
                   platform/<resource>.json. kn-core's core package and module packages use it."
)]
pub enum PackageDocument {
    /// `package.json`.
    Manifest(Manifest),
    /// `collections/<name>.json`.
    Collection(Box<CollectionSpec>),
    /// `records/<collection>.json`.
    Records(RecordFile),
    /// `platform/<resource>.json`.
    Platform(PlatformFile),
}

/// A parsed package. Files keep their order: collections and record files are applied in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    /// `package.json`.
    pub manifest: Manifest,
    /// The version recorded in `package_install` and `package_resource`.
    pub version: String,
    /// `collections/*.json`.
    pub collections: Vec<CollectionSpec>,
    /// `records/*.json`.
    pub records: Vec<RecordFile>,
    /// `platform/*.json`.
    pub platform: Vec<PlatformFile>,
    /// SHA-256 over the canonical JSON of the kernel definitions and every file.
    pub hash: String,
}

impl Package {
    /// Parses `files` (path relative to the package root, contents). `kernel` is hashed with
    /// the files; `default_version` is the version when `package.json` has none. Every problem
    /// is listed (package check 1).
    pub fn parse(
        files: &[(&str, &str)],
        kernel: &[CollectionSpec],
        default_version: &str,
    ) -> Result<Self, Vec<String>> {
        let mut problems = Vec::new();
        let mut manifest = None;
        let mut collections = Vec::new();
        let mut records = Vec::new();
        let mut platform = Vec::new();
        let mut hashed: BTreeMap<String, Value> = BTreeMap::new();
        for (path, contents) in files {
            let value: Value = match serde_json::from_str(contents) {
                Ok(value) => value,
                Err(e) => {
                    problems.push(format!("{path}: not JSON: {e}"));
                    continue;
                }
            };
            hashed.insert((*path).to_owned(), value.clone());
            let stem = |dir: &str| {
                path.strip_prefix(dir)
                    .and_then(|rest| rest.strip_suffix(".json"))
                    .filter(|name| !name.contains('/'))
                    .map(str::to_owned)
            };
            if *path == "package.json" {
                match serde_json::from_value::<Manifest>(value) {
                    Ok(m) => manifest = Some(m),
                    Err(e) => problems.push(format!("{path}: {e}")),
                }
            } else if let Some(name) = stem("collections/") {
                match serde_json::from_value::<CollectionSpec>(value) {
                    Ok(spec) if spec.name == name => collections.push(spec),
                    Ok(spec) => problems.push(format!("{path}: declares collection {}, not {name}", spec.name)),
                    Err(e) => problems.push(format!("{path}: {e}")),
                }
            } else if let Some(name) = stem("records/") {
                match serde_json::from_value::<RecordFile>(value) {
                    Ok(file) if file.collection == name => records.push(file),
                    Ok(file) => problems.push(format!("{path}: holds records of {}, not {name}", file.collection)),
                    Err(e) => problems.push(format!("{path}: {e}")),
                }
            } else if let Some(name) = stem("platform/") {
                match serde_json::from_value::<PlatformFile>(value) {
                    Ok(file) if file.resource == name => platform.push(file),
                    Ok(file) => problems.push(format!("{path}: holds rows of {}, not {name}", file.resource)),
                    Err(e) => problems.push(format!("{path}: {e}")),
                }
            } else {
                problems.push(format!(
                    "{path}: not a package file (package.json, collections/, records/ or platform/)"
                ));
            }
        }
        let Some(manifest) = manifest else {
            problems.push("package.json is missing".to_owned());
            return Err(problems);
        };
        if manifest.format_version != FORMAT_VERSION {
            problems.push(format!(
                "package.json: formatVersion {} is not {FORMAT_VERSION}",
                manifest.format_version
            ));
        }
        if !problems.is_empty() {
            return Err(problems);
        }
        let kernel: Vec<Value> = kernel
            .iter()
            .map(|spec| serde_json::to_value(spec).unwrap_or(Value::Null))
            .collect();
        let hash = content_hash(&json!({ "kernel": kernel, "files": hashed }));
        Ok(Self {
            version: manifest.version.clone().unwrap_or_else(|| default_version.to_owned()),
            manifest,
            collections,
            records,
            platform,
            hash,
        })
    }

    /// [`Package::parse`] for kn-core's own system package, with its agent check (kn-dev spec
    /// p8/04 R7, R8): every collection of the package and of `kernel` states its agent path, or
    /// the package is refused with every problem. [`core`] loads the embedded package with it.
    pub fn parse_system(
        files: &[(&str, &str)],
        kernel: &[CollectionSpec],
        default_version: &str,
    ) -> Result<Self, Vec<String>> {
        let package = Self::parse(files, kernel, default_version)?;
        let problems: Vec<String> = kernel
            .iter()
            .chain(&package.collections)
            .flat_map(agent_problems)
            .collect();
        if problems.is_empty() {
            Ok(package)
        } else {
            Err(problems)
        }
    }

    /// The package key (`core` or the module id).
    pub fn key(&self) -> &str {
        &self.manifest.id
    }

    /// The record file of `collection`, if the package has one.
    pub fn records_of(&self, collection: &str) -> Option<&RecordFile> {
        self.records.iter().find(|file| file.collection == collection)
    }
}

/// The problems of a system collection's `agent` tag (kn-dev spec p8/04 R7, R8), each naming the
/// collection: the tag is required; `reason` is required when `read` is false or `write` is
/// `never`; a `readOnly` collection is never `write: direct`, and unless it is `never` for
/// `module-principal` or `public` its `detail` names who writes it.
pub fn agent_problems(spec: &CollectionSpec) -> Vec<String> {
    let name = &spec.name;
    let Some(agent) = &spec.agent else {
        return vec![format!(
            "collection {name}: a system collection needs `agent` (read, write, reason, detail; kn-dev spec p8/04 R7)"
        )];
    };
    let mut problems = Vec::new();
    if (!agent.read || agent.write == AgentWrite::Never) && agent.reason.is_none() {
        problems.push(format!(
            "collection {name}: agent needs a reason when read is false or write is never (kn-dev spec p8/04 R7)"
        ));
    }
    if agent.detail.as_deref().is_some_and(|d| d.trim().is_empty()) {
        problems.push(format!("collection {name}: agent detail is empty"));
    }
    if spec.read_only {
        if agent.write == AgentWrite::Direct {
            problems.push(format!(
                "collection {name}: a readOnly collection is never agent write direct (kn-dev spec p8/04 R8)"
            ));
        }
        let unwritten = agent.write == AgentWrite::Never
            && matches!(agent.reason, Some(AgentReason::ModulePrincipal | AgentReason::Public));
        if !unwritten && agent.detail.is_none() {
            problems.push(format!(
                "collection {name}: a readOnly collection's agent detail names who writes it (kn-dev spec p8/04 R8)"
            ));
        }
    }
    problems
}

/// The files of a package directory that are the edge's, not metadata documents (spec p1/10 →
/// Route registry contract): `routes.json` (kn-protocol `edge-route.v1` `$defs.routesFile`) and
/// `route-policies.cedar` (the route check's Cedar policies).
pub const EDGE_FILES: [&str; 2] = ["routes.json", "route-policies.cedar"];

/// The files of a module version's package that are the module host's, not metadata documents
/// (spec p4/06 C2): `module-routes.json` (kn-protocol `module-routes.v1`), the routes an install
/// serves under its module prefix. The package loader keeps them aside as it keeps
/// [`EDGE_FILES`]; a distribution package holds none.
pub const MODULE_FILES: [&str; 1] = ["module-routes.json"];

/// The core package's files, in apply order, embedded in the binary. A test checks that the
/// list is exactly the contents of `metadata/system/` but its [`EDGE_FILES`].
pub const CORE_FILES: &[(&str, &str)] = &[
    (
        "collections/components.json",
        include_str!("../../../metadata/system/collections/components.json"),
    ),
    (
        "records/components.json",
        include_str!("../../../metadata/system/records/components.json"),
    ),
    (
        "collections/audit-events.json",
        include_str!("../../../metadata/system/collections/audit-events.json"),
    ),
    (
        "collections/config-applies.json",
        include_str!("../../../metadata/system/collections/config-applies.json"),
    ),
    (
        "collections/event-types.json",
        include_str!("../../../metadata/system/collections/event-types.json"),
    ),
    (
        "records/event-types.json",
        include_str!("../../../metadata/system/records/event-types.json"),
    ),
    (
        "collections/global-picklists.json",
        include_str!("../../../metadata/system/collections/global-picklists.json"),
    ),
    ("package.json", include_str!("../../../metadata/system/package.json")),
    (
        "collections/setting-values.json",
        include_str!("../../../metadata/system/collections/setting-values.json"),
    ),
    (
        "records/field-types.json",
        include_str!("../../../metadata/system/records/field-types.json"),
    ),
    (
        "collections/permissions.json",
        include_str!("../../../metadata/system/collections/permissions.json"),
    ),
    (
        "records/permissions.json",
        include_str!("../../../metadata/system/records/permissions.json"),
    ),
    (
        "records/profiles.json",
        include_str!("../../../metadata/system/records/profiles.json"),
    ),
    (
        "collections/profile-system-permissions.json",
        include_str!("../../../metadata/system/collections/profile-system-permissions.json"),
    ),
    (
        "records/profile-system-permissions.json",
        include_str!("../../../metadata/system/records/profile-system-permissions.json"),
    ),
    (
        "collections/profile-object-permissions.json",
        include_str!("../../../metadata/system/collections/profile-object-permissions.json"),
    ),
    (
        "collections/profile-field-permissions.json",
        include_str!("../../../metadata/system/collections/profile-field-permissions.json"),
    ),
    (
        "collections/activity-sources.json",
        include_str!("../../../metadata/system/collections/activity-sources.json"),
    ),
    (
        "records/activity-sources.json",
        include_str!("../../../metadata/system/records/activity-sources.json"),
    ),
    (
        "collections/ui-setup-categories.json",
        include_str!("../../../metadata/system/collections/ui-setup-categories.json"),
    ),
    (
        "records/ui-setup-categories.json",
        include_str!("../../../metadata/system/records/ui-setup-categories.json"),
    ),
    (
        "collections/ui-routes.json",
        include_str!("../../../metadata/system/collections/ui-routes.json"),
    ),
    (
        "records/ui-routes.json",
        include_str!("../../../metadata/system/records/ui-routes.json"),
    ),
    (
        "collections/ui-views.json",
        include_str!("../../../metadata/system/collections/ui-views.json"),
    ),
    (
        "collections/ui-menus.json",
        include_str!("../../../metadata/system/collections/ui-menus.json"),
    ),
    (
        "records/ui-menus.json",
        include_str!("../../../metadata/system/records/ui-menus.json"),
    ),
    (
        "collections/list-views.json",
        include_str!("../../../metadata/system/collections/list-views.json"),
    ),
    (
        "collections/ui-themes.json",
        include_str!("../../../metadata/system/collections/ui-themes.json"),
    ),
    (
        "collections/ui-hierarchies.json",
        include_str!("../../../metadata/system/collections/ui-hierarchies.json"),
    ),
    (
        "records/ui-hierarchies.json",
        include_str!("../../../metadata/system/records/ui-hierarchies.json"),
    ),
    (
        "collections/org-node-types.json",
        include_str!("../../../metadata/system/collections/org-node-types.json"),
    ),
    (
        "records/org-node-types.json",
        include_str!("../../../metadata/system/records/org-node-types.json"),
    ),
    (
        "collections/org-nodes.json",
        include_str!("../../../metadata/system/collections/org-nodes.json"),
    ),
    (
        "collections/org-assignments.json",
        include_str!("../../../metadata/system/collections/org-assignments.json"),
    ),
    (
        "collections/org-assignment-nodes.json",
        include_str!("../../../metadata/system/collections/org-assignment-nodes.json"),
    ),
    (
        "collections/org-node-domains.json",
        include_str!("../../../metadata/system/collections/org-node-domains.json"),
    ),
    (
        "collections/org-node-templates.json",
        include_str!("../../../metadata/system/collections/org-node-templates.json"),
    ),
    (
        "collections/org-node-offboardings.json",
        include_str!("../../../metadata/system/collections/org-node-offboardings.json"),
    ),
    (
        "collections/org-node-tombstones.json",
        include_str!("../../../metadata/system/collections/org-node-tombstones.json"),
    ),
    (
        "collections/org-node-domain-checks.json",
        include_str!("../../../metadata/system/collections/org-node-domain-checks.json"),
    ),
    (
        "collections/org-node-email-domains.json",
        include_str!("../../../metadata/system/collections/org-node-email-domains.json"),
    ),
    (
        "collections/org-node-email-domain-checks.json",
        include_str!("../../../metadata/system/collections/org-node-email-domain-checks.json"),
    ),
    (
        "collections/ui-messages.json",
        include_str!("../../../metadata/system/collections/ui-messages.json"),
    ),
    (
        "records/ui-messages.json",
        include_str!("../../../metadata/system/records/ui-messages.json"),
    ),
    (
        "collections/ui-record-actions.json",
        include_str!("../../../metadata/system/collections/ui-record-actions.json"),
    ),
    (
        "collections/ui-slot-assignments.json",
        include_str!("../../../metadata/system/collections/ui-slot-assignments.json"),
    ),
    (
        "collections/ui-view-templates.json",
        include_str!("../../../metadata/system/collections/ui-view-templates.json"),
    ),
    (
        "records/ui-view-templates.json",
        include_str!("../../../metadata/system/records/ui-view-templates.json"),
    ),
    (
        "records/ui-views.json",
        include_str!("../../../metadata/system/records/ui-views.json"),
    ),
    (
        "collections/currencies.json",
        include_str!("../../../metadata/system/collections/currencies.json"),
    ),
    (
        "records/currencies.json",
        include_str!("../../../metadata/system/records/currencies.json"),
    ),
    (
        "collections/fx-rates.json",
        include_str!("../../../metadata/system/collections/fx-rates.json"),
    ),
    (
        "collections/decision-tables.json",
        include_str!("../../../metadata/system/collections/decision-tables.json"),
    ),
    (
        "collections/reach-relations.json",
        include_str!("../../../metadata/system/collections/reach-relations.json"),
    ),
    (
        "collections/field-definition-sets.json",
        include_str!("../../../metadata/system/collections/field-definition-sets.json"),
    ),
    (
        "collections/field-definitions.json",
        include_str!("../../../metadata/system/collections/field-definitions.json"),
    ),
    (
        "collections/lifecycles.json",
        include_str!("../../../metadata/system/collections/lifecycles.json"),
    ),
    (
        "records/lifecycles.json",
        include_str!("../../../metadata/system/records/lifecycles.json"),
    ),
    (
        "collections/record-transitions.json",
        include_str!("../../../metadata/system/collections/record-transitions.json"),
    ),
    (
        "collections/retention-policies.json",
        include_str!("../../../metadata/system/collections/retention-policies.json"),
    ),
    (
        "collections/erasure-rules.json",
        include_str!("../../../metadata/system/collections/erasure-rules.json"),
    ),
    (
        "collections/erasure-reasons.json",
        include_str!("../../../metadata/system/collections/erasure-reasons.json"),
    ),
    (
        "collections/legal-holds.json",
        include_str!("../../../metadata/system/collections/legal-holds.json"),
    ),
    (
        "collections/erasure-requests.json",
        include_str!("../../../metadata/system/collections/erasure-requests.json"),
    ),
    (
        "collections/erasure-request-items.json",
        include_str!("../../../metadata/system/collections/erasure-request-items.json"),
    ),
    (
        "collections/erasure-tombstones.json",
        include_str!("../../../metadata/system/collections/erasure-tombstones.json"),
    ),
    (
        "records/erasure-reasons.json",
        include_str!("../../../metadata/system/records/erasure-reasons.json"),
    ),
    (
        "collections/seal-rules.json",
        include_str!("../../../metadata/system/collections/seal-rules.json"),
    ),
    (
        "collections/analytics-schemas.json",
        include_str!("../../../metadata/system/collections/analytics-schemas.json"),
    ),
    (
        "collections/analytics-columns.json",
        include_str!("../../../metadata/system/collections/analytics-columns.json"),
    ),
    (
        "collections/analytics-schema-changes.json",
        include_str!("../../../metadata/system/collections/analytics-schema-changes.json"),
    ),
    (
        "collections/calendars.json",
        include_str!("../../../metadata/system/collections/calendars.json"),
    ),
    (
        "collections/calendar-rules.json",
        include_str!("../../../metadata/system/collections/calendar-rules.json"),
    ),
    (
        "collections/calendar-days.json",
        include_str!("../../../metadata/system/collections/calendar-days.json"),
    ),
    (
        "collections/period-schedules.json",
        include_str!("../../../metadata/system/collections/period-schedules.json"),
    ),
    (
        "collections/cutoff-rules.json",
        include_str!("../../../metadata/system/collections/cutoff-rules.json"),
    ),
    (
        "collections/snapshot-specs.json",
        include_str!("../../../metadata/system/collections/snapshot-specs.json"),
    ),
    (
        "collections/calculation-runs.json",
        include_str!("../../../metadata/system/collections/calculation-runs.json"),
    ),
    (
        "collections/defined-value-revalidation-results.json",
        include_str!("../../../metadata/system/collections/defined-value-revalidation-results.json"),
    ),
    (
        "collections/llm-models.json",
        include_str!("../../../metadata/system/collections/llm-models.json"),
    ),
    (
        "collections/llm-prompts.json",
        include_str!("../../../metadata/system/collections/llm-prompts.json"),
    ),
    (
        "records/llm-prompts.json",
        include_str!("../../../metadata/system/records/llm-prompts.json"),
    ),
    (
        "collections/llm-calls.json",
        include_str!("../../../metadata/system/collections/llm-calls.json"),
    ),
    (
        "collections/llm-recordings.json",
        include_str!("../../../metadata/system/collections/llm-recordings.json"),
    ),
    (
        "collections/llm-protocols.json",
        include_str!("../../../metadata/system/collections/llm-protocols.json"),
    ),
    (
        "records/llm-protocols.json",
        include_str!("../../../metadata/system/records/llm-protocols.json"),
    ),
    (
        "collections/calculation-kinds.json",
        include_str!("../../../metadata/system/collections/calculation-kinds.json"),
    ),
    (
        "collections/data-snapshots.json",
        include_str!("../../../metadata/system/collections/data-snapshots.json"),
    ),
    (
        "collections/validation-rules.json",
        include_str!("../../../metadata/system/collections/validation-rules.json"),
    ),
    (
        "collections/job-types.json",
        include_str!("../../../metadata/system/collections/job-types.json"),
    ),
    (
        "records/job-types.json",
        include_str!("../../../metadata/system/records/job-types.json"),
    ),
    (
        "collections/scheduled-jobs.json",
        include_str!("../../../metadata/system/collections/scheduled-jobs.json"),
    ),
    (
        "records/scheduled-jobs.json",
        include_str!("../../../metadata/system/records/scheduled-jobs.json"),
    ),
    (
        "collections/job-runs.json",
        include_str!("../../../metadata/system/collections/job-runs.json"),
    ),
    (
        "collections/trigger-types.json",
        include_str!("../../../metadata/system/collections/trigger-types.json"),
    ),
    (
        "records/trigger-types.json",
        include_str!("../../../metadata/system/records/trigger-types.json"),
    ),
    (
        "collections/flow-tools.json",
        include_str!("../../../metadata/system/collections/flow-tools.json"),
    ),
    (
        "collections/flows.json",
        include_str!("../../../metadata/system/collections/flows.json"),
    ),
    (
        "records/flow-tools.json",
        include_str!("../../../metadata/system/records/flow-tools.json"),
    ),
    (
        "collections/flow-runs.json",
        include_str!("../../../metadata/system/collections/flow-runs.json"),
    ),
    (
        "collections/flow-run-steps.json",
        include_str!("../../../metadata/system/collections/flow-run-steps.json"),
    ),
    (
        "collections/flow-signals.json",
        include_str!("../../../metadata/system/collections/flow-signals.json"),
    ),
    (
        "collections/credential-types.json",
        include_str!("../../../metadata/system/collections/credential-types.json"),
    ),
    (
        "records/credential-types.json",
        include_str!("../../../metadata/system/records/credential-types.json"),
    ),
    (
        "collections/credentials.json",
        include_str!("../../../metadata/system/collections/credentials.json"),
    ),
    (
        "collections/credential-tests.json",
        include_str!("../../../metadata/system/collections/credential-tests.json"),
    ),
    (
        "collections/config-git-pushes.json",
        include_str!("../../../metadata/system/collections/config-git-pushes.json"),
    ),
    (
        "collections/sandboxes.json",
        include_str!("../../../metadata/system/collections/sandboxes.json"),
    ),
    (
        "collections/approval-processes.json",
        include_str!("../../../metadata/system/collections/approval-processes.json"),
    ),
    (
        "collections/record-entries.json",
        include_str!("../../../metadata/system/collections/record-entries.json"),
    ),
    (
        "collections/approval-requests.json",
        include_str!("../../../metadata/system/collections/approval-requests.json"),
    ),
    (
        "collections/approval-assignments.json",
        include_str!("../../../metadata/system/collections/approval-assignments.json"),
    ),
    (
        "collections/module-tasks.json",
        include_str!("../../../metadata/system/collections/module-tasks.json"),
    ),
    (
        "collections/user-entitlements.json",
        include_str!("../../../metadata/system/collections/user-entitlements.json"),
    ),
    (
        "collections/member-quotas.json",
        include_str!("../../../metadata/system/collections/member-quotas.json"),
    ),
    // Kn-dev spec p9/11 R1, R14.
    (
        "collections/node-quotas.json",
        include_str!("../../../metadata/system/collections/node-quotas.json"),
    ),
    (
        "collections/node-entitlements.json",
        include_str!("../../../metadata/system/collections/node-entitlements.json"),
    ),
    (
        "collections/tenant-module-applies.json",
        include_str!("../../../metadata/system/collections/tenant-module-applies.json"),
    ),
    (
        "collections/tenant-modules.json",
        include_str!("../../../metadata/system/collections/tenant-modules.json"),
    ),
    (
        "collections/tenant-module-dead-letters.json",
        include_str!("../../../metadata/system/collections/tenant-module-dead-letters.json"),
    ),
    // Kn-dev spec p4/07 C28: core stores the collection; its packaged templates are kn-notify's.
    (
        "collections/message-templates.json",
        include_str!("../../../metadata/system/collections/message-templates.json"),
    ),
    // Kn-dev spec p5/02: how the tenant's users sign in, and the seeded password method.
    (
        "collections/auth-methods.json",
        include_str!("../../../metadata/system/collections/auth-methods.json"),
    ),
    (
        "records/auth-methods.json",
        include_str!("../../../metadata/system/records/auth-methods.json"),
    ),
    // Kn-dev spec p5/13 C1: the addresses mail is no longer sent to; written by admins and, through
    // the internal module-record routes, by the native module its `nativeWrite` names (C24).
    (
        "collections/email-suppressions.json",
        include_str!("../../../metadata/system/collections/email-suppressions.json"),
    ),
    // Kn-dev spec p5/08: the tenant's OAuth 2.0 clients.
    (
        "collections/connected-apps.json",
        include_str!("../../../metadata/system/collections/connected-apps.json"),
    ),
    // Kn-dev spec p5/06: the tenant's external OpenID Providers.
    (
        "collections/oidc-providers.json",
        include_str!("../../../metadata/system/collections/oidc-providers.json"),
    ),
    // Kn-dev spec p6/10: the outside hosts a tenant's flows may call, and the APIs they call.
    (
        "collections/egress-hosts.json",
        include_str!("../../../metadata/system/collections/egress-hosts.json"),
    ),
    (
        "collections/apis.json",
        include_str!("../../../metadata/system/collections/apis.json"),
    ),
    // Kn-dev spec p10/16: vendor connectors, their requests and their inbound events.
    (
        "collections/connectors.json",
        include_str!("../../../metadata/system/collections/connectors.json"),
    ),
    (
        "collections/connector-requests.json",
        include_str!("../../../metadata/system/collections/connector-requests.json"),
    ),
    (
        "collections/connector-events.json",
        include_str!("../../../metadata/system/collections/connector-events.json"),
    ),
    // Kn-dev spec p10/13: notification channels, providers, categories, destinations, preferences and the inbox.
    (
        "collections/notification-channels.json",
        include_str!("../../../metadata/system/collections/notification-channels.json"),
    ),
    (
        "collections/channel-providers.json",
        include_str!("../../../metadata/system/collections/channel-providers.json"),
    ),
    (
        "collections/notification-categories.json",
        include_str!("../../../metadata/system/collections/notification-categories.json"),
    ),
    (
        "collections/notification-destinations.json",
        include_str!("../../../metadata/system/collections/notification-destinations.json"),
    ),
    (
        "collections/notification-preferences.json",
        include_str!("../../../metadata/system/collections/notification-preferences.json"),
    ),
    (
        "collections/notifications.json",
        include_str!("../../../metadata/system/collections/notifications.json"),
    ),
    (
        "collections/bulk-jobs.json",
        include_str!("../../../metadata/system/collections/bulk-jobs.json"),
    ),
    (
        "collections/bulk-job-results.json",
        include_str!("../../../metadata/system/collections/bulk-job-results.json"),
    ),
    // Kn-dev spec p6/12 C3, C9: the documents config types.
    (
        "collections/document-templates.json",
        include_str!("../../../metadata/system/collections/document-templates.json"),
    ),
    (
        "collections/document-assets.json",
        include_str!("../../../metadata/system/collections/document-assets.json"),
    ),
    // Kn-dev spec p6/17 R1: a PDF form a person fills and signs.
    (
        "collections/form-templates.json",
        include_str!("../../../metadata/system/collections/form-templates.json"),
    ),
    // Kn-dev spec p8/09 R1: named metrics.
    (
        "collections/metrics.json",
        include_str!("../../../metadata/system/collections/metrics.json"),
    ),
    // Kn-dev spec p11/02 A: saved reports, their folders, shares and runs.
    (
        "collections/reports.json",
        include_str!("../../../metadata/system/collections/reports.json"),
    ),
    (
        "collections/report-folders.json",
        include_str!("../../../metadata/system/collections/report-folders.json"),
    ),
    (
        "collections/report-shares.json",
        include_str!("../../../metadata/system/collections/report-shares.json"),
    ),
    (
        "collections/report-runs.json",
        include_str!("../../../metadata/system/collections/report-runs.json"),
    ),
    (
        "platform/tiers.json",
        include_str!("../../../metadata/system/platform/tiers.json"),
    ),
    (
        "platform/setting-definitions.json",
        include_str!("../../../metadata/system/platform/setting-definitions.json"),
    ),
    (
        "platform/setting-platform-values.json",
        include_str!("../../../metadata/system/platform/setting-platform-values.json"),
    ),
];

/// kn-core's version: the core package's when `package.json` names none.
pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The core package, parsed with the kernel.
pub fn core() -> Result<Package, Vec<String>> {
    Package::parse_system(CORE_FILES, &crate::kernel::collections(), CORE_VERSION)
}

/// The core package without its platform files, for tests that build a registry without
/// declaring core's platform resources (kn-core declares them, spec p1/04).
#[cfg(test)]
pub(crate) fn core_without_platform() -> Package {
    let files: Vec<(&str, &str)> = CORE_FILES
        .iter()
        .filter(|(path, _)| !path.starts_with("platform/"))
        .copied()
        .collect();
    match Package::parse(&files, &crate::kernel::collections(), CORE_VERSION) {
        Ok(package) => package,
        Err(problems) => panic!("{problems:?}"),
    }
}

#[cfg(test)]
mod tests;
