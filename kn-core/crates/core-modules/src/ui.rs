//! A version's UI bundle (spec p4/01 C6): its `ui-manifest.json` is kn-protocol's
//! `ui-bundle-manifest.v1` (spec p2/09a), whose `name` is the module id and `version` the module
//! version, and whose `files` pins each asset with an SRI `sha256-…`. [`check`] reads the assets to
//! fetch; their paths are relative to the UI manifest.

use std::sync::OnceLock;

use base64::Engine as _;
use serde_json::Value;

/// kn-protocol's `schemas/ui/ui-bundle-manifest.v1.schema.json`, vendored.
pub const SCHEMA: &str = include_str!("../../../schemas/ui/ui-bundle-manifest.v1.schema.json");

/// Why a UI bundle is refused (`422 INVALID_UI_BUNDLE` with `meta.problem`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Not JSON, or fails `ui-bundle-manifest.v1`.
    Document,
    /// `name` is not the module id.
    NameMismatch,
    /// `version` is not the module version.
    VersionMismatch,
    /// More files than `modules.ui.max-files`.
    TooManyFiles {
        /// The limit.
        limit: usize,
    },
    /// The bundle passes `modules.ui.max-bytes`.
    TooLarge {
        /// The limit.
        limit: usize,
    },
}

impl Problem {
    /// `meta.problem`.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Document => "DOCUMENT",
            Self::NameMismatch => "NAME_MISMATCH",
            Self::VersionMismatch => "VERSION_MISMATCH",
            Self::TooManyFiles { .. } => "TOO_MANY_FILES",
            Self::TooLarge { .. } => "TOO_LARGE",
        }
    }

    /// The detail.
    pub fn detail(&self) -> String {
        match self {
            Self::Document => "The UI manifest is not a ui-bundle-manifest.v1 document".to_owned(),
            Self::NameMismatch => "The UI bundle is named for another module".to_owned(),
            Self::VersionMismatch => "The UI bundle's version is not the module version".to_owned(),
            Self::TooManyFiles { limit } => format!("The UI bundle has more than {limit} files"),
            Self::TooLarge { limit } => format!("The UI bundle is larger than {limit} bytes"),
        }
    }
}

/// One asset the UI manifest pins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    /// Relative to the UI manifest.
    pub path: String,
    /// Lower-case hex SHA-256, from the SRI form.
    pub sha256: String,
}

fn validator() -> Option<&'static jsonschema::Validator> {
    static VALIDATOR: OnceLock<Option<jsonschema::Validator>> = OnceLock::new();
    VALIDATOR
        .get_or_init(|| {
            let schema: Value = serde_json::from_str(SCHEMA).ok()?;
            jsonschema::draft202012::options().build(&schema).ok()
        })
        .as_ref()
}

/// The hex digest of an SRI `sha256-<base64>`.
pub fn sri_hex(sri: &str) -> Option<String> {
    let encoded = sri.strip_prefix("sha256-")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
    (bytes.len() == 32).then(|| crate::hex(&bytes))
}

/// Checks the UI manifest of module `id` at `version` and returns its assets, sorted by path.
pub fn check(bytes: &[u8], id: &str, version: &str, max_files: usize) -> Result<Vec<Asset>, Problem> {
    let document: Value = serde_json::from_slice(bytes).map_err(|_| Problem::Document)?;
    let validator = validator().ok_or(Problem::Document)?;
    if !validator.is_valid(&document) {
        return Err(Problem::Document);
    }
    if document.get("name").and_then(Value::as_str) != Some(id) {
        return Err(Problem::NameMismatch);
    }
    if document.get("version").and_then(Value::as_str) != Some(version) {
        return Err(Problem::VersionMismatch);
    }
    let files = document
        .get("files")
        .and_then(Value::as_object)
        .ok_or(Problem::Document)?;
    if files.len() > max_files {
        return Err(Problem::TooManyFiles { limit: max_files });
    }
    let mut assets = Vec::with_capacity(files.len());
    for (path, sri) in files {
        let sha256 = sri.as_str().and_then(sri_hex).ok_or(Problem::Document)?;
        assets.push(Asset {
            path: path.clone(),
            sha256,
        });
    }
    assets.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(assets)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    fn manifest(name: &str, version: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "name": name,
            "version": version,
            "shared": {},
            "exposes": {"acc-x.widget": {"kind": "block", "file": "assets/w.js", "export": "Widget", "imports": []}},
            "files": {"assets/w.js": "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU="},
        }))
        .unwrap()
    }

    #[test]
    fn reads_the_assets_in_hex() {
        let assets = check(&manifest("acc-x", "1.0.0"), "acc-x", "1.0.0", 10).unwrap();
        assert_eq!(
            assets,
            [Asset {
                path: "assets/w.js".into(),
                sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
            }]
        );
    }

    #[test]
    fn names_versions_and_budgets_are_checked() {
        assert_eq!(
            check(&manifest("acc-y", "1.0.0"), "acc-x", "1.0.0", 10),
            Err(Problem::NameMismatch)
        );
        assert_eq!(
            check(&manifest("acc-x", "1.0.1"), "acc-x", "1.0.0", 10),
            Err(Problem::VersionMismatch)
        );
        assert_eq!(
            check(&manifest("acc-x", "1.0.0"), "acc-x", "1.0.0", 0),
            Err(Problem::TooManyFiles { limit: 0 })
        );
        assert_eq!(check(b"<html>", "acc-x", "1.0.0", 10), Err(Problem::Document));
        assert_eq!(check(b"{}", "acc-x", "1.0.0", 10), Err(Problem::Document));
    }
}
