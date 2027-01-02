//! kn-identity's settings (spec p1/09a → Settings): the `identity.*` definitions of its package,
//! compiled in as the fallback, and typed readers over `kn_settings`.
//!
//! The values come from core's `/internal/settings/layers` ([`kn_settings::HttpLayers`]). Core
//! installs these definitions from its copy of kn-identity's package (kn-core `system_modules`,
//! spec 04 Q5); a key its registry lacks (a core older than this package) answers the compiled
//! default, never an error. A one-shot job reads the platform values before core serves through
//! [`Values::of_registry`].

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use kn_config::Live;
use kn_db::TenantId;
use kn_nats::config::ConfigDelivery;
use kn_settings::{Definition, Registry, Settings, SettingsError, View};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::clients::{self, Client};

/// A bounded live snapshot of delivery operational controls. These values are not
/// credential-issuance policy; policy decisions use the authoritative Core P endpoint.
#[derive(Clone, Copy, Debug)]
pub struct Delivery {
    /// Poll interval for durable pending work.
    pub poll: Duration,
    /// Maximum rows per poll.
    pub batch_size: usize,
    /// Non-destructive retry delay.
    pub retry_delay: Duration,
    /// Maximum one remote call; the original decision deadline can shorten it.
    pub call_timeout: Duration,
    /// Public evidence visibility, never canonical tombstone deletion.
    pub work_retention: Duration,
    /// Maximum immutable serialized Notify request.
    pub max_request_bytes: usize,
    /// One logical decision's transitive budget, including replans.
    pub decision_deadline: Duration,
    /// Maximum durable stream bytes.
    pub stream_max_bytes: i64,
    /// Independent durable secret-free quarantine capacity; no automatic evidence TTL.
    pub quarantine_max_bytes: u64,
}

/// Password recovery's and email verification's live knobs (kn-dev spec p5/03 → Settings).
#[derive(Clone, Copy, Debug)]
pub struct Recovery {
    /// `identity.password-reset.enabled`.
    pub enabled: bool,
    /// `identity.password-reset.ttl-seconds`.
    pub ttl: Duration,
    /// `identity.password-reset.max-requests`.
    pub max_per_window: u64,
    /// `identity.password-reset.window-seconds`.
    pub window: Duration,
    /// `identity.password-reset.tenant-max-per-hour`.
    pub tenant_max_per_hour: u64,
    /// `identity.password-reset.lock-wait-ms`.
    pub lock_wait: Duration,
    /// `identity.email-verification.ttl-seconds`.
    pub verify_ttl: Duration,
    /// `identity.email-verification.max-requests`.
    pub verify_max_per_window: u64,
    /// `identity.email-verification.window-seconds`.
    pub verify_window: Duration,
}

/// `identity.mfa.*` (kn-dev spec p5/05 C10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mfa {
    /// `identity.mfa.totp.skew-steps`.
    pub skew_steps: i64,
    /// `identity.mfa.max-failures`.
    pub max_failures: i32,
    /// `identity.mfa.lock-seconds`.
    pub lock_seconds: i64,
    /// `identity.mfa.lock-max-seconds`.
    pub lock_max_seconds: i64,
    /// `identity.mfa.lock-notice-interval-seconds`.
    pub lock_notice_interval_seconds: i64,
    /// `identity.mfa.recovery-codes`.
    pub recovery_codes: usize,
    /// `identity.mfa.reset-max-auth-age-seconds`.
    pub reset_max_auth_age_seconds: i64,
}

impl Mfa {
    /// The length of the `lock_count`-th lock in a row (C7): `lock-seconds × 2^(n−1)`, at most
    /// `lock-max-seconds`.
    pub fn lock_length(&self, lock_count: i32) -> i64 {
        let doublings = u32::try_from(lock_count.saturating_sub(1).max(0)).unwrap_or(0).min(40);
        self.lock_seconds
            .saturating_mul(1_i64 << doublings)
            .min(self.lock_max_seconds)
    }
}

/// The client metadata document fetch's platform knobs (kn-dev spec p8/07 C8, C17).
#[derive(Clone, Debug)]
pub struct DocumentFetch {
    /// `…private-hosts`: exact `host:port` destinations the fetch may reach on a private address.
    pub private_hosts: Vec<String>,
    /// `…fetch-timeout-ms`.
    pub timeout: Duration,
    /// `…max-bytes`.
    pub max_bytes: usize,
    /// `…cache-max-seconds`.
    pub cache_max: Duration,
    /// `…negative-cache-seconds`.
    pub negative: Duration,
    /// `…cache-entries`.
    pub entries: usize,
    /// `…max-concurrent-fetches`.
    pub max_concurrent: usize,
    /// `…max-concurrent-per-host`.
    pub max_per_host: usize,
    /// `…per-host-fetches-per-minute`.
    pub per_host_per_minute: usize,
}

/// The federation's live knobs (kn-dev spec p5/06 → Settings).
#[derive(Clone, Copy, Debug)]
pub struct Federation {
    /// `identity.federation.state-ttl-seconds`.
    pub state_ttl: Duration,
    /// `identity.federation.link-confirm-ttl-seconds`.
    pub link_ttl: Duration,
    /// `identity.federation.token-timeout-ms`: the token request's and the JWKS fetch's.
    pub timeout: Duration,
    /// `identity.federation.max-response-bytes`.
    pub max_bytes: usize,
    /// `identity.federation.jwks-max-age-seconds`.
    pub jwks_max_age: Duration,
    /// `identity.federation.jwks-min-refetch-seconds`.
    pub jwks_min_refetch: Duration,
    /// `identity.federation.clock-skew-seconds`.
    pub skew: Duration,
    /// `identity.federation.max-id-token-age-seconds`.
    pub max_token_age: Duration,
}

/// The back-channel logout endpoint's live knobs (kn-dev spec p10/14 R19, R20).
#[derive(Clone, Copy, Debug)]
pub struct Backchannel {
    /// `identity.federation.backchannel.max-bytes`.
    pub max_bytes: usize,
    /// `identity.federation.backchannel.max-age-seconds`.
    pub max_age: Duration,
}

/// Staff impersonation's live knobs (kn-dev spec p10/14 R38). `enabled` is core's to read
/// (the check refuses `IMPERSONATION_DISABLED`); kn-identity reads the rest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Impersonation {
    /// `identity.impersonation.enabled`.
    pub enabled: bool,
    /// `identity.impersonation.max-ttl-seconds`.
    pub max_ttl: Duration,
    /// `identity.impersonation.max-auth-age-seconds`.
    pub max_auth_age: i64,
    /// `identity.impersonation.max-concurrent-per-actor`.
    pub max_concurrent: usize,
    /// `identity.impersonation.notify-user` (R52).
    pub notify_user: bool,
}

/// `identity.impersonation.enabled` (kn-dev spec p10/14 R38).
pub const IMPERSONATION_ENABLED: &str = "identity.impersonation.enabled";
/// `identity.impersonation.max-ttl-seconds`.
pub const IMPERSONATION_MAX_TTL: &str = "identity.impersonation.max-ttl-seconds";
/// `identity.impersonation.max-auth-age-seconds`.
pub const IMPERSONATION_MAX_AUTH_AGE: &str = "identity.impersonation.max-auth-age-seconds";
/// `identity.impersonation.max-concurrent-per-actor`.
pub const IMPERSONATION_MAX_CONCURRENT: &str = "identity.impersonation.max-concurrent-per-actor";
/// `identity.impersonation.notify-user`.
pub const IMPERSONATION_NOTIFY_USER: &str = "identity.impersonation.notify-user";
/// `identity.impersonation.sweep-seconds` (platform).
pub const IMPERSONATION_SWEEP: &str = "identity.impersonation.sweep-seconds";

/// The package's definition file.
pub const DEFINITIONS_JSON: &str = include_str!("../package/platform/setting-definitions.json");
/// The package manifest.
pub const PACKAGE_JSON: &str = include_str!("../package/package.json");
/// The definitions' owner.
pub const OWNER: &str = "module:kn-identity";
/// The prefixes kn-identity reads from core's layers: its own keys, plus the service, cache and
/// telemetry knobs every process reads (spec p1/04), and the config subscription's knobs.
pub const PREFIXES: [&str; 11] = [
    "identity.",
    // The native app builds (kn-edge's keys, kn-dev spec p8/03 R3): the native client's schemes.
    "native.",
    // The outbound guard's policy (kn-dev spec p3/05 C18), core's keys: the federation's token
    // request and JWKS fetch go through kn-egress (spec p5/06 C18).
    "net.egress.",
    "audit.",
    "edge.request.",
    "platform.",
    "service.",
    "cache.",
    "telemetry.",
    "events.broadcast.",
    "events.subscribe.",
];

/// `identity.password.hash-workers` (zero uses half the available CPUs).
pub const HASH_WORKERS: &str = "identity.password.hash-workers";
/// `identity.sweep.principal-reads-in-flight`.
pub const SWEEP_READS: &str = "identity.sweep.principal-reads-in-flight";
/// `identity.sweep.retry-delay-ms`.
pub const SWEEP_RETRY: &str = "identity.sweep.retry-delay-ms";
/// The shared request body limit owned by the edge.
pub const MAX_BODY_BYTES: &str = "edge.request.max-body-bytes";
/// Core's fallback public link base.
pub const PUBLIC_BASE_URL: &str = "platform.public-base-url";
/// `identity.clients`.
pub const CLIENTS: &str = "identity.clients";
/// `identity.cors.allowed-origins`.
pub const CORS_ORIGINS: &str = "identity.cors.allowed-origins";
/// `identity.direct-login.enabled`.
pub const DIRECT_LOGIN_ENABLED: &str = "identity.direct-login.enabled";
/// `identity.direct-login.client-id`.
pub const DIRECT_LOGIN_CLIENT: &str = "identity.direct-login.client-id";
/// `identity.authorize.pending-ttl-seconds`.
pub const PENDING_TTL: &str = "identity.authorize.pending-ttl-seconds";
/// `identity.authorize.max-request-bytes`.
pub const MAX_REQUEST_BYTES: &str = "identity.authorize.max-request-bytes";
/// `identity.authorize.max-parameter-bytes`.
pub const MAX_PARAMETER_BYTES: &str = "identity.authorize.max-parameter-bytes";
/// `identity.kv.timeout-ms`.
pub const KV_TIMEOUT: &str = "identity.kv.timeout-ms";
/// `identity.session.cookie-name`.
pub const COOKIE_NAME: &str = "identity.session.cookie-name";
/// `identity.session.cookie-same-site`.
pub const COOKIE_SAME_SITE: &str = "identity.session.cookie-same-site";
/// `identity.session.max-age-seconds`.
pub const SESSION_MAX_AGE: &str = "identity.session.max-age-seconds";
/// `identity.session.idle-timeout-seconds` (spec 09b).
pub const SESSION_IDLE: &str = "identity.session.idle-timeout-seconds";
/// `identity.refresh.idle-timeout-seconds` (spec 09b P1).
pub const REFRESH_IDLE: &str = "identity.refresh.idle-timeout-seconds";
/// `identity.refresh.max-age-seconds` (spec 09b P1).
pub const REFRESH_MAX_AGE: &str = "identity.refresh.max-age-seconds";
/// The lifetimes a tenant may only shorten (spec 09b finding 19).
pub const SHORTEN_ONLY: [&str; 12] = [
    SESSION_MAX_AGE,
    SESSION_IDLE,
    REFRESH_IDLE,
    REFRESH_MAX_AGE,
    // kn-dev spec p5/08 C25: a tenant may only narrow an app secret's longest lifetime and the
    // cap of live machine grants.
    APP_SECRET_MAX_DAYS,
    APP_MAX_LIVE_MACHINE_GRANTS,
    // kn-dev spec p5/11 → Settings: a tenant may only lower its signup caps.
    PORTAL_SIGNUP_TENANT_MAX_PER_HOUR,
    PORTAL_SIGNUP_MAX_PENDING,
    // kn-dev spec p8/03 R16: a tenant may only shorten a device code's lifetime.
    DEVICE_CODE_TTL,
    // kn-dev spec p8/07 C17: a tenant may only lower a resource token's lifetime and the cap of
    // live grants per URL client.
    RESOURCE_TOKEN_TTL,
    RESOURCE_MAX_LIVE_GRANTS,
    // kn-dev spec p10/14 R38: a tenant may only lower an impersonation's longest lifetime.
    IMPERSONATION_MAX_TTL,
];
/// `identity.outbox.relay.tasks` and the other relay knobs of kn-identity's own outbox.
pub const RELAY_TASKS: &str = "identity.outbox.relay.tasks";
/// `identity.outbox.relay.batch-size`.
pub const RELAY_BATCH_SIZE: &str = "identity.outbox.relay.batch-size";
/// `identity.outbox.relay.poll-ms`.
pub const RELAY_POLL: &str = "identity.outbox.relay.poll-ms";
/// `identity.outbox.relay.ack-timeout-ms`.
pub const RELAY_ACK_TIMEOUT: &str = "identity.outbox.relay.ack-timeout-ms";
/// `identity.outbox.relay.idle-in-transaction-timeout-ms`.
pub const RELAY_IDLE_IN_TX: &str = "identity.outbox.relay.idle-in-transaction-timeout-ms";
/// `identity.outbox.stats-interval-ms`.
pub const OUTBOX_STATS_INTERVAL: &str = "identity.outbox.stats-interval-ms";
/// `identity.password.lockout-threshold`.
pub const LOCKOUT_THRESHOLD: &str = "identity.password.lockout-threshold";
/// `identity.password.lockout-duration-seconds`.
pub const LOCKOUT_DURATION: &str = "identity.password.lockout-duration-seconds";
/// `identity.password.min-length`.
pub const MIN_LENGTH: &str = "identity.password.min-length";
/// `identity.password.max-length`.
pub const MAX_LENGTH: &str = "identity.password.max-length";
/// `identity.password.dictionary-check`.
pub const DICTIONARY_CHECK: &str = "identity.password.dictionary-check";
/// `identity.password.personal-data-check`.
pub const PERSONAL_DATA_CHECK: &str = "identity.password.personal-data-check";
/// `identity.password.argon2`.
pub const ARGON2: &str = "identity.password.argon2";
/// `identity.password.history-depth` (kn-dev spec p5/04 C5).
pub const HISTORY_DEPTH: &str = "identity.password.history-depth";
/// `identity.password.history-refusal-limit` (kn-dev spec p5/04 C6).
pub const HISTORY_REFUSAL_LIMIT: &str = "identity.password.history-refusal-limit";
/// `identity.password.max-age-days` (kn-dev spec p5/04 C7).
pub const MAX_AGE_DAYS: &str = "identity.password.max-age-days";
/// `identity.password.required-character-classes` (kn-dev spec p5/04 C9).
pub const REQUIRED_CLASSES: &str = "identity.password.required-character-classes";
/// `identity.password.hash-queue`.
pub const HASH_QUEUE: &str = "identity.password.hash-queue";
/// `identity.federation.state-ttl-seconds` (kn-dev spec p5/06).
pub const FEDERATION_STATE_TTL: &str = "identity.federation.state-ttl-seconds";
/// `identity.federation.link-confirm-ttl-seconds` (kn-dev spec p5/06 C12).
pub const FEDERATION_LINK_TTL: &str = "identity.federation.link-confirm-ttl-seconds";
/// `identity.federation.token-timeout-ms`.
pub const FEDERATION_TIMEOUT: &str = "identity.federation.token-timeout-ms";
/// `identity.federation.max-response-bytes`.
pub const FEDERATION_MAX_BYTES: &str = "identity.federation.max-response-bytes";
/// `identity.federation.jwks-max-age-seconds`.
pub const FEDERATION_JWKS_MAX_AGE: &str = "identity.federation.jwks-max-age-seconds";
/// `identity.federation.jwks-min-refetch-seconds`.
pub const FEDERATION_JWKS_MIN_REFETCH: &str = "identity.federation.jwks-min-refetch-seconds";
/// `identity.federation.clock-skew-seconds`.
pub const FEDERATION_SKEW: &str = "identity.federation.clock-skew-seconds";
/// `identity.federation.max-id-token-age-seconds`.
pub const FEDERATION_MAX_TOKEN_AGE: &str = "identity.federation.max-id-token-age-seconds";
/// `identity.federation.backchannel.max-bytes`.
pub const BACKCHANNEL_MAX_BYTES: &str = "identity.federation.backchannel.max-bytes";
/// `identity.federation.backchannel.max-age-seconds`.
pub const BACKCHANNEL_MAX_AGE: &str = "identity.federation.backchannel.max-age-seconds";
/// `identity.sign-in.min-failure-ms`.
pub const MIN_FAILURE: &str = "identity.sign-in.min-failure-ms";
/// `identity.claim-link.ttl-seconds`.
pub const CLAIM_LINK_TTL: &str = "identity.claim-link.ttl-seconds";
/// `identity.password-reset.enabled` (kn-dev spec p5/03).
pub const RESET_ENABLED: &str = "identity.password-reset.enabled";
/// `identity.password-reset.ttl-seconds`.
pub const RESET_TTL: &str = "identity.password-reset.ttl-seconds";
/// `identity.recovery-link.retention-days`: how long an ended reset or verification link is kept
/// (kn-dev spec p5/03 C16).
pub const RECOVERY_RETENTION: &str = "identity.recovery-link.retention-days";
/// `identity.password-reset.max-requests`.
pub const RESET_MAX: &str = "identity.password-reset.max-requests";
/// `identity.password-reset.window-seconds`.
pub const RESET_WINDOW: &str = "identity.password-reset.window-seconds";
/// `identity.password-reset.tenant-max-per-hour`.
pub const RESET_TENANT_MAX: &str = "identity.password-reset.tenant-max-per-hour";
/// `identity.password-reset.lock-wait-ms`.
pub const RESET_LOCK_WAIT: &str = "identity.password-reset.lock-wait-ms";
/// `identity.email-verification.ttl-seconds`.
pub const VERIFY_TTL: &str = "identity.email-verification.ttl-seconds";
/// `identity.email-verification.max-requests`.
pub const VERIFY_MAX: &str = "identity.email-verification.max-requests";
/// `identity.email-verification.window-seconds`.
pub const VERIFY_WINDOW: &str = "identity.email-verification.window-seconds";
/// `identity.bootstrap.claim-link-ttl-minutes`.
pub const BOOTSTRAP_LINK_TTL: &str = "identity.bootstrap.claim-link-ttl-minutes";
/// `identity.magic-link.ttl-seconds` (kn-dev spec p5/10 → Settings).
pub const MAGIC_LINK_TTL: &str = "identity.magic-link.ttl-seconds";
/// `identity.magic-link.max-links`.
pub const MAGIC_LINK_MAX_PER_WINDOW: &str = "identity.magic-link.max-links";
/// `identity.magic-link.window-seconds`.
pub const MAGIC_LINK_WINDOW: &str = "identity.magic-link.window-seconds";
/// `identity.portal-invite.ttl-seconds`.
pub const PORTAL_INVITE_TTL: &str = "identity.portal-invite.ttl-seconds";
/// Kn-dev spec p5/11 → Settings.
pub const PORTAL_SIGNUP_TTL: &str = "identity.portal-signup.ttl-seconds";
/// See [`PORTAL_SIGNUP_TTL`].
pub const PORTAL_SIGNUP_TENANT_MAX_PER_HOUR: &str = "identity.portal-signup.tenant-max-per-hour";
/// See [`PORTAL_SIGNUP_TTL`].
pub const PORTAL_SIGNUP_MAX_PENDING: &str = "identity.portal-signup.max-pending";
/// `identity.portal-signup.cleanup-batch`.
pub const PORTAL_SIGNUP_CLEANUP_BATCH: &str = "identity.portal-signup.cleanup-batch";
/// See [`PORTAL_SIGNUP_TTL`].
pub const PORTAL_SIGNUP_WORK_TIMEOUT: &str = "identity.portal-signup.work-timeout-ms";
/// See [`PORTAL_SIGNUP_TTL`].
pub const PORTAL_SIGNUP_MAX_CONCURRENT: &str = "identity.portal-signup.max-concurrent";
/// See [`PORTAL_SIGNUP_TTL`].
pub const SIGN_IN_LINKS_TTL: &str = "identity.sign-in-links.ttl-seconds";
/// See [`PORTAL_SIGNUP_TTL`].
pub const BOT_CHALLENGE_MAX_NUMBER: &str = "identity.bot-challenge.max-number";
/// See [`PORTAL_SIGNUP_TTL`].
pub const BOT_CHALLENGE_TTL: &str = "identity.bot-challenge.ttl-seconds";
/// See [`PORTAL_SIGNUP_TTL`].
pub const BOT_CHALLENGE_SIGN_IN_LINKS: &str = "identity.bot-challenge.sign-in-links";
/// See [`PORTAL_SIGNUP_TTL`].
pub const PORTAL_LANDING_APP: &str = "identity.portal.landing-app";
/// `identity.sign-in-link.retention-days` (platform).
pub const SIGN_IN_LINK_RETENTION: &str = "identity.sign-in-link.retention-days";
/// `identity.core-call.timeout-ms`.
pub const CORE_TIMEOUT: &str = "identity.core-call.timeout-ms";
/// `identity.audit.coalesce-seconds`.
pub const AUDIT_COALESCE: &str = "identity.audit.coalesce-seconds";
/// `identity.audit.max-open-windows`.
pub const AUDIT_MAX_WINDOWS: &str = "identity.audit.max-open-windows";
/// `identity.audit.admission.tenant-in-flight`.
pub const ADMISSION_TENANT: &str = "identity.audit.admission.tenant-in-flight";
/// `identity.audit.admission.address-in-flight`.
pub const ADMISSION_ADDRESS: &str = "identity.audit.admission.address-in-flight";
/// `identity.service-tokens.ttl-seconds`: a service token's lifetime (kn-dev spec p4/02 C21).
pub const SERVICE_TOKEN_TTL: &str = "identity.service-tokens.ttl-seconds";
/// `identity.service-tokens.audit-window-seconds`: the coalescing window of `service-token.issued`
/// (C25).
pub const SERVICE_TOKEN_AUDIT_WINDOW: &str = "identity.service-tokens.audit-window-seconds";
/// `identity.service-tokens.retention-hours`: how long an expired service token's row is kept (C21).
pub const SERVICE_TOKEN_RETENTION: &str = "identity.service-tokens.retention-hours";
/// `identity.delegated-tokens.ttl-seconds`: a delegated token's longest lifetime (kn-dev spec p5/01
/// C9).
pub const DELEGATED_TOKEN_TTL: &str = "identity.delegated-tokens.ttl-seconds";
/// `identity.delegated-tokens.audit-window-seconds`: the coalescing window of
/// `delegated-token.issued` (C18).
pub const DELEGATED_TOKEN_AUDIT_WINDOW: &str = "identity.delegated-tokens.audit-window-seconds";
/// `identity.delegated-tokens.retention-hours`: how long an expired delegated token's row is kept
/// (C9).
pub const DELEGATED_TOKEN_RETENTION: &str = "identity.delegated-tokens.retention-hours";
/// The delegated-token settings: guard settings, platform scope only (kn-dev spec p5/01 C19).
pub const DELEGATED_TOKEN_SETTINGS: [&str; 3] = [
    DELEGATED_TOKEN_TTL,
    DELEGATED_TOKEN_AUDIT_WINDOW,
    DELEGATED_TOKEN_RETENTION,
];
/// `identity.core-keys.refresh-interval-seconds`: the backstop refresh of core's grant keys (C20).
pub const CORE_KEYS_REFRESH: &str = "identity.core-keys.refresh-interval-seconds";
/// `identity.core-keys.min-refresh-interval-seconds`: the floor between two refreshes an unknown
/// `kid` starts (C20).
pub const CORE_KEYS_MIN_REFRESH: &str = "identity.core-keys.min-refresh-interval-seconds";
/// The service-token and core-key settings: guard settings, platform scope only (C27).
pub const SERVICE_TOKEN_SETTINGS: [&str; 5] = [
    SERVICE_TOKEN_TTL,
    SERVICE_TOKEN_AUDIT_WINDOW,
    SERVICE_TOKEN_RETENTION,
    CORE_KEYS_REFRESH,
    CORE_KEYS_MIN_REFRESH,
];
/// `identity.connected-apps.secret-default-days`: a new app secret's lifetime when the request
/// names none (kn-dev spec p5/08 C6, C25).
pub const APP_SECRET_DEFAULT_DAYS: &str = "identity.connected-apps.secret-default-days";
/// `identity.connected-apps.secret-max-days`: a new app secret's longest lifetime (C6, C25).
pub const APP_SECRET_MAX_DAYS: &str = "identity.connected-apps.secret-max-days";
/// `identity.connected-apps.max-live-machine-grants`: an app's cap of live machine grants (C12).
pub const APP_MAX_LIVE_MACHINE_GRANTS: &str = "identity.connected-apps.max-live-machine-grants";
/// `identity.connected-apps.audit-window-seconds`: the coalescing window of the app entries (C22).
pub const APP_AUDIT_WINDOW: &str = "identity.connected-apps.audit-window-seconds";
/// `identity.grant-retention.max-age-days`: how long an expired grant is kept (C24).
pub const GRANT_RETENTION_MAX_AGE_DAYS: &str = "identity.grant-retention.max-age-days";
/// `identity.grant-retention.dry-run`: the retention job counts and deletes nothing (C24).
pub const GRANT_RETENTION_DRY_RUN: &str = "identity.grant-retention.dry-run";
/// The connected-app and grant-retention settings (kn-dev spec p5/08 C25), each a guard.
pub const CONNECTED_APP_SETTINGS: [&str; 6] = [
    APP_SECRET_DEFAULT_DAYS,
    APP_SECRET_MAX_DAYS,
    APP_MAX_LIVE_MACHINE_GRANTS,
    APP_AUDIT_WINDOW,
    GRANT_RETENTION_MAX_AGE_DAYS,
    GRANT_RETENTION_DRY_RUN,
];
/// Core's `platform.ui-base-url` (X4 e): the claim page's "Continue to sign in" link.
pub const UI_BASE_URL: &str = "platform.ui-base-url";
/// kn-edge's `native.apple.app-ids` (kn-dev spec p8/02 R51, p8/03 R3).
pub const APPLE_APP_IDS: &str = "native.apple.app-ids";
/// kn-edge's `native.android.app-ids` (kn-dev spec p8/03 R3).
pub const ANDROID_APP_IDS: &str = "native.android.app-ids";
/// `identity.dpop.proof-max-age-seconds` (kn-dev spec p8/03 R7).
pub const DPOP_PROOF_MAX_AGE: &str = "identity.dpop.proof-max-age-seconds";
/// `identity.refresh.retry-window-seconds` (kn-dev spec p8/03 R9).
pub const REFRESH_RETRY_WINDOW: &str = "identity.refresh.retry-window-seconds";
/// `identity.device-code.ttl-seconds` (kn-dev spec p8/03 R16), shortened only.
pub const DEVICE_CODE_TTL: &str = "identity.device-code.ttl-seconds";
/// `identity.client-metadata-documents.enabled` (kn-dev spec p8/07 C7).
pub const URL_CLIENTS_ENABLED: &str = "identity.client-metadata-documents.enabled";
/// `identity.client-metadata-documents.allowed-hosts` (kn-dev spec p8/07 C7, C17).
pub const URL_CLIENTS_ALLOWED_HOSTS: &str = "identity.client-metadata-documents.allowed-hosts";
/// `identity.oauth-resources.access-token-ttl-seconds` (kn-dev spec p8/07 C13).
pub const RESOURCE_TOKEN_TTL: &str = "identity.oauth-resources.access-token-ttl-seconds";
/// `identity.oauth-resources.max-live-grants-per-client` (kn-dev spec p8/07 C13).
pub const RESOURCE_MAX_LIVE_GRANTS: &str = "identity.oauth-resources.max-live-grants-per-client";
/// `identity.device-code.interval-seconds` (kn-dev spec p8/03 R16).
pub const DEVICE_CODE_INTERVAL: &str = "identity.device-code.interval-seconds";
/// `identity.device-code.max-failed-approvals` (kn-dev spec p8/03 R17).
pub const DEVICE_MAX_FAILED_APPROVALS: &str = "identity.device-code.max-failed-approvals";
/// `identity.device-code.failure-window-seconds` (kn-dev spec p8/03 R17).
pub const DEVICE_FAILURE_WINDOW: &str = "identity.device-code.failure-window-seconds";

#[derive(Deserialize)]
struct DefinitionFile {
    records: Vec<serde_json::Map<String, Value>>,
}

/// The package's definitions, owned by [`OWNER`]. The file is checked by this crate's tests, so
/// a record that does not parse is left out here.
pub fn definitions() -> Vec<Definition> {
    let Ok(file) = serde_json::from_str::<DefinitionFile>(DEFINITIONS_JSON) else {
        return Vec::new();
    };
    file.records
        .into_iter()
        .filter_map(|mut record| {
            record.insert("owner".into(), Value::String(OWNER.into()));
            serde_json::from_value(Value::Object(record)).ok()
        })
        .collect()
}

/// The registry of the compiled definitions: the fallback before the first load.
pub fn fallback_registry() -> Registry {
    Registry::fallback(definitions())
}

/// The argon2id parameters (`identity.password.argon2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Argon2Params {
    /// Memory in KiB.
    pub memory_kib: u32,
    /// Passes.
    pub iterations: u32,
    /// Lanes.
    pub parallelism: u32,
}

impl Default for Argon2Params {
    fn default() -> Self {
        Self {
            memory_kib: 19_456,
            iterations: 2,
            parallelism: 1,
        }
    }
}

/// The session cookie's `SameSite`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum SameSite {
    /// `Lax`, the default.
    Lax,
    /// `Strict`.
    Strict,
}

impl SameSite {
    /// The attribute value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lax => "Lax",
            Self::Strict => "Strict",
        }
    }
}

/// kn-identity's view of the settings.
#[derive(Clone)]
pub struct IdentitySettings {
    settings: Settings,
    compiled: Arc<Registry>,
    observed: Arc<Mutex<Observed>>,
}

impl std::fmt::Debug for IdentitySettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdentitySettings").finish_non_exhaustive()
    }
}

/// What the last config delivery saw of the values whose changes are `security` lines.
#[derive(Default)]
struct Observed {
    clients: Option<Value>,
    direct_login: Option<bool>,
    bounds_registry: Option<Arc<Registry>>,
}

/// The effective values of one context (the platform, or one tenant).
#[derive(Clone)]
pub struct Values {
    view: View,
    compiled: Arc<Registry>,
}

impl Values {
    /// The platform values of `registry`, falling back to the compiled defaults like
    /// [`IdentitySettings::platform`]: a one-shot job's view, read from core's tables before core
    /// serves (`provision-identity-buckets`, spec p1/09a §9 item 2).
    pub fn of_registry(registry: Registry) -> Self {
        Self {
            view: View::new(Arc::new(registry), None),
            compiled: Arc::new(fallback_registry()),
        }
    }

    /// The value of `key`: the effective value when core's registry knows the key and it
    /// deserializes as `T`, else the compiled default. A key that is neither is a programming
    /// error caught by the tests; it answers `T::default()`.
    pub fn get<T: DeserializeOwned + Default>(&self, key: &str) -> T {
        if let Ok(value) = self.view.get::<T>(key) {
            return value;
        }
        match self.compiled.definition(key) {
            Some(definition) => serde_json::from_value(definition.default.clone()).unwrap_or_default(),
            None => T::default(),
        }
    }

    /// The value of a key core owns (spec p2/11 → Settings: `audit.*`), not in kn-identity's
    /// package: `None` until core's layers name it.
    pub fn core_u64(&self, key: &str) -> Option<u64> {
        self.view.get::<u64>(key).ok()
    }

    fn get_u64(&self, key: &str) -> u64 {
        let value = self.get::<u64>(key);
        let Some(definition) = self.compiled.definition(key) else {
            return value;
        };
        let min = definition.schema.get("minimum").and_then(Value::as_u64).unwrap_or(0);
        let max = definition
            .schema
            .get("maximum")
            .and_then(Value::as_u64)
            .unwrap_or(u64::MAX);
        if (min..=max).contains(&value) {
            value
        } else {
            definition.default.as_u64().unwrap_or_default()
        }
    }

    /// Current bounded worker controls; never reads automatic/password policy.
    pub fn delivery(&self) -> Delivery {
        Delivery {
            poll: self.millis("identity.delivery.poll-ms"),
            batch_size: usize::try_from(self.get_u64("identity.delivery.batch-size")).unwrap_or(1),
            retry_delay: self.millis("identity.delivery.retry-delay-ms"),
            call_timeout: self.millis("identity.delivery.call-timeout-ms"),
            work_retention: Duration::from_secs(self.get_u64("identity.delivery.work-retention-seconds")),
            max_request_bytes: usize::try_from(self.get_u64("identity.delivery.max-request-bytes")).unwrap_or(1024),
            decision_deadline: self.millis("identity.delivery.decision-deadline-ms"),
            stream_max_bytes: i64::try_from(self.get_u64("identity.delivery.stream-max-bytes")).unwrap_or(1048576),
            quarantine_max_bytes: self.get_u64("identity.delivery.quarantine-max-bytes"),
        }
    }

    /// `identity.audit.coalesce-seconds`.
    pub fn audit_coalesce(&self) -> Duration {
        Duration::from_secs(self.get_u64(AUDIT_COALESCE))
    }

    /// `identity.audit.max-open-windows`.
    pub fn audit_max_windows(&self) -> i64 {
        i64::try_from(self.get_u64(AUDIT_MAX_WINDOWS)).unwrap_or(i64::MAX)
    }

    /// `identity.audit.admission.tenant-in-flight`.
    pub fn admission_tenant(&self) -> usize {
        usize::try_from(self.get_u64(ADMISSION_TENANT)).unwrap_or(usize::MAX)
    }

    /// `identity.audit.admission.address-in-flight`.
    pub fn admission_address(&self) -> usize {
        usize::try_from(self.get_u64(ADMISSION_ADDRESS)).unwrap_or(usize::MAX)
    }

    /// Current hashing-pool setting; zero means the CPU-derived default.
    pub fn hash_workers(&self) -> usize {
        usize::try_from(self.get_u64(HASH_WORKERS)).unwrap_or(0)
    }
    /// The concurrency bound of the next principal gap sweep.
    pub fn sweep_reads(&self) -> usize {
        usize::try_from(self.get_u64(SWEEP_READS)).unwrap_or(1).max(1)
    }
    /// The redelivery delay of the next failed event.
    pub fn sweep_retry(&self) -> Duration {
        self.millis(SWEEP_RETRY)
    }
    /// The effective edge body limit, with the shared service fallback before layers load.
    pub fn max_body_bytes(&self) -> u64 {
        self.view
            .get::<u64>(MAX_BODY_BYTES)
            .unwrap_or(kn_service::body_limit::MAX_BODY_BYTES)
    }

    fn millis(&self, key: &str) -> Duration {
        Duration::from_millis(self.get_u64(key))
    }

    /// `identity.kv.timeout-ms`.
    pub fn kv_timeout(&self) -> Duration {
        self.millis(KV_TIMEOUT)
    }

    /// `identity.core-call.timeout-ms`.
    pub fn core_timeout(&self) -> Duration {
        self.millis(CORE_TIMEOUT)
    }

    /// `identity.authorize.pending-ttl-seconds`.
    pub fn pending_ttl(&self) -> Duration {
        Duration::from_secs(self.get_u64(PENDING_TTL))
    }

    /// `identity.authorize.max-request-bytes`.
    pub fn max_request_bytes(&self) -> usize {
        usize::try_from(self.get_u64(MAX_REQUEST_BYTES)).unwrap_or(usize::MAX)
    }

    /// `identity.authorize.max-parameter-bytes`.
    pub fn max_parameter_bytes(&self) -> usize {
        usize::try_from(self.get_u64(MAX_PARAMETER_BYTES)).unwrap_or(usize::MAX)
    }

    /// `identity.session.cookie-name`.
    pub fn cookie_name(&self) -> String {
        self.get::<String>(COOKIE_NAME)
    }

    /// `identity.session.cookie-same-site`.
    pub fn same_site(&self) -> SameSite {
        match self.get::<String>(COOKIE_SAME_SITE).as_str() {
            "Strict" => SameSite::Strict,
            _ => SameSite::Lax,
        }
    }

    /// `identity.session.max-age-seconds`, shortened only (spec 09b finding 19): the smaller of
    /// this context's effective value and the value it would get without its tenant value.
    pub fn session_max_age(&self) -> Duration {
        self.shortened(SESSION_MAX_AGE)
    }

    /// `identity.session.idle-timeout-seconds`, shortened only; read when a session is used, so
    /// a change applies to live sessions at once (finding 22).
    pub fn session_idle(&self) -> Duration {
        self.shortened(SESSION_IDLE)
    }

    /// `identity.refresh.idle-timeout-seconds`, shortened only; read when a refresh token is
    /// issued.
    pub fn refresh_idle(&self) -> Duration {
        self.shortened(REFRESH_IDLE)
    }

    /// `identity.dpop.proof-max-age-seconds` (kn-dev spec p8/03 R7).
    pub fn dpop_proof_max_age(&self) -> Duration {
        Duration::from_secs(self.get_u64(DPOP_PROOF_MAX_AGE))
    }

    /// `identity.refresh.retry-window-seconds` (kn-dev spec p8/03 R9); zero turns the retry off.
    pub fn refresh_retry_window(&self) -> Duration {
        Duration::from_secs(self.get_u64(REFRESH_RETRY_WINDOW))
    }

    /// `identity.device-code.ttl-seconds`, shortened only (kn-dev spec p8/03 R16).
    pub fn device_code_ttl(&self) -> Duration {
        self.shortened(DEVICE_CODE_TTL)
    }

    /// `identity.device-code.interval-seconds` (kn-dev spec p8/03 R16).
    pub fn device_code_interval(&self) -> Duration {
        Duration::from_secs(self.get_u64(DEVICE_CODE_INTERVAL))
    }

    /// `identity.device-code.max-failed-approvals` and `.failure-window-seconds` (kn-dev spec
    /// p8/03 R17).
    pub fn device_approval_failures(&self) -> (u64, Duration) {
        (
            self.get_u64(DEVICE_MAX_FAILED_APPROVALS),
            Duration::from_secs(self.get_u64(DEVICE_FAILURE_WINDOW)),
        )
    }

    /// `identity.refresh.max-age-seconds`, shortened only; read when a family starts.
    pub fn refresh_max_age(&self) -> Duration {
        self.shortened(REFRESH_MAX_AGE)
    }

    /// The smaller of this context's effective value of `key` and the value it would get
    /// without its tenant value (finding 19): a platform or tier value lowered later wins over
    /// an older, longer tenant value.
    fn shortened(&self, key: &str) -> Duration {
        let effective = self.get_u64(key);
        let inherited = self.inherited_u64(key).unwrap_or(effective);
        Duration::from_secs(effective.min(inherited))
    }

    /// kn-identity's relay settings (`identity.outbox.relay.*`, `identity.outbox.stats-interval-ms`).
    pub fn relay(&self) -> kn_outbox::RelaySettings {
        let d = kn_outbox::RelaySettings::default();
        kn_outbox::RelaySettings {
            tasks: usize::try_from(self.get_u64(RELAY_TASKS)).unwrap_or(1).max(1),
            batch_size: u32::try_from(self.get_u64(RELAY_BATCH_SIZE)).unwrap_or(d.batch_size),
            poll: self.millis(RELAY_POLL),
            ack_timeout: self.millis(RELAY_ACK_TIMEOUT),
            idle_in_transaction_timeout: self.millis(RELAY_IDLE_IN_TX),
            stats_interval: self.millis(OUTBOX_STATS_INTERVAL),
        }
    }

    /// The value of `key` below the tenant scope (tier, platform or default), when core's
    /// registry knows the key.
    fn inherited_u64(&self, key: &str) -> Option<u64> {
        let chain = self.view.chain(key).ok()?;
        chain
            .iter()
            .filter(|entry| entry.scope != "tenant")
            .find(|entry| entry.scope == "default" || entry.set == Some(true))
            .and_then(|entry| entry.value.as_ref())
            .and_then(Value::as_u64)
    }

    /// `identity.password.lockout-threshold`.
    pub fn lockout_threshold(&self) -> i32 {
        i32::try_from(self.get_u64(LOCKOUT_THRESHOLD)).unwrap_or(5)
    }

    /// `identity.password.lockout-duration-seconds`.
    pub fn lockout_duration(&self) -> Duration {
        Duration::from_secs(self.get_u64(LOCKOUT_DURATION))
    }

    /// `identity.password.max-age-days`: `None` when 0 (passwords never expire; kn-dev spec p5/04
    /// C7).
    pub fn max_age(&self) -> Option<jiff::SignedDuration> {
        match self.get_u64(MAX_AGE_DAYS) {
            0 => None,
            days => Some(jiff::SignedDuration::from_hours(
                i64::try_from(days.min(3650)).unwrap_or(3650) * 24,
            )),
        }
    }

    /// `identity.password.history-depth` of this context (kn-dev spec p5/04 C5).
    pub fn history_depth(&self) -> u32 {
        u32::try_from(self.get_u64(HISTORY_DEPTH)).unwrap_or(3).clamp(1, 24)
    }

    /// `identity.password.argon2`.
    pub fn argon2(&self) -> Argon2Params {
        let fallback = Argon2Params::default();
        let params: Option<Argon2Params> = self.get(ARGON2);
        params.unwrap_or(fallback)
    }

    /// `identity.password.hash-queue`.
    pub fn hash_queue(&self) -> usize {
        usize::try_from(self.get_u64(HASH_QUEUE)).unwrap_or(64)
    }

    /// `identity.sign-in.min-failure-ms`.
    pub fn min_failure(&self) -> Duration {
        self.millis(MIN_FAILURE)
    }

    /// `identity.mfa.*` (kn-dev spec p5/05 C10), read live per step. The guessing limits are
    /// platform scope only, so a tenant's values are the platform's.
    pub fn mfa(&self) -> Mfa {
        let secs = |key| i64::try_from(self.get_u64(key)).unwrap_or(i64::MAX);
        Mfa {
            skew_steps: i64::try_from(self.get_u64("identity.mfa.totp.skew-steps").min(1)).unwrap_or(1),
            max_failures: i32::try_from(self.get_u64("identity.mfa.max-failures")).unwrap_or(5),
            lock_seconds: secs("identity.mfa.lock-seconds"),
            lock_max_seconds: secs("identity.mfa.lock-max-seconds"),
            lock_notice_interval_seconds: secs("identity.mfa.lock-notice-interval-seconds"),
            recovery_codes: usize::try_from(self.get_u64("identity.mfa.recovery-codes")).unwrap_or(10),
            reset_max_auth_age_seconds: secs("identity.mfa.reset-max-auth-age-seconds"),
        }
    }

    /// `identity.federation.*` (kn-dev spec p5/06 → Settings), read live per step.
    pub fn federation(&self) -> Federation {
        let secs = |key| Duration::from_secs(self.get_u64(key));
        Federation {
            state_ttl: secs(FEDERATION_STATE_TTL),
            link_ttl: secs(FEDERATION_LINK_TTL),
            timeout: self.millis(FEDERATION_TIMEOUT),
            max_bytes: usize::try_from(self.get_u64(FEDERATION_MAX_BYTES)).unwrap_or(65_536),
            jwks_max_age: secs(FEDERATION_JWKS_MAX_AGE),
            jwks_min_refetch: secs(FEDERATION_JWKS_MIN_REFETCH),
            skew: secs(FEDERATION_SKEW),
            max_token_age: secs(FEDERATION_MAX_TOKEN_AGE),
        }
    }

    /// The back-channel logout knobs (kn-dev spec p10/14 R19, R20).
    pub fn backchannel(&self) -> Backchannel {
        Backchannel {
            max_bytes: usize::try_from(self.get_u64(BACKCHANNEL_MAX_BYTES)).unwrap_or(8192),
            max_age: Duration::from_secs(self.get_u64(BACKCHANNEL_MAX_AGE)),
        }
    }

    /// `identity.impersonation.*` (kn-dev spec p10/14 R38) at this layer, read live per request.
    pub fn impersonation(&self) -> Impersonation {
        Impersonation {
            enabled: self.get::<bool>(IMPERSONATION_ENABLED),
            max_ttl: Duration::from_secs(self.get_u64(IMPERSONATION_MAX_TTL)),
            max_auth_age: i64::try_from(self.get_u64(IMPERSONATION_MAX_AUTH_AGE)).unwrap_or(300),
            max_concurrent: usize::try_from(self.get_u64(IMPERSONATION_MAX_CONCURRENT)).unwrap_or(1),
            notify_user: self.get::<bool>(IMPERSONATION_NOTIFY_USER),
        }
    }

    /// `identity.impersonation.sweep-seconds` (platform, kn-dev spec p10/14 R44).
    pub fn impersonation_sweep(&self) -> Duration {
        Duration::from_secs(self.get_u64(IMPERSONATION_SWEEP))
    }

    /// `identity.client-metadata-documents.enabled` (kn-dev spec p8/07 C7).
    pub fn url_clients_enabled(&self) -> bool {
        self.get::<bool>(URL_CLIENTS_ENABLED)
    }

    /// `identity.client-metadata-documents.allowed-hosts` at this layer (empty: any host).
    pub fn url_client_hosts(&self) -> Vec<String> {
        self.get::<Vec<String>>(URL_CLIENTS_ALLOWED_HOSTS)
    }

    /// `identity.oauth-resources.access-token-ttl-seconds` (kn-dev spec p8/07 C13).
    pub fn resource_token_ttl(&self) -> u64 {
        self.get_u64(RESOURCE_TOKEN_TTL)
    }

    /// `identity.oauth-resources.max-live-grants-per-client` (kn-dev spec p8/07 C13).
    pub fn resource_max_live_grants(&self) -> u64 {
        self.get_u64(RESOURCE_MAX_LIVE_GRANTS)
    }

    /// `identity.client-metadata-documents.*`'s fetch knobs (kn-dev spec p8/07 C8), platform
    /// scope only.
    pub fn document_fetch(&self) -> DocumentFetch {
        let count = |key: &str| usize::try_from(self.get_u64(key)).unwrap_or(usize::MAX);
        let secs = |key: &str| Duration::from_secs(self.get_u64(key));
        let k = |name: &str| format!("identity.client-metadata-documents.{name}");
        DocumentFetch {
            private_hosts: self.get::<Vec<String>>(&k("private-hosts")),
            timeout: self.millis(&k("fetch-timeout-ms")),
            max_bytes: count(&k("max-bytes")),
            cache_max: secs(&k("cache-max-seconds")),
            negative: secs(&k("negative-cache-seconds")),
            entries: count(&k("cache-entries")),
            max_concurrent: count(&k("max-concurrent-fetches")),
            max_per_host: count(&k("max-concurrent-per-host")),
            per_host_per_minute: count(&k("per-host-fetches-per-minute")),
        }
    }

    /// The document fetch's egress policy (kn-dev spec p8/07 C8): `net.egress.*`'s ports and
    /// denied ranges, but only `…private-hosts` as exceptions, never `net.egress.allowed-hosts`.
    pub fn document_egress_policy(&self, private_hosts: &[String]) -> Option<kn_egress::Policy> {
        let ports: Vec<u16> = self.view.get("net.egress.allowed-ports").ok()?;
        let cidrs: Vec<String> = self.view.get("net.egress.denied-cidrs").ok()?;
        kn_egress::Policy::new(&ports, private_hosts, &cidrs).ok()
    }

    /// The outbound guard's policy, `net.egress.*` (kn-dev spec p3/05 C18), core's keys. `None`
    /// while core's layers lack one or a value does not parse: every destination is refused.
    pub fn egress_policy(&self) -> Option<kn_egress::Policy> {
        let ports: Vec<u16> = self.view.get("net.egress.allowed-ports").ok()?;
        let hosts: Vec<String> = self.view.get("net.egress.allowed-hosts").unwrap_or_default();
        let cidrs: Vec<String> = self.view.get("net.egress.denied-cidrs").ok()?;
        kn_egress::Policy::new(&ports, &hosts, &cidrs).ok()
    }

    /// `identity.claim-link.ttl-seconds`.
    pub fn claim_link_ttl(&self) -> Duration {
        Duration::from_secs(self.get_u64(CLAIM_LINK_TTL))
    }

    /// `identity.recovery-link.retention-days` (kn-dev spec p5/03 C16).
    pub fn recovery_retention(&self) -> Duration {
        Duration::from_secs(self.get_u64(RECOVERY_RETENTION).saturating_mul(86_400))
    }

    /// `identity.password-reset.*` (kn-dev spec p5/03 → Settings), read live per request.
    pub fn recovery(&self) -> Recovery {
        let secs = |key| Duration::from_secs(self.get_u64(key));
        Recovery {
            enabled: self.get::<bool>(RESET_ENABLED),
            ttl: secs(RESET_TTL),
            max_per_window: self.get_u64(RESET_MAX),
            window: secs(RESET_WINDOW),
            tenant_max_per_hour: self.get_u64(RESET_TENANT_MAX),
            lock_wait: self.millis(RESET_LOCK_WAIT),
            verify_ttl: secs(VERIFY_TTL),
            verify_max_per_window: self.get_u64(VERIFY_MAX),
            verify_window: secs(VERIFY_WINDOW),
        }
    }

    /// `identity.magic-link.ttl-seconds`.
    pub fn magic_link_ttl(&self) -> Duration {
        Duration::from_secs(self.get_u64(MAGIC_LINK_TTL))
    }

    /// `identity.magic-link.max-links`.
    pub fn magic_link_max_per_window(&self) -> i64 {
        i64::try_from(self.get_u64(MAGIC_LINK_MAX_PER_WINDOW)).unwrap_or(i64::MAX)
    }

    /// `identity.magic-link.window-seconds`.
    pub fn magic_link_window(&self) -> Duration {
        Duration::from_secs(self.get_u64(MAGIC_LINK_WINDOW))
    }

    /// `identity.portal-invite.ttl-seconds`.
    pub fn portal_invite_ttl(&self) -> Duration {
        Duration::from_secs(self.get_u64(PORTAL_INVITE_TTL))
    }

    /// `identity.portal-signup.ttl-seconds` (kn-dev spec p5/11): a signup link's and its user's
    /// pending lifetime.
    pub fn portal_signup_ttl(&self) -> Duration {
        Duration::from_secs(self.get_u64(PORTAL_SIGNUP_TTL))
    }

    /// `identity.portal-signup.tenant-max-per-hour`.
    pub fn portal_signup_tenant_max_per_hour(&self) -> i64 {
        i64::try_from(self.get_u64(PORTAL_SIGNUP_TENANT_MAX_PER_HOUR)).unwrap_or(i64::MAX)
    }

    /// `identity.portal-signup.cleanup-batch` (core reads it; kn-identity only repeats while
    /// core answers `more`).
    pub fn portal_signup_cleanup_batch(&self) -> u64 {
        self.get_u64(PORTAL_SIGNUP_CLEANUP_BATCH)
    }

    /// `identity.portal-signup.work-timeout-ms`: the detached signup work's own deadline.
    pub fn portal_signup_work_timeout(&self) -> Duration {
        self.millis(PORTAL_SIGNUP_WORK_TIMEOUT)
    }

    /// `identity.portal-signup.max-concurrent`: the signup work pool's size, per replica.
    pub fn portal_signup_max_concurrent(&self) -> usize {
        usize::try_from(self.get_u64(PORTAL_SIGNUP_MAX_CONCURRENT)).unwrap_or(1)
    }

    /// `identity.sign-in-links.ttl-seconds`: a headless link-code's lifetime.
    pub fn sign_in_links_ttl(&self) -> Duration {
        Duration::from_secs(self.get_u64(SIGN_IN_LINKS_TTL))
    }

    /// `identity.bot-challenge.max-number`.
    pub fn bot_challenge_max_number(&self) -> u64 {
        self.get_u64(BOT_CHALLENGE_MAX_NUMBER)
    }

    /// `identity.bot-challenge.ttl-seconds`.
    pub fn bot_challenge_ttl(&self) -> Duration {
        Duration::from_secs(self.get_u64(BOT_CHALLENGE_TTL))
    }

    /// `identity.bot-challenge.sign-in-links`: whether a headless sign-in request needs a solved
    /// challenge (a signup always does).
    pub fn bot_challenge_sign_in_links(&self) -> bool {
        self.get::<bool>(BOT_CHALLENGE_SIGN_IN_LINKS)
    }

    /// `identity.portal.landing-app`: the `connected-apps` name whose `initiateLoginUri` an
    /// invite lands on, if any.
    pub fn portal_landing_app(&self) -> Option<String> {
        self.get::<Option<String>>(PORTAL_LANDING_APP)
            .filter(|name| !name.is_empty())
    }

    /// `identity.sign-in-link.retention-days`.
    pub fn sign_in_link_retention(&self) -> Duration {
        Duration::from_secs(self.get_u64(SIGN_IN_LINK_RETENTION) * 86_400)
    }

    /// `identity.bootstrap.claim-link-ttl-minutes`.
    pub fn bootstrap_link_ttl(&self) -> Duration {
        Duration::from_secs(self.get_u64(BOOTSTRAP_LINK_TTL) * 60)
    }

    /// `identity.service-tokens.ttl-seconds`.
    pub fn service_token_ttl(&self) -> Duration {
        Duration::from_secs(self.get_u64(SERVICE_TOKEN_TTL))
    }

    /// `identity.service-tokens.audit-window-seconds`.
    pub fn service_token_audit_window(&self) -> Duration {
        Duration::from_secs(self.get_u64(SERVICE_TOKEN_AUDIT_WINDOW))
    }

    /// `identity.connected-apps.secret-default-days`.
    pub fn app_secret_default_days(&self) -> u64 {
        self.get_u64(APP_SECRET_DEFAULT_DAYS)
    }

    /// `identity.connected-apps.secret-max-days`.
    pub fn app_secret_max_days(&self) -> u64 {
        self.get_u64(APP_SECRET_MAX_DAYS)
    }

    /// `identity.connected-apps.max-live-machine-grants`.
    pub fn app_max_live_machine_grants(&self) -> u64 {
        self.get_u64(APP_MAX_LIVE_MACHINE_GRANTS)
    }

    /// `identity.connected-apps.audit-window-seconds`.
    pub fn app_audit_window(&self) -> Duration {
        Duration::from_secs(self.get_u64(APP_AUDIT_WINDOW))
    }

    /// `identity.grant-retention.max-age-days`.
    pub fn grant_retention_max_age_days(&self) -> u64 {
        self.get_u64(GRANT_RETENTION_MAX_AGE_DAYS)
    }

    /// `identity.grant-retention.dry-run`.
    pub fn grant_retention_dry_run(&self) -> bool {
        self.get::<bool>(GRANT_RETENTION_DRY_RUN)
    }

    /// `identity.service-tokens.retention-hours`.
    pub fn service_token_retention(&self) -> Duration {
        Duration::from_secs(self.get_u64(SERVICE_TOKEN_RETENTION).saturating_mul(3600))
    }

    /// `identity.delegated-tokens.ttl-seconds`.
    pub fn delegated_token_ttl(&self) -> Duration {
        Duration::from_secs(self.get_u64(DELEGATED_TOKEN_TTL))
    }

    /// `identity.delegated-tokens.audit-window-seconds`.
    pub fn delegated_token_audit_window(&self) -> Duration {
        Duration::from_secs(self.get_u64(DELEGATED_TOKEN_AUDIT_WINDOW))
    }

    /// `identity.delegated-tokens.retention-hours`.
    pub fn delegated_token_retention(&self) -> Duration {
        Duration::from_secs(self.get_u64(DELEGATED_TOKEN_RETENTION).saturating_mul(3600))
    }

    /// `identity.core-keys.refresh-interval-seconds`.
    pub fn core_keys_refresh(&self) -> Duration {
        Duration::from_secs(self.get_u64(CORE_KEYS_REFRESH))
    }

    /// `identity.core-keys.min-refresh-interval-seconds`.
    pub fn core_keys_min_refresh(&self) -> Duration {
        Duration::from_secs(self.get_u64(CORE_KEYS_MIN_REFRESH))
    }

    /// `identity.clients`, the usable ones (`clients::usable`).
    pub fn clients(&self) -> Vec<Client> {
        clients::usable(&self.get::<Value>(CLIENTS))
    }

    /// The usable client `client_id`.
    pub fn client(&self, client_id: &str) -> Option<Client> {
        self.clients().into_iter().find(|c| c.client_id == client_id)
    }

    /// The origins that are listed: `identity.cors.allowed-origins`, and the platform's own address
    /// ([`Self::platform_origin`]).
    pub fn cors_origins(&self) -> Vec<String> {
        let mut origins = self.get::<Vec<String>>(CORS_ORIGINS);
        if let Some(own) = self.platform_origin().filter(|own| !origins.contains(own)) {
            origins.push(own);
        }
        origins
    }

    /// The platform's own address as an origin (kn-dev spec ops/dev-quickstart C3): where the shell
    /// signs in without being listed. It is [`Self::ui_base_url`] when that is a bare origin, on
    /// `https` or on a loopback host; anything else is none.
    pub fn platform_origin(&self) -> Option<String> {
        let url = url::Url::parse(&self.ui_base_url()?).ok()?;
        let safe = url.scheme() == "https" || (url.scheme() == "http" && crate::config::is_loopback_host(&url));
        let origin = url.origin().ascii_serialization();
        // The parser writes a bare origin with the path `/`.
        (safe && url.as_str() == format!("{origin}/")).then_some(origin)
    }

    /// `identity.direct-login.enabled`.
    pub fn direct_login_enabled(&self) -> bool {
        self.get::<bool>(DIRECT_LOGIN_ENABLED)
    }

    /// `identity.direct-login.client-id`.
    pub fn direct_login_client(&self) -> String {
        self.get::<String>(DIRECT_LOGIN_CLIENT)
    }

    /// The new-password rules of this context.
    pub fn password_rules(&self) -> crate::password::policy::Rules {
        crate::password::policy::Rules {
            min_length: usize::try_from(self.get_u64(MIN_LENGTH)).unwrap_or(15),
            max_length: usize::try_from(self.get_u64(MAX_LENGTH)).unwrap_or(128),
            dictionary_check: self.get::<bool>(DICTIONARY_CHECK),
            personal_data_check: self.get::<bool>(PERSONAL_DATA_CHECK),
            classes: crate::password::policy::Classes::of(
                &self.get::<Vec<crate::password::policy::CharacterClass>>(REQUIRED_CLASSES),
            ),
        }
    }

    /// Whether `resource` (normalized) is a resource URI kn-routes can build for the tenant
    /// `slug` (kn-dev spec p8/07 C2, C11 step 2): under
    /// `{platform.public-base-url}/{slug}/modules/`, with a module id, no query, no fragment.
    /// Whether a route carries it is core's answer (C11 step 4).
    pub fn resource_shape_ok(&self, slug: &str, resource: &str) -> bool {
        let Ok(base) = self.view.get::<String>(PUBLIC_BASE_URL) else {
            return false;
        };
        let Some(module) = kn_routes::module::resource_uri(&base, slug, "m", "/") else {
            return false;
        };
        let prefix = &module[..module.len() - 1];
        resource
            .strip_prefix(prefix)
            .is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'))
            && !resource.contains(['?', '#'])
            && resource.bytes().all(|b| (0x21..0x7f).contains(&b))
            && resource.len() <= 2048
    }

    /// The issuer of core's module calls, `{platform.public-base-url}/api/modules` (kn-dev spec
    /// p4/07 C18), or `None` while the base URL is unset.
    pub fn module_call_issuer(&self) -> Option<String> {
        let base: String = self.view.get(PUBLIC_BASE_URL).ok()?;
        let base = base.trim().trim_end_matches('/');
        (!base.is_empty()).then(|| format!("{base}/api/modules"))
    }

    /// Core's shared retention bounds (kn-dev spec p3/04 C4), `retention.batch-size` (100–10000)
    /// and `retention.max-batches` (1–1000), clamped to their schemas.
    pub fn retention_bounds(&self) -> (u64, u64) {
        (
            self.core_u64("retention.batch-size").unwrap_or(1000).clamp(100, 10000),
            self.core_u64("retention.max-batches").unwrap_or(20).clamp(1, 1000),
        )
    }

    /// The app schemes of the platform's native app ids (kn-dev spec p8/03 R3).
    pub fn native_schemes(&self) -> Vec<String> {
        let ids = |key: &str| self.view.get::<Vec<String>>(key).unwrap_or_default();
        let (apple, android) = (ids(APPLE_APP_IDS), ids(ANDROID_APP_IDS));
        clients::native_schemes(apple.iter().map(String::as_str), android.iter().map(String::as_str))
    }

    /// `platform.public-base-url` as stored, without a trailing slash; `None` when blank.
    pub fn public_base_url(&self) -> Option<String> {
        self.view
            .get::<String>(PUBLIC_BASE_URL)
            .ok()
            .map(|value| value.trim().trim_end_matches('/').to_owned())
            .filter(|value| !value.is_empty())
    }

    /// UI link base, falling back to the public platform base; blank means no link.
    pub fn ui_base_url(&self) -> Option<String> {
        [UI_BASE_URL, PUBLIC_BASE_URL].into_iter().find_map(|key| {
            self.view
                .get::<String>(key)
                .ok()
                .map(|value| value.trim().trim_end_matches('/').to_owned())
                .filter(|value| !value.is_empty())
        })
    }
}

impl IdentitySettings {
    /// kn-identity's reader over `settings`, whose fallback is [`fallback_registry`].
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            compiled: Arc::new(fallback_registry()),
            observed: Arc::default(),
        }
    }

    /// The underlying settings (startup load, config handler).
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The platform values.
    pub fn platform(&self) -> Values {
        Values {
            view: self.settings.platform(),
            compiled: self.compiled.clone(),
        }
    }

    /// A weak platform reader for configuring the settings source's own timeout.
    pub fn live_platform(&self) -> Live<Values> {
        let compiled = self.compiled.clone();
        self.settings.live_platform().map(move |view| Values {
            view,
            compiled: compiled.clone(),
        })
    }

    /// `tenant`'s effective values (tenant, tier, platform, default).
    pub async fn tenant(&self, tenant: TenantId) -> Result<Values, SettingsError> {
        Ok(Values {
            view: self.settings.tenant(tenant).await?,
            compiled: self.compiled.clone(),
        })
    }

    /// The config handler (rule 3): applies `delivery` to the settings, then writes one
    /// `security` line for each effective change of `identity.clients` (the client ids added,
    /// removed or changed, never a secret: the setting holds none) and of
    /// `identity.direct-login.enabled`.
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), SettingsError> {
        self.settings.apply(delivery).await?;
        self.observe();
        Ok(())
    }

    /// Records the current values of the observed keys, writing the `security` lines of their
    /// changes. The startup load calls it once (no line), every delivery after it.
    pub fn observe(&self) -> Vec<String> {
        let platform = self.platform();
        let clients = platform.get::<Value>(CLIENTS);
        let direct = platform.direct_login_enabled();
        let mut observed = self.observed.lock().unwrap_or_else(PoisonError::into_inner);
        let mut lines = Vec::new();
        let registry = self.settings.registry();
        if observed
            .bounds_registry
            .as_ref()
            .is_none_or(|previous| !Arc::ptr_eq(previous, &registry))
        {
            for definition in definitions() {
                if let Ok(value) = platform.view.get::<u64>(&definition.key) {
                    let min = definition.schema.get("minimum").and_then(Value::as_u64).unwrap_or(0);
                    let max = definition
                        .schema
                        .get("maximum")
                        .and_then(Value::as_u64)
                        .unwrap_or(u64::MAX);
                    if !(min..=max).contains(&value) {
                        tracing::warn!(setting = %definition.key, "out-of-schema integer; compiled default applies");
                    }
                }
            }
            observed.bounds_registry = Some(registry);
        }
        if let Some(before) = &observed.clients
            && *before != clients
        {
            let (added, removed, changed) = client_diff(before, &clients);
            tracing::info!(
                target: "security",
                action = "clients.changed",
                actor = "settings",
                added = ?added,
                removed = ?removed,
                changed = ?changed,
                "identity.clients changed"
            );
            lines.push("clients.changed".to_owned());
        }
        if let Some(before) = observed.direct_login
            && before != direct
        {
            tracing::info!(
                target: "security",
                action = "direct_login.enabled_changed",
                enabled = direct,
                "identity.direct-login.enabled changed"
            );
            lines.push("direct_login.enabled_changed".to_owned());
        }
        observed.clients = Some(clients);
        observed.direct_login = Some(direct);
        lines
    }
}

/// The client ids added, removed and changed between two values of `identity.clients`.
fn client_diff(before: &Value, after: &Value) -> (Vec<String>, Vec<String>, Vec<String>) {
    let index = |value: &Value| -> std::collections::BTreeMap<String, Value> {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| Some((c.get("clientId")?.as_str()?.to_owned(), c.clone())))
            .collect()
    };
    let (b, a) = (index(before), index(after));
    let added = a.keys().filter(|k| !b.contains_key(*k)).cloned().collect();
    let removed = b.keys().filter(|k| !a.contains_key(*k)).cloned().collect();
    let changed = a
        .iter()
        .filter(|(k, v)| b.get(*k).is_some_and(|old| old != *v))
        .map(|(k, _)| k.clone())
        .collect();
    (added, removed, changed)
}

/// The tenant-value check of `identity.session.max-age-seconds` (spec 09b finding 19): a tenant
/// value may not exceed the value the tenant would get without it, whoever writes it. Core's
/// validator hook for module definitions runs it (kn-core follow-up).
pub fn check_tenant_session_max_age(value: u64, inherited: u64) -> Result<(), String> {
    check_tenant_lifetime(SESSION_MAX_AGE, value, inherited)
}

/// The tenant-value check of every key in [`SHORTEN_ONLY`] (spec 09b finding 19): a tenant
/// value may not exceed the value the tenant would get without it, a grant holder's write
/// included. Any other key passes. Core's validator hook for module definitions runs it
/// (kn-core follow-up); readers also take the smaller value.
pub fn check_tenant_lifetime(key: &str, value: u64, inherited: u64) -> Result<(), String> {
    if SHORTEN_ONLY.contains(&key) && value > inherited {
        Err(format!("A tenant may only narrow {key}: at most {inherited}"))
    } else {
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use kn_settings::testing::StaticLayers;
    use kn_settings::{Exposure, Layers, PlatformValue, Scope, TenantLayer, TenantValue};
    use serde_json::json;

    use super::*;

    pub(crate) fn layers(values: Vec<(&str, Value)>) -> Layers {
        let mut definitions = definitions();
        // Borrowed platform/edge keys arrive from core's layers, never Identity's package.
        for (key, default, schema) in [
            (UI_BASE_URL, json!(""), json!({"type": "string"})),
            (
                APPLE_APP_IDS,
                json!([]),
                json!({"type": "array", "items": {"type": "string"}}),
            ),
            (
                ANDROID_APP_IDS,
                json!([]),
                json!({"type": "array", "items": {"type": "string"}}),
            ),
            (PUBLIC_BASE_URL, json!(""), json!({"type": "string"})),
            (MAX_BODY_BYTES, json!(10485760), json!({"type": "integer"})),
            ("retention.batch-size", json!(1000), json!({"type": "integer"})),
            ("retention.max-batches", json!(20), json!({"type": "integer"})),
            // Core's outbound guard (kn-dev spec p3/05 C18), as core's package defines it.
            (
                "net.egress.allowed-ports",
                json!([443]),
                json!({"type": "array", "items": {"type": "integer"}}),
            ),
            (
                "net.egress.allowed-hosts",
                json!([]),
                json!({"type": "array", "items": {"type": "string"}}),
            ),
            (
                "net.egress.denied-cidrs",
                json!([
                    "0.0.0.0/8",
                    "10.0.0.0/8",
                    "127.0.0.0/8",
                    "169.254.0.0/16",
                    "172.16.0.0/12",
                    "192.168.0.0/16",
                    "::1/128",
                    "fc00::/7",
                    "fe80::/10"
                ]),
                json!({"type": "array", "items": {"type": "string"}}),
            ),
        ] {
            let mut definition = definitions[0].clone();
            definition.key = key.to_owned();
            definition.default = default;
            definition.schema = schema;
            definition.allowed_scopes = vec![Scope::Platform, Scope::Tenant];
            definitions.push(definition);
        }
        Layers {
            definitions,
            tiers: Vec::new(),
            values: values
                .into_iter()
                .map(|(key, value)| PlatformValue {
                    scope: Scope::Platform,
                    tier_id: None,
                    key: key.into(),
                    value,
                })
                .collect(),
            tenant: None,
        }
    }

    /// Platform values of `values` over the compiled defaults, for handler tests.
    pub(crate) fn values_with(values: &[(&str, Value)]) -> Values {
        Values::of_registry(Registry::from_layers(layers(values.to_vec())))
    }

    async fn loaded(source: Arc<StaticLayers>) -> IdentitySettings {
        let settings = IdentitySettings::new(Settings::new(source, fallback_registry()));
        settings.settings().load().await.unwrap();
        settings
    }

    #[test]
    fn live_knobs_use_defaults_and_clamp_legacy_out_of_bounds_values() {
        let defaults = values_with(&[]);
        assert_eq!(defaults.hash_workers(), 0);
        assert_eq!(defaults.sweep_reads(), 8);
        assert_eq!(defaults.sweep_retry(), Duration::from_millis(1000));
        let changed = values_with(&[
            (HASH_WORKERS, json!(3)),
            (SWEEP_READS, json!(4)),
            (SWEEP_RETRY, json!(2500)),
            (MAX_REQUEST_BYTES, json!(8192)),
        ]);
        assert_eq!(changed.hash_workers(), 3);
        assert_eq!(changed.sweep_reads(), 4);
        assert_eq!(changed.sweep_retry(), Duration::from_millis(2500));
        assert_eq!(changed.get_u64(MAX_REQUEST_BYTES), 4096);
    }

    /// kn-dev spec p4/02 C27: the service-token and core-key settings are guard settings (a PAT or
    /// a principal token cannot change them), platform scope only, with the spec's bounds and
    /// defaults, and the readers answer the defaults and clamp a value out of bounds.
    #[test]
    fn service_token_settings_are_guards() {
        let expected = [
            (SERVICE_TOKEN_TTL, 300, 3600, 900),
            (SERVICE_TOKEN_AUDIT_WINDOW, 60, 86400, 3600),
            (SERVICE_TOKEN_RETENTION, 1, 720, 24),
            (CORE_KEYS_REFRESH, 30, 3600, 300),
            (CORE_KEYS_MIN_REFRESH, 1, 3600, 10),
        ];
        let all = definitions();
        for (key, min, max, default) in expected {
            let d = all
                .iter()
                .find(|d| d.key == key)
                .unwrap_or_else(|| panic!("{key} is defined"));
            assert!(d.guard, "{key} is a guard setting");
            assert_eq!(d.allowed_scopes, [Scope::Platform], "{key}");
            assert_eq!(d.exposure, Exposure::Platform, "{key}");
            assert_eq!(d.schema["minimum"], json!(min), "{key}");
            assert_eq!(d.schema["maximum"], json!(max), "{key}");
            assert_eq!(d.default, json!(default), "{key}");
        }
        assert_eq!(
            SERVICE_TOKEN_SETTINGS.to_vec(),
            expected.iter().map(|(key, ..)| *key).collect::<Vec<_>>()
        );
        let defaults = values_with(&[]);
        assert_eq!(defaults.service_token_ttl(), Duration::from_secs(900));
        assert_eq!(defaults.service_token_audit_window(), Duration::from_secs(3600));
        assert_eq!(defaults.service_token_retention(), Duration::from_secs(24 * 3600));
        assert_eq!(defaults.core_keys_refresh(), Duration::from_secs(300));
        assert_eq!(defaults.core_keys_min_refresh(), Duration::from_secs(10));
        let changed = values_with(&[(SERVICE_TOKEN_TTL, json!(600)), (CORE_KEYS_MIN_REFRESH, json!(0))]);
        assert_eq!(changed.service_token_ttl(), Duration::from_secs(600));
        assert_eq!(
            changed.core_keys_min_refresh(),
            Duration::from_secs(10),
            "out of bounds: the default"
        );
    }

    /// kn-dev spec p5/08 C25: the six connected-app and grant-retention settings are guard
    /// settings (no PAT, machine token or app user token changes one), with the spec's bounds,
    /// defaults, scopes and categories, and the readers answer the defaults.
    #[test]
    fn connected_app_settings_are_guards() {
        let all = definitions();
        /// Key, scopes, bounds, default, category.
        type Row<'a> = (&'a str, &'a [Scope], Option<(u64, u64)>, Value, &'a str);
        let expected: [Row<'_>; 6] = [
            (
                APP_SECRET_DEFAULT_DAYS,
                &[Scope::Platform, Scope::Tier, Scope::Tenant],
                Some((1, 3650)),
                json!(365),
                "identity",
            ),
            (
                APP_SECRET_MAX_DAYS,
                &[Scope::Platform, Scope::Tier, Scope::Tenant],
                Some((1, 3650)),
                json!(730),
                "identity",
            ),
            (
                APP_MAX_LIVE_MACHINE_GRANTS,
                &[Scope::Platform, Scope::Tier, Scope::Tenant],
                Some((1, 10000)),
                json!(100),
                "identity",
            ),
            (
                APP_AUDIT_WINDOW,
                &[Scope::Platform],
                Some((60, 86400)),
                json!(3600),
                "identity",
            ),
            (
                GRANT_RETENTION_MAX_AGE_DAYS,
                &[Scope::Platform, Scope::Tier, Scope::Tenant],
                Some((1, 3650)),
                json!(30),
                "retention",
            ),
            (
                GRANT_RETENTION_DRY_RUN,
                &[Scope::Platform, Scope::Tenant],
                None,
                json!(true),
                "retention",
            ),
        ];
        for (key, scopes, bounds, default, category) in &expected {
            let d = all
                .iter()
                .find(|d| d.key == *key)
                .unwrap_or_else(|| panic!("{key} is defined"));
            assert!(d.guard, "{key} is a guard setting");
            assert_eq!(d.allowed_scopes, scopes.to_vec(), "{key}");
            assert_eq!(&d.default, default, "{key}");
            assert_eq!(d.category, *category, "{key}");
            if let Some((min, max)) = bounds {
                assert_eq!(d.schema["minimum"], json!(min), "{key}");
                assert_eq!(d.schema["maximum"], json!(max), "{key}");
            }
        }
        assert_eq!(
            CONNECTED_APP_SETTINGS.to_vec(),
            expected.iter().map(|(key, ..)| *key).collect::<Vec<_>>()
        );
        let defaults = values_with(&[]);
        assert_eq!(defaults.app_secret_default_days(), 365);
        assert_eq!(defaults.app_secret_max_days(), 730);
        assert_eq!(defaults.app_max_live_machine_grants(), 100);
        assert_eq!(defaults.app_audit_window(), Duration::from_secs(3600));
        assert_eq!(defaults.grant_retention_max_age_days(), 30);
        assert!(defaults.grant_retention_dry_run());
    }

    /// C25: the secret's longest lifetime and the machine-grant cap may be set per tenant only
    /// lower than the inherited value (core's `at-most-inherited` check); the default lifetime and
    /// the retention window are free per tenant.
    #[test]
    fn tenant_values_only_narrow() {
        let all = definitions();
        let check = |key: &str| {
            all.iter()
                .find(|d| d.key == key)
                .unwrap_or_else(|| panic!("{key} is defined"))
                .schema
                .get("x-kn-check")
                .cloned()
        };
        for key in [APP_SECRET_MAX_DAYS, APP_MAX_LIVE_MACHINE_GRANTS] {
            assert_eq!(check(key), Some(json!("at-most-inherited")), "{key}");
        }
        for key in [APP_SECRET_DEFAULT_DAYS, GRANT_RETENTION_MAX_AGE_DAYS] {
            assert_eq!(check(key), None, "{key}");
        }
    }

    /// kn-dev spec p5/01 C19: the three delegated-token settings are platform-scope guards with
    /// the spec's bounds and defaults, and their readers fall back to the default out of bounds.
    #[test]
    fn delegated_token_settings_are_guards() {
        let expected = [
            (DELEGATED_TOKEN_TTL, 120, 900, 300),
            (DELEGATED_TOKEN_AUDIT_WINDOW, 60, 86400, 3600),
            (DELEGATED_TOKEN_RETENTION, 1, 720, 24),
        ];
        let all = definitions();
        for (key, min, max, default) in expected {
            let d = all
                .iter()
                .find(|d| d.key == key)
                .unwrap_or_else(|| panic!("{key} is defined"));
            assert!(d.guard, "{key} is a guard setting");
            assert_eq!(d.allowed_scopes, [Scope::Platform], "{key}");
            assert_eq!(d.exposure, Exposure::Platform, "{key}");
            assert_eq!(d.schema["minimum"], json!(min), "{key}");
            assert_eq!(d.schema["maximum"], json!(max), "{key}");
            assert_eq!(d.default, json!(default), "{key}");
        }
        assert_eq!(
            DELEGATED_TOKEN_SETTINGS.to_vec(),
            expected.iter().map(|(key, ..)| *key).collect::<Vec<_>>()
        );
        let defaults = values_with(&[]);
        assert_eq!(defaults.delegated_token_ttl(), Duration::from_secs(300));
        assert_eq!(defaults.delegated_token_audit_window(), Duration::from_secs(3600));
        assert_eq!(defaults.delegated_token_retention(), Duration::from_secs(24 * 3600));
        let changed = values_with(&[(DELEGATED_TOKEN_TTL, json!(120)), (DELEGATED_TOKEN_RETENTION, json!(0))]);
        assert_eq!(changed.delegated_token_ttl(), Duration::from_secs(120));
        assert_eq!(
            changed.delegated_token_retention(),
            Duration::from_secs(24 * 3600),
            "out of bounds: the default"
        );
    }

    #[test]
    fn public_base_url_is_used_only_when_ui_base_url_is_blank() {
        let fallback = values_with(&[(PUBLIC_BASE_URL, json!("https://public.test/"))]);
        assert_eq!(fallback.ui_base_url().as_deref(), Some("https://public.test"));
        let explicit = values_with(&[
            (PUBLIC_BASE_URL, json!("https://public.test")),
            (UI_BASE_URL, json!("https://ui.test/")),
        ]);
        assert_eq!(explicit.ui_base_url().as_deref(), Some("https://ui.test"));
    }

    #[test]
    fn the_package_parses_and_owns_only_identity_keys() {
        let manifest: Value = serde_json::from_str(PACKAGE_JSON).unwrap();
        assert_eq!(manifest["id"], "kn-identity");
        let file: Value = serde_json::from_str(DEFINITIONS_JSON).unwrap();
        let records = file["records"].as_array().unwrap();
        let parsed = definitions();
        assert_eq!(parsed.len(), records.len(), "every record parses");
        for d in &parsed {
            assert!(d.key.starts_with("identity."), "{}", d.key);
            assert_eq!(d.owner, OWNER);
        }
    }

    /// Kn-dev spec p9/09 R24: the node-scoped keys. `identity.sign-in.allowed-methods` and
    /// `identity.mfa.required` are `org-node` only (`intersect`, `any`); the six person password
    /// keys gain `org-node` beside platform, tier and tenant, each with its strictest combine;
    /// the four credential keys stay tenant-wide. Every one is a guard, category as the spec
    /// says, written with `MANAGE_USERS`.
    #[test]
    fn node_policy_definitions() {
        use kn_settings::Combine;
        let all = definitions();
        let find = |key: &str| {
            all.iter()
                .find(|d| d.key == key)
                .unwrap_or_else(|| panic!("{key} is defined"))
        };
        for (key, combine, default) in [
            ("identity.sign-in.allowed-methods", Combine::Intersect, Value::Null),
            ("identity.mfa.required", Combine::Any, json!(false)),
        ] {
            let d = find(key);
            assert_eq!(d.allowed_scopes, [Scope::OrgNode], "{key}");
            assert_eq!(d.combine, Some(combine), "{key}");
            assert_eq!(d.default, default, "{key}");
            assert_eq!(d.category, "sign-in-policy", "{key}");
            assert!(d.guard, "{key}");
            assert_eq!(d.write_permission, "MANAGE_USERS", "{key}");
        }
        let methods = &find("identity.sign-in.allowed-methods").schema;
        assert_eq!(methods["minItems"], json!(1));
        assert_eq!(methods["maxItems"], json!(20));
        assert_eq!(methods["uniqueItems"], json!(true));
        assert!(methods["items"].get("x-kn-ref").is_some(), "names auth-methods rows");
        for (key, combine) in [
            ("identity.password.min-length", Combine::Max),
            ("identity.password.required-character-classes", Combine::Union),
            ("identity.password.history-depth", Combine::Max),
            ("identity.password.max-age-days", Combine::MinNonzero),
            ("identity.password.dictionary-check", Combine::Any),
            ("identity.password.personal-data-check", Combine::Any),
        ] {
            let d = find(key);
            assert_eq!(
                d.allowed_scopes,
                [Scope::Platform, Scope::Tier, Scope::Tenant, Scope::OrgNode],
                "{key}"
            );
            assert_eq!(d.combine, Some(combine), "{key}");
            assert!(d.guard, "{key}");
        }
        for key in [
            "identity.password.max-length",
            "identity.password.lockout-threshold",
            "identity.password.lockout-duration-seconds",
            "identity.password.history-refusal-limit",
        ] {
            let d = find(key);
            assert!(!d.allowed_scopes.contains(&Scope::OrgNode), "{key}");
            assert_eq!(d.combine, None, "{key}");
        }
    }

    /// Spec p1/09a §9 item 3: the package's `x-kn-check` annotations (kn-protocol's copy) name
    /// the value checks this crate implements, on exactly the keys they cover: `oidc-clients`
    /// ([`clients::problems`]) on `identity.clients`, `at-most-inherited`
    /// ([`check_tenant_lifetime`]) on [`SHORTEN_ONLY`].
    #[test]
    fn value_checks_are_annotated_on_their_keys() {
        let file: Value = serde_json::from_str(DEFINITIONS_JSON).unwrap();
        let mut annotated: Vec<(String, String)> = file["records"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|record| {
                let check = record["schema"].get("x-kn-check")?.as_str()?.to_owned();
                Some((record["key"].as_str()?.to_owned(), check))
            })
            .collect();
        annotated.sort();
        let mut expected: Vec<(String, String)> = SHORTEN_ONLY
            .iter()
            .map(|key| ((*key).to_owned(), "at-most-inherited".to_owned()))
            .chain([(CLIENTS.to_owned(), "oidc-clients".to_owned())])
            .collect();
        expected.sort();
        assert_eq!(annotated, expected);
    }

    #[test]
    fn platform_only_keys_have_platform_exposure() {
        for d in definitions() {
            let platform_only = d.allowed_scopes == [Scope::Platform];
            if platform_only {
                assert_eq!(d.exposure, Exposure::Platform, "{}", d.key);
            } else {
                assert_eq!(d.exposure, Exposure::Admin, "{}", d.key);
                // kn-dev spec p5/08 C25: the connected-app keys are written with the apps' own
                // permission, and so are p5/11's portal keys (→ Settings), except the invite's,
                // and p8/07's URL client and resource keys (C17).
                let portal = [
                    "identity.portal-signup.",
                    "identity.sign-in-links.",
                    "identity.bot-challenge.",
                    "identity.portal.",
                    "identity.client-metadata-documents.",
                    "identity.oauth-resources.",
                ];
                let permission = if d.key.starts_with("identity.connected-apps.")
                    || portal.iter().any(|prefix| d.key.starts_with(prefix))
                {
                    crate::connected_apps::MANAGE
                } else {
                    "MANAGE_USERS"
                };
                assert_eq!(d.write_permission, permission, "{}", d.key);
            }
        }
    }

    /// Finding 10: with the threshold's and the duration's bounds, at most 60 failed attempts
    /// per hour per account (ASVS 5.0 L2).
    #[test]
    fn lockout_bounds_allow_at_most_60_attempts_per_hour() {
        let bound = |key: &str, edge: &str| -> u64 {
            let d = definitions().into_iter().find(|d| d.key == key).unwrap();
            d.schema[edge].as_u64().unwrap()
        };
        let max_threshold = bound(LOCKOUT_THRESHOLD, "maximum");
        let min_duration = bound(LOCKOUT_DURATION, "minimum");
        assert!(max_threshold * 3600 / min_duration <= 60);
        assert!(bound(MIN_LENGTH, "minimum") >= 12);
        assert!(bound(MAX_LENGTH, "minimum") >= 64);
    }

    /// R18.
    #[test]
    fn seeded_clients_match_todays_lifetimes() {
        let values = IdentitySettings::new(Settings::new(
            Arc::new(StaticLayers::new(Layers::default())),
            fallback_registry(),
        ))
        .platform();
        let spa = values.client("kelta-platform").unwrap();
        let cli = values.client("kelta-cli").unwrap();
        assert_eq!(spa.access_token_ttl_seconds, 3600);
        assert_eq!(cli.access_token_ttl_seconds, 900);
        assert!(cli.refresh_tokens);
        assert_eq!(spa.id_token_claims.len(), 7);
        assert!(cli.id_token_claims.is_empty());
        assert!(clients::problems(&values.clients()).is_empty());
    }

    /// C34.
    #[test]
    fn api_access_defaults_false_and_seeded_clients_have_it() {
        let c: Client = serde_json::from_value(json!({
            "clientId": "x", "name": "X", "type": "public", "redirectRule": "loopback-tenant-callback",
            "scopes": ["openid"], "accessTokenTtlSeconds": 60, "idTokenTtlSeconds": 60
        }))
        .unwrap();
        assert!(!c.api_access);
        let values = IdentitySettings::new(Settings::new(
            Arc::new(StaticLayers::new(Layers::default())),
            fallback_registry(),
        ))
        .platform();
        assert!(values.clients().iter().all(|c| c.api_access));
    }

    #[tokio::test]
    async fn unknown_to_core_answers_the_compiled_default() {
        // Core's registry has no identity definitions (spec 04 Q5 not built yet).
        let settings = IdentitySettings::new(Settings::new(
            Arc::new(StaticLayers::new(Layers::default())),
            fallback_registry(),
        ));
        settings.settings().load().await.unwrap();
        assert_eq!(settings.platform().kv_timeout(), Duration::from_millis(1000));
        assert_eq!(settings.platform().cookie_name(), "kelta_auth_session");
    }

    #[tokio::test]
    async fn platform_values_win_over_defaults() {
        let settings = loaded(Arc::new(StaticLayers::new(layers(vec![(KV_TIMEOUT, json!(250))])))).await;
        assert_eq!(settings.platform().kv_timeout(), Duration::from_millis(250));
    }

    #[test]
    fn tenant_session_max_age_above_platform_is_refused() {
        assert!(check_tenant_session_max_age(28_801, 28_800).is_err());
        assert!(check_tenant_session_max_age(3_600, 28_800).is_ok());
    }

    #[test]
    fn grant_holder_cannot_lengthen_either() {
        // The check takes no actor: a grant holder's write is refused the same way.
        assert!(check_tenant_session_max_age(86_400, 3_600).is_err());
        for key in SHORTEN_ONLY {
            assert!(check_tenant_lifetime(key, 3_601, 3_600).is_err(), "{key}");
        }
    }

    /// C3, finding 19: every lifetime a tenant may only shorten.
    #[test]
    fn tenant_lifetime_above_platform_is_refused() {
        for key in SHORTEN_ONLY {
            assert!(check_tenant_lifetime(key, 7_776_001, 7_776_000).is_err(), "{key}");
            assert!(check_tenant_lifetime(key, 3_600, 7_776_000).is_ok(), "{key}");
            assert!(check_tenant_lifetime(key, 7_776_000, 7_776_000).is_ok(), "{key}");
        }
        // Another key is not a lifetime.
        assert!(check_tenant_lifetime(PENDING_TTL, 10, 1).is_ok());
    }

    /// R6, P1: 30-day idle and 90-day absolute refresh limits; a 30-minute session idle limit.
    #[tokio::test]
    async fn seeded_refresh_lifetimes() {
        let values = loaded(Arc::new(StaticLayers::new(Layers::default()))).await.platform();
        assert_eq!(values.refresh_idle(), Duration::from_secs(2_592_000));
        assert_eq!(values.refresh_max_age(), Duration::from_secs(7_776_000));
        assert_eq!(values.session_idle(), Duration::from_secs(1_800));
        let relay = values.relay();
        assert_eq!(relay.tasks, 1);
        assert_eq!(relay.poll, Duration::from_millis(100));
    }

    /// R6, C19: the SPA refreshes through the cookie. kn-dev spec p5/19 C11: the CLI gets refresh
    /// tokens in the body (no cookie, no post-logout redirect), and its access token stays 900 s;
    /// its family follows the tenant's `identity.refresh.*` settings like every client's.
    #[test]
    fn seeded_clients_refresh_fields() {
        let values = IdentitySettings::new(Settings::new(
            Arc::new(StaticLayers::new(Layers::default())),
            fallback_registry(),
        ))
        .platform();
        let spa = values.client("kelta-platform").unwrap();
        let cli = values.client("kelta-cli").unwrap();
        assert!(spa.refresh_tokens);
        assert!(spa.refresh_token_cookie);
        assert!(cli.refresh_tokens);
        assert!(!cli.refresh_token_cookie);
        assert_eq!(cli.access_token_ttl_seconds, 900);
        assert!(cli.post_logout_redirect_rule.is_none());
        assert!(cli.post_logout_redirect_uris.is_empty());
        assert!(spa.first_party && cli.first_party, "kn-dev spec p5/01 C8 (11)");
        // kn-dev spec p8/03 R1: the native client's refresh tokens are in the body, DPoP-bound.
        let native = values.client("kelta-native").unwrap();
        assert!(native.refresh_tokens && !native.refresh_token_cookie && native.require_dpop);
        assert!(native.first_party && !native.browser_session_bound && native.device_grant);
        assert_eq!(native.access_token_ttl_seconds, 900);
        assert!(clients::problems(&values.clients()).is_empty());
    }

    #[tokio::test]
    async fn reader_takes_the_smaller_value() {
        let source = Arc::new(StaticLayers::new(layers(vec![(SESSION_MAX_AGE, json!(3600))])));
        let tenant = TenantId::generate();
        source.set_tenant(
            tenant,
            TenantLayer {
                tenant_id: tenant.as_uuid(),
                edition: None,
                values: vec![TenantValue {
                    scope: Scope::Tenant,
                    profile_id: None,
                    org_node_id: None,
                    key: SESSION_MAX_AGE.into(),
                    value: json!(28_800),
                }],
            },
        );
        let settings = loaded(source).await;
        // An older, longer tenant value loses to a platform value lowered later.
        let values = settings.tenant(tenant).await.unwrap();
        assert_eq!(values.session_max_age(), Duration::from_secs(3600));
    }

    #[tokio::test]
    async fn clients_change_logs_a_security_line() {
        let source = Arc::new(StaticLayers::new(layers(Vec::new())));
        let settings = loaded(source.clone()).await;
        assert!(settings.observe().is_empty(), "the first observation logs nothing");
        let mut clients = settings.platform().get::<Value>(CLIENTS);
        clients.as_array_mut().unwrap().pop();
        source.set_platform(layers(vec![(CLIENTS, clients), (DIRECT_LOGIN_ENABLED, json!(true))]));
        settings.apply(&kn_nats::testing::reloaded_delivery()).await.unwrap();
        assert_eq!(
            settings.observe().len(),
            0,
            "apply already logged and recorded the change"
        );
        source.set_platform(layers(Vec::new()));
        settings
            .settings()
            .apply(&kn_nats::testing::reloaded_delivery())
            .await
            .unwrap();
        assert_eq!(settings.observe(), ["clients.changed", "direct_login.enabled_changed"]);
    }
}
