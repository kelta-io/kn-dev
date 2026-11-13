//! The `ui` contributor (kn-dev spec p4/08 C14, C15, Annex D): whether a version's UI bundle fits
//! this platform's shell, checked in each install, upgrade and enable plan (enable reruns every
//! plan check, spec p4/03 C23). It writes nothing at apply: the component rows are package rows
//! (C13), and the UI manifest reads the install's status (C7).
//!
//! - A registered version with a `ui`: U1–U10 against its stored UI manifest, the package's
//!   `components` items and the running platform's module surface (`schemas/ui/module-surface.json`,
//!   vendored from kn-protocol). Each failure is `MODULE_UI_INVALID` at `/ui` with `meta.problem`.
//! - A version of either source with `components` items and no `ui`: U7.
//! - A tenant version with a `ui`: `MODULE_CAPABILITY_UNSUPPORTED` at `/ui` alone (C1). Slice
//!   p4/14 replaces this branch.
//!
//! The checks never run at fetch: whether a bundle fits is known only at install, since a platform
//! upgrade can change the surface.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use serde_json::{Value, json};

use crate::contributors::Planned;
use crate::fetch::Kind;
use crate::installs::Finding;
use crate::plan::Items;
use crate::settings;
use crate::store::FileEntry;

/// The blocker of a bundle that does not fit.
pub const INVALID: &str = "MODULE_UI_INVALID";
/// The config type of a module's component descriptors.
pub const COMPONENTS: &str = "components";
/// The vendored module surface (C12).
pub const SURFACE: &str = include_str!("../../../../schemas/ui/module-surface.json");

/// One specifier of the module surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Specifier {
    /// The contract version.
    pub version: semver::Version,
    /// The names a bundle may import.
    pub exports: BTreeSet<String>,
}

/// The module surface: what a module bundle may import, by specifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Surface {
    /// By specifier.
    pub specifiers: BTreeMap<String, Specifier>,
}

impl Surface {
    /// The surface of a `module-surface.json` document; `None` when it does not parse.
    pub fn parse(text: &str) -> Option<Self> {
        let document: Value = serde_json::from_str(text).ok()?;
        let mut specifiers = BTreeMap::new();
        for (name, entry) in document.get("specifiers")?.as_object()? {
            let version = semver::Version::parse(entry.get("version")?.as_str()?).ok()?;
            let exports = entry
                .get("exports")?
                .as_array()?
                .iter()
                .map(|name| name.as_str().map(str::to_owned))
                .collect::<Option<BTreeSet<_>>>()?;
            specifiers.insert(name.clone(), Specifier { version, exports });
        }
        Some(Self { specifiers })
    }

    /// The running platform's surface: the vendored file.
    pub fn platform() -> &'static Self {
        static SURFACE_OF: OnceLock<Surface> = OnceLock::new();
        SURFACE_OF.get_or_init(|| {
            Surface::parse(SURFACE).unwrap_or(Surface {
                specifiers: BTreeMap::new(),
            })
        })
    }
}

/// Whether the surface's `version` satisfies a manifest `range` (`^x.y`, `^x.y.z` or an exact
/// `x.y.z`, with semver caret rules).
pub fn satisfies(range: &str, version: &semver::Version) -> bool {
    let requirement = if range.starts_with('^') {
        range.to_owned()
    } else {
        format!("={range}")
    };
    semver::VersionReq::parse(&requirement).is_ok_and(|req| req.matches(version))
}

/// The `modules.ui.*` bounds U10 reads at their current values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    /// `modules.ui.max-file-bytes`.
    pub file_bytes: u64,
    /// `modules.ui.max-bytes`.
    pub bytes: u64,
    /// `modules.ui.max-files`.
    pub files: usize,
}

impl Budget {
    /// The platform's current values.
    pub fn read(platform: &kn_settings::View) -> Self {
        let limits = settings::Limits::read(platform, platform);
        Self {
            file_bytes: limits.ui_file_bytes as u64,
            bytes: limits.ui_bytes as u64,
            files: limits.ui_files,
        }
    }
}

/// What the contributor reads of one version.
#[derive(Clone, Copy, Debug)]
pub struct Input<'a> {
    /// The module.
    pub module_id: &'a str,
    /// The version's manifest.
    pub manifest: &'a Value,
    /// Whether it is a registry (platform-partition) version.
    pub registered: bool,
    /// Its stored UI manifest, when it has a `ui`.
    pub ui: Option<&'a [u8]>,
    /// Its stored files, for U10.
    pub files: &'a [FileEntry],
    /// The package's items (C13).
    pub items: &'a Items,
    /// The bounds of U10.
    pub budget: Budget,
    /// The module surface.
    pub surface: &'a Surface,
}

fn invalid(problem: &str, detail: String, members: Value) -> Finding {
    let mut meta = json!({"problem": problem});
    if let (Some(meta), Value::Object(members)) = (meta.as_object_mut(), members) {
        meta.extend(members);
    }
    Finding::at(INVALID, detail, "/ui").with_meta(meta)
}

/// A component key under `<moduleId>.` on the component key grammar.
fn key_ok(key: &str, module_id: &str) -> bool {
    let Some(rest) = key.strip_prefix(module_id).and_then(|rest| rest.strip_prefix('.')) else {
        return false;
    };
    !rest.is_empty()
        && rest.split('.').all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// The plan's blockers for `input` (Annex D).
pub fn plan(input: &Input<'_>) -> Planned {
    let mut out = Planned::default();
    let components: BTreeMap<&str, (&serde_json::Map<String, Value>, &str)> = input
        .items
        .items
        .iter()
        .filter(|(node, _)| node.kind == COMPONENTS)
        .map(|(node, row)| {
            let file = input.items.files.get(node).map(String::as_str).unwrap_or_default();
            (node.key.as_str(), (row, file))
        })
        .collect();
    let has_ui = !matches!(input.manifest.get("ui"), None | Some(Value::Null));
    if !has_ui {
        // U7: components without a bundle that ships them.
        for (key, (_, file)) in &components {
            out.blockers.push(invalid(
                "EXPOSE_MISSING",
                format!("The package describes {key}, but the version has no ui"),
                json!({"key": key, "file": file}),
            ));
        }
        return out;
    }
    if !input.registered {
        // C1: a tenant version's UI runs isolated, slice p4/14.
        out.blockers.push(Finding::at(
            "MODULE_CAPABILITY_UNSUPPORTED",
            "This platform does not run a tenant version's ui yet (slice p4/14)",
            "/ui",
        ));
        return out;
    }
    let Some(document) = input.ui.and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok()) else {
        // A registered version's UI manifest passed its fetch's checks; one that is gone or
        // unreadable has nothing to check against, so the bundle cannot load.
        out.blockers.push(invalid(
            "EXPOSE_MISSING",
            "The version's stored UI manifest cannot be read".to_owned(),
            json!({}),
        ));
        return out;
    };
    let empty = serde_json::Map::new();
    let exposes = document.get("exposes").and_then(Value::as_object).unwrap_or(&empty);
    for (key, expose) in exposes {
        let kind = expose.get("kind").and_then(Value::as_str).unwrap_or_default();
        // U1
        if matches!(kind, "page" | "chrome") {
            out.blockers.push(invalid(
                "EXPOSE_KIND",
                format!("A module bundle exposes only blocks and actions; {key} is a {kind}"),
                json!({"key": key}),
            ));
        }
        // U2
        if !key_ok(key, input.module_id) {
            out.blockers.push(invalid(
                "EXPOSE_KEY",
                format!(
                    "An expose key starts {}. and is a component key; {key} is not",
                    input.module_id
                ),
                json!({"key": key}),
            ));
        }
        // U6
        if !components.contains_key(key.as_str()) {
            out.blockers.push(invalid(
                "DESCRIPTOR_MISSING",
                format!("{key} has no components item in the package"),
                json!({"key": key}),
            ));
        }
    }
    let shared = document.get("shared").and_then(Value::as_object).unwrap_or(&empty);
    for (specifier, entry) in shared {
        // U3
        let Some(offered) = input.surface.specifiers.get(specifier) else {
            out.blockers.push(invalid(
                "SHARED_SPECIFIER",
                format!("{specifier} is not on the module surface"),
                json!({"specifier": specifier}),
            ));
            continue;
        };
        // U4
        let names: Vec<&str> = entry
            .get("imports")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|name| !offered.exports.contains(*name))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if !names.is_empty() {
            out.blockers.push(invalid(
                "SHARED_NAME",
                format!("{specifier} does not export {}", names.join(", ")),
                json!({"specifier": specifier, "names": names}),
            ));
        }
        // U5
        let range = entry.get("range").and_then(Value::as_str).unwrap_or_default();
        if !satisfies(range, &offered.version) {
            out.blockers.push(invalid(
                "SHARED_RANGE",
                format!("{specifier} is {} here, outside {range}", offered.version),
                json!({"specifier": specifier, "range": range, "surfaceVersion": offered.version.to_string()}),
            ));
        }
    }
    for (key, (row, file)) in &components {
        let expose = exposes.get(*key);
        // U7
        if expose.is_none() {
            out.blockers.push(invalid(
                "EXPOSE_MISSING",
                format!("The bundle exposes no {key}"),
                json!({"key": key, "file": file}),
            ));
        }
        // U8 (C14)
        let placements: Vec<&str> = row
            .get("placements")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let action = placements.contains(&"record-action");
        let fits_kind = match expose.and_then(|e| e.get("kind")).and_then(Value::as_str) {
            Some("block") => placements.iter().any(|p| matches!(*p, "view" | "slot")) && !action,
            Some("action") => action,
            _ => true,
        };
        let placement_ok = !placements.is_empty()
            && placements
                .iter()
                .all(|p| matches!(*p, "view" | "slot" | "record-action"))
            && (!action || placements.len() == 1)
            && fits_kind;
        if !placement_ok {
            out.blockers.push(invalid(
                "PLACEMENT",
                format!(
                    "{key}'s placements are view or slot for a block, record-action alone for an action, never route"
                ),
                json!({"key": key}),
            ));
        }
        // U9
        let code = |field: &str| !matches!(row.get(field), None | Some(Value::Null));
        if code("codeExport") || code("bundle") {
            out.blockers.push(invalid(
                "DESCRIPTOR_CODE",
                format!("A module component is loaded by key: {key}'s codeExport and bundle are null"),
                json!({"key": key}),
            ));
        }
    }
    // U10: the bounds at their current values (one lowered after the fetch).
    let ui_files: Vec<&FileEntry> = input
        .files
        .iter()
        .filter(|f| matches!(f.kind, Kind::UiManifest | Kind::UiAsset))
        .collect();
    let listed = document
        .get("files")
        .and_then(Value::as_object)
        .map_or(0, serde_json::Map::len);
    let total: u64 = ui_files.iter().map(|f| f.bytes).sum();
    let over = [
        (listed > input.budget.files, settings::UI_MAX_FILES),
        (
            ui_files.iter().any(|f| f.bytes > input.budget.file_bytes),
            settings::UI_MAX_FILE_BYTES,
        ),
        (total > input.budget.bytes, settings::UI_MAX_BYTES),
    ];
    for (exceeded, limit) in over {
        if exceeded {
            out.blockers.push(invalid(
                "BUNDLE_BUDGET",
                format!("The bundle exceeds {limit}"),
                json!({"limit": limit}),
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests;
