//! The fetch-and-pin step (spec p4/01 C10–C14, Annex B steps 2 and 3): a version's manifest, then
//! every file it pins, through `kn-egress`, each checked against its digest. It runs outside any
//! database transaction and stores nothing: [`Fetcher::fetch`] answers every file's bytes, or the
//! first failure. Admission (rate, quota, slots) and the store are the callers' (`crate::api`).
//!
//! - Every request is a `GET` with `Accept-Encoding: identity` and no credential, cookie or
//!   assertion (R7): `kn-egress` sends nothing ambient.
//! - Each request has the connect and total timeouts and its kind's byte cap, lowered to the
//!   version's remaining deadline and byte budget. `kn-egress` refuses a `Content-Length` above the
//!   cap before the body and stops reading at the cap without one (C12).
//! - Only a `200` passes; a `3xx` is `REDIRECT` (R4); any `Content-Encoding` but `identity` is
//!   refused (C12). The manifest, the package and the UI manifest must be `application/json`
//!   (C13). A pinned file is checked by its digest alone.
//! - A path is resolved against the manifest's directory URL, and a file two entries name arrives
//!   once.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::header::{ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_TYPE, USER_AGENT};
use http::{HeaderValue, StatusCode};
use kn_egress::{Egress, EgressError, Limits as EgressLimits, Policy, Request};
use url::Url;

use crate::manifest::{self, Manifest, Source};
use crate::settings::Limits;
use crate::{package, sha256_hex, ui};

/// The longest URL a caller may give (C14).
pub const MAX_URL: usize = 2048;

/// The `User-Agent` of every fetch.
const AGENT: &str = "kelta-next-module-fetch";

/// The kind of a version's file (C9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// The manifest itself.
    Manifest,
    /// The package document.
    Package,
    /// The UI bundle's `ui-manifest.json`.
    UiManifest,
    /// One asset of the UI bundle.
    UiAsset,
    /// A wasm component.
    Wasm,
}

impl Kind {
    /// The wire form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manifest => "manifest",
            Self::Package => "package",
            Self::UiManifest => "ui-manifest",
            Self::UiAsset => "ui-asset",
            Self::Wasm => "wasm",
        }
    }

    /// The kind of `value`.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "manifest" => Some(Self::Manifest),
            "package" => Some(Self::Package),
            "ui-manifest" => Some(Self::UiManifest),
            "ui-asset" => Some(Self::UiAsset),
            "wasm" => Some(Self::Wasm),
            _ => None,
        }
    }

    /// Whether the file must arrive as `application/json` (C13).
    fn json(self) -> bool {
        matches!(self, Self::Manifest | Self::Package | Self::UiManifest)
    }
}

/// One fetched file: its kind, its path relative to the manifest's directory, its digest and bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    /// What it is.
    pub kind: Kind,
    /// Relative to the manifest's directory; the manifest's own entry is its file name.
    pub path: String,
    /// Lower-case hex SHA-256 of `bytes`.
    pub sha256: String,
    /// The bytes as fetched.
    pub bytes: Bytes,
}

/// A fetched version: every file passed its checks.
#[derive(Clone, Debug)]
pub struct Fetched {
    /// The manifest URL.
    pub url: String,
    /// The checked manifest.
    pub manifest: Manifest,
    /// The checked package.
    pub package: package::Checked,
    /// Every file, the manifest first, then the package, the UI manifest, its assets and the
    /// wasm components.
    pub files: Vec<File>,
}

impl Fetched {
    /// The sum of the files' bytes.
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.bytes.len() as u64).sum()
    }

    /// The digest of the file of `kind` (the first one).
    pub fn digest(&self, kind: Kind) -> Option<&str> {
        self.files.iter().find(|f| f.kind == kind).map(|f| f.sha256.as_str())
    }
}

/// Why a fetch failed (`502 MODULE_FETCH_FAILED`'s `meta.reason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The host could not be reached, or gave no readable HTTP answer.
    Connect,
    /// TLS failed.
    Tls,
    /// One request passed `modules.fetch.timeout-ms`.
    Timeout,
    /// A status other than `200` (and not a redirect).
    Status(u16),
    /// A `3xx`: never followed.
    Redirect,
    /// A JSON file not served as `application/json`.
    ContentType,
    /// A `Content-Encoding` other than `identity`.
    ContentEncoding,
    /// Over the file's cap or the version's budget.
    TooLarge,
    /// The version passed `modules.fetch.deadline-ms`.
    Deadline,
}

impl Reason {
    /// `meta.reason`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connect => "CONNECT",
            Self::Tls => "TLS",
            Self::Timeout => "TIMEOUT",
            Self::Status(_) => "STATUS",
            Self::Redirect => "REDIRECT",
            Self::ContentType => "CONTENT_TYPE",
            Self::ContentEncoding => "CONTENT_ENCODING",
            Self::TooLarge => "TOO_LARGE",
            Self::Deadline => "DEADLINE",
        }
    }
}

/// A failed fetch. Nothing is stored after any of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchError {
    /// `422 DESTINATION_BLOCKED` (C11).
    Blocked,
    /// `502 MODULE_FETCH_FAILED`.
    Failed {
        /// The file's path relative to the manifest's directory.
        file: String,
        /// Why.
        reason: Reason,
    },
    /// `422 MODULE_DIGEST_MISMATCH`; `pinned` when the caller's `sha256` failed (C14).
    Digest {
        /// The file.
        file: String,
        /// The digest the manifest (or the caller) pinned.
        expected: String,
        /// The digest of the bytes.
        actual: String,
        /// The caller's own pin.
        pinned: bool,
    },
    /// `422` with the manifest's codes (C17).
    Manifest(Vec<manifest::Problem>),
    /// `422 INVALID_PACKAGE`.
    Package {
        /// The package's path.
        file: String,
        /// Why.
        problem: package::Problem,
    },
    /// `422 INVALID_UI_BUNDLE`.
    Ui {
        /// The UI manifest's path.
        file: String,
        /// Why.
        problem: ui::Problem,
    },
    /// `422 INVALID_WASM_COMPONENT` (spec p4/11 → Install checks).
    Wasm {
        /// The component's path.
        file: String,
        /// The sandbox's refusal: its check code and a detail that never holds code bytes.
        problem: core_wasm::Refusal,
    },
}

impl FetchError {
    /// The error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Blocked => "DESTINATION_BLOCKED",
            Self::Failed { .. } => "MODULE_FETCH_FAILED",
            Self::Digest { .. } => "MODULE_DIGEST_MISMATCH",
            Self::Manifest(problems) => problems.first().map_or("INVALID_MANIFEST", manifest::Problem::code),
            Self::Package { .. } => "INVALID_PACKAGE",
            Self::Ui { .. } => "INVALID_UI_BUNDLE",
            Self::Wasm { .. } => "INVALID_WASM_COMPONENT",
        }
    }

    /// `meta.reason` of a failed request.
    pub fn reason(&self) -> Option<&'static str> {
        match self {
            Self::Failed { reason, .. } => Some(reason.as_str()),
            _ => None,
        }
    }
}

/// Why a URL is refused before anything is fetched (`400 format` at `/data/attributes/url`).
pub fn parse_url(raw: &str) -> Option<Url> {
    if raw.len() > MAX_URL || raw.contains(['?', '#']) || raw.chars().any(char::is_whitespace) {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.host_str().is_none_or(str::is_empty)
        || file_name(&url).is_none()
    {
        return None;
    }
    Some(url)
}

/// The manifest's file name: the URL path's last segment.
fn file_name(url: &Url) -> Option<String> {
    url.path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

/// The process's fetch slots (`modules.fetch.max-concurrent`): the limit is read at each take,
/// so a new value applies to the next fetch.
#[derive(Clone, Debug, Default)]
pub struct Slots {
    taken: Arc<AtomicUsize>,
}

/// One taken slot, given back when dropped.
#[derive(Debug)]
pub struct Slot {
    taken: Arc<AtomicUsize>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.taken.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Slots {
    /// A slot, or `None` while `limit` are taken.
    pub fn take(&self, limit: usize) -> Option<Slot> {
        self.taken
            .try_update(Ordering::AcqRel, Ordering::Acquire, |taken| {
                (taken < limit).then_some(taken + 1)
            })
            .ok()
            .map(|_| Slot {
                taken: self.taken.clone(),
            })
    }

    /// The slots taken now.
    pub fn taken(&self) -> usize {
        self.taken.load(Ordering::Acquire)
    }
}

/// The current `net.egress.*` policy; `None` refuses every destination.
pub type PolicySource = Arc<dyn Fn() -> Option<Policy> + Send + Sync>;

/// The fetcher: `kn-egress`, the policy source and the process's slots.
#[derive(Clone)]
pub struct Fetcher {
    egress: Arc<Egress>,
    policy: PolicySource,
    slots: Slots,
}

impl std::fmt::Debug for Fetcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fetcher")
            .field("slots", &self.slots)
            .finish_non_exhaustive()
    }
}

/// One version's running budget.
struct Budget {
    started: Instant,
    deadline: Duration,
    remaining_bytes: usize,
}

impl Budget {
    fn remaining_time(&self) -> Duration {
        self.deadline.saturating_sub(self.started.elapsed())
    }
}

impl Fetcher {
    /// A fetcher on `egress` under the policy `policy` gives.
    pub fn new(egress: Arc<Egress>, policy: PolicySource) -> Self {
        Self {
            egress,
            policy,
            slots: Slots::default(),
        }
    }

    /// The process's slots.
    pub fn slots(&self) -> &Slots {
        &self.slots
    }

    /// One `GET`: see the module docs.
    #[allow(clippy::too_many_arguments)]
    async fn get(
        &self,
        policy: &Policy,
        url: Url,
        kind: Kind,
        path: &str,
        cap: usize,
        limits: &Limits,
        budget: &mut Budget,
    ) -> Result<Bytes, FetchError> {
        let failed = |reason| FetchError::Failed {
            file: path.to_owned(),
            reason,
        };
        let remaining = budget.remaining_time();
        if remaining.is_zero() {
            return Err(failed(Reason::Deadline));
        }
        let total = limits.timeout.min(remaining);
        let by_deadline = remaining < limits.timeout;
        let byte_budget = budget.remaining_bytes;
        let max_body = cap.min(byte_budget);
        let accept = if kind.json() { "application/json" } else { "*/*" };
        let request = Request::get(url)
            .header(ACCEPT, HeaderValue::from_static(accept))
            .header(ACCEPT_ENCODING, HeaderValue::from_static("identity"))
            .header(USER_AGENT, HeaderValue::from_static(AGENT));
        let egress_limits = EgressLimits {
            connect: limits.connect.min(total),
            total,
            max_body,
        };
        let answer = match self.egress.send(policy, request, egress_limits).await {
            Ok(answer) => answer,
            Err(EgressError::Blocked(_)) => return Err(FetchError::Blocked),
            Err(EgressError::Timeout) => {
                return Err(failed(if by_deadline { Reason::Deadline } else { Reason::Timeout }));
            }
            Err(EgressError::Tls) => return Err(failed(Reason::Tls)),
            Err(EgressError::TooLarge) => return Err(failed(Reason::TooLarge)),
            Err(EgressError::Unreachable | EgressError::Protocol | EgressError::Request) => {
                return Err(failed(Reason::Connect));
            }
        };
        if answer.status.is_redirection() {
            return Err(failed(Reason::Redirect));
        }
        if answer.status != StatusCode::OK {
            return Err(failed(Reason::Status(answer.status.as_u16())));
        }
        if let Some(encoding) = answer.headers.get(CONTENT_ENCODING)
            && !encoding
                .to_str()
                .is_ok_and(|value| value.trim().eq_ignore_ascii_case("identity"))
        {
            return Err(failed(Reason::ContentEncoding));
        }
        if kind.json() && !is_json(answer.headers.get(CONTENT_TYPE)) {
            return Err(failed(Reason::ContentType));
        }
        budget.remaining_bytes = byte_budget.saturating_sub(answer.body.len());
        Ok(answer.body)
    }

    /// Fetches the version at `url` for `source`; `pin` is the caller's `sha256` of the manifest,
    /// and `reserved` the registry's module ids, which a tenant's fetch may not use (C7). The
    /// caller holds a slot. Stores nothing.
    pub async fn fetch(
        &self,
        url: &Url,
        pin: Option<&str>,
        source: Source,
        limits: &Limits,
        reserved: &BTreeSet<String>,
    ) -> Result<Fetched, FetchError> {
        let policy = (self.policy)().ok_or(FetchError::Blocked)?;
        let mut budget = Budget {
            started: Instant::now(),
            deadline: limits.deadline,
            remaining_bytes: limits.version_bytes,
        };
        let manifest_path = file_name(url).ok_or(FetchError::Blocked)?;
        let body = self
            .get(
                &policy,
                url.clone(),
                Kind::Manifest,
                &manifest_path,
                limits.manifest_bytes,
                limits,
                &mut budget,
            )
            .await?;
        let manifest_sha = sha256_hex(&body);
        if let Some(pin) = pin
            && pin != manifest_sha
        {
            return Err(FetchError::Digest {
                file: manifest_path,
                expected: pin.to_owned(),
                actual: manifest_sha,
                pinned: true,
            });
        }
        let manifest = manifest::check(&body, source).map_err(FetchError::Manifest)?;
        if source == Source::Fetched && reserved.contains(&manifest.id) {
            return Err(FetchError::Manifest(vec![manifest::Problem::IdReserved]));
        }
        let mut files = vec![File {
            kind: Kind::Manifest,
            path: manifest_path,
            sha256: manifest_sha,
            bytes: body,
        }];
        let mut fetched: BTreeMap<String, Bytes> = BTreeMap::new();

        let package_bytes = self
            .pinned(
                &policy,
                url,
                Kind::Package,
                &manifest.package,
                limits.package_bytes,
                limits,
                &mut budget,
                &mut fetched,
            )
            .await?;
        let package = package::check(
            &package_bytes,
            &manifest.id,
            &manifest.version,
            manifest.tier,
            source,
            limits.package_files,
        )
        .and_then(|package| {
            // Spec p4/06 C2: an install without a base URL is `active` at once (spec p4/03 C21),
            // and core would have no module to call for its routes.
            if package.routes.is_some() && manifest.base_url.is_none() {
                return Err(package::Problem::Routes {
                    pointer: None,
                    constraint: None,
                    detail: package::ROUTES_NEED_BASE_URL.to_owned(),
                });
            }
            Ok(package)
        })
        .map_err(|problem| FetchError::Package {
            file: manifest.package.path.clone(),
            problem,
        })?;
        // Kn-dev spec p5/16 C1: a direct action's permission is one its own package declares.
        let direct = manifest::direct_package_problems(&manifest.document, &package.permission_names());
        if !direct.is_empty() {
            return Err(FetchError::Manifest(direct));
        }
        files.push(File {
            kind: Kind::Package,
            path: manifest.package.path.clone(),
            sha256: manifest.package.sha256.clone(),
            bytes: package_bytes,
        });

        if let Some(ui_pin) = &manifest.ui {
            let ui_bytes = self
                .pinned(
                    &policy,
                    url,
                    Kind::UiManifest,
                    ui_pin,
                    limits.ui_file_bytes,
                    limits,
                    &mut budget,
                    &mut fetched,
                )
                .await?;
            let invalid = |problem| FetchError::Ui {
                file: ui_pin.path.clone(),
                problem,
            };
            let assets = ui::check(&ui_bytes, &manifest.id, &manifest.version, limits.ui_files).map_err(invalid)?;
            let mut ui_total = ui_bytes.len();
            files.push(File {
                kind: Kind::UiManifest,
                path: ui_pin.path.clone(),
                sha256: ui_pin.sha256.clone(),
                bytes: ui_bytes,
            });
            let directory = ui_pin.path.rsplit_once('/').map_or("", |(dir, _)| dir);
            for asset in assets {
                let path = if directory.is_empty() {
                    asset.path.clone()
                } else {
                    format!("{directory}/{}", asset.path)
                };
                let pin = manifest::Pin {
                    path,
                    sha256: asset.sha256,
                };
                let cap = limits.ui_file_bytes.min(limits.ui_bytes.saturating_sub(ui_total));
                let bytes = match self
                    .pinned(
                        &policy,
                        url,
                        Kind::UiAsset,
                        &pin,
                        cap,
                        limits,
                        &mut budget,
                        &mut fetched,
                    )
                    .await
                {
                    Err(FetchError::Failed {
                        reason: Reason::TooLarge,
                        ..
                    }) if cap < limits.ui_file_bytes => {
                        return Err(invalid(ui::Problem::TooLarge { limit: limits.ui_bytes }));
                    }
                    other => other?,
                };
                ui_total += bytes.len();
                files.push(File {
                    kind: Kind::UiAsset,
                    path: pin.path,
                    sha256: pin.sha256,
                    bytes,
                });
            }
        }

        for component in &manifest.wasm_components {
            let bytes = self
                .pinned(
                    &policy,
                    url,
                    Kind::Wasm,
                    &component.pin,
                    limits.wasm_component_bytes,
                    limits,
                    &mut budget,
                    &mut fetched,
                )
                .await?;
            // Spec p4/11 → Install checks: right after the component's digest, the checks that
            // need only the version. A check validates and never compiles.
            let declared = core_wasm::Declared {
                world: &component.world,
                kind: if component.javascript {
                    core_wasm::Kind::Javascript
                } else {
                    core_wasm::Kind::Component
                },
                caps: core_wasm::StaticCaps::default(),
            };
            if let Err(problem) = core_wasm::check(&bytes, &declared) {
                return Err(FetchError::Wasm {
                    file: component.pin.path.clone(),
                    problem,
                });
            }
            files.push(File {
                kind: Kind::Wasm,
                path: component.pin.path.clone(),
                sha256: component.pin.sha256.clone(),
                bytes,
            });
        }
        Ok(Fetched {
            url: url.to_string(),
            manifest,
            package,
            files,
        })
    }

    /// The bytes of `pin`, fetched once per path, checked against its digest as the last byte
    /// arrives.
    #[allow(clippy::too_many_arguments)]
    async fn pinned(
        &self,
        policy: &Policy,
        manifest_url: &Url,
        kind: Kind,
        pin: &manifest::Pin,
        cap: usize,
        limits: &Limits,
        budget: &mut Budget,
        fetched: &mut BTreeMap<String, Bytes>,
    ) -> Result<Bytes, FetchError> {
        let bytes = match fetched.get(&pin.path) {
            Some(bytes) => bytes.clone(),
            None => {
                let url = manifest_url.join(&pin.path).map_err(|_| FetchError::Blocked)?;
                let bytes = self.get(policy, url, kind, &pin.path, cap, limits, budget).await?;
                fetched.insert(pin.path.clone(), bytes.clone());
                bytes
            }
        };
        let actual = sha256_hex(&bytes);
        if actual != pin.sha256 {
            return Err(FetchError::Digest {
                file: pin.path.clone(),
                expected: pin.sha256.clone(),
                actual,
                pinned: false,
            });
        }
        Ok(bytes)
    }
}

/// Whether a `Content-Type` is `application/json`, parameters allowed.
fn is_json(value: Option<&HeaderValue>) -> bool {
    value
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|essence| essence.trim().eq_ignore_ascii_case("application/json"))
}

#[cfg(test)]
mod tests;
