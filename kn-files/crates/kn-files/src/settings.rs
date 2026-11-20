//! kn-files' settings (kn-dev spec p6/04 C3, C4, C6, C13), read through kn-sdk-rust's settings
//! client. The registry changes only in [`FilesSettings::apply`], the `ConfigChanged` handler
//! (rule 3); each call reads the platform or tenant view fresh.
use crate::sniff;
use kn_nats::config::ConfigDelivery;
use kn_settings::{Definition, Registry, Settings, SettingsError, View};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use url::Url;

/// Definition provenance installed by core.
pub const OWNER: &str = "module:kn-files";

/// `files.store.endpoint`.
pub const STORE_ENDPOINT: &str = "files.store.endpoint";
/// `files.store.public-endpoint`.
pub const STORE_PUBLIC_ENDPOINT: &str = "files.store.public-endpoint";
/// `files.store.bucket`.
pub const STORE_BUCKET: &str = "files.store.bucket";
/// `files.store.region`.
pub const STORE_REGION: &str = "files.store.region";
/// `files.store.path-style`.
pub const STORE_PATH_STYLE: &str = "files.store.path-style";
/// `files.store.credential`.
pub const STORE_CREDENTIAL: &str = "files.store.credential";
/// `files.store.connect-timeout-ms`.
pub const STORE_CONNECT_TIMEOUT: &str = "files.store.connect-timeout-ms";
/// `files.store.request-timeout-ms`.
pub const STORE_REQUEST_TIMEOUT: &str = "files.store.request-timeout-ms";
/// `files.max-upload-bytes`.
pub const MAX_UPLOAD_BYTES: &str = "files.max-upload-bytes";
/// `files.max-upload-bytes-ceiling`.
pub const MAX_UPLOAD_BYTES_CEILING: &str = "files.max-upload-bytes-ceiling";
/// `files.allowed-types`.
pub const ALLOWED_TYPES: &str = "files.allowed-types";
/// `files.max-attachments-per-record`.
pub const MAX_PER_RECORD: &str = "files.max-attachments-per-record";
/// `files.max-tenant-bytes`.
pub const MAX_TENANT_BYTES: &str = "files.max-tenant-bytes";
/// `files.upload-url-ttl-seconds`.
pub const UPLOAD_TTL: &str = "files.upload-url-ttl-seconds";
/// `files.download-url-ttl-seconds`.
pub const DOWNLOAD_TTL: &str = "files.download-url-ttl-seconds";
/// `files.core.check-timeout-ms`.
pub const CHECK_TIMEOUT: &str = "files.core.check-timeout-ms";
/// Core's public base URL: the module-call issuer's root and a platform origin (C3).
pub const PUBLIC_BASE_URL: &str = "platform.public-base-url";
/// The shell's origin, when it is not the public base (C3).
pub const UI_BASE_URL: &str = "platform.ui-base-url";
/// The isolated module UI origin (spec p4/14), a platform origin (C3).
pub const ISOLATED_UI_ORIGIN: &str = "edge.isolated-ui.origin";

/// The platform origin settings the site check compares the store's public endpoint with (C3).
/// The issuer base is kn-identity's bootstrap value, which kn-files cannot read: an issuer on
/// another site than these is the operator's to keep apart (`.claude/docs/operations.md`).
pub const PLATFORM_ORIGINS: [&str; 3] = [PUBLIC_BASE_URL, UI_BASE_URL, ISOLATED_UI_ORIGIN];

/// The layers this service reads: its own namespace, core's audit capacity and outbox relay
/// knobs, the knobs every service follows, and the platform origins.
pub const PREFIXES: [&str; 10] = [
    "files.",
    "audit.",
    "events.outbox.",
    "telemetry.",
    "service.",
    "events.broadcast.",
    "events.subscribe.",
    PUBLIC_BASE_URL,
    UI_BASE_URL,
    ISOLATED_UI_ORIGIN,
];

/// The package's setting definitions (kn-protocol `modules/kn-files/`).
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

/// The store settings an adapter is built from, without the credential's value. Equal values
/// build an equal adapter, so the config handler rebuilds only on a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreSettings {
    /// The URL kn-files calls.
    pub endpoint: Url,
    /// The URL links are signed for.
    pub public_endpoint: Url,
    /// The bucket.
    pub bucket: String,
    /// The SigV4 region.
    pub region: String,
    /// Path-style URLs.
    pub path_style: bool,
    /// The platform credential's key.
    pub credential: String,
    /// Each call's connect deadline.
    pub connect_timeout: Duration,
    /// Each call's whole deadline.
    pub request_timeout: Duration,
}

/// One effective snapshot (platform, or a tenant's). No `Debug`: it would print the endpoints.
#[derive(Clone)]
pub struct Values {
    view: View,
    compiled: Arc<Registry>,
}

impl Values {
    /// Values over `registry` alone (tests).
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

    /// A value of core's own (`audit.*`, `events.outbox.*`), when its registry names it.
    pub fn core_u64(&self, key: &str) -> Option<u64> {
        self.view.get::<u64>(key).ok()
    }

    /// A platform knob in milliseconds.
    pub fn millis_or(&self, key: &str, fallback: Duration) -> Duration {
        self.view.millis_or(key, fallback)
    }

    fn url(&self, key: &str) -> Option<Url> {
        self.get::<Option<String>>(key)
            .flatten()
            .filter(|value| !value.trim().is_empty())
            .and_then(|value| crate::config::base(&value))
    }

    /// The store settings, or `None` while one of endpoint, bucket or credential is unset.
    pub fn store(&self) -> Option<StoreSettings> {
        let endpoint = self.url(STORE_ENDPOINT)?;
        let public_endpoint = self
            .url(STORE_PUBLIC_ENDPOINT)
            .unwrap_or_else(|| endpoint.clone());
        let bucket = self
            .get::<Option<String>>(STORE_BUCKET)
            .flatten()
            .filter(|b| !b.is_empty())?;
        let credential = self
            .get::<Option<String>>(STORE_CREDENTIAL)
            .flatten()
            .filter(|c| !c.is_empty())?;
        Some(StoreSettings {
            endpoint,
            public_endpoint,
            bucket,
            region: self
                .get::<String>(STORE_REGION)
                .unwrap_or_else(|| "us-east-1".to_owned()),
            path_style: self.get::<bool>(STORE_PATH_STYLE).unwrap_or(true),
            credential,
            connect_timeout: Duration::from_millis(self.bounded(
                STORE_CONNECT_TIMEOUT,
                100,
                30_000,
                2_000,
            )),
            request_timeout: Duration::from_millis(self.bounded(
                STORE_REQUEST_TIMEOUT,
                100,
                60_000,
                5_000,
            )),
        })
    }

    /// The platform origins the site check compares with (C3): each set one, as a URL.
    pub fn platform_origins(&self) -> Vec<Url> {
        PLATFORM_ORIGINS
            .iter()
            .filter_map(|key| self.url(key))
            .collect()
    }

    /// The effective upload limit: `min(files.max-upload-bytes, files.max-upload-bytes-ceiling)`.
    pub fn effective_limit(&self) -> u64 {
        let tenant = self.bounded(MAX_UPLOAD_BYTES, 1, 4_294_967_296, 26_214_400);
        let ceiling = self.bounded(MAX_UPLOAD_BYTES_CEILING, 1, 5_368_709_120, 104_857_600);
        tenant.min(ceiling)
    }

    /// The allow-list, without any entry that covers a never-allowed type: core refuses such a
    /// write (`FILES_TYPE_NEVER_ALLOWED`), and a stored one is still never honoured.
    pub fn allowed_types(&self) -> Vec<String> {
        self.get::<Vec<String>>(ALLOWED_TYPES)
            .unwrap_or_default()
            .into_iter()
            .filter(|entry| {
                sniff::parse_entry(entry).is_some() && sniff::never_allowed_entry(entry).is_none()
            })
            .collect()
    }

    /// `files.max-attachments-per-record`.
    pub fn max_per_record(&self) -> u64 {
        self.bounded(MAX_PER_RECORD, 1, 1000, 100)
    }

    /// `files.max-tenant-bytes`.
    pub fn max_tenant_bytes(&self) -> u64 {
        self.bounded(MAX_TENANT_BYTES, 0, 1_099_511_627_776, 10_737_418_240)
    }

    /// `files.upload-url-ttl-seconds`.
    pub fn upload_ttl_seconds(&self) -> u32 {
        u32::try_from(self.bounded(UPLOAD_TTL, 60, 3600, 300)).unwrap_or(300)
    }

    /// `files.download-url-ttl-seconds`.
    pub fn download_ttl_seconds(&self) -> u32 {
        u32::try_from(self.bounded(DOWNLOAD_TTL, 10, 3600, 60)).unwrap_or(60)
    }

    /// `files.core.check-timeout-ms`: C6's deadline.
    pub fn check_timeout(&self) -> Duration {
        Duration::from_millis(self.bounded(CHECK_TIMEOUT, 100, 10_000, 2_000))
    }

    /// `{platform.public-base-url}/api/modules`, the module-call issuer.
    pub fn module_issuer(&self) -> Option<String> {
        self.url(PUBLIC_BASE_URL)
            .map(|base| format!("{}/api/modules", base.as_str().trim_end_matches('/')))
    }
}

/// The site of a URL's host (C3): its registrable domain under the Public Suffix List, or the
/// host itself when it has none (an IP address, `localhost`, a bare suffix).
pub fn site(url: &Url) -> Option<String> {
    let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    if host.parse::<std::net::IpAddr>().is_ok() {
        return Some(host);
    }
    Some(psl::domain_str(&host).map_or(host.clone(), str::to_owned))
}

/// `FILES_STORE_SAME_SITE` (C3): the public endpoint's site equals a platform origin's.
pub fn same_site(public_endpoint: &Url, origins: &[Url]) -> bool {
    let Some(store) = site(public_endpoint) else {
        return true;
    };
    origins
        .iter()
        .any(|origin| site(origin).as_deref() == Some(store.as_str()))
}

/// The live settings. Clone freely: clones share the registry.
#[derive(Clone)]
pub struct FilesSettings {
    settings: Settings,
    compiled: Arc<Registry>,
}

impl FilesSettings {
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

    /// The values of `tenant` (a cached snapshot after the first read).
    ///
    /// # Errors
    /// Core's layers could not be read.
    pub async fn tenant(&self, tenant: kn_db::TenantId) -> Result<Values, SettingsError> {
        Ok(Values {
            view: self.settings.tenant(tenant).await?,
            compiled: self.compiled.clone(),
        })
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
pub(crate) mod tests {
    use super::*;
    use kn_settings::{Layers, PlatformValue, Scope};

    /// Core's and kn-edge's definitions of the platform origins, as core's layers carry them.
    pub(crate) fn origin_definitions() -> Vec<Definition> {
        PLATFORM_ORIGINS
            .iter()
            .map(|key| {
                serde_json::from_value(serde_json::json!({
                    "key": key, "label": key, "category": "platform", "owner": "kn-core",
                    "schema": {"type": ["string", "null"], "format": "uri"}, "default": null,
                    "allowedScopes": ["platform"], "exposure": "platform",
                }))
                .unwrap()
            })
            .collect()
    }

    pub(crate) fn layers(values: &[(&str, Value)]) -> Layers {
        Layers {
            definitions: definitions()
                .into_iter()
                .chain(origin_definitions())
                .collect(),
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
        assert_eq!(definitions().len(), 16);
        let values = Values::of_registry(fallback_registry());
        assert!(values.store().is_none());
        assert_eq!(values.effective_limit(), 26_214_400);
        assert_eq!(values.allowed_types().len(), 20);
        assert_eq!(values.max_per_record(), 100);
        assert_eq!(values.max_tenant_bytes(), 10_737_418_240);
        assert_eq!(values.upload_ttl_seconds(), 300);
        assert_eq!(values.download_ttl_seconds(), 60);
        assert_eq!(values.check_timeout(), Duration::from_secs(2));
    }

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    /// C3: the registrable domain against every platform origin; rechecked from whatever the
    /// origins are when the check runs, so a later origin change is caught by the next check.
    #[test]
    fn a_public_endpoint_on_the_platform_site_is_refused() {
        let origins = [
            url("https://app.example.com"),
            url("https://ui.example.org"),
        ];
        assert!(same_site(&url("https://files.example.com"), &origins));
        assert!(same_site(&url("https://example.com:9000"), &origins));
        assert!(same_site(&url("https://cdn.ui.example.org/b"), &origins));
        // A public suffix with private registrations: two sites.
        assert!(!same_site(
            &url("https://a.github.io"),
            &[url("https://b.github.io")]
        ));
        assert!(same_site(
            &url("https://x.a.github.io"),
            &[url("https://a.github.io")]
        ));
        assert!(!same_site(&url("https://files.example.net"), &origins));
        // An address is its own site.
        assert!(same_site(
            &url("http://127.0.0.1:9000"),
            &[url("http://127.0.0.1:8080")]
        ));
        assert!(!same_site(
            &url("http://127.0.0.2:9000"),
            &[url("http://127.0.0.1:8080")]
        ));
        // A changed origin: the same endpoint now fails.
        assert!(same_site(
            &url("https://files.example.net"),
            &[url("https://kn.example.net")]
        ));
        // The origins come from the three settings.
        let registry = Registry::from_layers(layers(&[
            (
                PUBLIC_BASE_URL,
                Value::String("https://kn.example.com".into()),
            ),
            (
                ISOLATED_UI_ORIGIN,
                Value::String("https://isolated.example.dev".into()),
            ),
        ]));
        let values = Values::of_registry(registry);
        let origins = values.platform_origins();
        assert_eq!(origins.len(), 2);
        assert!(same_site(&url("https://s3.example.dev"), &origins));
    }

    /// C10: an entry that covers a never-allowed type is refused; an exact safe type or a
    /// wildcard of a safe top-level type passes. A stored bad entry is never honoured.
    #[test]
    fn the_allow_list_refuses_never_allowed_types() {
        for entry in [
            "text/html",
            "image/svg+xml",
            "*/*",
            "text/*",
            "image/*",
            "application/*",
            "application/octet-stream",
        ] {
            assert!(sniff::never_allowed_entry(entry).is_some(), "{entry}");
        }
        for entry in [
            "video/*",
            "audio/*",
            "image/png",
            "application/pdf",
            "message/rfc822",
        ] {
            assert_eq!(sniff::never_allowed_entry(entry), None, "{entry}");
        }
        let registry = Registry::from_layers(layers(&[(
            ALLOWED_TYPES,
            serde_json::json!(["image/png", "video/*"]),
        )]));
        assert_eq!(
            Values::of_registry(registry).allowed_types(),
            ["image/png", "video/*"]
        );
    }

    #[test]
    fn the_store_settings_need_endpoint_bucket_and_credential() {
        let registry = Registry::from_layers(layers(&[
            (STORE_ENDPOINT, Value::String("http://minio:9000".into())),
            (STORE_BUCKET, Value::String("kn-files".into())),
            (STORE_CREDENTIAL, Value::String("files-key".into())),
        ]));
        let store = Values::of_registry(registry).store().unwrap();
        assert_eq!(store.public_endpoint, store.endpoint);
        assert_eq!(store.region, "us-east-1");
        assert!(store.path_style);
        assert_eq!(store.request_timeout, Duration::from_secs(5));
    }
}

#[cfg(test)]
mod it;
