//! Platform resources (spec p1/03 → Terms, Package format contract → Platform content; C33): a
//! platform table that platform content or a platform write path fills, declared in Rust by the
//! slice that creates the table. kn-core declares none in slice 03; slice p1/04 declares
//! `setting-definitions`, `setting-platform-values` and `tiers`.
//!
//! A platform file's records are written to the table generically: `id` (UUIDv7) on create,
//! one column per declared field (its `column`, or the snake_case of its name), `updated_at`
//! on every write. `created_at` is the table's default.

use std::fmt;

use serde_json::{Map, Value};

use crate::package::{CORE, Package};
use crate::spec::FieldSpec;

/// A resource's own checks of one package's platform-file records (package check 9), e.g. spec
/// p1/04's definition checks for `setting-definitions`. Each problem is one line.
pub type ResourceCheck = fn(package: &Package, records: &[Map<String, Value>]) -> Vec<String>;

/// One declared platform resource.
#[derive(Clone)]
pub struct PlatformResource {
    /// The resource name: a platform file's `resource`, the platform `ConfigChanged` subject
    /// token, a binding name (C21).
    pub name: String,
    /// The platform table (RLS on, no policy; spec p1/02 convention 4).
    pub table: String,
    /// The attributes that identify a record across installs (`key`, `code`).
    pub natural_key: Vec<String>,
    /// The attributes a platform file may set, typed by `field-types` keys.
    pub fields: Vec<FieldSpec>,
    /// The resource's own checks.
    pub check: Option<ResourceCheck>,
    /// A system-maintained field the loader sets to the owning package ([`owner_of`]); a
    /// platform file never carries it (spec p1/04: a definition's `owner`).
    pub owner_field: Option<String>,
    /// Fields of a platform file that name a row of another platform resource by its natural
    /// key (kn-dev spec p2/06: a tier value names its tier by code).
    pub lookups: Vec<PlatformLookup>,
}

/// A platform-file field that names a row of another platform resource by its natural key. The
/// loader stores that row's id in [`PlatformLookup::id_field`]; a record whose row does not
/// exist is skipped and reported (kn-dev spec p2/06 → Seed content).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformLookup {
    /// The file's field: the target's natural key (`tier`).
    pub field: String,
    /// The declared field that stores the target's id (`tierId`).
    pub id_field: String,
    /// The target resource (`tiers`).
    pub target: String,
}

/// The owner a package's platform content records: `core`, or `module:<id>`.
pub fn owner_of(package_key: &str) -> String {
    if package_key == CORE {
        CORE.to_owned()
    } else {
        format!("module:{package_key}")
    }
}

impl fmt::Debug for PlatformResource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformResource")
            .field("name", &self.name)
            .field("table", &self.table)
            .field("natural_key", &self.natural_key)
            .field("fields", &self.fields.len())
            .field("check", &self.check.is_some())
            .field("owner_field", &self.owner_field)
            .field("lookups", &self.lookups)
            .finish()
    }
}

impl PlatformResource {
    /// The field named `name`.
    pub fn field(&self, name: &str) -> Option<&FieldSpec> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// The natural key of `record`: its key values joined by `:`. `None` when one is missing
    /// or not a scalar.
    pub fn natural_key_of(&self, record: &Map<String, Value>) -> Option<String> {
        let mut parts = Vec::with_capacity(self.natural_key.len());
        for field in &self.natural_key {
            parts.push(match record.get(field)? {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => return None,
            });
        }
        Some(parts.join(":"))
    }
}
