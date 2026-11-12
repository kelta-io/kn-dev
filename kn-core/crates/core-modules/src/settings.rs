//! The `modules.*` settings (spec p4/01 C19): core's package defines them with their defaults,
//! ranges and scopes. Each reader here falls back to the seeded default when a value cannot be read,
//! so a missing row never lifts a bound.

use std::time::Duration;

use kn_settings::View;

/// `modules.fetch.connect-timeout-ms` (platform).
pub const CONNECT_TIMEOUT_MS: &str = "modules.fetch.connect-timeout-ms";
/// `modules.fetch.timeout-ms` (platform): one request, total.
pub const TIMEOUT_MS: &str = "modules.fetch.timeout-ms";
/// `modules.fetch.deadline-ms` (platform): every file of one version.
pub const DEADLINE_MS: &str = "modules.fetch.deadline-ms";
/// `modules.fetch.max-concurrent` (platform): fetch slots per process.
pub const MAX_CONCURRENT: &str = "modules.fetch.max-concurrent";
/// `modules.fetch.max-per-minute` (per tenant): admitted fetches, failed ones too.
pub const MAX_PER_MINUTE: &str = "modules.fetch.max-per-minute";
/// `modules.manifest.max-bytes` (platform).
pub const MANIFEST_MAX_BYTES: &str = "modules.manifest.max-bytes";
/// `modules.package.max-bytes` (platform).
pub const PACKAGE_MAX_BYTES: &str = "modules.package.max-bytes";
/// `modules.package.max-files` (platform).
pub const PACKAGE_MAX_FILES: &str = "modules.package.max-files";
/// `modules.ui.max-file-bytes` (platform).
pub const UI_MAX_FILE_BYTES: &str = "modules.ui.max-file-bytes";
/// `modules.ui.max-bytes` (platform): every asset plus the UI manifest.
pub const UI_MAX_BYTES: &str = "modules.ui.max-bytes";
/// `modules.ui.max-files` (platform).
pub const UI_MAX_FILES: &str = "modules.ui.max-files";
/// `modules.wasm.max-component-bytes` (per tenant; spec p4/11 → Install checks).
pub const WASM_MAX_COMPONENT_BYTES: &str = "modules.wasm.max-component-bytes";
/// `modules.version.max-bytes` (platform): every file of one version.
pub const VERSION_MAX_BYTES: &str = "modules.version.max-bytes";
/// `modules.registry.max-versions` (platform).
pub const REGISTRY_MAX_VERSIONS: &str = "modules.registry.max-versions";
/// `modules.tenant.max-stored-bytes` (per tenant).
pub const TENANT_MAX_STORED_BYTES: &str = "modules.tenant.max-stored-bytes";
/// `quota.module-versions` (per tenant): the tenant's own versions.
pub const QUOTA_VERSIONS: &str = "quota.module-versions";
/// `quota.module-installs` (kn-dev spec p4/03 C20).
pub const QUOTA_INSTALLS: &str = "quota.module-installs";
/// `modules.notices.timeout-ms` (kn-dev spec p4/03 C22).
pub const NOTICE_TIMEOUT_MS: &str = "modules.notices.timeout-ms";
/// `modules.notices.max-attempts`.
pub const NOTICE_MAX_ATTEMPTS: &str = "modules.notices.max-attempts";
/// `modules.notices.backoff-seconds`.
pub const NOTICE_BACKOFF_SECONDS: &str = "modules.notices.backoff-seconds";

/// Every `modules.*` key and `quota.module-versions`, in C19's order.
pub const KEYS: [&str; 16] = [
    CONNECT_TIMEOUT_MS,
    TIMEOUT_MS,
    DEADLINE_MS,
    MAX_CONCURRENT,
    MAX_PER_MINUTE,
    MANIFEST_MAX_BYTES,
    PACKAGE_MAX_BYTES,
    PACKAGE_MAX_FILES,
    UI_MAX_FILE_BYTES,
    UI_MAX_BYTES,
    UI_MAX_FILES,
    WASM_MAX_COMPONENT_BYTES,
    VERSION_MAX_BYTES,
    REGISTRY_MAX_VERSIONS,
    TENANT_MAX_STORED_BYTES,
    QUOTA_VERSIONS,
];

fn size(view: &View, key: &str, default: u64) -> usize {
    usize::try_from(view.u64_or(key, default)).unwrap_or(usize::MAX)
}

/// The fetch's bounds: the platform's values, and the per-tenant ones of the fetching tenant (the
/// platform's for a registration).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Connect timeout of one request.
    pub connect: Duration,
    /// Total timeout of one request.
    pub timeout: Duration,
    /// Deadline over every file of one version.
    pub deadline: Duration,
    /// Byte cap of the manifest.
    pub manifest_bytes: usize,
    /// Byte cap of the package document.
    pub package_bytes: usize,
    /// File count of the package document.
    pub package_files: usize,
    /// Byte cap of one UI file.
    pub ui_file_bytes: usize,
    /// Byte cap of the UI bundle.
    pub ui_bytes: usize,
    /// File count of the UI bundle.
    pub ui_files: usize,
    /// Byte cap of one wasm component.
    pub wasm_component_bytes: usize,
    /// Byte cap of every file of the version.
    pub version_bytes: usize,
}

impl Limits {
    /// The bounds of `platform`'s values, with the per-tenant ones from `tenant`.
    pub fn read(platform: &View, tenant: &View) -> Self {
        Self {
            connect: Duration::from_millis(platform.u64_or(CONNECT_TIMEOUT_MS, 5_000)),
            timeout: Duration::from_millis(platform.u64_or(TIMEOUT_MS, 15_000)),
            deadline: Duration::from_millis(platform.u64_or(DEADLINE_MS, 60_000)),
            manifest_bytes: size(platform, MANIFEST_MAX_BYTES, 262_144),
            package_bytes: size(platform, PACKAGE_MAX_BYTES, 4_194_304),
            package_files: size(platform, PACKAGE_MAX_FILES, 10_000),
            ui_file_bytes: size(platform, UI_MAX_FILE_BYTES, 5_242_880),
            ui_bytes: size(platform, UI_MAX_BYTES, 20_971_520),
            ui_files: size(platform, UI_MAX_FILES, 500),
            wasm_component_bytes: size(tenant, WASM_MAX_COMPONENT_BYTES, 4_194_304),
            version_bytes: size(platform, VERSION_MAX_BYTES, 67_108_864),
        }
    }
}

/// `modules.fetch.max-concurrent`.
pub fn max_concurrent(platform: &View) -> usize {
    size(platform, MAX_CONCURRENT, 4).max(1)
}

/// `modules.fetch.max-per-minute` of a tenant.
pub fn max_per_minute(tenant: &View) -> u64 {
    tenant.u64_or(MAX_PER_MINUTE, 30).max(1)
}

/// `modules.registry.max-versions`.
pub fn registry_max_versions(platform: &View) -> u64 {
    platform.u64_or(REGISTRY_MAX_VERSIONS, 1_000).max(1)
}

/// `modules.tenant.max-stored-bytes` of a tenant.
pub fn tenant_max_stored_bytes(tenant: &View) -> u64 {
    tenant.u64_or(TENANT_MAX_STORED_BYTES, 268_435_456)
}

/// `quota.module-versions` of a tenant; `None` is no limit (an empty value).
/// `quota.module-installs` (kn-dev spec p4/03 C20): the most installs a tenant may hold; `None`
/// for no limit.
pub fn quota_installs(tenant: &View) -> Option<u64> {
    tenant.get::<Option<u64>>(QUOTA_INSTALLS).unwrap_or(Some(25))
}

/// The lifecycle notices' policy (kn-dev spec p4/03 C22, Annex E): the call's deadline, the
/// attempts and the first backoff, which doubles per attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Notices {
    /// `modules.notices.timeout-ms`.
    pub timeout: Duration,
    /// `modules.notices.max-attempts`.
    pub max_attempts: u32,
    /// `modules.notices.backoff-seconds`.
    pub backoff: Duration,
}

impl Notices {
    /// The policy from the platform's settings, each within its range.
    pub fn read(platform: &View) -> Self {
        Self {
            timeout: Duration::from_millis(platform.u64_or(NOTICE_TIMEOUT_MS, 10_000).clamp(500, 30_000)),
            max_attempts: u32::try_from(platform.u64_or(NOTICE_MAX_ATTEMPTS, 8).clamp(1, 12)).unwrap_or(8),
            backoff: Duration::from_secs(platform.u64_or(NOTICE_BACKOFF_SECONDS, 5).clamp(1, 60)),
        }
    }
}

/// `quota.module-versions`: the tenant's own versions (spec p4/01 C14).
pub fn quota_versions(tenant: &View) -> Option<u64> {
    tenant.get::<Option<u64>>(QUOTA_VERSIONS).unwrap_or(Some(100))
}
