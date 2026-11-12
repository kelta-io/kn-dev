//! The package document (spec p4/01 C8): `{"formatVersion": 1, "files": [{"path", "content"}]}`,
//! kn-protocol `schemas/module/package-document.v1.schema.json`. A file is a tree file of the package
//! layout of spec p1/03. [`check`] parses it with the package loader's structural check
//! ([`core_model::Package::parse`], check 1); the edge's files ([`EDGE_FILES`]) are kept aside, as
//! the loader keeps them out of a package's metadata. Checks against a tenant are p4/03's plan.

use std::collections::BTreeSet;

use core_model::Package;
use core_model::package::EDGE_FILES;
use serde::Deserialize;

use crate::manifest::Tier;
use crate::module_settings;

/// The document's format version.
pub const FORMAT_VERSION: u64 = 1;

/// The longest tree path.
pub const MAX_PATH: usize = 4096;

/// The route policies file: platform content (C8).
const ROUTE_POLICIES: &str = "route-policies.cedar";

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
    /// A `tenant`-tier package holds platform content.
    PlatformContent {
        /// The tree file.
        entry: String,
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
            Self::TooManyFiles { .. } => "TOO_MANY_FILES",
        }
    }

    /// `meta.entry`, when one tree file is at fault.
    pub fn entry(&self) -> Option<&str> {
        match self {
            Self::Structure { entry, .. } => entry.as_deref(),
            Self::PlatformContent { entry } => Some(entry),
            _ => None,
        }
    }

    /// The detail.
    pub fn detail(&self) -> String {
        match self {
            Self::Document(detail) => format!("The package is not a package document: {detail}"),
            Self::Structure { detail, .. } => format!("The package fails its structural check: {detail}"),
            Self::IdMismatch => "The package's package.json names another module".to_owned(),
            Self::PlatformContent { .. } => "A tenant module's package cannot hold platform content".to_owned(),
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
    /// The metadata package (every file but [`EDGE_FILES`]).
    pub package: Package,
}

impl Checked {
    /// The edge file `name` ([`EDGE_FILES`]), if the package has it.
    pub fn edge_file(&self, name: &str) -> Option<&str> {
        self.files
            .iter()
            .find(|file| file.path == name)
            .map(|file| file.content.as_str())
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

/// Checks the package document of module `id` at `version` and `tier` (C8): the document, check 1,
/// `package.json`'s id, and no platform content in a `tenant` package.
pub fn check(bytes: &[u8], id: &str, version: &str, tier: Tier, max_files: usize) -> Result<Checked, Problem> {
    let files = parse_document(bytes, max_files)?;
    if tier == Tier::Tenant
        && let Some(file) = files
            .iter()
            .find(|file| file.path.starts_with("platform/") || file.path == ROUTE_POLICIES)
    {
        return Err(Problem::PlatformContent {
            entry: file.path.clone(),
        });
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
        .filter(|file| !EDGE_FILES.contains(&file.path.as_str()) && file.path != module_settings::FILE)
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
    Ok(Checked { files, package })
}

#[cfg(test)]
mod tests;
