//! The streams kn-core declares and provisions: kn-sdk-rust's [`CORE_STREAMS`] and
//! [`KELTA_EVENTS`], the triggerable events flows start on (kn-dev spec p3/09 C4). `KN_AUDIT` has
//! its own provisioning ([`kn_nats::streams::audit`]).

use std::time::Duration;

use kn_nats::streams::{CORE_STREAMS, MIN_DUPLICATE_WINDOW, StreamDecl, Tenancy};

/// Events of triggerable `event-types` entries on `kelta.event.<tenantId>.<eventType>`: tenant
/// events, written only through the outbox (C5). Its max age and duplicate window are the
/// settings `events.stream.kelta-events.*` (24 h, 2 min).
pub const KELTA_EVENTS: StreamDecl = StreamDecl {
    name: "KELTA_EVENTS",
    subjects: &["kelta.event.>"],
    tenancy: &[("kelta.event.>", Tenancy::Tenant)],
    max_age: Duration::from_secs(24 * 3600),
    duplicate_window: MIN_DUPLICATE_WINDOW,
};

/// Every stream `migrate` provisions and `serve` checks.
pub const STREAMS: [StreamDecl; 4] = [CORE_STREAMS[0], CORE_STREAMS[1], CORE_STREAMS[2], KELTA_EVENTS];

/// The subject of `event_type`'s event in `tenant`.
pub fn event_subject(tenant: uuid::Uuid, event_type: &str) -> String {
    format!("kelta.event.{tenant}.{event_type}")
}
