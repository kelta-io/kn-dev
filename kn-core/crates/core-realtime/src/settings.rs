//! The `realtime.*` settings (spec p2/02 → Settings; core's package declares them). Each counts
//! per replica and is read from the settings registry's snapshot when it applies (rule 3): a
//! change applies to the next socket or subscribe.

use std::time::Duration;

use kn_settings::View;

use crate::registry::Limits;

/// `realtime.socket.max-per-tenant` (platform, tier, tenant).
pub const MAX_PER_TENANT: &str = "realtime.socket.max-per-tenant";
/// `realtime.socket.max-per-user` (platform, tier, tenant).
pub const MAX_PER_USER: &str = "realtime.socket.max-per-user";
/// `realtime.socket.max-per-process` (platform).
pub const MAX_PER_PROCESS: &str = "realtime.socket.max-per-process";
/// `realtime.socket.max-subscriptions` (platform, tier, tenant).
pub const MAX_SUBSCRIPTIONS: &str = "realtime.socket.max-subscriptions";
/// `realtime.socket.max-message-bytes` (platform).
pub const MAX_MESSAGE_BYTES: &str = "realtime.socket.max-message-bytes";
/// `realtime.socket.client-messages-per-minute` (platform).
pub const CLIENT_MESSAGES_PER_MINUTE: &str = "realtime.socket.client-messages-per-minute";
/// `realtime.socket.send-queue-messages` (platform).
pub const SEND_QUEUE_MESSAGES: &str = "realtime.socket.send-queue-messages";
/// `realtime.socket.ping-interval-ms` (platform).
pub const PING_INTERVAL_MS: &str = "realtime.socket.ping-interval-ms";
/// `realtime.delivery.max-concurrent-reads` (platform).
pub const MAX_CONCURRENT_READS: &str = "realtime.delivery.max-concurrent-reads";
/// `realtime.delivery.max-batch-events` (platform; kn-dev spec p9/05 R19 → Batching).
pub const MAX_BATCH_EVENTS: &str = "realtime.delivery.max-batch-events";
/// The edge's tunnel idle timeout, which the ping interval must stay below half of.
pub const EDGE_WS_IDLE_TIMEOUT_MS: &str = "edge.upstream.ws-idle-timeout-ms";

/// Every key, in the package's order.
pub const KEYS: [&str; 10] = [
    MAX_PER_TENANT,
    MAX_PER_USER,
    MAX_PER_PROCESS,
    MAX_SUBSCRIPTIONS,
    MAX_MESSAGE_BYTES,
    CLIENT_MESSAGES_PER_MINUTE,
    SEND_QUEUE_MESSAGES,
    PING_INTERVAL_MS,
    MAX_CONCURRENT_READS,
    MAX_BATCH_EVENTS,
];

fn usize_or(view: &View, key: &str, fallback: usize) -> usize {
    usize::try_from(view.u64_or(key, fallback as u64)).unwrap_or(usize::MAX)
}

/// The connection limits: the tenant's view for the two tenant-scoped ones, the platform's for
/// the process.
pub fn limits(tenant: &View, platform: &View) -> Limits {
    Limits {
        per_tenant: usize_or(tenant, MAX_PER_TENANT, 100),
        per_user: usize_or(tenant, MAX_PER_USER, 20),
        per_process: usize_or(platform, MAX_PER_PROCESS, 10_000),
    }
}

/// `realtime.socket.max-subscriptions` of the tenant.
pub fn max_subscriptions(tenant: &View) -> usize {
    usize_or(tenant, MAX_SUBSCRIPTIONS, 50)
}

/// `realtime.socket.max-message-bytes`.
pub fn max_message_bytes(platform: &View) -> usize {
    usize_or(platform, MAX_MESSAGE_BYTES, 4096)
}

/// `realtime.socket.client-messages-per-minute`.
pub fn client_messages_per_minute(platform: &View) -> u64 {
    platform.u64_or(CLIENT_MESSAGES_PER_MINUTE, 300)
}

/// `realtime.socket.send-queue-messages`.
pub fn send_queue_messages(platform: &View) -> usize {
    usize_or(platform, SEND_QUEUE_MESSAGES, 256)
}

/// `realtime.socket.ping-interval-ms`.
pub fn ping_interval(platform: &View) -> Duration {
    platform.millis_or(PING_INTERVAL_MS, Duration::from_secs(30))
}

/// `realtime.delivery.max-concurrent-reads`.
pub fn max_concurrent_reads(platform: &View) -> usize {
    usize_or(platform, MAX_CONCURRENT_READS, 32).max(1)
}

/// `realtime.delivery.max-batch-events`: the most record events one delivery batch takes, and
/// so one closure probe answers (kn-dev spec p9/05 R19 → Batching). `1` turns batching off.
pub fn max_batch_events(platform: &View) -> usize {
    usize_or(platform, MAX_BATCH_EVENTS, MAX_BATCH_EVENTS_DEFAULT).max(1)
}

/// `realtime.delivery.max-batch-events`' seeded default (core's package).
pub const MAX_BATCH_EVENTS_DEFAULT: usize = 100;

/// Warns when the ping interval is not below half of the edge's tunnel idle timeout (spec p2/02
/// → Backpressure and liveness): the edge would cut live sockets.
pub fn warn_on_ping_interval(platform: &View) {
    let ping = ping_interval(platform);
    let idle = platform.millis_or(EDGE_WS_IDLE_TIMEOUT_MS, Duration::from_secs(3600));
    if ping * 2 >= idle {
        tracing::warn!(
            ping_interval_ms = ping.as_millis(),
            ws_idle_timeout_ms = idle.as_millis(),
            "realtime.socket.ping-interval-ms is not below half of edge.upstream.ws-idle-timeout-ms: the edge may cut live sockets"
        );
    }
}
