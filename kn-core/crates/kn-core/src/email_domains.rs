//! Verified email domains (kn-dev spec p9/09 R1–R11, R23, R32, R33): the
//! `org-node-email-domains` collection's hooks and computed attributes, the check route
//! (`POST /{slug}/api/org-node-email-domain-checks`, R9), the domain-checks job's second walk, the
//! `auth-methods` delete guard of R23 and the decommission of R33.
//!
//! The proof is slice p9/10's (`core_tenancy::domains::proof`) and its settings are read through
//! [`crate::domains::Domains`]: one label, one lookup, one set of clocks. What differs from p9/10
//! is that an email domain is unique **per tenant only** (R10, C1): a `VERIFIED` check makes the
//! row `ACTIVE` in its own `TenantTx`. Nothing here opens a `PlatformTx`
//! (`email_domains_it::no_platform_table_is_written`), so there is no holder, no takeover and no
//! `taken-over` lapse. The match rule of R2 and R15 is `core_tenancy::email_domains`.

pub mod api;
pub mod check;
pub mod extension;
pub mod hooks;
pub mod jobs;
pub(crate) mod store;

/// The email domains' collection (R1).
pub const EMAIL_DOMAINS: &str = "org-node-email-domains";
/// The checks' collection (R9).
pub const CHECKS: &str = "org-node-email-domain-checks";
/// The audit target type (R32).
pub const TARGET: &str = "org-node-email-domain";
/// `quota.max-email-domains` (R8): a `count` quota the write stage enforces.
pub const MAX_EMAIL_DOMAINS: &str = "quota.max-email-domains";
/// `quota.email-domain-adds-per-day` (R8): a `period` quota consumed by each add.
pub const ADDS_PER_DAY: &str = "quota.email-domain-adds-per-day";
