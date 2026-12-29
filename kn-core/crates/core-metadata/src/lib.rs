//! The generic metadata framework of spec p1/03: the validator, the write pipeline, metadata
//! history, provenance and the core package loader. Every system collection, kernel or package,
//! goes through the same code; nothing here names a collection except the kernel's own tables.
//! Spec p1/07 adds the rules of the collections a tenant defines ([`definitions`]).

pub mod actor;
pub mod admission;
pub mod apis;
pub mod apply;
pub mod audit;
pub mod auth_methods;
pub mod auto_number;
pub mod ceiling;
pub mod checks;
pub mod collection_schema;
pub mod collections;
pub mod conditions;
pub mod config;
pub mod connectors;
pub mod currencies;
pub mod decisions;
pub mod define;
pub mod defined;
pub mod defined_serve;
pub mod defined_sets;
pub mod defined_write;
pub mod definitions;
pub mod derive;
pub mod egress_hosts;
pub mod entitlements;
pub mod erasure;
pub mod error;
pub mod export;
pub mod extensions;
pub mod field_types;
pub mod fields;
pub mod flows;
pub mod formulas;
pub mod graph;
pub mod group_check;
pub mod guards;
pub mod hierarchies;
pub mod hierarchy;
pub mod history;
pub mod hooks;
pub mod icons;
pub mod inbox;
pub mod input;
pub mod ledger;
pub mod ledger_group;
pub mod lifecycles;
pub mod llm;
pub mod loader;
pub mod lock;
pub mod lookup_refs;
pub mod lookups;
pub mod menus;
pub mod message_templates;
pub mod messages;
pub mod money;
pub mod natural_key;
pub mod node_bound;
pub mod oidc_providers;
pub mod owner_rules;
pub mod packaged;
pub mod personal;
pub mod pipeline;
pub mod placement;
pub mod plan_checks;
pub mod protection;
pub mod provenance;
pub mod quota;
pub mod range_keys;
pub mod record_actions;
pub mod record_entry_rules;
pub mod record_triggers;
pub mod related;
pub mod related_lists;
pub mod reset;
pub mod resource;
pub mod rollups;
pub mod rules;
pub mod schema;
pub mod seal;
pub(crate) mod search_index;
pub mod shared_rows;
pub mod snapshots;
pub mod store;
pub mod theme;
pub mod tombstone;
pub mod touch;
pub mod tree_scope;
pub mod ui_messages;
pub mod unique_constraints;
pub mod validate;
pub mod value_display;
pub mod value_format;
pub mod view_templates;
pub mod writable_by;

#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;

pub use actor::{Actor, Amr, AuthSubject, PlatformWriter, UserAuthorization, ViewCeilings};
pub use admission::{AdmissionFacts, AdmissionSource, Admissions, CreateScope, OwnerAdmission, WriteAdmission};
pub use error::{ConflictAt, DerivedError, FieldError, WriteError};
pub use group_check::{Change, GroupCheck, GroupChecks, Refusal, Touched};
pub use hooks::{HookContext, Hooks, HooksBuilder, SealHook, SealedWrite};
pub use input::InputOnly;
pub use ledger_group::{EntryStamp, LedgerGroupCheck};
pub use pipeline::{ImportedAudit, Pipeline, Precondition, Request, Written};
pub use store::{Record, Tx};

/// Picklist metadata and record rules (p2/15).
pub mod picklists;
