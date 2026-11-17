//! The module's settings (kn-dev spec p5/17 C19), read through kn-sdk-rust's settings client.
//! The registry changes only in [`ObservabilitySettings::apply`], the `ConfigChanged` handler
//! (rule 3); every query reads [`ObservabilitySettings::platform`] fresh, so a change applies to
//! the next call on every replica.
use kn_nats::config::ConfigDelivery;
use kn_settings::{Definition, Registry, Settings, SettingsError, View};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use url::Url;

/// Definition provenance installed by core.
pub const OWNER: &str = "module:kn-observability";

/// `observability.traces.query-url`: Tempo's HTTP API.
pub const TRACES_URL: &str = "observability.traces.query-url";
/// `observability.logs.query-url`: Loki's HTTP API.
pub const LOGS_URL: &str = "observability.logs.query-url";
/// `observability.logs.stream-selector`.
pub const STREAM_SELECTOR: &str = "observability.logs.stream-selector";
/// `observability.query.timeout-ms`.
pub const TIMEOUT_MS: &str = "observability.query.timeout-ms";
/// `observability.query.max-range-hours`.
pub const MAX_RANGE_HOURS: &str = "observability.query.max-range-hours";
/// `observability.query.max-response-bytes`.
pub const MAX_RESPONSE_BYTES: &str = "observability.query.max-response-bytes";
/// `observability.traces.exposed-attributes`.
pub const TRACES_EXPOSED: &str = "observability.traces.exposed-attributes";
/// `observability.logs.exposed-attributes`.
pub const LOGS_EXPOSED: &str = "observability.logs.exposed-attributes";
/// `observability.backends.credential`.
pub const CREDENTIAL: &str = "observability.backends.credential";
/// `observability.backends.org-id`.
pub const ORG_ID: &str = "observability.backends.org-id";
/// Core's `telemetry.traces.sample-ratio`: `meta.sampleRatio`.
pub const SAMPLE_RATIO: &str = "telemetry.traces.sample-ratio";
/// Core's public base URL, the root of the module-call issuer.
pub const PUBLIC_BASE_URL: &str = "platform.public-base-url";

/// The layers this service reads: its own namespace, the telemetry and service knobs every
/// service follows, the broadcast knobs of its config subscription, and the issuer root.
pub const PREFIXES: [&str; 6] = [
    "observability.",
    "telemetry.",
    "service.",
    "events.broadcast.",
    "events.subscribe.",
    PUBLIC_BASE_URL,
];

/// The key `kn.user.id`: the row's own `user`, never an exposed attribute.
pub const USER_ATTRIBUTE: &str = "kn.user.id";

/// The package's setting definitions (kn-protocol `modules/kn-observability/`).
pub fn definitions_json() -> &'static str {
    crate::package::file("platform/setting-definitions.json")
}

#[derive(Deserialize)]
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

/// The fallback registry, used until core's layers load.
pub fn fallback_registry() -> Registry {
    Registry::fallback(definitions())
}

/// One effective platform snapshot. No `Debug`: it would print the backend URLs.
#[derive(Clone)]
pub struct Values {
    view: View,
    compiled: Arc<Registry>,
}

fn key_ok(key: &str) -> bool {
    let bytes = key.as_bytes();
    (1..=128).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_'))
}

impl Values {
    /// Values over `registry` alone (the migrate step, tests).
    pub fn of_registry(registry: Registry) -> Self {
        Self {
            view: View::new(Arc::new(registry), None),
            compiled: Arc::new(fallback_registry()),
        }
    }

    fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        self.view.get(key).ok().or_else(|| {
            self.compiled
                .definition(key)
                .and_then(|definition| serde_json::from_value(definition.default.clone()).ok())
        })
    }

    fn bounded(&self, key: &str, low: u64, high: u64, fallback: u64) -> u64 {
        self.get::<u64>(key)
            .filter(|value| (low..=high).contains(value))
            .unwrap_or(fallback)
    }

    fn url(&self, key: &str) -> Option<Url> {
        self.get::<Option<String>>(key)
            .flatten()
            .and_then(|value| crate::config::base(&value))
    }

    /// Tempo's base URL, or `None`: `424 TELEMETRY_UNAVAILABLE`.
    pub fn traces_url(&self) -> Option<Url> {
        self.url(TRACES_URL)
    }

    /// Loki's base URL, or `None`.
    pub fn logs_url(&self) -> Option<Url> {
        self.url(LOGS_URL)
    }

    /// The LogQL stream selector; a stored value that breaks the schema's shape keeps the default.
    pub fn stream_selector(&self) -> String {
        const DEFAULT: &str = "{service_name=~\".+\"}";
        self.get::<String>(STREAM_SELECTOR)
            .filter(|value| {
                let inner = value
                    .strip_prefix('{')
                    .and_then(|rest| rest.strip_suffix('}'));
                inner.is_some_and(|inner| {
                    (1..=512).contains(&inner.chars().count()) && !inner.contains(['{', '}'])
                })
            })
            .unwrap_or_else(|| DEFAULT.to_owned())
    }

    /// The whole-call deadline of one backend call.
    pub fn timeout(&self) -> Duration {
        Duration::from_millis(self.bounded(TIMEOUT_MS, 1_000, 30_000, 10_000))
    }

    /// The longest range a list may ask for.
    pub fn max_range_hours(&self) -> u64 {
        self.bounded(MAX_RANGE_HOURS, 1, 720, 168)
    }

    /// The largest backend answer read.
    pub fn max_response_bytes(&self) -> usize {
        usize::try_from(self.bounded(MAX_RESPONSE_BYTES, 1_048_576, 67_108_864, 8_388_608))
            .unwrap_or(8_388_608)
    }

    fn exposed(&self, key: &str) -> Vec<String> {
        let mut keys: Vec<String> = self
            .get::<Vec<String>>(key)
            .unwrap_or_default()
            .into_iter()
            .filter(|key| key_ok(key))
            .filter(|key| key != kn_telemetry::tenant::ATTRIBUTE && key != USER_ATTRIBUTE)
            .collect();
        keys.sort();
        keys.dedup();
        keys.truncate(64);
        keys
    }

    /// The span attribute keys a tenant sees; never the tenant or the user (C19).
    pub fn traces_exposed(&self) -> Vec<String> {
        self.exposed(TRACES_EXPOSED)
    }

    /// The log record attribute keys a tenant sees; never the tenant or the user (C19).
    pub fn logs_exposed(&self) -> Vec<String> {
        self.exposed(LOGS_EXPOSED)
    }

    /// The platform credential holding the backends' `Authorization`, or `None`.
    pub fn credential(&self) -> Option<String> {
        self.get::<Option<String>>(CREDENTIAL)
            .flatten()
            .filter(|name| {
                (1..=100).contains(&name.len())
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
            })
    }

    /// `X-Scope-OrgID`, or `None`.
    pub fn org_id(&self) -> Option<String> {
        self.get::<Option<String>>(ORG_ID).flatten().filter(|id| {
            (1..=128).contains(&id.len())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
    }

    /// The effective trace sample ratio, 0–1.
    pub fn sample_ratio(&self) -> f64 {
        self.get::<f64>(SAMPLE_RATIO)
            .filter(|ratio| (0.0..=1.0).contains(ratio))
            .unwrap_or(1.0)
    }

    /// `{platform.public-base-url}/api/modules`, the module-call issuer.
    pub fn module_issuer(&self) -> Option<String> {
        self.get::<Option<String>>(PUBLIC_BASE_URL)
            .flatten()
            .and_then(|base| crate::config::base(&base))
            .map(|base| format!("{}/api/modules", base.as_str().trim_end_matches('/')))
    }

    /// What a backend client and its credential depend on: a change of any drops the cached
    /// credential.
    pub fn backend_fingerprint(&self) -> (Option<String>, Option<Url>, Option<Url>) {
        (self.credential(), self.traces_url(), self.logs_url())
    }
}

/// The live settings. Clone freely: clones share the registry.
#[derive(Clone)]
pub struct ObservabilitySettings {
    settings: Settings,
    compiled: Arc<Registry>,
}

impl ObservabilitySettings {
    /// Settings over `settings`, with the package's definitions as the fallback defaults.
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            compiled: Arc::new(fallback_registry()),
        }
    }

    /// The underlying client, for the startup load and the config subscription.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The current platform values (memory only).
    pub fn platform(&self) -> Values {
        Values {
            view: self.settings.platform(),
            compiled: self.compiled.clone(),
        }
    }

    /// The `ConfigChanged` handler: the only path that changes the registry.
    ///
    /// # Errors
    /// The layers could not be reloaded; the delivery is retried.
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), SettingsError> {
        self.settings.apply(delivery).await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use kn_settings::{Layers, PlatformValue, Scope, testing::StaticLayers};

    fn layers(values: &[(&str, Value)]) -> Layers {
        Layers {
            definitions: definitions(),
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

    #[test]
    fn the_package_definitions_compile_with_their_defaults() {
        let definitions = definitions();
        assert_eq!(definitions.len(), 10);
        let values = Values::of_registry(fallback_registry());
        assert_eq!(values.traces_url(), None);
        assert_eq!(values.logs_url(), None);
        assert_eq!(values.stream_selector(), "{service_name=~\".+\"}");
        assert_eq!(values.timeout(), Duration::from_secs(10));
        assert_eq!(values.max_range_hours(), 168);
        assert_eq!(values.max_response_bytes(), 8_388_608);
        assert_eq!(values.traces_exposed().len(), 8);
        assert!(values.logs_exposed().is_empty());
        assert_eq!(values.credential(), None);
        assert_eq!(values.org_id(), None);
        assert!((values.sample_ratio() - 1.0).abs() < f64::EPSILON);
    }

    /// C19, rule 3: a stored change is read only after the `ConfigChanged` delivery applies it.
    #[tokio::test]
    async fn changes_apply_only_from_config_changed() {
        let source = Arc::new(StaticLayers::new(layers(&[(
            TRACES_URL,
            Value::String("http://tempo-a:3200".to_owned()),
        )])));
        let settings =
            ObservabilitySettings::new(Settings::new(source.clone(), fallback_registry()));
        settings.settings().load().await.unwrap();
        assert_eq!(
            settings.platform().traces_url().unwrap().as_str(),
            "http://tempo-a:3200/"
        );
        source.set_platform(layers(&[
            (TRACES_URL, Value::String("http://tempo-b:3200".to_owned())),
            (TIMEOUT_MS, Value::from(2_000)),
        ]));
        // Stored, not applied: every read still answers the old values.
        assert_eq!(
            settings.platform().traces_url().unwrap().as_str(),
            "http://tempo-a:3200/"
        );
        assert_eq!(settings.platform().timeout(), Duration::from_secs(10));
        settings
            .apply(&kn_nats::testing::reloaded_delivery())
            .await
            .unwrap();
        assert_eq!(
            settings.platform().traces_url().unwrap().as_str(),
            "http://tempo-b:3200/"
        );
        assert_eq!(settings.platform().timeout(), Duration::from_secs(2));
    }

    /// C19: the tenant attribute and `kn.user.id` are never exposed, even when stored in the list.
    #[test]
    fn tenant_and_user_are_refused_as_exposed_attributes() {
        let stored = Value::from(vec![
            kn_telemetry::tenant::ATTRIBUTE.to_owned(),
            USER_ATTRIBUTE.to_owned(),
            "http.route".to_owned(),
            "Bad Key".to_owned(),
        ]);
        let values = Values::of_registry(Registry::from_layers(layers(&[
            (TRACES_EXPOSED, stored.clone()),
            (LOGS_EXPOSED, stored),
        ])));
        assert_eq!(values.traces_exposed(), ["http.route"]);
        assert_eq!(values.logs_exposed(), ["http.route"]);
    }

    #[test]
    fn bad_stored_values_keep_their_defaults() {
        let values = Values::of_registry(Registry::from_layers(layers(&[
            (TRACES_URL, Value::String("ftp://tempo".to_owned())),
            (STREAM_SELECTOR, Value::String("{a} | b".to_owned())),
            (TIMEOUT_MS, Value::from(5)),
            (ORG_ID, Value::String("a b".to_owned())),
        ])));
        assert_eq!(values.traces_url(), None);
        assert_eq!(values.stream_selector(), "{service_name=~\".+\"}");
        assert_eq!(values.timeout(), Duration::from_secs(10));
        assert_eq!(values.org_id(), None);
    }
}
