//! The provider's sample (spec p2/18-clock-source-contract §3): one fixed function with no
//! arguments, read in the SQL backend after the last ledger lock.

use sqlx::FromRow;

/// The ABI this build reads.
pub const ABI_VERSION: i32 = 1;

/// The one way a sample is taken.
pub const SAMPLE: &str = "SELECT abi_version, source_fingerprint, domain_id, boot_id, authority_term, tick_ns, \
     resolution_ns, drift_ppm, supported, healthy FROM kn_infra.rate_clock_sample_v1()";

/// The largest drift bound a sample may declare, in parts per million.
pub const MAX_DRIFT_PPM: i64 = 100_000;

/// One sample.
#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Sample {
    /// The ABI.
    pub abi_version: i32,
    /// What produced the sample.
    pub source_fingerprint: String,
    /// The clock domain.
    pub domain_id: String,
    /// The continuity epoch: a new boot is a new one.
    pub boot_id: String,
    /// The authority's term.
    pub authority_term: i64,
    /// Nanoseconds since the domain's fixed origin.
    pub tick_ns: i64,
    /// The tick's resolution.
    pub resolution_ns: i64,
    /// The declared rate bound.
    pub drift_ppm: i64,
    /// The source is one the provider supports here.
    pub supported: bool,
    /// The source reads healthy now.
    pub healthy: bool,
}

impl Sample {
    /// Whether this sample can decide anything at all.
    pub fn usable(&self) -> bool {
        self.abi_version == ABI_VERSION
            && self.supported
            && self.healthy
            && self.tick_ns >= 0
            && self.resolution_ns > 0
            && (0..=MAX_DRIFT_PPM).contains(&self.drift_ppm)
    }

    /// Whether this sample continues `domain`, `boot` and `term` from `last_tick`.
    pub fn continues(&self, domain: &str, boot: &str, term: i64, last_tick: i64) -> bool {
        self.usable()
            && self.domain_id == domain
            && self.boot_id == boot
            && self.authority_term == term
            && self.tick_ns >= last_tick
    }
}
