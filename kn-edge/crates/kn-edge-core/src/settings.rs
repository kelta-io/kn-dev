//! The edge's settings (spec p1/10 → Settings): the `edge.*` definitions of the kn-edge package,
//! compiled in as the fallback, and typed readers over `kn_settings`.
//!
//! The values come from core's `/internal/settings/layers`. Every reader answers the compiled
//! default when core's registry lacks a key or its value does not parse, so a missing package
//! never leaves the edge without a value. Parsed platform values (profiles, CIDR lists, CORS
//! lists) are kept per registry snapshot: the registry itself changes only in the settings
//! handler (rule 3), and the parsed copy is a pure function of it.

use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwapOption;
use kn_config::Live;
use kn_db::TenantId;
use kn_nats::config::ConfigDelivery;
use kn_settings::{Definition, Registry, Settings, SettingsError, View};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::bootstrap::IssuerBase;
use crate::client_ip::Cidr;
use crate::cors::{CorsLists, OriginPattern};
use crate::headers::ISOLATED_UI_PROFILE;
use crate::headers::{Fills, Profiles};

/// The package's definition file (kn-protocol `packages/system-modules/kn-edge/`).
pub const DEFINITIONS_JSON: &str = include_str!("../package/platform/setting-definitions.json");
/// The package manifest.
pub const PACKAGE_JSON: &str = include_str!("../package/package.json");
/// The definitions' owner.
pub const OWNER: &str = "module:kn-edge";
/// The prefixes the edge reads from core's layers: its own keys, the budgets kn-core owns
/// (`quota.`, kn-dev spec p2/25, p2/18), the login budget kn-identity owns, the tier a tenant
/// falls back to (spec p2/18), `platform.public-base-url` (the app's origin, which the isolated
/// origin may never be, kn-dev spec p4/14 C2), plus the lifecycle, cache, telemetry and
/// config-subscription knobs every process reads (spec p1/04).
pub const PREFIXES: [&str; 10] = [
    "edge.",
    "platform.public-base-url",
    "quota.",
    "identity.rate-limit.",
    "tenancy.default-tier",
    "service.",
    "cache.",
    "telemetry.",
    "events.broadcast.",
    "events.subscribe.",
];

/// `edge.robots-txt`.
pub const ROBOTS_TXT: &str = "edge.robots-txt";
/// `edge.upstream.dns-ttl-seconds`.
pub const DNS_TTL: &str = "edge.upstream.dns-ttl-seconds";
/// `edge.trusted-proxies`.
pub const TRUSTED_PROXIES: &str = "edge.trusted-proxies";
/// `edge.proxy-protocol.trusted-senders`.
pub const PROXY_SENDERS: &str = "edge.proxy-protocol.trusted-senders";
/// `edge.proxy-protocol.header-timeout-ms`.
pub const PROXY_HEADER_TIMEOUT: &str = "edge.proxy-protocol.header-timeout-ms";
/// `edge.principal-cache.ttl-seconds`.
pub const PRINCIPAL_TTL: &str = "edge.principal-cache.ttl-seconds";
/// `edge.principal-cache.max-entries`.
pub const PRINCIPAL_MAX: &str = "edge.principal-cache.max-entries";
/// `edge.principal-cache.negative-ttl-seconds`.
pub const PRINCIPAL_NEGATIVE_TTL: &str = "edge.principal-cache.negative-ttl-seconds";
/// `edge.jwt.clock-skew-seconds`.
pub const CLOCK_SKEW: &str = "edge.jwt.clock-skew-seconds";
/// `edge.jwks.refresh-interval-seconds`.
pub const JWKS_REFRESH: &str = "edge.jwks.refresh-interval-seconds";
/// `edge.jwks.min-refresh-interval-seconds`.
pub const JWKS_MIN_REFRESH: &str = "edge.jwks.min-refresh-interval-seconds";
/// `edge.internal-call.timeout-ms`.
pub const INTERNAL_CALL_TIMEOUT: &str = "edge.internal-call.timeout-ms";
/// Delay between actual tenant-policy503 catch-up reads within one internal-call budget.
pub const TENANT_POLICY_RETRY_DELAY: &str = "edge.tenant-policies.retry-delay-ms";
/// How long a request waits for a pending tenant policy refresh before `503` (spec p2/14 → convergence window).
pub const TENANT_POLICY_REFRESH_WAIT: &str = "edge.tenant-policies.refresh-wait-ms";
/// `edge.upstream.connect-timeout-ms`.
pub const CONNECT_TIMEOUT: &str = "edge.upstream.connect-timeout-ms";
/// `edge.upstream.response-timeout-ms`.
pub const RESPONSE_TIMEOUT: &str = "edge.upstream.response-timeout-ms";
/// `edge.upstream.write-timeout-ms`.
pub const WRITE_TIMEOUT: &str = "edge.upstream.write-timeout-ms";
/// `edge.upstream.sse-idle-timeout-ms`.
pub const SSE_IDLE_TIMEOUT: &str = "edge.upstream.sse-idle-timeout-ms";
/// `edge.upstream.ws-idle-timeout-ms`.
pub const WS_IDLE_TIMEOUT: &str = "edge.upstream.ws-idle-timeout-ms";
/// `edge.upstream.idle-timeout-ms`.
pub const UPSTREAM_IDLE_TIMEOUT: &str = "edge.upstream.idle-timeout-ms";
/// `edge.downstream.keepalive-timeout-ms`.
pub const KEEPALIVE_TIMEOUT: &str = "edge.downstream.keepalive-timeout-ms";
/// `edge.downstream.header-read-timeout-ms`.
pub const HEADER_READ_TIMEOUT: &str = "edge.downstream.header-read-timeout-ms";
/// `edge.downstream.body-read-idle-timeout-ms`.
pub const BODY_READ_IDLE_TIMEOUT: &str = "edge.downstream.body-read-idle-timeout-ms";
/// `edge.downstream.write-idle-timeout-ms`.
pub const WRITE_IDLE_TIMEOUT: &str = "edge.downstream.write-idle-timeout-ms";
/// `edge.downstream.max-connections`.
pub const MAX_CONNECTIONS: &str = "edge.downstream.max-connections";
/// `edge.request.max-body-bytes`.
pub const MAX_BODY_BYTES: &str = "edge.request.max-body-bytes";
/// `edge.request.max-target-bytes`: the longest request target (path and query), so the
/// assertion that carries it as `htu` stays under kn-service's 8 KiB cap.
pub const MAX_TARGET_BYTES: &str = "edge.request.max-target-bytes";
/// `edge.request.max-header-bytes`.
pub const MAX_HEADER_BYTES: &str = "edge.request.max-header-bytes";
/// `edge.cors.allowed-origin-patterns`.
pub const CORS_ORIGINS: &str = "edge.cors.allowed-origin-patterns";
/// `edge.cors.allowed-headers`.
pub const CORS_ALLOWED_HEADERS: &str = "edge.cors.allowed-headers";
/// `edge.cors.exposed-headers`.
pub const CORS_EXPOSED_HEADERS: &str = "edge.cors.exposed-headers";
/// `edge.cors.max-age-seconds`.
pub const CORS_MAX_AGE: &str = "edge.cors.max-age-seconds";
/// `edge.response-headers`.
pub const RESPONSE_HEADERS: &str = "edge.response-headers";
/// `edge.image-origins`: the origins the `shell` profile's `{imageOrigins}` lists (spec p2/05 D11).
pub const IMAGE_ORIGINS: &str = "edge.image-origins";
/// `edge.connect-origins`: the origins the `shell` profile's `{connectOrigins}` lists (kn-dev spec
/// p6/04 C16).
pub const CONNECT_ORIGINS: &str = "edge.connect-origins";
/// `edge.isolated-ui.origin`: the isolated host's origin (kn-dev spec p4/14 C2).
pub const ISOLATED_UI_ORIGIN: &str = "edge.isolated-ui.origin";
/// `platform.public-base-url` (kn-core's): the app's origin when set.
pub const PUBLIC_BASE_URL: &str = "platform.public-base-url";
/// `edge.revocation.max-stale-seconds`.
pub const REVOCATION_MAX_STALE: &str = "edge.revocation.max-stale-seconds";
/// `edge.pat.cache-ttl-seconds`.
pub const PAT_TTL: &str = "edge.pat.cache-ttl-seconds";
/// `edge.pat.negative-ttl-seconds`.
pub const PAT_NEGATIVE_TTL: &str = "edge.pat.negative-ttl-seconds";
/// `edge.pat.cache-max-entries`.
pub const PAT_MAX: &str = "edge.pat.cache-max-entries";
/// `edge.pat.last-used-window-seconds`.
pub const PAT_LAST_USED_WINDOW: &str = "edge.pat.last-used-window-seconds";
/// `edge.pat.last-used-max-tokens`.
pub const PAT_LAST_USED_MAX: &str = "edge.pat.last-used-max-tokens";
/// `edge.quota.usage-window-seconds` (kn-dev spec p2/06).
pub const QUOTA_USAGE_WINDOW: &str = "edge.quota.usage-window-seconds";
/// `edge.audit.coalesce-seconds` (kn-dev spec p2/11).
pub const AUDIT_COALESCE: &str = "edge.audit.coalesce-seconds";
/// `edge.audit.max-open-windows`.
pub const AUDIT_MAX_WINDOWS: &str = "edge.audit.max-open-windows";
/// `edge.audit.flush-ms`.
pub const AUDIT_FLUSH: &str = "edge.audit.flush-ms";
/// `edge.audit.batch-max`.
pub const AUDIT_BATCH_MAX: &str = "edge.audit.batch-max";
/// `edge.audit.buffer-max`.
pub const AUDIT_BUFFER_MAX: &str = "edge.audit.buffer-max";

#[derive(Deserialize)]
struct DefinitionFile {
    records: Vec<serde_json::Map<String, Value>>,
}

/// The package's definitions, owned by [`OWNER`]. The file is checked by this crate's tests, so a
/// record that does not parse is left out here.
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

/// The platform values the edge parses once per registry snapshot.
#[derive(Debug)]
pub struct Parsed {
    /// `edge.response-headers`, `{issuerOrigin}`, `{imageOrigins}`, `{connectOrigins}` and
    /// `{isolatedUiOrigin}` filled.
    pub profiles: Profiles,
    /// The isolated host, while isolated UI is on (kn-dev spec p4/14 C2).
    pub isolated: Option<IsolatedHost>,
    /// `edge.trusted-proxies`.
    pub trusted_proxies: Vec<Cidr>,
    /// `edge.proxy-protocol.trusted-senders`.
    pub proxy_senders: Vec<Cidr>,
    /// The CORS lists (platform only).
    pub cors: CorsLists,
    /// `edge.cors.allowed-origin-patterns` at the platform scope.
    pub platform_origins: Vec<OriginPattern>,
}

/// The isolated host (kn-dev spec p4/14 C2, C3): the origin of `edge.isolated-ui.origin` while
/// isolated UI is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsolatedHost {
    /// The origin, `scheme://host[:port]` (the `{isolatedUiOrigin}` fill).
    pub origin: String,
    /// The host as a request's normalized `Host` is compared with it.
    pub host: String,
}

/// Why a stored `edge.isolated-ui.origin` is treated as `""` (logged, never the value).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IsolatedRefusal {
    /// Not `https://host[:port]`, or `http://` on a loopback host, with no path.
    Grammar(&'static str),
    /// Its origin or host is the issuer base's.
    IssuerOrigin,
    /// Its origin is `platform.public-base-url`'s.
    PublicBaseUrl,
}

impl IsolatedRefusal {
    /// The reason logged.
    pub fn reason(self) -> &'static str {
        match self {
            IsolatedRefusal::Grammar(reason) => reason,
            IsolatedRefusal::IssuerOrigin => "equal to the issuer's origin or host",
            IsolatedRefusal::PublicBaseUrl => "equal to platform.public-base-url's origin",
        }
    }
}

/// Parses `edge.isolated-ui.origin` (kn-dev spec p4/14 C2): `Ok(None)` for `""`; an origin with
/// no path, `https://host[:port]` or `http://` on a loopback host only (the issuer base's rule),
/// that is neither the issuer's origin or host nor `public_base_url`'s origin.
pub fn isolated_host(
    value: &str,
    issuer: &IssuerBase,
    public_base_url: &str,
) -> Result<Option<IsolatedHost>, IsolatedRefusal> {
    if value.is_empty() {
        return Ok(None);
    }
    let base = IssuerBase::parse(value).map_err(|_| IsolatedRefusal::Grammar("not an http(s) origin"))?;
    if !base.path().is_empty() {
        return Err(IsolatedRefusal::Grammar("has a path"));
    }
    let isolated = IsolatedHost {
        origin: base.origin(),
        host: base.normalized_host(),
    };
    if isolated.origin == issuer.origin() || isolated.host == issuer.normalized_host() {
        return Err(IsolatedRefusal::IssuerOrigin);
    }
    if !public_base_url.is_empty()
        && url::Url::parse(public_base_url).is_ok_and(|url| url.origin().ascii_serialization() == isolated.origin)
    {
        return Err(IsolatedRefusal::PublicBaseUrl);
    }
    Ok(Some(isolated))
}

/// The effective values of one context: the platform, or one tenant.
#[derive(Clone)]
pub struct Values {
    view: View,
    compiled: Arc<Registry>,
}

impl std::fmt::Debug for Values {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Values").field("tenant", &self.view.tenant()).finish()
    }
}

impl Values {
    /// The value of `key`: the effective value when core's registry knows the key and it
    /// deserializes as `T`, else the compiled default, else `T::default()`.
    pub fn get<T: DeserializeOwned + Default>(&self, key: &str) -> T {
        if let Ok(value) = self.view.get::<T>(key) {
            return value;
        }
        self.compiled_default(key)
    }

    fn compiled_default<T: DeserializeOwned + Default>(&self, key: &str) -> T {
        match self.compiled.definition(key) {
            Some(definition) => serde_json::from_value(definition.default.clone()).unwrap_or_default(),
            None => T::default(),
        }
    }

    /// An integer setting, clamped to its compiled schema's bounds: a value outside them is
    /// never applied, whatever core's registry holds.
    pub fn u64(&self, key: &str) -> u64 {
        let value = self.get::<u64>(key);
        let Some(schema) = self.compiled.definition(key).map(|d| &d.schema) else {
            return value;
        };
        let min = schema.get("minimum").and_then(Value::as_u64).unwrap_or(0);
        let max = schema.get("maximum").and_then(Value::as_u64).unwrap_or(u64::MAX);
        if (min..=max).contains(&value) {
            value
        } else {
            self.compiled_default(key)
        }
    }

    /// An integer setting in milliseconds.
    pub fn millis(&self, key: &str) -> Duration {
        Duration::from_millis(self.u64(key))
    }

    /// An integer setting in seconds.
    pub fn seconds(&self, key: &str) -> Duration {
        Duration::from_secs(self.u64(key))
    }

    /// `edge.request.max-body-bytes` of this context.
    pub fn max_body_bytes(&self) -> u64 {
        self.u64(MAX_BODY_BYTES)
    }

    /// `edge.cors.allowed-origin-patterns` of this context: the tenant's value when it has one
    /// (spec 04 resolution), else the platform's. A pattern that does not parse is left out.
    pub fn cors_origins(&self) -> Vec<OriginPattern> {
        crate::cors::parse_patterns(&self.get::<Vec<String>>(CORS_ORIGINS))
    }

    /// The underlying view.
    pub fn view(&self) -> &View {
        &self.view
    }

    /// The values of `view` over the compiled defaults (tests).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn of_view(view: View) -> Self {
        Self {
            view,
            compiled: Arc::new(fallback_registry()),
        }
    }
}

/// The edge's view of the settings.
#[derive(Clone)]
pub struct EdgeSettings {
    settings: Settings,
    compiled: Arc<Registry>,
    issuer: Arc<IssuerBase>,
    parsed: Arc<ArcSwapOption<(Arc<Registry>, Arc<Parsed>)>>,
}

impl std::fmt::Debug for EdgeSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EdgeSettings")
            .field("loaded", &self.settings.is_loaded())
            .finish_non_exhaustive()
    }
}

impl EdgeSettings {
    /// The edge's reader over `settings`, whose fallback is [`fallback_registry`]. `issuer` fills
    /// the `{issuerOrigin}` placeholder of the response-header profiles.
    pub fn new(settings: Settings, issuer: &IssuerBase) -> Self {
        Self {
            settings,
            compiled: Arc::new(fallback_registry()),
            issuer: Arc::new(issuer.clone()),
            parsed: Arc::new(ArcSwapOption::empty()),
        }
    }

    /// The underlying settings (startup load, config handler).
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Whether the startup load succeeded.
    pub fn is_loaded(&self) -> bool {
        self.settings.is_loaded()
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
        let view = self.settings.live_platform();
        let compiled = self.compiled.clone();
        view.map(move |view| Values {
            view,
            compiled: compiled.clone(),
        })
    }

    /// `tenant`'s effective values (tenant, tier, platform, default). A miss loads the tenant's
    /// layer from core; a failure is the request's `503`.
    pub async fn tenant(&self, tenant: TenantId) -> Result<Values, SettingsError> {
        Ok(Values {
            view: self.settings.tenant(tenant).await?,
            compiled: self.compiled.clone(),
        })
    }

    /// `tenant`'s effective values if its view is cached and current; memory only, never a load.
    pub fn cached_tenant(&self, tenant: TenantId) -> Option<Values> {
        Some(Values {
            view: self.settings.cached_tenant(tenant)?,
            compiled: self.compiled.clone(),
        })
    }

    /// The parsed platform values of the current registry.
    pub fn parsed(&self) -> Arc<Parsed> {
        let registry = self.settings.registry();
        if let Some(current) = self.parsed.load_full()
            && Arc::ptr_eq(&current.0, &registry)
        {
            return current.1.clone();
        }
        let values = Values {
            view: View::new(registry.clone(), None),
            compiled: self.compiled.clone(),
        };
        let parsed = Arc::new(self.parse(&values));
        self.parsed.store(Some(Arc::new((registry, parsed.clone()))));
        parsed
    }

    fn parse(&self, values: &Values) -> Parsed {
        // The effective profiles: the stored value, or the compiled default when it is refused.
        let mut stored = values.get::<Value>(RESPONSE_HEADERS);
        let problems = crate::headers::check(&stored);
        if !problems.is_empty() {
            tracing::error!(
                setting = RESPONSE_HEADERS,
                problems = %problems.join("; "),
                "response-header profiles refused; the compiled default applies"
            );
            stored = values.compiled_default::<Value>(RESPONSE_HEADERS);
        }
        let isolated = self.isolated(values, &stored);
        let fills = Fills {
            issuer_origin: self.issuer.origin(),
            image_origins: origins(values, IMAGE_ORIGINS).join(" "),
            connect_origins: origins(values, CONNECT_ORIGINS).join(" "),
            isolated_ui_origin: isolated.as_ref().map(|host| host.origin.clone()),
        };
        let profiles = Profiles::parse(&stored, &fills).unwrap_or_else(|problems| {
            tracing::error!(
                setting = RESPONSE_HEADERS,
                problems = %problems.join("; "),
                "response-header profiles refused once filled"
            );
            Profiles::default()
        });
        Parsed {
            profiles,
            isolated,
            trusted_proxies: cidrs(values, TRUSTED_PROXIES),
            proxy_senders: cidrs(values, PROXY_SENDERS),
            cors: CorsLists::from_values(values),
            platform_origins: values.cors_origins(),
        }
    }

    /// The isolated host of this snapshot (kn-dev spec p4/14 C2): off while
    /// `edge.isolated-ui.origin` is empty or refused, or while the effective profiles have no
    /// `isolated-ui`. A refused value is logged once per settings snapshot (this runs once per
    /// registry), with its reason and never the value.
    fn isolated(&self, values: &Values, profiles: &Value) -> Option<IsolatedHost> {
        let origin = values.get::<String>(ISOLATED_UI_ORIGIN);
        let public_base_url = values.get::<String>(PUBLIC_BASE_URL);
        let host = match isolated_host(&origin, &self.issuer, &public_base_url) {
            Ok(host) => host?,
            Err(refusal) => {
                tracing::error!(
                    setting = ISOLATED_UI_ORIGIN,
                    reason = refusal.reason(),
                    "isolated UI origin refused; isolated UI is off"
                );
                return None;
            }
        };
        if profiles.get(ISOLATED_UI_PROFILE).is_none() {
            tracing::warn!(
                setting = RESPONSE_HEADERS,
                "edge.response-headers has no isolated-ui profile; isolated UI is off"
            );
            return None;
        }
        Some(host)
    }

    /// The settings handler (rule 3).
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), SettingsError> {
        self.settings.apply(delivery).await
    }
}

/// An origin list, `edge.image-origins` or `edge.connect-origins` (kn-dev spec p6/04 C16): each
/// an `https` origin without a wildcard (the setting's schema). An entry that is not one is left
/// out and logged, so nothing else reaches the CSP.
fn origins(values: &Values, key: &'static str) -> Vec<String> {
    values
        .get::<Vec<String>>(key)
        .into_iter()
        .filter(|entry| {
            let ok = entry.starts_with("https://") && !entry.contains('*') && OriginPattern::parse(entry).is_ok();
            if !ok {
                tracing::error!(setting = key, "origin left out: not an https origin");
            }
            ok
        })
        .collect()
}

/// A CIDR list; an entry that does not parse is left out and logged.
fn cidrs(values: &Values, key: &str) -> Vec<Cidr> {
    values
        .get::<Vec<String>>(key)
        .iter()
        .filter_map(|entry| match Cidr::parse(entry) {
            Ok(cidr) => Some(cidr),
            Err(problem) => {
                tracing::error!(setting = key, %problem, "CIDR entry left out");
                None
            }
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use kn_settings::Scope;

    use super::*;

    fn definition(key: &str) -> Definition {
        definitions().into_iter().find(|d| d.key == key).unwrap()
    }

    /// The bounds of an integer definition's schema, as core's validator applies them.
    pub(crate) fn schema_accepts(key: &str, value: &Value) -> bool {
        let schema = &definition(key).schema;
        match schema.get("type").and_then(Value::as_str) {
            Some("integer") => value.as_i64().is_some_and(|v| {
                schema.get("minimum").and_then(Value::as_i64).is_none_or(|min| v >= min)
                    && schema.get("maximum").and_then(Value::as_i64).is_none_or(|max| v <= max)
            }),
            Some("array") => {
                let pattern = schema
                    .pointer("/items/pattern")
                    .and_then(Value::as_str)
                    .map(|p| regex::Regex::new(p).unwrap());
                value.as_array().is_some_and(|items| {
                    items.iter().all(|item| {
                        item.as_str()
                            .is_some_and(|s| pattern.as_ref().is_none_or(|re| re.is_match(s)))
                    })
                })
            }
            _ => true,
        }
    }

    #[test]
    fn every_definition_parses_and_is_owned_by_the_edge() {
        let file: Value = serde_json::from_str(DEFINITIONS_JSON).unwrap();
        let records = file["records"].as_array().unwrap().len();
        let defs = definitions();
        assert_eq!(defs.len(), records, "a record does not parse as a Definition");
        assert!(defs.iter().all(|d| d.owner == OWNER && d.key.starts_with("edge.")));
        let package: Value = serde_json::from_str(PACKAGE_JSON).unwrap();
        assert_eq!(package["id"], "kn-edge");
    }

    /// Spec 09b X18: the skew stays inside the revocation markers' 120 s margin.
    #[test]
    fn clock_skew_above_60_is_refused_by_schema() {
        assert!(schema_accepts(CLOCK_SKEW, &Value::from(60)));
        assert!(!schema_accepts(CLOCK_SKEW, &Value::from(61)));
        assert!(schema_accepts(CLOCK_SKEW, &Value::from(0)));
        assert_eq!(definition(CLOCK_SKEW).default, Value::from(30));
    }

    /// Finding 17: a tenant value needs the platform-admin grant.
    #[test]
    fn max_body_bytes_is_protected() {
        let d = definition(MAX_BODY_BYTES);
        assert!(d.protected);
        assert!(d.allows(Scope::Tenant) && d.allows(Scope::Platform));
        assert_eq!(d.default, Value::from(10_485_760));
    }

    /// Spec p2/05 D11.
    #[test]
    fn seeded_shell_profile_takes_the_image_origins() {
        let d = definition(IMAGE_ORIGINS);
        assert_eq!(d.default, Value::Array(Vec::new()));
        assert!(d.allows(Scope::Platform) && !d.allows(Scope::Tenant));
        assert!(schema_accepts(
            IMAGE_ORIGINS,
            &serde_json::json!(["https://images.example.test:8443"])
        ));
        for refused in [
            "http://images.example.test",
            "https://*.example.test",
            "https://images.example.test/path",
            "https://images.example.test; script-src *",
        ] {
            assert!(
                !schema_accepts(IMAGE_ORIGINS, &serde_json::json!([refused])),
                "{refused}"
            );
        }

        let issuer = IssuerBase::parse("https://auth.example.test").unwrap();
        let csp = |values: &[(&str, Value)]| {
            let layers = Arc::new(crate::testing::FakeLayers::default());
            let edge = EdgeSettings::new(Settings::new(layers, fallback_registry()), &issuer);
            let parsed = edge.parse(&crate::testing::values_with(values));
            let (_, value) = parsed
                .profiles
                .headers("shell")
                .iter()
                .find(|(n, _)| n == "content-security-policy")
                .unwrap();
            value.to_str().unwrap().to_owned()
        };
        // The default [] keeps today's policy.
        assert!(csp(&[]).contains("; img-src 'self' data:; "));
        let listed = csp(&[(
            IMAGE_ORIGINS,
            serde_json::json!(["https://images.example.test", "https://tiles.example.test:8443"]),
        )]);
        assert!(
            listed.contains("; img-src 'self' data: https://images.example.test https://tiles.example.test:8443; ")
        );
        // An entry outside the schema never reaches the CSP.
        let refused = csp(&[(
            IMAGE_ORIGINS,
            serde_json::json!([
                "https://images.example.test",
                "http://plain.example.test",
                "https://x.test; script-src *"
            ]),
        )]);
        assert!(refused.contains("; img-src 'self' data: https://images.example.test; "));
        assert!(!refused.contains("plain") && !refused.contains("script-src *"));
    }

    /// Kn-dev spec p6/04 C16: `edge.connect-origins` takes what `edge.image-origins` takes and
    /// fills the `shell` profile's `connect-src` after the issuer.
    #[test]
    fn seeded_shell_profile_takes_the_connect_origins() {
        let d = definition(CONNECT_ORIGINS);
        assert_eq!(d.default, Value::Array(Vec::new()));
        assert!(d.allows(Scope::Platform) && !d.allows(Scope::Tenant));
        assert_eq!(d.schema, definition(IMAGE_ORIGINS).schema);

        let issuer = IssuerBase::parse("https://auth.example.test").unwrap();
        let csp = |values: &[(&str, Value)]| {
            let layers = Arc::new(crate::testing::FakeLayers::default());
            let edge = EdgeSettings::new(Settings::new(layers, fallback_registry()), &issuer);
            let parsed = edge.parse(&crate::testing::values_with(values));
            let (_, value) = parsed
                .profiles
                .headers("shell")
                .iter()
                .find(|(n, _)| n == "content-security-policy")
                .unwrap();
            value.to_str().unwrap().to_owned()
        };
        assert!(csp(&[]).contains("; connect-src 'self' https://auth.example.test; "));
        let listed = csp(&[(
            CONNECT_ORIGINS,
            serde_json::json!(["https://files.example.test", "https://store.example.test:9000"]),
        )]);
        assert!(listed.contains(
            "; connect-src 'self' https://auth.example.test https://files.example.test https://store.example.test:9000; "
        ));
        assert!(!listed.contains("img-src 'self' data: https://files"));
    }

    #[test]
    fn a_value_outside_the_schema_answers_the_compiled_default() {
        let values = crate::testing::values_with(&[(CLOCK_SKEW, Value::from(3600))]);
        assert_eq!(values.u64(CLOCK_SKEW), 30);
        let values = crate::testing::values_with(&[(CLOCK_SKEW, Value::from(45))]);
        assert_eq!(values.u64(CLOCK_SKEW), 45);
    }

    // kn-dev spec p4/14 C2.

    fn issuer(value: &str) -> IssuerBase {
        IssuerBase::parse(value).unwrap()
    }

    fn parsed_with(issuer_base: &str, values: &[(&str, Value)]) -> (Parsed, String) {
        let issuer = issuer(issuer_base);
        let layers = Arc::new(crate::testing::FakeLayers::default());
        let edge = EdgeSettings::new(Settings::new(layers, fallback_registry()), &issuer);
        let mut parsed = None;
        let logs = crate::testing::capture_logs(|| parsed = Some(edge.parse(&crate::testing::values_with(values))));
        (parsed.unwrap(), logs)
    }

    #[test]
    fn isolated_origin_grammar() {
        let d = definition(ISOLATED_UI_ORIGIN);
        assert_eq!(d.default, Value::from(""));
        assert!(d.protected && d.allows(Scope::Platform) && !d.allows(Scope::Tenant));
        let pattern = regex::Regex::new(d.schema["pattern"].as_str().unwrap()).unwrap();
        let auth = issuer("https://auth.example.test");
        for (value, origin, host) in [
            (
                "https://modules.example.test",
                "https://modules.example.test",
                "modules.example.test",
            ),
            (
                "https://modules.example.test:8443",
                "https://modules.example.test:8443",
                "modules.example.test:8443",
            ),
            (
                "https://modules.example.test:443",
                "https://modules.example.test",
                "modules.example.test",
            ),
            (
                "http://module-ui.localhost:8080",
                "http://module-ui.localhost:8080",
                "module-ui.localhost:8080",
            ),
            ("http://localhost:9000", "http://localhost:9000", "localhost:9000"),
            ("http://127.0.0.1:9000", "http://127.0.0.1:9000", "127.0.0.1:9000"),
            ("http://[::1]:8080", "http://[::1]:8080", "[::1]:8080"),
        ] {
            let host_of = isolated_host(value, &auth, "").unwrap().unwrap();
            assert_eq!(host_of.origin, origin, "{value}");
            assert_eq!(host_of.host, host, "{value}");
            if value != "http://[::1]:8080" {
                assert!(pattern.is_match(value), "the schema refuses {value}");
            }
        }
        assert_eq!(isolated_host("", &auth, ""), Ok(None));
        assert!(pattern.is_match(""));
        for refused in [
            "http://modules.example.test",
            "https://modules.example.test/",
            "https://modules.example.test/ui",
            "https://user:pw@modules.example.test",
            "https://user@modules.example.test",
            "https://modules.example.test?x=1",
            "https://modules.example.test#x",
            "ftp://modules.example.test",
            "modules.example.test",
            "https://",
        ] {
            assert!(
                matches!(isolated_host(refused, &auth, ""), Err(IsolatedRefusal::Grammar(_))),
                "{refused}"
            );
            assert!(!pattern.is_match(refused), "the schema admits {refused}");
        }
        // Through the settings: a value off the grammar turns isolated UI off, logged without it.
        let (parsed, logs) = parsed_with(
            "https://auth.example.test",
            &[(ISOLATED_UI_ORIGIN, Value::from("http://modules.example.test"))],
        );
        assert!(parsed.isolated.is_none());
        assert!(logs.contains("isolated UI origin refused"), "{logs}");
        assert!(!logs.contains("modules.example.test"), "{logs}");
        let (parsed, logs) = parsed_with(
            "https://auth.example.test",
            &[(ISOLATED_UI_ORIGIN, Value::from("https://modules.example.test"))],
        );
        assert_eq!(parsed.isolated.unwrap().host, "modules.example.test");
        assert!(!logs.contains("refused"), "{logs}");
    }

    #[test]
    fn isolated_origin_equal_to_issuer_is_unset() {
        let auth = issuer("https://auth.example.test");
        for value in [
            "https://auth.example.test",
            "https://auth.example.test:443",
            "https://AUTH.example.test",
        ] {
            assert_eq!(
                isolated_host(value, &auth, ""),
                Err(IsolatedRefusal::IssuerOrigin),
                "{value}"
            );
        }
        // An issuer base with a path: its origin is the app's host.
        let with_path = issuer("https://app.example.test/auth");
        assert_eq!(
            isolated_host("https://app.example.test", &with_path, ""),
            Err(IsolatedRefusal::IssuerOrigin)
        );
        // The issuer's host on another scheme or port is still the issuer's host only when the
        // port matches; another port is another host.
        assert!(
            isolated_host("https://auth.example.test:8443", &auth, "")
                .unwrap()
                .is_some()
        );
        let (parsed, logs) = parsed_with(
            "https://auth.example.test",
            &[(ISOLATED_UI_ORIGIN, Value::from("https://auth.example.test"))],
        );
        assert!(parsed.isolated.is_none());
        assert!(logs.contains("equal to the issuer's origin or host"), "{logs}");
        let csp = parsed
            .profiles
            .upstream_templates("shell")
            .iter()
            .find(|(n, _)| n == "content-security-policy")
            .map(|(_, v)| v.clone())
            .unwrap();
        assert!(csp.contains("frame-src 'none';"), "{csp}");
    }

    #[test]
    fn isolated_origin_equal_to_public_base_url_is_unset() {
        let auth = issuer("https://auth.example.test");
        for public in [
            "https://app.example.test",
            "https://app.example.test/",
            "https://app.example.test/base",
            "https://app.example.test:443/base",
        ] {
            assert_eq!(
                isolated_host("https://app.example.test", &auth, public),
                Err(IsolatedRefusal::PublicBaseUrl),
                "{public}"
            );
        }
        // Another origin of the same site is allowed (the guide recommends another site).
        assert!(
            isolated_host("https://modules.app.example.test", &auth, "https://app.example.test")
                .unwrap()
                .is_some()
        );
        let (parsed, logs) = parsed_with(
            "https://auth.example.test",
            &[
                (ISOLATED_UI_ORIGIN, Value::from("https://app.example.test")),
                (PUBLIC_BASE_URL, Value::from("https://app.example.test")),
            ],
        );
        assert!(parsed.isolated.is_none());
        assert!(logs.contains("platform.public-base-url's origin"), "{logs}");
        // Without a public base URL the same value is the isolated host.
        let (parsed, _) = parsed_with(
            "https://auth.example.test",
            &[(ISOLATED_UI_ORIGIN, Value::from("https://app.example.test"))],
        );
        assert!(parsed.isolated.is_some());
    }

    #[test]
    fn isolated_ui_off_without_its_profile() {
        let mut profiles = definition(RESPONSE_HEADERS).default;
        profiles.as_object_mut().unwrap().remove(ISOLATED_UI_PROFILE);
        let (parsed, logs) = parsed_with(
            "https://auth.example.test",
            &[
                (ISOLATED_UI_ORIGIN, Value::from("https://modules.example.test")),
                (RESPONSE_HEADERS, profiles),
            ],
        );
        assert!(parsed.isolated.is_none());
        assert!(logs.contains("no isolated-ui profile"), "{logs}");
        let csp = parsed
            .profiles
            .upstream_templates("shell")
            .iter()
            .find(|(n, _)| n == "content-security-policy")
            .map(|(_, v)| v.clone())
            .unwrap();
        assert!(csp.contains("frame-src 'none';"), "{csp}");
        // With the profile (the seed), the same origin is on.
        let (parsed, _) = parsed_with(
            "https://auth.example.test",
            &[(ISOLATED_UI_ORIGIN, Value::from("https://modules.example.test"))],
        );
        assert_eq!(parsed.isolated.unwrap().origin, "https://modules.example.test");
    }
}
