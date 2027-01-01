//! Live module settings, with compiled package defaults while Core layers load.
use kn_config::Live;
use kn_db::TenantId;
use kn_settings::{Definition, Registry, Settings, SettingsError, View};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use std::{sync::Arc, time::Duration};

/// The package's setting definitions (kn-protocol `modules/kn-notify/`, [`crate::package`]).
pub fn definitions_json() -> &'static str {
    crate::package::file("platform/setting-definitions.json")
}
/// Definition provenance installed by Core.
pub const OWNER: &str = "module:kn-notify";
/// The layers actually read by the service, HTTP query renderer, relay and config subscription.
pub const PREFIXES: [&str; 16] = [
    "notify.",
    // A tenant relay is reached through kn-egress's TCP connector (kn-dev spec p5/12 C5, C6).
    "net.egress.",
    "retention.",
    "service.",
    "cache.",
    "telemetry.",
    "events.broadcast.",
    "events.subscribe.",
    "events.outbox.",
    "edge.request.",
    "query.",
    "users.locale.",
    "metadata.validation.",
    // The module-call issuer is `{platform.public-base-url}/api/modules` (kn-dev spec p4/07 C18).
    PUBLIC_BASE_URL,
    // `tenant.appUrl` in every render (kn-dev spec p6/07 C16).
    UI_BASE_URL,
    // The platform's Apple apps, `native.apple.app-ids` (kn-dev spec p8/02 R52).
    "native.",
];
/// The web UI's base URL, the root of `tenant.appUrl` (kn-dev spec p6/07 C16).
pub const UI_BASE_URL: &str = "platform.ui-base-url";
/// Core's public base URL, the root of the module-call issuer.
pub const PUBLIC_BASE_URL: &str = "platform.public-base-url";
#[derive(Deserialize)]
struct DefinitionFile {
    records: Vec<serde_json::Map<String, Value>>,
}
/// The module's compiled definitions; malformed packaged defaults fail the consistency test.
pub fn definitions() -> Vec<Definition> {
    let Ok(file) = serde_json::from_str::<DefinitionFile>(definitions_json()) else {
        return Vec::new();
    };
    file.records
        .into_iter()
        .filter_map(|mut record| {
            record.insert("owner".to_owned(), Value::String(OWNER.to_owned()));
            serde_json::from_value(Value::Object(record)).ok()
        })
        .collect()
}
/// Initial/fallback registry, with precisely the reviewed module keys.
pub fn fallback_registry() -> Registry {
    Registry::fallback(definitions())
}
/// A tenant's caps on one channel (kn-dev spec p10/13 R23, R49, R50); `None` is unlimited and
/// `Some(0)` closes the channel.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChannelLimits {
    /// Deliveries per fixed hour.
    pub per_hour: Option<u64>,
    /// Deliveries per fixed day.
    pub per_day: Option<u64>,
    /// Cost per fixed day, in the tenant's own unit.
    pub cost_per_day: Option<rust_decimal::Decimal>,
    /// Deliveries one user receives in a rolling day; 0 is off.
    pub per_user_per_day: u64,
}
/// One effective platform/tenant snapshot. Deliberately no Debug implementation.
#[derive(Clone)]
pub struct Values {
    view: View,
    compiled: Arc<Registry>,
}
impl Values {
    /// Values of `platform` and `tenant` layers over the package's definitions and
    /// `definitions` (another owner's, such as core's `net.egress.*`), for tests.
    #[cfg(test)]
    pub(crate) fn testing(
        definitions: Vec<Definition>,
        platform: &[(&str, Value)],
        tenant: &[(&str, Value)],
    ) -> Self {
        use kn_settings::{Layers, PlatformValue, Scope, TenantLayer, TenantSnapshot, TenantValue};
        let id = TenantId::generate();
        let mut all = self::definitions();
        all.extend(definitions);
        let registry = Registry::from_layers(Layers {
            definitions: all,
            values: platform
                .iter()
                .map(|(key, value)| PlatformValue {
                    scope: Scope::Platform,
                    tier_id: None,
                    key: (*key).to_owned(),
                    value: value.clone(),
                })
                .collect(),
            ..Layers::default()
        });
        let snapshot = TenantSnapshot::new(
            id,
            TenantLayer {
                tenant_id: id.as_uuid(),
                edition: None,
                values: tenant
                    .iter()
                    .map(|(key, value)| TenantValue {
                        scope: Scope::Tenant,
                        profile_id: None,
                        org_node_id: None,
                        key: (*key).to_owned(),
                        value: value.clone(),
                    })
                    .collect(),
            },
        );
        Self {
            view: View::new(Arc::new(registry), Some(Arc::new(snapshot))),
            compiled: Arc::new(fallback_registry()),
        }
    }
    /// Platform settings for the migration job before Core's HTTP endpoint is available.
    pub fn of_registry(registry: Registry) -> Self {
        Self {
            view: View::new(Arc::new(registry), None),
            compiled: Arc::new(fallback_registry()),
        }
    }
    /// Effective validated value, with a compiled module default for older Core registries.
    pub fn get<T: DeserializeOwned + Default>(&self, key: &str) -> T {
        self.view
            .get(key)
            .ok()
            .or_else(|| {
                self.compiled
                    .definition(key)
                    .and_then(|definition| serde_json::from_value(definition.default.clone()).ok())
            })
            .unwrap_or_default()
    }
    /// Numeric settings are bounded again at the typed reader, including externally supplied
    /// registries; absent inherited keys use the caller's framework fallback.
    pub fn number(&self, key: &str) -> u64 {
        let value = self.get::<u64>(key);
        let Some(definition) = self.compiled.definition(key) else {
            return value;
        };
        let min = definition
            .schema
            .get("minimum")
            .and_then(Value::as_u64)
            .unwrap_or(0);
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
    /// The email log's retention window in days and dry-run (kn-dev spec p3/04 C14); dry-run
    /// unless a layer says otherwise.
    pub fn log_retention(&self) -> (u64, bool) {
        (
            self.number("notify.log-retention.max-age-days").max(1),
            self.view
                .get("notify.log-retention.dry-run")
                .unwrap_or(true),
        )
    }
    /// Core's shared retention bounds, `retention.batch-size` (100–10000) and
    /// `retention.max-batches` (1–1000), clamped to their schemas.
    pub fn retention_bounds(&self) -> (u64, u64) {
        (
            self.view
                .get::<u64>("retention.batch-size")
                .unwrap_or(1000)
                .clamp(100, 10000),
            self.view
                .get::<u64>("retention.max-batches")
                .unwrap_or(20)
                .clamp(1, 1000),
        )
    }
    /// Shared upstream request-body ceiling; no second module-specific knob exists.
    pub fn body_bytes(&self) -> u64 {
        self.view
            .get("edge.request.max-body-bytes")
            .unwrap_or(kn_service::body_limit::MAX_BODY_BYTES)
    }
    /// Shared page defaults and HTTP maximum.
    pub fn page_sizes(&self) -> (u64, u64) {
        (
            self.view.get("query.page-size.default").unwrap_or(20),
            self.view.get("query.page-size.max-http").unwrap_or(200),
        )
    }
    /// Shared regex execution budget used by the definition-schema validator.
    pub fn regex_limit(&self) -> usize {
        self.view
            .get("metadata.validation.regex-backtrack-limit")
            .unwrap_or(1_000_000)
    }
    /// Fresh Core call complete deadline.
    pub fn core_timeout(&self) -> Duration {
        Duration::from_millis(self.number("notify.core-call.timeout-ms"))
    }
    /// The deadline of one read of an attached file from core (kn-dev spec p11/05 R22).
    pub fn attachment_timeout(&self) -> Duration {
        Duration::from_millis(self.number("notify.core-call.attachment-timeout-ms"))
    }
    /// The most bytes of all files of one mail, before their encoding (kn-dev spec p11/05 R24).
    pub fn attachment_bytes(&self) -> usize {
        usize::try_from(self.capped("notify.email.max-attachment-bytes")).unwrap_or(0)
    }
    /// Complete SMTP attempt deadline.
    pub fn smtp_timeout(&self) -> Duration {
        Duration::from_millis(self.number("notify.smtp.timeout-ms"))
    }
    /// Exclusive delivery lease; the worker renews it during long SMTP attempts.
    pub fn lease(&self) -> Duration {
        Duration::from_secs(self.number("notify.delivery.lease-seconds"))
    }
    /// Initial retry delay, exponentially increased by the delivery policy.
    pub fn backoff(&self) -> Duration {
        Duration::from_secs(self.number("notify.delivery.backoff-seconds"))
    }
    /// Maximum attempts, including expired attempts recovered after a crash.
    pub fn max_attempts(&self) -> u32 {
        u32::try_from(self.number("notify.delivery.max-attempts")).unwrap_or(5)
    }
    /// Per-process worker parallelism, sampled before fetching each additional job.
    pub fn concurrency(&self) -> usize {
        usize::try_from(self.number("notify.delivery.concurrency"))
            .unwrap_or(8)
            .max(1)
    }
    /// Bound on caller variables before validation/rendering.
    pub fn variable_bytes(&self) -> usize {
        usize::try_from(self.number("notify.variables.max-bytes")).unwrap_or(65536)
    }
    /// Shared rendered/MIME message bound.
    pub fn message_bytes(&self) -> usize {
        usize::try_from(self.number("notify.message.max-bytes")).unwrap_or(1048576)
    }
    /// MiniJinja VM instruction budget for each part.
    pub fn fuel(&self) -> u64 {
        self.number("notify.render.fuel")
    }
    /// Hourly public API cap; zero closes public enqueue without blocking service producers.
    pub fn hourly_limit(&self) -> u64 {
        self.capped("notify.api.max-sends-per-hour")
    }
    /// Hourly cap on flow mail (kn-dev spec p3/10 C13); zero turns the email step off.
    pub fn flow_hourly_limit(&self) -> u64 {
        self.capped("notify.flows.max-sends-per-hour")
    }
    /// Hourly cap on module mail through the port `kn-notify.send` (kn-dev spec p4/07 C22), every
    /// caller that is not a system module together; zero turns module mail off.
    pub fn module_hourly_limit(&self) -> u64 {
        self.capped("notify.modules.max-sends-per-hour")
    }
    /// Hourly cap on deliveries of reports (kn-dev spec p11/06 R25), one per person or address; zero
    /// stops them. They use no other cap of the kind, and nothing else uses this one.
    pub fn reports_hourly_limit(&self) -> u64 {
        self.capped("notify.reports.max-sends-per-hour")
    }
    /// The issuer of core's module calls, `{platform.public-base-url}/api/modules` (kn-dev spec
    /// p4/07 C18), or `None` while the base URL is unset.
    pub fn module_call_issuer(&self) -> Option<String> {
        let base: String = self.view.get(PUBLIC_BASE_URL).ok()?;
        let base = base.trim().trim_end_matches('/');
        (!base.is_empty()).then(|| format!("{base}/api/modules"))
    }
    /// `platform.public-base-url` without a trailing `/`, or `None` while blank: the root of
    /// the unsubscribe link (kn-dev spec p5/13 C6).
    pub fn public_base_url(&self) -> Option<String> {
        let base: String = self.view.get(PUBLIC_BASE_URL).ok()?;
        let base = base.trim().trim_end_matches('/');
        (!base.is_empty()).then(|| base.to_owned())
    }
    /// Push to native apps is on for the tenant (kn-dev spec p8/02 R52; default true).
    pub fn push_enabled(&self) -> bool {
        self.view
            .get::<bool>(crate::push::ENABLED)
            .ok()
            .or_else(|| {
                self.compiled
                    .definition(crate::push::ENABLED)
                    .and_then(|definition| definition.default.as_bool())
            })
            .unwrap_or(true)
    }
    /// The platform's Apple app ids (kn-edge's `native.apple.app-ids`).
    pub fn apple_app_ids(&self) -> Vec<String> {
        self.get::<Vec<String>>(crate::push::APPLE_APP_IDS)
    }
    /// The APNs base URL of `environment`; `None` when the value is not an `https` URL.
    pub fn apns_base(&self, environment: crate::push::apns::Environment) -> Option<url::Url> {
        let key = match environment {
            crate::push::apns::Environment::Production => "notify.push.apns.production-url",
            crate::push::apns::Environment::Sandbox => "notify.push.apns.sandbox-url",
        };
        let value = self.get::<String>(key);
        let url = url::Url::parse(value.trim_end_matches('/')).ok()?;
        (url.scheme() == "https" && url.host_str().is_some() && url.query().is_none())
            .then_some(url)
    }
    /// One APNs request's deadline.
    pub fn apns_timeout(&self) -> Duration {
        Duration::from_millis(self.number("notify.push.apns.timeout-ms").max(1000))
    }
    /// How long a push service may hold a browser's push, in seconds (kn-dev spec p6/14 R15).
    pub fn web_push_ttl(&self) -> u32 {
        u32::try_from(self.number("notify.push.web.ttl-seconds")).unwrap_or(0)
    }
    /// Whether the tenant sends on `channel` at all (kn-dev spec p10/13 R21): `push` also needs
    /// `notify.push.enabled` (the two ANDed).
    pub fn channel_enabled(&self, channel: &str) -> bool {
        let on = self
            .view
            .get::<bool>(&format!("notify.channels.{channel}.enabled"))
            .unwrap_or(true);
        on && (channel != "push" || self.push_enabled())
    }
    /// The tenant's caps on `channel` (kn-dev spec p10/13 R23, R49, R50).
    pub fn channel_limits(&self, channel: &str) -> ChannelLimits {
        let key = |name: &str| format!("notify.channels.{channel}.{name}");
        ChannelLimits {
            per_hour: self
                .view
                .get::<Option<u64>>(&key("max-per-hour"))
                .ok()
                .flatten(),
            per_day: self
                .view
                .get::<Option<u64>>(&key("max-per-day"))
                .ok()
                .flatten(),
            cost_per_day: self
                .view
                .get::<Option<f64>>(&key("max-cost-per-day"))
                .ok()
                .flatten()
                .and_then(rust_decimal::Decimal::from_f64_retain),
            per_user_per_day: self
                .view
                .get::<u64>(&key("max-per-user-per-day"))
                .ok()
                .unwrap_or(0),
        }
    }
    /// `notify.quiet-hours.max-defer-hours` (R22).
    pub fn quiet_max_defer_hours(&self) -> i64 {
        i64::try_from(self.number("notify.quiet-hours.max-defer-hours"))
            .unwrap_or(24)
            .max(1)
    }
    /// `notify.sms.max-chars` (R9).
    pub fn sms_max_chars(&self) -> usize {
        usize::try_from(self.number("notify.sms.max-chars")).unwrap_or(1600)
    }
    /// `notify.sms.segment-chars` (R50).
    pub fn sms_segment_chars(&self) -> usize {
        usize::try_from(self.number("notify.sms.segment-chars"))
            .unwrap_or(160)
            .max(1)
    }
    /// `notify.channel.part.max-bytes` (R9).
    pub fn part_bytes(&self) -> usize {
        usize::try_from(self.number("notify.channel.part.max-bytes")).unwrap_or(4096)
    }
    /// `notify.idempotency.ttl-hours` (R28).
    pub fn idempotency_ttl_hours(&self) -> i64 {
        i64::try_from(self.number("notify.idempotency.ttl-hours"))
            .unwrap_or(24)
            .max(1)
    }
    /// `notify.inbox.retention-days` and `notify.inbox.max-per-user`, and whether it is a dry run
    /// (R34).
    pub fn inbox_retention(&self) -> (u64, u64, bool) {
        (
            self.number("notify.inbox.retention-days").max(1),
            self.number("notify.inbox.max-per-user").max(1),
            self.view
                .get("notify.inbox.retention-dry-run")
                .unwrap_or(true),
        )
    }
    /// `notify.deliveries.retention-days` and its dry run (R48).
    pub fn deliveries_retention(&self) -> (u64, bool) {
        (
            self.number("notify.deliveries.retention-days").max(1),
            self.view
                .get("notify.deliveries.retention-dry-run")
                .unwrap_or(true),
        )
    }
    /// The destination verification settings (R16): code lifetime and starts per hour.
    pub fn verification(&self) -> (u64, u64) {
        (
            self.number("notify.destinations.code-ttl-seconds").max(1),
            self.number("notify.destinations.verify-max-per-hour"),
        )
    }
    /// The breaker's two settings (R7).
    pub fn breaker(&self) -> crate::channels::provider::BreakerSettings {
        crate::channels::provider::BreakerSettings {
            failures: u32::try_from(self.number("notify.provider.breaker-failures"))
                .unwrap_or(5)
                .max(1),
            open_for: Duration::from_secs(self.number("notify.provider.breaker-seconds").max(1)),
        }
    }
    /// FCM's two base URLs and its request deadline (R41).
    pub fn fcm(&self) -> (String, String, Duration) {
        (
            self.get::<String>("notify.push.fcm.url"),
            self.get::<String>("notify.push.fcm.token-url"),
            Duration::from_millis(self.number("notify.push.fcm.timeout-ms").max(1000)),
        )
    }
    /// The app ids a registration for `platform` (`apple` or `android`) is admitted for (kn-dev
    /// spec p10/15 R30 b): the platform's list of that platform and the workspace's own
    /// `notify.push.app-ids`. Only the registration check reads the second list.
    pub fn registration_app_ids(&self, platform: &str) -> Vec<String> {
        let mut ids = if platform == "android" {
            self.android_app_ids()
        } else {
            self.apple_app_ids()
        };
        ids.extend(self.get::<Vec<String>>(crate::push::OWN_APP_IDS));
        ids
    }
    /// The platform's Android app ids (kn-edge's `native.android.app-ids`, R39).
    pub fn android_app_ids(&self) -> Vec<String> {
        self.get::<Vec<String>>("native.android.app-ids")
    }
    /// `tenant.appUrl` of the tenant `slug` (kn-dev spec p6/07 C16):
    /// `{platform.ui-base-url, else platform.public-base-url}/{slug}`, empty when both are blank.
    pub fn tenant_app_url(&self, slug: &str) -> String {
        let ui: Option<String> = self.view.get(UI_BASE_URL).ok();
        let public: Option<String> = self.view.get(PUBLIC_BASE_URL).ok();
        crate::template::app_url(ui.as_deref(), public.as_deref(), slug)
    }
    /// `notify.feedback.ses.topic-arns`: the tenant's SNS topics (kn-dev spec p5/13 C15).
    pub fn feedback_topics(&self) -> Vec<String> {
        self.get("notify.feedback.ses.topic-arns")
    }
    /// `notify.feedback.ses.cert-hosts` (C16).
    pub fn feedback_cert_hosts(&self) -> Vec<String> {
        self.get("notify.feedback.ses.cert-hosts")
    }
    /// `notify.feedback.ses.cert-subjects` (C17).
    pub fn feedback_cert_subjects(&self) -> Vec<String> {
        self.get("notify.feedback.ses.cert-subjects")
    }
    /// `notify.feedback.ses.min-signature-version` (C17): `1` or `2`.
    pub fn feedback_min_signature_version(&self) -> u64 {
        self.number("notify.feedback.ses.min-signature-version")
    }
    /// `notify.feedback.ses.cert-timeout-ms` (C17): the certificate and confirmation fetches.
    pub fn feedback_cert_timeout(&self) -> Duration {
        Duration::from_millis(self.number("notify.feedback.ses.cert-timeout-ms"))
    }
    /// `notify.feedback.ses.cert-cache-seconds` (C17).
    pub fn feedback_cert_cache(&self) -> Duration {
        Duration::from_secs(self.number("notify.feedback.ses.cert-cache-seconds"))
    }
    /// `notify.feedback.ses.max-age-seconds` (C14).
    pub fn feedback_max_age(&self) -> Duration {
        Duration::from_secs(self.number("notify.feedback.ses.max-age-seconds"))
    }
    /// The `net.egress.*` policy for the SNS fetches (C17, C18): `None` while a value does not
    /// parse, which refuses every fetch.
    pub fn egress_policy(&self) -> Option<kn_egress::Policy> {
        self.tenant_route().policy
    }
    /// An `at-most-inherited` cap: the tenant's value, never above the inherited one.
    fn capped(&self, key: &str) -> u64 {
        let effective = self.number(key);
        let inherited = self.view.chain(key).ok().and_then(|chain| {
            chain
                .iter()
                .filter(|entry| entry.scope != "tenant")
                .find(|entry| entry.scope == "default" || entry.set == Some(true))
                .and_then(|entry| entry.value.as_ref())
                .and_then(Value::as_u64)
        });
        effective.min(inherited.unwrap_or(effective))
    }
    /// Work queue storage ceiling, applied by migration and checked at startup.
    pub fn stream_bytes(&self) -> u64 {
        self.number("notify.stream.max-bytes")
    }
    /// Fallback template locale after the requested full/primary candidate.
    pub fn default_locale(&self) -> String {
        self.get("notify.templates.default-locale")
    }
    /// Recipient locale default when the request omits one.
    pub fn user_locale(&self) -> String {
        self.view
            .get("users.locale.default")
            .unwrap_or_else(|_| "en_US".to_owned())
    }
    /// The tenant relay's host (kn-dev spec p5/12): set, the tenant has its own relay.
    fn tenant_relay_host(&self) -> Option<String> {
        self.get::<Option<String>>("notify.relay.host")
            .filter(|host| !host.is_empty())
    }
    /// The tenant relay's port and transport (`notify.relay.port`, `notify.relay.tls`): the
    /// credential test reads them without a host (kn-dev spec p5/12 C11).
    pub fn tenant_relay_transport(&self) -> (u16, crate::smtp::Tls) {
        let tls = match self.get::<String>("notify.relay.tls").as_str() {
            "tls" => crate::smtp::Tls::Tls,
            _ => crate::smtp::Tls::StartTls,
        };
        let port = u16::try_from(self.number("notify.relay.port"))
            .ok()
            .filter(|port| *port != 0)
            .unwrap_or(587);
        (port, tls)
    }
    /// Browser pushes use the platform's denied CIDRs in addition to mandatory reserved ranges.
    /// A missing or invalid policy fails closed rather than silently dropping denied ranges.
    pub(crate) fn web_push_denied_cidrs(&self) -> Option<Vec<String>> {
        self.view.get("net.egress.denied-cidrs").ok()
    }

    /// The guard of a tenant relay's destination: `notify.relay.allowed-ports` and the
    /// `net.egress.*` policy (kn-dev spec p5/12 C5). Values that do not parse refuse every
    /// destination.
    pub fn tenant_route(&self) -> Route {
        let ports: Vec<u16> = self
            .view
            .get("notify.relay.allowed-ports")
            .unwrap_or_else(|_| {
                self.compiled
                    .definition("notify.relay.allowed-ports")
                    .and_then(|definition| serde_json::from_value(definition.default.clone()).ok())
                    .unwrap_or_default()
            });
        let policy = (|| {
            let egress_ports: Vec<u16> = self.view.get("net.egress.allowed-ports").ok()?;
            let hosts: Vec<String> = self
                .view
                .get("net.egress.allowed-hosts")
                .unwrap_or_default();
            let cidrs: Vec<String> = self.view.get("net.egress.denied-cidrs").ok()?;
            kn_egress::Policy::new(&egress_ports, &hosts, &cidrs).ok()
        })();
        Route {
            allowed_ports: ports,
            policy,
        }
    }
    /// Materializes one attempt's owned SMTP settings; no PII/configuration enters Debug. With
    /// a tenant relay (`notify.relay.host` set) every value is the tenant relay's and the From
    /// address is `notify.relay.from-address`; there is no fallback to the platform relay
    /// (kn-dev spec p5/12 C3, C10).
    pub fn relay(&self) -> Relay {
        if let Some(host) = self.tenant_relay_host() {
            let (port, tls) = self.tenant_relay_transport();
            return Relay {
                host: Some(host),
                port,
                tls,
                credential: self.get("notify.relay.credential"),
                from_address: self.get("notify.relay.from-address"),
                from_name: self.sender_name(),
                timeout: self.smtp_timeout(),
                max_bytes: self.message_bytes(),
                tenant: Some(self.tenant_route()),
            };
        }
        let tls = match self.get::<String>("notify.smtp.tls").as_str() {
            "none" => crate::smtp::Tls::None,
            "tls" => crate::smtp::Tls::Tls,
            _ => crate::smtp::Tls::StartTls,
        };
        Relay {
            host: self.get("notify.smtp.host"),
            port: u16::try_from(self.number("notify.smtp.port")).unwrap_or(587),
            tls,
            credential: self.get("notify.smtp.credential"),
            from_address: self.get("notify.from.address"),
            from_name: self.sender_name(),
            timeout: self.smtp_timeout(),
            max_bytes: self.message_bytes(),
            tenant: None,
        }
    }
    /// `notify.from.name`: the tenant's value, else the inherited one.
    fn sender_name(&self) -> Option<String> {
        self.get::<Option<String>>("notify.from.name").or_else(|| {
            self.view.chain("notify.from.name").ok().and_then(|chain| {
                chain
                    .iter()
                    .filter(|entry| {
                        entry.scope != "tenant"
                            && (entry.scope == "default" || entry.set == Some(true))
                    })
                    .find_map(|entry| {
                        entry
                            .value
                            .as_ref()
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    })
            })
        })
    }
}
/// A tenant relay's destination guard (kn-dev spec p5/12 C5).
pub struct Route {
    /// `notify.relay.allowed-ports`.
    pub allowed_ports: Vec<u16>,
    /// The `net.egress.*` policy; `None` when its values do not parse, which refuses every
    /// destination.
    pub policy: Option<kn_egress::Policy>,
}
/// Owned snapshot behind the borrowed SMTP adapter settings, without Debug/Serialize.
pub struct Relay {
    host: Option<String>,
    port: u16,
    tls: crate::smtp::Tls,
    credential: Option<String>,
    from_address: Option<String>,
    from_name: Option<String>,
    timeout: Duration,
    max_bytes: usize,
    tenant: Option<Route>,
}
impl Relay {
    /// The tenant relay's guard, `None` for the platform relay.
    pub fn tenant(&self) -> Option<&Route> {
        self.tenant.as_ref()
    }
    /// The email log's `relay` (kn-dev spec p5/12 C9).
    pub fn kind(&self) -> &'static str {
        if self.tenant.is_some() {
            "tenant"
        } else {
            "platform"
        }
    }
    /// SMTP adapter view, borrowed for one attempt.
    pub fn settings(&self) -> crate::smtp::Settings<'_> {
        crate::smtp::Settings {
            host: self.host.as_deref(),
            port: self.port,
            tls: self.tls,
            credential: self.credential.as_deref(),
            from_address: self.from_address.as_deref(),
            from_name: self.from_name.as_deref(),
            timeout: self.timeout,
            max_bytes: self.max_bytes,
        }
    }
}
/// Live readers over platform and tenant-effective Core settings.
#[derive(Clone)]
pub struct NotifySettings {
    settings: Settings,
    compiled: Arc<Registry>,
}
impl NotifySettings {
    /// Wraps the shared settings source.
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            compiled: Arc::new(fallback_registry()),
        }
    }
    /// Underlying source for startup load and config subscription delivery.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }
    /// Current platform values.
    pub fn platform(&self) -> Values {
        Values {
            view: self.settings.platform(),
            compiled: self.compiled.clone(),
        }
    }
    /// Weak live platform view for transport and supervision settings.
    pub fn live_platform(&self) -> Live<Values> {
        let compiled = self.compiled.clone();
        self.settings.live_platform().map(move |view| Values {
            view,
            compiled: compiled.clone(),
        })
    }
    /// Tenant overrides/tier/platform/default values, loaded fresh through shared layers.
    pub async fn tenant(&self, tenant: TenantId) -> Result<Values, SettingsError> {
        Ok(Values {
            view: self.settings.tenant(tenant).await?,
            compiled: self.compiled.clone(),
        })
    }
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    /// Kn-dev spec p10/15 R30 b: a workspace's own app ids extend the registration check of both
    /// platforms and nothing else; the platform lists stay the redirect schemes' source.
    #[test]
    fn a_workspaces_own_app_ids_extend_the_registration_check() {
        let own = serde_json::json!(["ABCDE12345.com.example.own", "com.example.own"]);
        let native = |key: &str| -> Definition {
            serde_json::from_value(serde_json::json!({
                "key": key, "label": key, "category": "native",
                "schema": {"type": "array", "items": {"type": "string"}},
                "default": [], "allowedScopes": ["platform"], "exposure": "platform", "owner": "kn-edge",
            }))
            .unwrap()
        };
        let with = Values::testing(
            vec![
                native("native.apple.app-ids"),
                native("native.android.app-ids"),
            ],
            &[
                (
                    "native.apple.app-ids",
                    serde_json::json!(["ZZZZZ99999.com.platform"]),
                ),
                (
                    "native.android.app-ids",
                    serde_json::json!(["com.platform"]),
                ),
            ],
            &[("notify.push.app-ids", own)],
        );
        assert_eq!(
            with.registration_app_ids("apple"),
            [
                "ZZZZZ99999.com.platform",
                "ABCDE12345.com.example.own",
                "com.example.own"
            ]
        );
        assert_eq!(
            with.registration_app_ids("android"),
            [
                "com.platform",
                "ABCDE12345.com.example.own",
                "com.example.own"
            ]
        );
        assert_eq!(
            with.apple_app_ids(),
            ["ZZZZZ99999.com.platform"],
            "the sender's list is the platform's"
        );
        let without = Values::testing(Vec::new(), &[], &[]);
        assert!(without.registration_app_ids("apple").is_empty());
    }

    #[test]
    fn compiled_package_has_all_reviewed_defaults() {
        let definitions = definitions();
        // 22, kn-dev spec p5/12 Annex A's six relay settings, p5/13's seven feedback ones and
        // p8/02 R52's four push ones.
        // Plus p10/13's channel, quiet-hours, sms, inbox, deliveries, destinations, fcm,
        // idempotency and provider settings.
        // Plus p6/14's browser push time to live, p11/05's two of attached files and p11/06's
        // hourly cap of report deliveries.
        assert_eq!(definitions.len(), 86);
        assert!(
            definitions.iter().all(
                |definition| definition.owner == OWNER && definition.key.starts_with("notify.")
            )
        );
        let values = Values::of_registry(Registry::fallback(Vec::new()));
        assert_eq!(values.core_timeout(), Duration::from_secs(2));
        assert_eq!(values.smtp_timeout(), Duration::from_secs(30));
        assert_eq!(values.lease(), Duration::from_secs(120));
        assert_eq!(values.max_attempts(), 5);
        assert_eq!(values.concurrency(), 8);
        assert_eq!(values.variable_bytes(), 65536);
        assert_eq!(values.message_bytes(), 1048576);
        assert_eq!(values.fuel(), 100000);
        assert_eq!(values.hourly_limit(), 200);
        assert_eq!(values.flow_hourly_limit(), 1000);
        assert_eq!(values.stream_bytes(), 268435456);
        assert_eq!(values.default_locale(), "en");
        assert_eq!(values.log_retention(), (90, true));
        assert_eq!(values.retention_bounds(), (1000, 20));
        let relay = values.relay();
        let settings = relay.settings();
        assert!(
            settings.host.is_none()
                && settings.from_address.is_none()
                && settings.credential.is_none()
        );
        assert_eq!(settings.tls, crate::smtp::Tls::StartTls);
        assert_eq!(settings.port, 587);
        assert_eq!(relay.kind(), "platform");
        assert_eq!(
            values.tenant_relay_transport(),
            (587, crate::smtp::Tls::StartTls)
        );
        assert_eq!(values.tenant_route().allowed_ports, [465, 587, 2525]);
    }
    /// Kn-dev spec p5/12 C16, rule 3: a tenant's relay values are read through the settings
    /// client and change only when a `ConfigChanged` delivery drops its snapshot.
    #[tokio::test]
    async fn relay_values_follow_config_changed() {
        use kn_settings::{Layers, Scope, TenantLayer, TenantValue, testing::StaticLayers};
        let id = TenantId::generate();
        let layer = |host: Option<&str>| TenantLayer {
            tenant_id: id.as_uuid(),
            edition: None,
            values: host
                .map(|host| TenantValue {
                    scope: Scope::Tenant,
                    profile_id: None,
                    org_node_id: None,
                    key: "notify.relay.host".to_owned(),
                    value: host.into(),
                })
                .into_iter()
                .collect(),
        };
        let source = Arc::new(StaticLayers::new(Layers {
            definitions: definitions(),
            ..Layers::default()
        }));
        source.set_tenant(id, layer(Some("smtp.example.com")));
        let settings = NotifySettings::new(Settings::new(source.clone(), fallback_registry()));
        settings.settings().load().await.unwrap();
        let kind = |values: Values| values.relay().kind();
        assert_eq!(kind(settings.tenant(id).await.unwrap()), "tenant");
        source.set_tenant(id, layer(None));
        assert_eq!(
            kind(settings.tenant(id).await.unwrap()),
            "tenant",
            "a cached snapshot until the broadcast"
        );
        settings
            .settings()
            .apply(&kn_nats::testing::requested_reload_delivery(
                "setting-values",
                Some(id),
            ))
            .await
            .unwrap();
        assert_eq!(kind(settings.tenant(id).await.unwrap()), "platform");
    }
    fn overridden(platform: u64, tenant: u64, name: Value) -> Values {
        use kn_settings::{Layers, PlatformValue, Scope, TenantLayer, TenantSnapshot, TenantValue};
        let id = TenantId::generate();
        let registry = Registry::from_layers(Layers {
            definitions: definitions(),
            values: vec![
                PlatformValue {
                    scope: Scope::Platform,
                    tier_id: None,
                    key: "notify.api.max-sends-per-hour".to_owned(),
                    value: platform.into(),
                },
                PlatformValue {
                    scope: Scope::Platform,
                    tier_id: None,
                    key: "notify.from.name".to_owned(),
                    value: "Platform sender".into(),
                },
            ],
            ..Layers::default()
        });
        let snapshot = TenantSnapshot::new(
            id,
            TenantLayer {
                tenant_id: id.as_uuid(),
                edition: None,
                values: vec![
                    TenantValue {
                        scope: Scope::Tenant,
                        profile_id: None,
                        org_node_id: None,
                        key: "notify.api.max-sends-per-hour".to_owned(),
                        value: tenant.into(),
                    },
                    TenantValue {
                        scope: Scope::Tenant,
                        profile_id: None,
                        org_node_id: None,
                        key: "notify.from.name".to_owned(),
                        value: name,
                    },
                ],
            },
        );
        Values {
            view: View::new(Arc::new(registry), Some(Arc::new(snapshot))),
            compiled: Arc::new(fallback_registry()),
        }
    }
    /// Kn-dev spec p5/13 C21: the feedback settings, their scopes and defaults.
    #[test]
    fn feedback_settings_definitions() {
        use kn_settings::Scope;
        let definitions = definitions();
        let find = |key: &str| {
            definitions
                .iter()
                .find(|definition| definition.key == key)
                .unwrap()
        };
        let topics = find("notify.feedback.ses.topic-arns");
        assert!(topics.allows(Scope::Tenant) && topics.guard);
        assert_eq!(topics.write_permission, "MANAGE_EMAIL_RELAY");
        for key in [
            "notify.feedback.ses.cert-hosts",
            "notify.feedback.ses.cert-subjects",
            "notify.feedback.ses.min-signature-version",
            "notify.feedback.ses.cert-timeout-ms",
            "notify.feedback.ses.cert-cache-seconds",
            "notify.feedback.ses.max-age-seconds",
        ] {
            let definition = find(key);
            assert!(!definition.allows(Scope::Tenant), "{key}");
            // The trust settings are guards; the timeouts and ages are not.
            let trust = !key.ends_with("-ms") && !key.ends_with("-seconds");
            assert_eq!(definition.guard, trust, "{key}");
        }
        let values = Values::of_registry(Registry::fallback(Vec::new()));
        assert!(values.feedback_topics().is_empty());
        assert_eq!(
            values.feedback_cert_hosts(),
            [
                "sns.{region}.amazonaws.com",
                "sns.{region}.amazonaws.com.cn"
            ]
        );
        assert_eq!(values.feedback_cert_subjects(), ["sns.amazonaws.com"]);
        assert_eq!(values.feedback_min_signature_version(), 2);
        assert_eq!(values.feedback_cert_timeout(), Duration::from_secs(5));
        assert_eq!(values.feedback_cert_cache(), Duration::from_secs(3600));
        assert_eq!(values.feedback_max_age(), Duration::from_secs(3600));
    }
    /// Kn-dev spec p9/08 R9: `notify.from.name` takes the `org-node` scope in the package's
    /// definitions (data, not code), beside the platform and the tenant; no other notify key
    /// does in this slice.
    #[test]
    fn from_name_takes_the_org_node_scope() {
        use kn_settings::Scope;
        let definitions = definitions();
        let name = definitions
            .iter()
            .find(|definition| definition.key == "notify.from.name")
            .unwrap();
        assert!(name.allows(Scope::Platform) && name.allows(Scope::Tenant));
        assert!(name.allows(Scope::OrgNode));
        let others: Vec<&str> = definitions
            .iter()
            .filter(|definition| definition.allows(Scope::OrgNode))
            .map(|definition| definition.key.as_str())
            .collect();
        assert_eq!(others, ["notify.from.name", "notify.relay.from-address"]);
    }
    /// Kn-dev spec p9/10 R34, §5 Q3: the relay's From address takes the `org-node` scope beside
    /// `tenant`; it stays a guard setting a node admin never sets (not `nodeAdminEditable`, 08 §5
    /// Q2), written with `MANAGE_EMAIL_RELAY`.
    #[test]
    fn relay_from_address_takes_the_org_node_scope() {
        use kn_settings::Scope;
        let definitions = definitions();
        let address = definitions
            .iter()
            .find(|definition| definition.key == "notify.relay.from-address")
            .unwrap();
        assert!(address.allows(Scope::Tenant) && address.allows(Scope::OrgNode));
        assert!(!address.allows(Scope::Platform));
        assert!(address.guard);
        assert_eq!(address.write_permission, "MANAGE_EMAIL_RELAY");
        // The marker is slice 07's; until then the packaged record must not carry it either.
        let file: Value = serde_json::from_str(definitions_json()).unwrap();
        let record = file["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|record| record["key"] == "notify.relay.from-address")
            .unwrap();
        assert_ne!(record.get("nodeAdminEditable"), Some(&Value::Bool(true)));
    }
    #[test]
    fn tenant_can_only_lower_hourly_cap_even_for_legacy_stored_values() {
        assert_eq!(overridden(10, 50, Value::Null).hourly_limit(), 10);
        assert_eq!(overridden(100, 25, Value::Null).hourly_limit(), 25);
        assert_eq!(overridden(0, 200, Value::Null).hourly_limit(), 0);
    }
    #[test]
    fn null_tenant_sender_name_falls_back_to_platform() {
        let values = overridden(100, 25, Value::Null);
        let relay = values.relay();
        assert_eq!(relay.settings().from_name, Some("Platform sender"));
        let values = overridden(100, 25, "Tenant sender".into());
        let relay = values.relay();
        assert_eq!(relay.settings().from_name, Some("Tenant sender"));
    }
}
