//! A tenant's installs of module versions (kn-dev spec p4/03): the `tenant_module` tables
//! ([`store`]), the grants a version declares and the bound the consenting admin sets on them
//! ([`grants`]), the plan, apply and `enabled` routes ([`api`]) and the lifecycle notices
//! ([`notices`]). The plan's computation is [`crate::plan`], the uninstall's removal fixed point
//! [`crate::uninstall`], the derived status [`crate::status`].

pub mod api;
pub mod grants;
pub mod notices;
pub mod store;

use serde::Serialize;
use serde_json::{Value, json};

/// The install resource type (Annex A).
pub const TYPE: &str = "tenant-modules";
/// The plan resource type (Annex B).
pub const PLANS: &str = "tenant-module-plans";
/// The apply resource type (Annex A).
pub const APPLIES: &str = "tenant-module-applies";
/// The lifecycle notice job's kind (C22).
pub const NOTICE_KIND: &str = "modules.lifecycle-notice";
/// The catalog of permissions.
pub const PERMISSIONS: &str = "permissions";
/// The tenant's collections.
pub const COLLECTIONS: &str = "collections";
/// The tenant's fields.
pub const FIELDS: &str = "fields";

/// The caller-bound blocker (C9), never in a digest (C13).
pub const CONSENT_EXCEEDS_CALLER: &str = "CONSENT_EXCEEDS_CALLER";

/// A plan's blocker or warning (Annex B): `{code, detail, pointer?, meta?}`. A finding about the
/// manifest points into it; one about a package row names it in `meta` (C5).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Finding {
    /// The error code.
    pub code: &'static str,
    /// What is wrong, for a person.
    pub detail: String,
    /// A JSON pointer into the manifest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pointer: Option<String>,
    /// The row or value it is about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

impl Finding {
    /// A finding with no pointer.
    pub fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
            pointer: None,
            meta: None,
        }
    }

    /// A finding at `pointer` into the manifest.
    pub fn at(code: &'static str, detail: impl Into<String>, pointer: &str) -> Self {
        Self {
            pointer: Some(pointer.to_owned()),
            ..Self::new(code, detail)
        }
    }

    /// The finding with `meta`.
    #[must_use]
    pub fn with_meta(mut self, meta: Value) -> Self {
        self.meta = Some(meta);
        self
    }

    /// A caller-bound blocker, which differs per caller and stays out of the digest (C13): what
    /// they may not consent to, and a report checked as them (kn-dev spec p11/07 R19).
    pub fn caller_bound(&self) -> bool {
        self.code == CONSENT_EXCEEDS_CALLER || self.code == crate::package_reports::MODULE_REPORT_INVALID
    }

    /// Its JSON form.
    pub fn to_json(&self) -> Value {
        let mut out = json!({"code": self.code, "detail": self.detail});
        if let Some(pointer) = &self.pointer {
            out["pointer"] = json!(pointer);
        }
        if let Some(meta) = &self.meta {
            out["meta"] = meta.clone();
        }
        out
    }
}
