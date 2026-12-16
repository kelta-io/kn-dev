//! The audit store's instruments (kn-dev spec p10/19 R33, R42, R43): `kn_audit_blocks_total{class}`,
//! `kn_audit_seal_failures_total{reason}`, `kn_audit_seal_seconds`, `kn_audit_chain_failures_total{kind}`
//! and `kn_audit_redactions_total`. They carry classes, kinds and counts, never a tenant or a row.

use std::sync::LazyLock;

use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram};

struct Instruments {
    blocks: Counter<u64>,
    seal_failures: Counter<u64>,
    seal_seconds: Histogram<f64>,
    chain_failures: Counter<u64>,
    redactions: Counter<u64>,
}

static INSTRUMENTS: LazyLock<Instruments> = LazyLock::new(|| {
    let meter = opentelemetry::global::meter("kn-core");
    Instruments {
        blocks: meter
            .u64_counter("kn.audit.blocks")
            .with_description("Audit blocks sealed, by retention class")
            .build(),
        seal_failures: meter
            .u64_counter("kn.audit.seal_failures")
            .with_description("Sealer runs that failed, by reason (key, db)")
            .build(),
        seal_seconds: meter
            .f64_histogram("kn.audit.seal_seconds")
            .with_description("Seconds one block took to seal")
            .build(),
        chain_failures: meter
            .u64_counter("kn.audit.chain_failures")
            .with_description("Verification failures, by kind: an alert, never a request failure")
            .build(),
        redactions: meter
            .u64_counter("kn.audit.redactions")
            .with_description("Audit rows redacted for an erasure")
            .build(),
    }
});

/// A block of `class` was sealed in `seconds`.
pub fn block_sealed(class: &str, seconds: f64) {
    INSTRUMENTS.blocks.add(1, &[KeyValue::new("class", class.to_owned())]);
    INSTRUMENTS.seal_seconds.record(seconds, &[]);
}

/// A sealer run failed for `reason` (`key`: the signing key does not open; `db`).
pub fn seal_failed(reason: &'static str) {
    INSTRUMENTS.seal_failures.add(1, &[KeyValue::new("reason", reason)]);
}

/// A verification found a failure of `kind` (R33).
pub fn chain_failure(kind: &str) {
    INSTRUMENTS
        .chain_failures
        .add(1, &[KeyValue::new("kind", kind.to_owned())]);
}

/// `rows` audit rows were redacted (R42).
pub fn redacted(rows: u64) {
    INSTRUMENTS.redactions.add(rows, &[]);
}
