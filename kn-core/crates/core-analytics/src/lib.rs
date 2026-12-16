//! Analytics extraction (kn-dev spec p10/17): a tenant declares named, versioned views over its
//! collections; this crate turns a declaration into the closed view shapes `kn-db` renders into a
//! published Postgres schema that a read-only login may replicate.
//!
//! - [`types`]: the closed column type list and how a field's storage type maps onto it (R4).
//! - [`declaration`]: the `analytics-schemas` item's `views` and `policy`, parsed (R1-R3, R8, R9).
//! - [`source`]: what the planner needs to know of a collection and its fields.
//! - [`plan`]: the refusals (R5-R7, R11, R15) and the contract and view shapes of a declaration.
//! - [`contract`]: the applied contract, its hash and the compatibility diff (R19, R28).
//! - [`health`]: drift against the stored contract, freshness and the catalog self-check (R35, R36, R38).
//! - [`hash`]: the padded keys of the `hash` redaction (R10).
//! - [`metrics`]: the metric names, which carry no tenant, view or column label (R37).

pub mod apply;
pub mod contract;
pub mod declaration;
pub mod hash;
pub mod health;
pub mod metrics;
pub mod plan;
pub mod reconcile;
pub mod rules;
pub mod source;
pub mod types;
pub mod world;

/// The domain of the pseudonym key (R10).
pub const KEY_DOMAIN: &str = "kn-core/analytics/v1";

/// The collections a tenant item cannot mark exposable: only these system collections carry
/// `analyticsExposable` (R2, open question 8).
pub const EXPOSABLE_SYSTEM: [&str; 2] = ["org-nodes", "org-node-types"];
