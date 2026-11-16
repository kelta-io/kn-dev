//! The `ui` contributor (kn-dev spec p4/08 C14, C15, Annex D): whether a version's UI bundle fits
//! this platform's shell, checked in each install, upgrade and enable plan (enable reruns every
//! plan check, spec p4/03 C23). It writes nothing at apply: the component rows are package rows
//! (C13), and the UI manifest reads the install's status (C7).
//!
//! - A registered version with a `ui`: U1–U10 against its stored UI manifest, the package's
//!   `components` items and the running platform's module surface (`module-surface.json`, a link to
//!   kn-protocol's `ui/module-surface.json`). Each failure is `MODULE_UI_INVALID` at `/ui` with `meta.problem`.
//! - A version of either source with `components` items and no `ui`: U7.
//! - A tenant version with a `ui` (kn-dev spec p4/14 C17, Annex D): its UI runs isolated. While
//!   isolated UI is off the one blocker is `MODULE_UI_ISOLATION_UNAVAILABLE` at `/ui`; otherwise
//!   U1, U2, U6–U10 and I1–I5, each failure `MODULE_UI_INVALID`. U3–U5 do not apply: an isolated
//!   bundle shares nothing with the shell (I4). I5 keeps the module from being its own view
//!   author: a packaged `ui-views` or `ui-slot-assignments` row that places one of its blocks
//!   binds only literals and `$message`, and wires none of its events.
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
/// The blocker of a tenant version's UI while isolated UI is off (kn-dev spec p4/14 C2, C17).
pub const ISOLATION_UNAVAILABLE: &str = "MODULE_UI_ISOLATION_UNAVAILABLE";
/// The config type of a module's component descriptors.
pub const COMPONENTS: &str = "components";
/// The config type of views (I5).
pub const UI_VIEWS: &str = "ui-views";
/// The config type of slot assignments (I5).
pub const UI_SLOT_ASSIGNMENTS: &str = "ui-slot-assignments";
/// The bindings I5 refuses in a packaged row's props of the module's own block: every kind that
/// reads data the person can read (`$message` is the module's own copy).
pub const DATA_BINDINGS: [&str; 4] = ["$source", "$state", "$route", "$formula"];
/// The module surface (C12): kn-protocol's `ui/module-surface.json`, read in place through the link
/// `crates/core-modules/module-surface.json`.
pub const SURFACE: &str = include_str!("../../module-surface.json");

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
    /// Whether isolated UI is on (kn-dev spec p4/14 C2): read only for a tenant version.
    pub isolation: bool,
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
    let isolated = !input.registered;
    if isolated && !input.isolation {
        // Kn-dev spec p4/14 C2, C17: a tenant version's UI runs only isolated.
        out.blockers.push(Finding::at(
            ISOLATION_UNAVAILABLE,
            "This platform has no isolated origin for module screens",
            "/ui",
        ));
        return out;
    }
    let Some(document) = input.ui.and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok()) else {
        // A version's UI manifest passed its fetch's checks; one that is gone or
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
        // I1 (kn-dev spec p4/14): a frame cannot be a record action.
        if isolated && kind == "action" {
            out.blockers.push(invalid(
                "ISOLATED_KIND",
                format!("An isolated module exposes blocks only; {key} is an action"),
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
    // I4: an isolated bundle shares nothing with the shell, so U3–U5 do not apply.
    if isolated && !shared.is_empty() {
        let specifiers: Vec<&str> = shared.keys().map(String::as_str).collect();
        out.blockers.push(invalid(
            "ISOLATED_SHARED",
            format!(
                "An isolated bundle bundles every import; it shares {}",
                specifiers.join(", ")
            ),
            json!({"specifiers": specifiers}),
        ));
    }
    let shared = if isolated { &empty } else { shared };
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
        // I2, I3 (kn-dev spec p4/14): a frame is placed in views and slots, and holds no children.
        if isolated && action {
            out.blockers.push(invalid(
                "ISOLATED_PLACEMENT",
                format!("An isolated block is never a record action; {key} is placed as one"),
                json!({"key": key}),
            ));
        }
        if isolated
            && row
                .get("slots")
                .and_then(Value::as_array)
                .is_some_and(|slots| !slots.is_empty())
        {
            out.blockers.push(invalid(
                "ISOLATED_SLOTS",
                format!("An isolated block holds no component slots; {key} declares some"),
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
    // I5 (kn-dev spec p4/14): the module's own packaged rows bind no data into its blocks.
    if isolated {
        let blocks: BTreeSet<&str> = exposes
            .iter()
            .filter(|(_, e)| e.get("kind").and_then(Value::as_str) == Some("block"))
            .map(|(key, _)| key.as_str())
            .collect();
        out.blockers.extend(packaged_bindings(input.items, &blocks));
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

/// RFC 6901: `~` as `~0`, `/` as `~1`.
fn escape(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}

/// The pointer of each data binding inside `value` (at `at`): an object member named one of
/// [`DATA_BINDINGS`], at any depth.
fn data_bindings(value: &Value, at: &str, out: &mut Vec<String>) {
    match value {
        Value::Object(members) => {
            if members.keys().any(|k| DATA_BINDINGS.contains(&k.as_str())) {
                out.push(at.to_owned());
                return;
            }
            for (name, inner) in members {
                data_bindings(inner, &format!("{at}/{}", escape(name)), out);
            }
        }
        Value::Array(items) => {
            for (index, inner) in items.iter().enumerate() {
                data_bindings(inner, &format!("{at}/{index}"), out);
            }
        }
        _ => {}
    }
}

fn binding_finding(key: &str, kind: &str, name: &str, pointer: &str) -> Finding {
    invalid(
        "ISOLATED_BINDING",
        format!("The packaged {kind} {name} binds data into or wires an event of the isolated block {key}"),
        json!({"key": key, "type": kind, "name": name, "pointer": pointer}),
    )
}

/// Walks a view's node tree for nodes of one of `blocks`.
fn view_nodes(node: &Value, at: &str, blocks: &BTreeSet<&str>, name: &str, out: &mut Vec<Finding>) {
    let Some(members) = node.as_object() else {
        return;
    };
    if let Some(key) = members
        .get("type")
        .and_then(Value::as_str)
        .filter(|k| blocks.contains(k))
    {
        let mut found = Vec::new();
        if let Some(props) = members.get("props") {
            data_bindings(props, &format!("{at}/props"), &mut found);
        }
        if let Some(events) = members.get("events").and_then(Value::as_object) {
            found.extend(events.keys().map(|event| format!("{at}/events/{}", escape(event))));
        }
        out.extend(
            found
                .iter()
                .map(|pointer| binding_finding(key, UI_VIEWS, name, pointer)),
        );
    }
    if let Some(slots) = members.get("slots").and_then(Value::as_object) {
        for (slot, nodes) in slots {
            for (index, child) in nodes.as_array().into_iter().flatten().enumerate() {
                view_nodes(
                    child,
                    &format!("{at}/slots/{}/{index}", escape(slot)),
                    blocks,
                    name,
                    out,
                );
            }
        }
    }
}

/// I5: each packaged `ui-views` and `ui-slot-assignments` row that places one of `blocks` with a
/// data binding in its props or an event wired.
pub fn packaged_bindings(items: &Items, blocks: &BTreeSet<&str>) -> Vec<Finding> {
    let mut out = Vec::new();
    for (node, row) in &items.items {
        let name = row.get("name").and_then(Value::as_str).unwrap_or(node.key.as_str());
        match node.kind.as_str() {
            UI_VIEWS => {
                let nodes = row
                    .get("definition")
                    .and_then(|d| d.get("nodes"))
                    .and_then(Value::as_array);
                for (index, child) in nodes.into_iter().flatten().enumerate() {
                    view_nodes(child, &format!("/definition/nodes/{index}"), blocks, name, &mut out);
                }
            }
            UI_SLOT_ASSIGNMENTS => {
                let Some(target) = row.get("target") else { continue };
                let is_block = target.get("kind").and_then(Value::as_str) == Some("component")
                    && target
                        .get("ref")
                        .and_then(Value::as_str)
                        .is_some_and(|k| blocks.contains(k));
                if !is_block {
                    continue;
                }
                let key = target.get("ref").and_then(Value::as_str).unwrap_or_default();
                let mut found = Vec::new();
                if let Some(params) = target.get("params") {
                    data_bindings(params, "/target/params", &mut found);
                }
                out.extend(
                    found
                        .iter()
                        .map(|pointer| binding_finding(key, UI_SLOT_ASSIGNMENTS, name, pointer)),
                );
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests;
