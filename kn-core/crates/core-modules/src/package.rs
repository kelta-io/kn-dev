//! The package document (spec p4/01 C8): `{"formatVersion": 1, "files": [{"path", "content"}]}`,
//! kn-protocol `schemas/module/package-document.v1.schema.json`. A file is a tree file of the package
//! layout of spec p1/03. [`check`] parses it with the package loader's structural check
//! ([`core_model::Package::parse`], check 1); the edge's files ([`EDGE_FILES`]) and the module
//! host's ([`MODULE_FILES`]) are kept aside, as the loader keeps them out of a package's metadata.
//! Checks against a tenant are p4/03's plan.
//!
//! Spec p4/06 C2 splits the two kinds of file by where a version comes from. The edge's files are
//! the distribution's: only `kn migrate` reads them, from the seed, so a fetched or registered
//! version that holds one is refused whatever its tier. `module-routes.json` is an installed
//! module's: it must pass `kn_routes::module::check`, and a distribution version holds none.

use std::collections::BTreeSet;

use core_model::Package;
use core_model::package::{EDGE_FILES, MODULE_FILES};
use kn_routes::module::{self, ModuleRoutesFile};
use serde::Deserialize;

use crate::manifest::{Source, Tier};
use crate::module_settings;

/// The document's format version.
pub const FORMAT_VERSION: u64 = 1;

/// The longest tree path.
pub const MAX_PATH: usize = 4096;

/// The route policies file: platform content (C8).
const ROUTE_POLICIES: &str = "route-policies.cedar";

/// A module version's routes file (spec p4/06 C1).
pub const MODULE_ROUTES: &str = module::FILE_NAME;

/// The package file of `components` rows (kn-dev spec p4/16 C5): no module writes one. A tenant
/// or registered version's file is the plan's blocker `PACKAGE_TYPE_NOT_ALLOWED` (the type has no
/// `moduleWrite`); the distribution seed refuses it ([`crate::seed::check`]).
pub const COMPONENTS_FILE: &str = "records/components.json";

/// The detail of a routes file in a version without a base URL (spec p4/06 C2).
pub const ROUTES_NEED_BASE_URL: &str = "Routes need a base URL";

/// Why a package document is refused (`422 INVALID_PACKAGE` with `meta.problem`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Not a package document.
    Document(String),
    /// The loader's check 1 failed; `entry` names the tree file at fault when one is.
    Structure {
        /// The tree file.
        entry: Option<String>,
        /// The loader's problem.
        detail: String,
    },
    /// `package.json`'s `id` is not the manifest's.
    IdMismatch,
    /// A `tenant`-tier package holds platform content, or a fetched or registered version of any
    /// tier holds one of the edge's files (spec p4/06 C2).
    PlatformContent {
        /// The tree file.
        entry: String,
    },
    /// `module-routes.json` fails its checks, is in a version without a base URL, or is in a
    /// distribution version (spec p4/06 C2).
    Routes {
        /// The JSON pointer into `module-routes.json`, when one entry is at fault.
        pointer: Option<String>,
        /// The check that entry fails (`meta.constraint`).
        constraint: Option<&'static str>,
        /// The check's detail.
        detail: String,
    },
    /// More files than `modules.package.max-files`.
    TooManyFiles {
        /// The limit.
        limit: usize,
    },
}

impl Problem {
    /// `meta.problem`.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Document(_) => "DOCUMENT",
            Self::Structure { .. } => "STRUCTURE",
            Self::IdMismatch => "ID_MISMATCH",
            Self::PlatformContent { .. } => "PLATFORM_CONTENT_NOT_ALLOWED",
            Self::Routes { .. } => "ROUTES",
            Self::TooManyFiles { .. } => "TOO_MANY_FILES",
        }
    }

    /// `meta.entry`, when one tree file is at fault.
    pub fn entry(&self) -> Option<&str> {
        match self {
            Self::Structure { entry, .. } => entry.as_deref(),
            Self::PlatformContent { entry } => Some(entry),
            Self::Routes { .. } => Some(MODULE_ROUTES),
            _ => None,
        }
    }

    /// `meta.constraint`: the check a `module-routes.json` entry fails.
    pub fn constraint(&self) -> Option<&'static str> {
        match self {
            Self::Routes { constraint, .. } => *constraint,
            _ => None,
        }
    }

    /// `meta.pointer`: into `module-routes.json`, when one of its entries is at fault.
    pub fn pointer(&self) -> Option<&str> {
        match self {
            Self::Routes { pointer, .. } => pointer.as_deref(),
            _ => None,
        }
    }

    /// The detail.
    pub fn detail(&self) -> String {
        match self {
            Self::Document(detail) => format!("The package is not a package document: {detail}"),
            Self::Structure { detail, .. } => format!("The package fails its structural check: {detail}"),
            Self::IdMismatch => "The package's package.json names another module".to_owned(),
            Self::PlatformContent { .. } => "A module's package cannot hold platform content".to_owned(),
            Self::Routes { detail, .. } => detail.clone(),
            Self::TooManyFiles { limit } => format!("The package has more than {limit} files"),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Document {
    format_version: u64,
    files: Vec<TreeFile>,
}

/// One tree file of the document.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TreeFile {
    /// Relative to the package root.
    pub path: String,
    /// The file's text.
    pub content: String,
}

/// A checked package document.
#[derive(Clone, Debug)]
pub struct Checked {
    /// The tree files, as the document lists them.
    pub files: Vec<TreeFile>,
    /// The metadata package (every file but [`EDGE_FILES`] and [`MODULE_FILES`]).
    pub package: Package,
    /// The checked `module-routes.json` (spec p4/06 C1), when the package has one.
    pub routes: Option<ModuleRoutesFile>,
}

impl Checked {
    /// The edge file `name` ([`EDGE_FILES`]), if the package has it.
    pub fn edge_file(&self, name: &str) -> Option<&str> {
        self.files
            .iter()
            .find(|file| file.path == name)
            .map(|file| file.content.as_str())
    }

    /// The names of the permissions its `records/permissions.json` declares (kn-dev spec p5/16
    /// C1: a direct action's permission is one of them).
    pub fn permission_names(&self) -> BTreeSet<String> {
        self.files
            .iter()
            .filter(|file| file.path == format!("records/{}.json", crate::installs::PERMISSIONS))
            .filter_map(|file| serde_json::from_str::<serde_json::Value>(&file.content).ok())
            .filter_map(|document| document.get("records").and_then(serde_json::Value::as_array).cloned())
            .flatten()
            .filter_map(|row| row.get("name").and_then(serde_json::Value::as_str).map(str::to_owned))
            .collect()
    }
}

fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH
        && !path.starts_with('/')
        && !path.contains('\\')
        && path
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

/// The tree files of a package document, or why it is none.
pub fn parse_document(bytes: &[u8], max_files: usize) -> Result<Vec<TreeFile>, Problem> {
    let document: Document = serde_json::from_slice(bytes)
        .map_err(|e| Problem::Document(format!("line {} column {}", e.line(), e.column())))?;
    if document.format_version != FORMAT_VERSION {
        return Err(Problem::Document(format!("formatVersion is not {FORMAT_VERSION}")));
    }
    if document.files.len() > max_files {
        return Err(Problem::TooManyFiles { limit: max_files });
    }
    let mut seen = BTreeSet::new();
    for file in &document.files {
        if !valid_path(&file.path) {
            return Err(Problem::Document("a file path is not a relative tree path".to_owned()));
        }
        if !seen.insert(file.path.as_str()) {
            return Err(Problem::Document("two files have the same path".to_owned()));
        }
    }
    Ok(document.files)
}

/// The checked `module-routes.json` of `files`, if they hold one: `ROUTES` at the first problem's
/// pointer (spec p4/06 C2).
pub fn module_routes(files: &[TreeFile]) -> Result<Option<ModuleRoutesFile>, Problem> {
    let Some(file) = files.iter().find(|file| file.path == MODULE_ROUTES) else {
        return Ok(None);
    };
    module::check(file.content.as_bytes()).map(Some).map_err(|problems| {
        let first = problems.into_iter().next();
        Problem::Routes {
            pointer: first.as_ref().map(|p| p.pointer.clone()),
            constraint: first.as_ref().map(|p| p.constraint),
            detail: first.map_or_else(
                || "module-routes.json fails its checks".to_owned(),
                |p| format!("module-routes.json fails its checks: {}", p.detail),
            ),
        }
    })
}

/// Kn-dev spec p9/06 R44: a fetched or registered version's module is out of the tree table
/// (only a reviewed in-tree module joins its enforcing owners), so its route may not say `reach`.
pub const TREE_REACH_NOT_ENFORCED: &str = "treeReachNotEnforced";

/// Kn-dev spec p9/06 R46: a fetched or registered version's `self` route must act for its caller.
pub const TREE_NEEDS_ACTS_FOR: &str = "treeNeedsActsFor";

/// Kn-dev spec p9/06 R44, R46: the tree rules of a fetched or registered version's routes, in the
/// file's order: `reach` is [`TREE_REACH_NOT_ENFORCED`], a `self` route without `actsFor: caller`
/// [`TREE_NEEDS_ACTS_FOR`], each `ROUTES` at the entry's `tree`. A seeded version's routes are
/// in-tree: the tree table decides for them.
fn tree_problem(file: &ModuleRoutesFile) -> Result<(), Problem> {
    use kn_routes::tree::Scope;
    for (n, route) in file.routes.iter().enumerate() {
        let refused = match route.tree {
            Some(Scope::Reach) => Some((
                TREE_REACH_NOT_ENFORCED,
                "a module out of the tree table cannot declare reach: only self, root-only or public",
            )),
            Some(Scope::Own) if !route.acts_for => Some((
                TREE_NEEDS_ACTS_FOR,
                "a self route acts for its caller (actsFor: caller), so the platform decides the caller's reach",
            )),
            _ => None,
        };
        if let Some((constraint, detail)) = refused {
            return Err(Problem::Routes {
                pointer: Some(format!("/routes/{n}/tree")),
                constraint: Some(constraint),
                detail: format!("module-routes.json fails its checks: {detail}"),
            });
        }
    }
    Ok(())
}

/// The one platform file a seeded `tenant`-tier version may hold (kn-dev spec p8/21 C3).
pub const SEEDED_PLATFORM_SETTINGS: &str = "platform/setting-definitions.json";

/// Checks the package document of module `id` at `version` and `tier`, come from `source` (C8;
/// spec p4/06 C2): the document, check 1, `package.json`'s id, no platform content in a `tenant`
/// package, none of the edge's files outside the distribution's seed, and `module-routes.json`:
/// checked in a fetched or registered version, refused in a seeded one.
pub fn check(
    bytes: &[u8],
    id: &str,
    version: &str,
    tier: Tier,
    source: Source,
    max_files: usize,
) -> Result<Checked, Problem> {
    let files = parse_document(bytes, max_files)?;
    // Kn-dev spec p8/21 C3: a seeded tenant-tier version may still define its own platform
    // settings; the distribution's seed writes them as the platform, never a tenant's fetch.
    let seeded_settings = |file: &TreeFile| source == Source::Seed && file.path == SEEDED_PLATFORM_SETTINGS;
    let platform = |file: &&TreeFile| {
        (tier == Tier::Tenant
            && ((file.path.starts_with("platform/") && !seeded_settings(file)) || file.path == ROUTE_POLICIES))
            || (source != Source::Seed && EDGE_FILES.contains(&file.path.as_str()))
    };
    if let Some(file) = files.iter().find(platform) {
        return Err(Problem::PlatformContent {
            entry: file.path.clone(),
        });
    }
    // Kn-dev spec p5/17 C20: a seeded version's routes are checked here like any other; whether
    // its version may hold them (a native platform version, every route `required` `http`) is the
    // seed's check, which reads the manifest ([`crate::seed::check`]).
    let routes = module_routes(&files)?;
    if source != Source::Seed
        && let Some(routes) = &routes
    {
        tree_problem(routes)?;
    }
    // Kn-dev spec p4/04 C19: the module's setting definitions are no metadata document either;
    // the settings size limit is the plan's (a platform setting may change after the fetch).
    if let Some(file) = files.iter().find(|file| file.path == module_settings::FILE) {
        module_settings::parse(&file.content, usize::MAX).map_err(|problem| Problem::Structure {
            entry: Some(file.path.clone()),
            detail: format!("{}: {}", file.path, problem.detail),
        })?;
    }
    let metadata: Vec<(&str, &str)> = files
        .iter()
        .filter(|file| {
            !EDGE_FILES.contains(&file.path.as_str())
                && !MODULE_FILES.contains(&file.path.as_str())
                && file.path != module_settings::FILE
        })
        .map(|file| (file.path.as_str(), file.content.as_str()))
        .collect();
    let package = Package::parse(&metadata, &[], version).map_err(|problems| {
        let first = problems.into_iter().next().unwrap_or_default();
        let entry = files
            .iter()
            .map(|file| file.path.as_str())
            .find(|path| first.starts_with(&format!("{path}:")))
            .map(str::to_owned);
        Problem::Structure { entry, detail: first }
    })?;
    if package.key() != id {
        return Err(Problem::IdMismatch);
    }
    // Kn-dev spec p5/13 C24: `nativeWrite` is core's own package's, never a module's.
    if let Some(spec) = package.collections.iter().find(|spec| spec.native_write.is_some()) {
        return Err(Problem::Structure {
            entry: Some(format!("collections/{}.json", spec.name)),
            detail: format!(
                "collections/{}.json: nativeWrite is declared by core's own package only",
                spec.name
            ),
        });
    }
    // Kn-dev spec p9/05 R26: a system collection's `treeScope` is core's own package's; a
    // module's collections take theirs from the `collections` row, as every user collection.
    if let Some(spec) = package.collections.iter().find(|spec| spec.tree_scope.is_some()) {
        return Err(Problem::Structure {
            entry: Some(format!("collections/{}.json", spec.name)),
            detail: format!(
                "collections/{}.json: treeScope is declared by core's own package only",
                spec.name
            ),
        });
    }
    Ok(Checked { files, package, routes })
}

#[cfg(test)]
mod tests;
