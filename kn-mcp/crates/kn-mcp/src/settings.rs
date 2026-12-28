//! The platform settings kn-mcp reads (kn-dev spec p5/14 C20), through kn-sdk-rust's settings
//! client: `platform.public-base-url` (the module-call issuer when `KN_MODULE_ISSUER` is unset),
//! the `service.*`, `events.*` and `telemetry.*` knobs every service follows, and its own
//! `mcp.max-in-flight` and `mcp.max-in-flight-wait-ms` (kn-dev spec p8/21 C3: a process's bound,
//! the package's `platform/setting-definitions.json`), and kn-dev spec p8/37 C4's bounds of the
//! catalog cache and of the view cores. Its per-install knobs are module settings
//! (C17), read from each call's signed `route.settings`. The registry, and the in-flight bounds
//! the module's limiter reads, change only in [`McpSettings::apply`], the `ConfigChanged` handler
//! (rule 3).
use std::sync::Arc;
use std::time::Duration;

use kn_module::{InFlight, InFlightLimits};
use kn_nats::config::ConfigDelivery;
use kn_settings::{Definition, Registry, Settings, SettingsError, View};
use serde_json::Value;

/// Core's public base URL, the root of the module-call issuer.
pub const PUBLIC_BASE_URL: &str = "platform.public-base-url";
/// Core's `telemetry.traces.sample-ratio`.
pub const SAMPLE_RATIO: &str = "telemetry.traces.sample-ratio";

/// `mcp.max-in-flight` (kn-dev spec p8/21 R7, C3).
pub const MAX_IN_FLIGHT: &str = "mcp.max-in-flight";
/// `mcp.max-in-flight-wait-ms` (kn-dev spec p8/21 R7, C3).
pub const MAX_IN_FLIGHT_WAIT_MS: &str = "mcp.max-in-flight-wait-ms";
/// `mcp.max-in-flight`'s default and range.
pub const DEFAULT_MAX_IN_FLIGHT: u64 = 32;
/// `mcp.max-in-flight-wait-ms`'s default.
pub const DEFAULT_MAX_IN_FLIGHT_WAIT_MS: u64 = 2_000;
/// `mcp.catalog-cache-max-bytes` (kn-dev spec p8/37 R14, C4).
pub const CATALOG_CACHE_MAX_BYTES: &str = "mcp.catalog-cache-max-bytes";
/// `mcp.catalog-cache-max-age-seconds` (kn-dev spec p8/37 R14, C4).
pub const CATALOG_CACHE_MAX_AGE_SECONDS: &str = "mcp.catalog-cache-max-age-seconds";
/// `mcp.max-view-cores` (kn-dev spec p8/37 R17a, C4).
pub const MAX_VIEW_CORES: &str = "mcp.max-view-cores";
/// `mcp.catalog-cache-max-bytes`'s default.
pub const DEFAULT_CATALOG_CACHE_MAX_BYTES: u64 = 67_108_864;
/// `mcp.catalog-cache-max-age-seconds`'s default.
pub const DEFAULT_CATALOG_CACHE_MAX_AGE_SECONDS: u64 = 60;
/// `mcp.max-view-cores`'s default.
pub const DEFAULT_MAX_VIEW_CORES: u64 = 2;
/// The owner of kn-mcp's definitions in core's registry.
pub const OWNER: &str = "module:kn-mcp";

/// The layers this service reads: its own namespace, the telemetry and service knobs every
/// service follows, the broadcast knobs of its config subscription, and the issuer root.
pub const PREFIXES: [&str; 6] = [
    "mcp.",
    "telemetry.",
    "service.",
    "events.broadcast.",
    "events.subscribe.",
    PUBLIC_BASE_URL,
];

/// The package's setting definitions (kn-protocol `modules/kn-mcp/package/platform/`).
pub fn definitions_json() -> &'static str {
    crate::package::file("platform/setting-definitions.json")
}

#[derive(serde::Deserialize)]
struct DefinitionFile {
    records: Vec<serde_json::Map<String, Value>>,
}

/// The module's compiled definitions.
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

/// The fallback registry, used until core's layers load: the package's definitions.
pub fn fallback_registry() -> Registry {
    Registry::fallback(definitions())
}

/// One effective platform snapshot.
#[derive(Clone)]
pub struct Values {
    view: View,
}

impl Values {
    /// `{platform.public-base-url}/api/modules`, the module-call issuer.
    pub fn module_issuer(&self) -> Option<String> {
        self.view
            .get::<Option<String>>(PUBLIC_BASE_URL)
            .ok()
            .flatten()
            .and_then(|base| crate::config::base(&base))
            .map(|base| format!("{}/api/modules", base.as_str().trim_end_matches('/')))
    }

    /// `platform.public-base-url` without a trailing slash: a view's workspace link (kn-dev spec
    /// p8/08 R4).
    pub fn public_base_url(&self) -> Option<String> {
        self.view
            .get::<Option<String>>(PUBLIC_BASE_URL)
            .ok()
            .flatten()
            .and_then(|base| crate::config::base(&base))
            .map(|base| base.as_str().trim_end_matches('/').to_owned())
    }

    /// The underlying view (the `service.*`, `events.*` and `telemetry.*` reads).
    pub fn view(&self) -> &View {
        &self.view
    }

    /// The process's in-flight bounds (kn-dev spec p8/21 R7, C3): `mcp.max-in-flight` (1–1024)
    /// and `mcp.max-in-flight-wait-ms` (0–10000), each its default when unset or out of range. The
    /// per-caller bound is the install's, from each call ([`crate::transport::Settings`]).
    pub fn in_flight_limits(&self) -> InFlightLimits {
        in_flight_limits(
            self.bounded(MAX_IN_FLIGHT, 1, 1_024, DEFAULT_MAX_IN_FLIGHT),
            self.bounded(
                MAX_IN_FLIGHT_WAIT_MS,
                0,
                10_000,
                DEFAULT_MAX_IN_FLIGHT_WAIT_MS,
            ),
        )
    }

    /// The catalog cache's bounds (kn-dev spec p8/37 R14, C4), each its default when unset or out
    /// of range.
    pub fn cache_limits(&self) -> CacheLimits {
        CacheLimits {
            max_bytes: usize::try_from(self.bounded(
                CATALOG_CACHE_MAX_BYTES,
                0,
                268_435_456,
                DEFAULT_CATALOG_CACHE_MAX_BYTES,
            ))
            .unwrap_or(usize::MAX),
            max_age: Duration::from_secs(self.bounded(
                CATALOG_CACHE_MAX_AGE_SECONDS,
                0,
                3_600,
                DEFAULT_CATALOG_CACHE_MAX_AGE_SECONDS,
            )),
        }
    }

    /// `mcp.max-view-cores` (kn-dev spec p8/37 R17a, C4): 1–16.
    pub fn max_view_cores(&self) -> usize {
        usize::try_from(self.bounded(MAX_VIEW_CORES, 1, 16, DEFAULT_MAX_VIEW_CORES)).unwrap_or(1)
    }

    fn bounded(&self, key: &str, low: u64, high: u64, default: u64) -> u64 {
        self.view
            .get::<u64>(key)
            .ok()
            .filter(|value| (low..=high).contains(value))
            .unwrap_or(default)
    }
}

/// The bounds of the catalog cache (kn-dev spec p8/37 R14).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheLimits {
    /// `mcp.catalog-cache-max-bytes`; 0 turns the cache off.
    pub max_bytes: usize,
    /// `mcp.catalog-cache-max-age-seconds`; 0 turns the cache off.
    pub max_age: Duration,
}

impl Default for CacheLimits {
    fn default() -> Self {
        Self {
            max_bytes: 67_108_864,
            max_age: Duration::from_secs(DEFAULT_CATALOG_CACHE_MAX_AGE_SECONDS),
        }
    }
}

impl CacheLimits {
    /// Whether nothing is kept: either bound is 0.
    pub fn is_off(self) -> bool {
        self.max_bytes == 0 || self.max_age.is_zero()
    }
}

/// The limits of `max_in_flight` slots and a `wait_ms` wait.
pub fn in_flight_limits(max_in_flight: u64, wait_ms: u64) -> InFlightLimits {
    InFlightLimits {
        per_process: Some(usize::try_from(max_in_flight).unwrap_or(usize::MAX)),
        per_caller: None,
        wait: Duration::from_millis(wait_ms),
    }
}

/// The defaults of [`Values::in_flight_limits`], before the settings load.
pub fn default_in_flight_limits() -> InFlightLimits {
    in_flight_limits(DEFAULT_MAX_IN_FLIGHT, DEFAULT_MAX_IN_FLIGHT_WAIT_MS)
}

/// The live settings. Clone freely: clones share the registry.
#[derive(Clone)]
pub struct McpSettings {
    settings: Settings,
    limits: Arc<tokio::sync::watch::Sender<InFlightLimits>>,
    in_flight: InFlight,
    cache: Arc<tokio::sync::watch::Sender<CacheLimits>>,
    view_cores: Arc<tokio::sync::watch::Sender<usize>>,
}

impl McpSettings {
    /// Settings over `settings`, the in-flight bounds at their defaults until the first
    /// `ConfigChanged` delivery applies.
    pub fn new(settings: Settings) -> Self {
        let (limits, receiver) = tokio::sync::watch::channel(default_in_flight_limits());
        Self {
            settings,
            limits: Arc::new(limits),
            in_flight: InFlight::new(receiver),
            cache: Arc::new(tokio::sync::watch::Sender::new(CacheLimits::default())),
            view_cores: Arc::new(tokio::sync::watch::Sender::new(2)),
        }
    }

    /// The catalog cache's bounds, live (kn-dev spec p8/37 C4): they change only in
    /// [`McpSettings::apply`].
    pub fn cache_limits(&self) -> tokio::sync::watch::Receiver<CacheLimits> {
        self.cache.subscribe()
    }

    /// `mcp.max-view-cores`, live (kn-dev spec p8/37 C4): it changes only in
    /// [`McpSettings::apply`].
    pub fn view_cores(&self) -> tokio::sync::watch::Receiver<usize> {
        self.view_cores.subscribe()
    }

    /// The module's in-flight limiter (kn-dev spec p8/21 R7, R11), whose bounds follow
    /// [`McpSettings::apply`]. Clones share its slots.
    pub fn in_flight(&self) -> InFlight {
        self.in_flight.clone()
    }

    /// The underlying client, for the startup load and the config subscription.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The current platform values (memory only).
    pub fn platform(&self) -> Values {
        Values {
            view: self.settings.platform(),
        }
    }

    /// The `ConfigChanged` handler: the only path that changes the registry.
    ///
    /// # Errors
    /// The layers could not be reloaded; the delivery is retried.
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), SettingsError> {
        self.settings.apply(delivery).await?;
        let values = self.platform();
        set(&self.limits, values.in_flight_limits());
        set(&self.cache, values.cache_limits());
        set(&self.view_cores, values.max_view_cores());
        Ok(())
    }
}

/// Writes `value` into `watched` when it differs.
fn set<T: PartialEq>(watched: &tokio::sync::watch::Sender<T>, value: T) {
    watched.send_if_modified(|current| {
        let changed = *current != value;
        *current = value;
        changed
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use kn_settings::{Definition, Exposure, Layers, PlatformValue, Scope, testing::StaticLayers};

    /// Core's definition of the issuer root, as core's layers carry it.
    fn public_base_url() -> Definition {
        Definition {
            key: PUBLIC_BASE_URL.to_owned(),
            label: "Public base URL".to_owned(),
            description: String::new(),
            category: "platform".to_owned(),
            schema: serde_json::json!({"type": ["string", "null"]}),
            default: Value::Null,
            allowed_scopes: vec![Scope::Platform],
            exposure: Exposure::Platform,
            write_permission: kn_settings::DEFAULT_WRITE_PERMISSION.to_owned(),
            user_editable: false,
            protected: false,
            guard: false,
            local: false,
            combine: None,
            owner: "core".to_owned(),
        }
    }

    fn layers(values: &[(&str, Value)]) -> Layers {
        Layers {
            definitions: vec![public_base_url()],
            values: values
                .iter()
                .map(|(key, value)| PlatformValue {
                    scope: Scope::Platform,
                    tier_id: None,
                    key: (*key).to_owned(),
                    value: value.clone(),
                })
                .collect(),
            ..Layers::default()
        }
    }

    /// Rule 3: the issuer moves only when the `ConfigChanged` delivery applies the change.
    #[tokio::test]
    async fn the_issuer_follows_config_changed_only() {
        let source = Arc::new(StaticLayers::new(layers(&[])));
        let settings = McpSettings::new(Settings::new(source.clone(), fallback_registry()));
        settings.settings().load().await.unwrap();
        assert_eq!(settings.platform().module_issuer(), None);
        source.set_platform(layers(&[(
            PUBLIC_BASE_URL,
            Value::String("https://kelta.example/".to_owned()),
        )]));
        assert_eq!(settings.platform().module_issuer(), None);
        settings
            .apply(&kn_nats::testing::reloaded_delivery())
            .await
            .unwrap();
        assert_eq!(
            settings.platform().module_issuer().as_deref(),
            Some("https://kelta.example/api/modules")
        );
    }

    /// Kn-dev spec p8/21 C3: the package defines the two process bounds, with their defaults.
    #[test]
    fn the_package_defines_the_process_bounds() {
        let keys: Vec<String> = definitions().into_iter().map(|d| d.key).collect();
        assert_eq!(
            keys,
            [
                MAX_IN_FLIGHT,
                MAX_IN_FLIGHT_WAIT_MS,
                CATALOG_CACHE_MAX_BYTES,
                CATALOG_CACHE_MAX_AGE_SECONDS,
                MAX_VIEW_CORES
            ]
        );
        let values = Values {
            view: View::new(Arc::new(fallback_registry()), None),
        };
        assert_eq!(values.in_flight_limits(), default_in_flight_limits());
        assert_eq!(default_in_flight_limits().per_process, Some(32));
        assert_eq!(default_in_flight_limits().wait, Duration::from_secs(2));
    }

    /// Kn-dev spec p8/21 C3, rule 3: the limiter's process bound and wait move only when the
    /// `ConfigChanged` delivery applies the change.
    #[tokio::test]
    async fn max_in_flight_changes_only_in_apply() {
        let mut base = layers(&[]);
        base.definitions.extend(definitions());
        let source = Arc::new(StaticLayers::new(base.clone()));
        let settings = McpSettings::new(Settings::new(source.clone(), fallback_registry()));
        settings.settings().load().await.unwrap();
        let limiter = settings.in_flight();
        assert_eq!(limiter.limits(), default_in_flight_limits());
        let mut changed = layers(&[
            (MAX_IN_FLIGHT, Value::from(5)),
            (MAX_IN_FLIGHT_WAIT_MS, Value::from(250)),
        ]);
        changed.definitions.extend(definitions());
        source.set_platform(changed);
        assert_eq!(limiter.limits(), default_in_flight_limits());
        settings
            .apply(&kn_nats::testing::reloaded_delivery())
            .await
            .unwrap();
        assert_eq!(limiter.limits(), in_flight_limits(5, 250));
        // An out-of-range value is the default.
        let mut wrong = layers(&[(MAX_IN_FLIGHT, Value::from(0))]);
        wrong.definitions.extend(definitions());
        source.set_platform(wrong);
        settings
            .apply(&kn_nats::testing::reloaded_delivery())
            .await
            .unwrap();
        assert_eq!(limiter.limits(), default_in_flight_limits());
    }

    /// Kn-dev spec p8/37 C4: the package's three definitions, their ranges and defaults, as the
    /// code reads them.
    #[test]
    fn fast_path_settings_and_defaults() {
        let definitions = definitions();
        let of = |key: &str| {
            let d = definitions.iter().find(|d| d.key == key).unwrap();
            assert_eq!(d.allowed_scopes, [Scope::Platform]);
            (
                d.schema["minimum"].as_u64().unwrap(),
                d.schema["maximum"].as_u64().unwrap(),
                d.default.as_u64().unwrap(),
            )
        };
        assert_eq!(
            of(CATALOG_CACHE_MAX_BYTES),
            (0, 268_435_456, DEFAULT_CATALOG_CACHE_MAX_BYTES)
        );
        assert_eq!(
            of(CATALOG_CACHE_MAX_AGE_SECONDS),
            (0, 3_600, DEFAULT_CATALOG_CACHE_MAX_AGE_SECONDS)
        );
        assert_eq!(of(MAX_VIEW_CORES), (1, 16, DEFAULT_MAX_VIEW_CORES));
        let values = Values {
            view: View::new(Arc::new(fallback_registry()), None),
        };
        assert_eq!(values.cache_limits(), CacheLimits::default());
        assert_eq!(values.max_view_cores(), 2);
    }

    /// Kn-dev spec p8/37 C4, rule 3: the cache's and the view cores' bounds move only when the
    /// `ConfigChanged` delivery applies the change.
    #[tokio::test]
    async fn cache_settings_change_only_in_apply() {
        let mut base = layers(&[]);
        base.definitions.extend(definitions());
        let source = Arc::new(StaticLayers::new(base));
        let settings = McpSettings::new(Settings::new(source.clone(), fallback_registry()));
        settings.settings().load().await.unwrap();
        let (cache, cores) = (settings.cache_limits(), settings.view_cores());
        let mut changed = layers(&[
            (CATALOG_CACHE_MAX_BYTES, Value::from(1_000)),
            (CATALOG_CACHE_MAX_AGE_SECONDS, Value::from(0)),
            (MAX_VIEW_CORES, Value::from(5)),
        ]);
        changed.definitions.extend(definitions());
        source.set_platform(changed);
        assert_eq!(*cache.borrow(), CacheLimits::default());
        assert_eq!(*cores.borrow(), 2);
        settings
            .apply(&kn_nats::testing::reloaded_delivery())
            .await
            .unwrap();
        assert_eq!(cache.borrow().max_bytes, 1_000);
        assert!(cache.borrow().is_off());
        assert_eq!(*cores.borrow(), 5);
    }
}
