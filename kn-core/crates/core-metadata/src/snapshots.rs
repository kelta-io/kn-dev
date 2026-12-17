//! Data snapshots (kn-dev spec p10/07): the pure rules. A snapshot pins the settings, config
//! items and records a run, flow or document used, as values with a digest.
//!
//! - [`spec`]: the `snapshot-specs` rules: parameters, selectors and the markers that stand for
//!   a parameter (R2, R5), checked on save and bound at capture.
//! - [`digest`]: an item's and a snapshot's digest, `sha256-jcs-v1` (R13), and verification from
//!   the stored content (R18).
//! - [`diff`]: two item lists compared by kind and key (R19).
//!
//! Nothing here reads a database; `kn_core::data_snapshots` does the reads, as the caller, and
//! the writes.

pub mod diff;
pub mod digest;
pub mod hooks;
pub mod spec;

pub use digest::{ALGORITHM, Item, Kind, Verification, snapshot_digest, verify};
pub use spec::{Setting, Spec};
