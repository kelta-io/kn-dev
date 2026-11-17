//! Declared bootstrap values (kn-dev spec p5/17 C28, rule 6): `kn-module`'s `KN_MODULE_*`
//! variables, `KN_CORE_INTERNAL_URL`, and the shared `KN_INTERNAL_TOKEN` (a kn-config variable,
//! read from [`kn_config::Bootstrap::internal_token`]). Any other `KN_OBSERVABILITY_*` name is
//! refused, as kn-config refuses every undeclared `KN_*` name (exit 78). Errors name variables,
//! never their values.
use kn_config::{ConfigError, ConfigErrors, ServiceVars, VarSpec};
use kn_module::config as module;
use std::collections::BTreeMap;
use url::Url;

/// Core's internal listener: the settings layers, the tenant check, the module-call JWKS and the
/// backend credential read.
pub const CORE_INTERNAL_URL: &str = "KN_CORE_INTERNAL_URL";
/// The prefix no variable of this service may use: kn-observability has no knob of its own
/// outside the settings service (rule 6).
pub const OWN_PREFIX: &str = "KN_OBSERVABILITY_";
/// The module id, and the only `KN_MODULE_NATIVE_ID` accepted.
pub const MODULE_ID: &str = "kn-observability";

const fn optional(name: &'static str, format: &'static str) -> VarSpec {
    VarSpec {
        name,
        required: false,
        default: None,
        secret: false,
        format,
    }
}

/// Every variable this service reads besides kn-config's.
pub const VARS: ServiceVars = ServiceVars {
    service: "kn-observability",
    vars: &[
        VarSpec {
            name: CORE_INTERNAL_URL,
            required: true,
            default: None,
            secret: false,
            format: "absolute http:// or https:// URL, no userinfo/query/fragment; in kn, unset uses core's loopback",
        },
        optional(
            module::ISSUER_VAR,
            "the platform's module issuer `{platform.public-base-url}/api/modules`; unset reads platform.public-base-url at startup",
        ),
        optional(
            module::NATIVE_ID_VAR,
            "kn-observability (the default); any other id is refused",
        ),
        optional(
            module::BASE_URL_VAR,
            "never set: kn-observability is a native module",
        ),
        optional(
            module::JWKS_URL_VAR,
            "absolute URL; unset uses core's /internal/modules/module-call-jwks with KN_INTERNAL_TOKEN",
        ),
        optional(
            module::JWKS_TOKEN_FILE_VAR,
            "file holding the internal token for KN_MODULE_JWKS_URL",
        ),
        optional(
            module::API_BASE_VAR,
            "unused: the module calls no platform API",
        ),
        optional(module::SKEW_SECONDS_VAR, "0-30, default 30"),
        optional(module::API_TIMEOUT_MS_VAR, "100-60000, default 10000"),
        optional(module::MAX_REPLAY_ENTRIES_VAR, "default 100000"),
        optional(module::ANSWER_TTL_SECONDS_VAR, "default 86400"),
        optional(module::ANSWER_CACHE_BYTES_VAR, "default 67108864"),
        optional(module::MAX_NOTICE_BYTES_VAR, "default 16384"),
        optional(module::MAX_CALL_BYTES_VAR, "default 5242880"),
        optional(module::MAX_PORT_BYTES_VAR, "default 5242880"),
        optional(module::MAX_DELIVERY_BYTES_VAR, "default 2097152"),
        optional(module::SSE_KEEPALIVE_MS_VAR, "1000-60000, default 30000"),
        optional(
            module::LISTEN_VAR,
            "unused: the module calls are served on SERVER_PORT",
        ),
        optional(
            module::PROBE_LISTEN_VAR,
            "the split binary's health listener, default 0.0.0.0:8081; unset in kn",
        ),
    ],
};

/// The issuer used only to validate the other `KN_MODULE_*` values when `KN_MODULE_ISSUER` is
/// unset; the real one is read from `platform.public-base-url` before the module is built.
const PLACEHOLDER_ISSUER: &str = "http://issuer.invalid/api/modules";

/// Listener topology selected by the executable, never by a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topology {
    /// The split binary: module calls on `SERVER_PORT`, health on `KN_MODULE_PROBE_LISTEN`.
    Split,
    /// `kn`: the routes join the shared loopback listener.
    AllInOne,
}

/// Validated bootstrap values. No `Debug` output prints a URL.
#[derive(Clone)]
pub struct Config {
    /// Core's internal listener.
    pub core_url: Url,
    /// The `KN_MODULE_*` values, checked by `ModuleConfig::from_vars`.
    module_vars: BTreeMap<String, String>,
    /// The split binary's health listener; `None` in `kn`.
    pub probe_listen: Option<std::net::SocketAddr>,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("core_url", &"[configured]")
            .field("module_vars", &self.module_vars.keys().collect::<Vec<_>>())
            .field("probe_listen", &self.probe_listen)
            .finish()
    }
}

fn raw<'a>(vars: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
    vars.get(name)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
}

fn problem(errors: &mut Vec<ConfigError>, variable: &str, text: &str) {
    errors.push(ConfigError {
        variable: variable.to_owned(),
        problem: text.to_owned(),
    });
}

/// An absolute `http`/`https` URL without userinfo, query or fragment.
pub fn base(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

impl Config {
    /// Parses the declared values, aggregating every problem. `core_loopback` is core's loopback
    /// address in `kn` (used when `KN_CORE_INTERNAL_URL` is unset).
    ///
    /// # Errors
    /// Every problem, one per variable.
    pub fn from_vars(
        vars: &BTreeMap<String, String>,
        topology: Topology,
        core_loopback: Option<Url>,
    ) -> Result<Self, ConfigErrors> {
        let mut errors = Vec::new();
        for name in vars.keys().filter(|name| name.starts_with(OWN_PREFIX)) {
            problem(
                &mut errors,
                name,
                "is not a kn-observability variable; its knobs are settings",
            );
        }
        let core_url = match raw(vars, CORE_INTERNAL_URL) {
            Some(value) => {
                let parsed = base(value);
                if parsed.is_none() {
                    problem(
                        &mut errors,
                        CORE_INTERNAL_URL,
                        "must be an absolute HTTP(S) URL without userinfo, query or fragment",
                    );
                }
                parsed
            }
            None => match (topology, core_loopback) {
                (Topology::AllInOne, Some(loopback)) => Some(loopback),
                _ => {
                    problem(&mut errors, CORE_INTERNAL_URL, "is required");
                    None
                }
            },
        };
        let mut module_vars: BTreeMap<String, String> = vars
            .iter()
            .filter(|(name, value)| name.starts_with("KN_MODULE_") && !value.trim().is_empty())
            .map(|(name, value)| (name.clone(), value.trim().to_owned()))
            .collect();
        if module_vars.contains_key(module::BASE_URL_VAR) {
            problem(
                &mut errors,
                module::BASE_URL_VAR,
                "must be unset: kn-observability is a native module",
            );
            module_vars.remove(module::BASE_URL_VAR);
        }
        match module_vars.get(module::NATIVE_ID_VAR) {
            Some(id) if id != MODULE_ID => {
                problem(
                    &mut errors,
                    module::NATIVE_ID_VAR,
                    "must be kn-observability",
                );
            }
            _ => {
                module_vars.insert(module::NATIVE_ID_VAR.to_owned(), MODULE_ID.to_owned());
            }
        }
        if topology == Topology::AllInOne && module_vars.contains_key(module::PROBE_LISTEN_VAR) {
            problem(
                &mut errors,
                module::PROBE_LISTEN_VAR,
                "must be unset in kn: health is served by kn's listener",
            );
        }
        let checked = module_config(&module_vars, None);
        let probe_listen = match (&checked, topology) {
            (Ok(config), Topology::Split) => Some(config.probe_listen),
            _ => None,
        };
        if let Err(error) = checked {
            problem(&mut errors, &error.variable, &error.reason);
        }
        match core_url {
            Some(core_url) if errors.is_empty() => Ok(Self {
                core_url,
                module_vars,
                probe_listen,
            }),
            _ => Err(ConfigErrors(errors)),
        }
    }

    /// Whether `KN_MODULE_ISSUER` is set; when it is not, the issuer is
    /// `{platform.public-base-url}/api/modules`, read once at startup.
    pub fn has_issuer(&self) -> bool {
        self.module_vars.contains_key(module::ISSUER_VAR)
    }

    /// The module configuration with `issuer` when `KN_MODULE_ISSUER` is unset, and core's
    /// internal JWKS route behind `internal_token` when `KN_MODULE_JWKS_URL` is unset.
    ///
    /// # Errors
    /// A value `ModuleConfig::from_vars` refuses.
    pub fn module(
        &self,
        issuer: Option<&str>,
        internal_token: &kn_config::Secret<String>,
    ) -> Result<kn_module::ModuleConfig, kn_module::ConfigError> {
        let mut config = module_config(&self.module_vars, issuer)?;
        if !self.module_vars.contains_key(module::JWKS_URL_VAR) {
            config.jwks = kn_module::Jwks::Internal {
                url: format!(
                    "{}/internal/modules/module-call-jwks",
                    self.core_url.as_str().trim_end_matches('/')
                ),
                token: internal_token.clone(),
            };
        }
        Ok(config)
    }
}

fn module_config(
    vars: &BTreeMap<String, String>,
    issuer: Option<&str>,
) -> Result<kn_module::ModuleConfig, kn_module::ConfigError> {
    let mut vars = vars.clone();
    if !vars.contains_key(module::ISSUER_VAR) {
        vars.insert(
            module::ISSUER_VAR.to_owned(),
            issuer.unwrap_or(PLACEHOLDER_ISSUER).to_owned(),
        );
    }
    kn_module::ModuleConfig::from_vars(vars)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn the_declaration_is_well_formed() {
        assert!(
            kn_config::check_declared(&[VARS]).is_empty(),
            "{:?}",
            kn_config::check_declared(&[VARS])
        );
        for name in module::VARS {
            assert!(VARS.vars.iter().any(|v| v.name == *name), "{name}");
        }
    }

    /// C28: any other `KN_OBSERVABILITY_*` name, and any undeclared `KN_*` name, is refused
    /// (exit 78 in the binary), and the refusal names the variable, never its value.
    #[test]
    fn unknown_variable_is_refused() {
        let own = vars(&[
            (CORE_INTERNAL_URL, "http://kn-core:8081"),
            ("KN_OBSERVABILITY_TEMPO_URL", "http://secret-host:3200"),
        ]);
        let error = Config::from_vars(&own, Topology::Split, None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("KN_OBSERVABILITY_TEMPO_URL"), "{error}");
        assert!(!error.contains("secret-host"), "{error}");

        let module_typo = vars(&[
            (CORE_INTERNAL_URL, "http://kn-core:8081"),
            ("KN_MODULE_ISSUR", "http://x/api/modules"),
        ]);
        let error = Config::from_vars(&module_typo, Topology::Split, None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("KN_MODULE_ISSUR"), "{error}");

        let bootstrap = kn_config::Bootstrap::from_vars_with(
            [
                ("DATABASE_URL", "postgres://kelta@127.0.0.1:1/kelta"),
                ("NATS_URL", "nats://127.0.0.1:1"),
                (
                    "KELTA_ENCRYPTION_KEY",
                    "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
                ),
                ("KN_INTERNAL_TOKEN", "internal-token-0123456789abcdefghij"),
                ("KN_OBSERVABILITY_TEMPO_URL", "http://secret-host:3200"),
            ],
            &[VARS],
        )
        .unwrap_err()
        .to_string();
        assert!(
            bootstrap.contains("KN_OBSERVABILITY_TEMPO_URL"),
            "{bootstrap}"
        );
        assert!(!bootstrap.contains("secret-host"), "{bootstrap}");
    }

    #[test]
    fn core_url_is_required_in_split_and_defaults_to_the_loopback_in_kn() {
        let error = Config::from_vars(&vars(&[]), Topology::Split, None)
            .unwrap_err()
            .to_string();
        assert!(error.contains(CORE_INTERNAL_URL), "{error}");
        let loopback = Url::parse("http://127.0.0.1:9000").unwrap();
        let config =
            Config::from_vars(&vars(&[]), Topology::AllInOne, Some(loopback.clone())).unwrap();
        assert_eq!(config.core_url, loopback);
        assert_eq!(config.probe_listen, None);
        let bad = Config::from_vars(
            &vars(&[(CORE_INTERNAL_URL, "http://user:pw@core/")]),
            Topology::Split,
            None,
        )
        .unwrap_err()
        .to_string();
        assert!(!bad.contains("pw"), "{bad}");
    }

    #[test]
    fn the_module_is_native_with_core_s_internal_jwks() {
        let config = Config::from_vars(
            &vars(&[(CORE_INTERNAL_URL, "http://kn-core:8081/")]),
            Topology::Split,
            None,
        )
        .unwrap();
        assert!(!config.has_issuer());
        assert_eq!(config.probe_listen.unwrap().port(), 8081);
        let token = kn_config::Secret::new("internal-token-0123456789abcdefghij".to_owned());
        let module = config
            .module(Some("https://kelta.example/api/modules"), &token)
            .unwrap();
        assert_eq!(module.issuer, "https://kelta.example/api/modules");
        assert_eq!(
            module.audience,
            kn_module::Audience::Native(MODULE_ID.to_owned())
        );
        match module.jwks {
            kn_module::Jwks::Internal { url, .. } => {
                assert_eq!(url, "http://kn-core:8081/internal/modules/module-call-jwks");
            }
            other => panic!("{other:?}"),
        }
        for (name, value) in [
            (module::NATIVE_ID_VAR, "kn-notify"),
            (module::BASE_URL_VAR, "https://module.example"),
        ] {
            let error = Config::from_vars(
                &vars(&[(CORE_INTERNAL_URL, "http://kn-core:8081"), (name, value)]),
                Topology::Split,
                None,
            )
            .unwrap_err()
            .to_string();
            assert!(error.contains(name), "{error}");
        }
    }
}
