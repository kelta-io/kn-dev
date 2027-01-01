//! The view definition validator (spec p2/29 → Definition, bindings and catalog integration;
//! typed local state; control reads). Pure: it reads no database and owns no I/O. A save and
//! `POST /api/ui-view-validations` call [`validate`] with the same inputs, so they cannot
//! disagree, and kn-protocol's `view-corpus.v1.json` keeps it in step with `view.v1`.
//!
//! Every problem is one [`Diagnostic`] with a stable code and a JSON pointer rooted at the
//! definition. Cross-references (a state, source, action, route or adapter not found) are
//! warnings on a draft and errors on publish; structure, security forms and cycles are errors
//! in both.

mod binding;
mod catalog;
mod chrome;
mod definition;
mod graph;
pub mod icons;
mod interval_tree;
mod metadata;
mod params;
mod paths;
pub mod pattern;
pub mod portability;
mod props;
mod record;
pub mod relative;
mod state;
mod value;
pub mod value_format;

pub use catalog::{Catalog, CollectionField, Descriptor, Metric, ModuleRoute, Reported, Slot};
pub use chrome::{CHROME_VIEW, OUTLET, outlet_problem};
pub use definition::{
    Area, FLOW_ADAPTER, FLOW_LAUNCH, Input, MODULE_ADAPTER, flow_launches, metric_sources, module_invokes,
    module_route_sources, report_blocks, validate,
};
pub use params::route_params;
pub use paths::{PathLimits, missing_targets};
pub use record::{RECORD_DETAIL, RECORD_FORM, is_record_page, record_collections, record_paths};

use serde::Serialize;

/// The `ui.views.*` bounds a definition is checked against: min(tenant request, platform
/// ceiling) of each setting, resolved by the caller (annex §3).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    /// `ui.views.max-bytes`.
    pub max_bytes: u64,
    /// `ui.views.max-nodes`.
    pub max_nodes: u64,
    /// `ui.views.max-depth`.
    pub max_depth: u64,
    /// `ui.views.max-sources`.
    pub max_sources: u64,
    /// `ui.views.max-actions`.
    pub max_actions: u64,
    /// `ui.views.max-source-concurrency`.
    pub max_source_concurrency: u64,
    /// `ui.views.max-source-page-size`.
    pub max_source_page_size: u64,
    /// `ui.views.max-binding-segments`.
    pub max_binding_segments: u64,
    /// `ui.views.source-timeout-ms`.
    pub source_timeout_ms: u64,
    /// `ui.views.max-actions-per-event`.
    pub max_actions_per_event: u64,
}

impl Default for Limits {
    /// The seeded defaults (annex §4), for tests and a definition's package check.
    fn default() -> Self {
        Self {
            max_bytes: 262_144,
            max_nodes: 500,
            max_depth: 32,
            max_sources: 12,
            max_actions: 64,
            max_source_concurrency: 4,
            max_source_page_size: 200,
            max_binding_segments: 16,
            source_timeout_ms: 5000,
            max_actions_per_event: 8,
        }
    }
}

/// How much a diagnostic matters.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// The definition cannot be saved, or cannot be published.
    Error,
    /// A draft may keep it; publishing refuses it.
    Warning,
}

/// One problem. It holds no record, source or state value.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Diagnostic {
    /// `error` or `warning`.
    pub severity: Severity,
    /// The stable code (`view-validation.v1` `$defs/code`).
    pub code: &'static str,
    /// The JSON pointer, rooted at the definition.
    pub pointer: String,
    /// A fixed sentence.
    pub message: String,
    /// The formula's own diagnostics (`VIEW_WHEN_INVALID`, kn-dev spec p8/24 R4), for the
    /// write's refusal; the validation report does not serve them.
    #[serde(skip)]
    pub formula: Vec<core_formula::Diagnostic>,
}

/// What [`validate`] found, in document order.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Report {
    /// Every diagnostic.
    pub diagnostics: Vec<Diagnostic>,
}

impl Report {
    /// No error: a warning does not stop a draft.
    pub fn valid(&self) -> bool {
        !self.diagnostics.iter().any(|item| item.severity == Severity::Error)
    }

    pub(crate) fn error(&mut self, code: &'static str, pointer: impl Into<String>, message: &str) {
        self.push(Severity::Error, code, pointer, message);
    }

    pub(crate) fn push(&mut self, severity: Severity, code: &'static str, pointer: impl Into<String>, message: &str) {
        self.diagnostics.push(Diagnostic {
            severity,
            code,
            pointer: pointer.into(),
            message: message.to_owned(),
            formula: Vec::new(),
        });
    }
}

/// Whether a view `name` is reserved for packages and resets (spec p2/41 R29): under `core.` or
/// the prefix of a module this binary embeds (`modules`, their ids), installed or not. A module's
/// prefix is its id and its id without `kn-` (`kn-notify.` and `notify.`), as its keys and routes
/// spell it. Only a package install or a reset creates such a view; p2/31's plan turns a create
/// of one into a reset step.
pub fn is_reserved_view_name(name: &str, modules: &[impl AsRef<str>]) -> bool {
    let under = |prefix: &str| name.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('.'));
    under("core")
        || modules
            .iter()
            .map(AsRef::as_ref)
            .any(|id| under(id) || id.strip_prefix("kn-").is_some_and(under))
}

/// One segment appended to a JSON pointer, escaped (RFC 6901).
pub(crate) fn child(pointer: &str, segment: &str) -> String {
    format!("{pointer}/{}", segment.replace('~', "~0").replace('/', "~1"))
}

/// A name of a state, source, action, slot, event, parameter or input.
pub(crate) fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|first| first.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_alphanumeric())
        && name.len() <= 64
        && !forbidden(name)
}

/// A name no binding may reach (spec p2/29 §3): prototype members and the members JSON:API 1.1
/// reserves inside an attribute. A `$source` path may still name `relationships` where a record
/// has it (`binding::reference_id`, kn-dev spec p8/20).
pub(crate) fn forbidden(name: &str) -> bool {
    matches!(
        name,
        "__proto__" | "prototype" | "constructor" | "links" | "relationships"
    )
}

#[cfg(test)]
mod tests;
