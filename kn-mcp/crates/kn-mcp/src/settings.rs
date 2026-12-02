//! The platform settings kn-mcp reads (kn-dev spec p5/14 C20), through kn-sdk-rust's settings
//! client: `platform.public-base-url` (the module-call issuer when `KN_MODULE_ISSUER` is unset)
//! and the `service.*`, `events.*` and `telemetry.*` knobs every service follows. kn-mcp defines
//! no platform setting: its per-install knobs are module settings (C17), read from each call's
//! signed `route.settings`, so its fallback registry is empty. The registry changes only in
//! [`McpSettings::apply`], the `ConfigChanged` handler (rule 3).
use kn_nats::config::ConfigDelivery;
use kn_settings::{Registry, Settings, SettingsError, View};

/// Core's public base URL, the root of the module-call issuer.
pub const PUBLIC_BASE_URL: &str = "platform.public-base-url";
/// Core's `telemetry.traces.sample-ratio`.
pub const SAMPLE_RATIO: &str = "telemetry.traces.sample-ratio";

/// The layers this service reads: the telemetry and service knobs every service follows, the
/// broadcast knobs of its config subscription, and the issuer root.
pub const PREFIXES: [&str; 5] = [
    "telemetry.",
    "service.",
    "events.broadcast.",
    "events.subscribe.",
    PUBLIC_BASE_URL,
];

/// The fallback registry, used until core's layers load: empty, since kn-mcp defines no
/// platform setting.
pub fn fallback_registry() -> Registry {
    Registry::fallback(Vec::new())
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
}

/// The live settings. Clone freely: clones share the registry.
#[derive(Clone)]
pub struct McpSettings {
    settings: Settings,
}

impl McpSettings {
    /// Settings over `settings`.
    pub fn new(settings: Settings) -> Self {
        Self { settings }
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
        self.settings.apply(delivery).await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use kn_settings::{Definition, Exposure, Layers, PlatformValue, Scope, testing::StaticLayers};
    use serde_json::Value;
    use std::sync::Arc;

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
}
