//! Declared split/all-in-one bootstrap values. Errors name variables without their contents.
use kn_config::{ConfigError, ConfigErrors, ServiceVars, VarSpec};
use std::collections::BTreeMap;
use url::Url;
/// Core's authenticated internal listener.
pub const CORE_URL: &str = "KN_CORE_URL";
/// The split service's internal listener, separate from SERVER_PORT.
pub const INTERNAL_PORT: &str = "KN_NOTIFY_INTERNAL_PORT";
/// Another address of the module-call JWKS than core's internal route (kn-dev spec p4/15 C6).
/// Only the Phase 4 gate's conformance replica sets it: its keys are the conformance kit's.
pub const MODULE_CALL_JWKS_URL: &str = "KN_NOTIFY_MODULE_CALL_JWKS_URL";
/// CA certificates the relay's TLS session trusts besides the webpki roots (kn-dev spec p3/05
/// C14): kn-egress's declaration, the same one kn-core uses.
pub const EXTRA_CA_FILE: &str = kn_egress::EXTRA_CA_VAR.name;
/// A test stack's browser push service (kn-dev spec p6/14 R16), the same variable kn-core reads.
pub const WEB_PUSH_STANDIN: &str = core_vault::web_push::provider::STANDIN_VAR.name;
/// The issuer base (spec p1/09a): read only to refuse [`WEB_PUSH_STANDIN`] outside a test stack.
pub const ISSUER_URI: &str = "KELTA_AUTH_ISSUER_URI";
/// Every extra environment variable this service consumes.
pub const VARS: ServiceVars = ServiceVars {
    service: "kn-notify",
    vars: &[
        VarSpec {
            name: CORE_URL,
            required: true,
            default: None,
            secret: false,
            format: "absolute http:// or https:// URL, no userinfo/query/fragment; in kn, unset uses Core loopback",
        },
        VarSpec {
            name: INTERNAL_PORT,
            required: true,
            default: None,
            secret: false,
            format: "integer 1-65535, different from SERVER_PORT; unset in all-in-one topology",
        },
        VarSpec {
            name: MODULE_CALL_JWKS_URL,
            required: false,
            default: None,
            secret: false,
            format: "absolute http:// or https:// URL, no userinfo/query/fragment; unset uses Core's /internal/modules/module-call-jwks",
        },
        kn_egress::EXTRA_CA_VAR,
        core_vault::web_push::provider::STANDIN_VAR,
    ],
};
/// Listener topology selected by the executable, never by an untrusted request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topology {
    /// Distinct public and internal ports in kn-notify.
    Split,
    /// Internal routes join kn's shared internal router.
    AllInOne,
}
/// Validated module bootstrap; no Debug implementation prints configured URLs.
#[derive(Clone)]
pub struct Config {
    /// Core base, with credentials/query/fragment forbidden.
    pub core_url: Url,
    /// A distinct split listener, or none when kn merges internal routes.
    pub internal_port: Option<u16>,
    /// The relay's TLS trust, with `KN_TLS_EXTRA_CA_FILE` read once here.
    pub tls_roots: crate::tls::Roots,
    /// `KN_NOTIFY_MODULE_CALL_JWKS_URL`, or `None`: core's internal module-call JWKS route.
    pub module_call_jwks_url: Option<Url>,
    /// The push services browsers enroll at (kn-dev spec p6/14 R12, R16).
    pub web_push: core_vault::web_push::provider::Providers,
}
impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("core_url", &"[configured]")
            .field("internal_port", &self.internal_port)
            .field("tls_roots", &self.tls_roots)
            .field(
                "module_call_jwks_url",
                &self.module_call_jwks_url.as_ref().map(|_| "[configured]"),
            )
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
fn base(value: &str) -> Option<Url> {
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
    /// Parses only declared module values, aggregating every problem. The caller combines
    /// errors with shared Bootstrap::from_env_with(&[VARS]) before binding any listener.
    pub fn from_vars(
        vars: &BTreeMap<String, String>,
        topology: Topology,
        server_port: u16,
        core_loopback: Option<Url>,
    ) -> Result<Self, ConfigErrors> {
        let mut errors = Vec::new();
        let core_url = match raw(vars, CORE_URL) {
            Some(value) => {
                let parsed = base(value);
                if parsed.is_none() {
                    problem(
                        &mut errors,
                        CORE_URL,
                        "must be an absolute HTTP(S) URL without userinfo, query or fragment",
                    );
                }
                parsed
            }
            None => match (topology, core_loopback) {
                (Topology::AllInOne, Some(loopback)) => Some(loopback),
                _ => {
                    problem(&mut errors, CORE_URL, "is required");
                    None
                }
            },
        };
        let internal_port = match (raw(vars, INTERNAL_PORT), topology) {
            (Some(_), Topology::AllInOne) => {
                problem(
                    &mut errors,
                    INTERNAL_PORT,
                    "must be unset in all-in-one topology",
                );
                None
            }
            (None, Topology::AllInOne) => Some(None),
            (None, Topology::Split) => {
                problem(&mut errors, INTERNAL_PORT, "is required");
                None
            }
            (Some(value), Topology::Split) => match value.parse::<u16>() {
                Ok(port) if port != 0 && port != server_port => Some(Some(port)),
                Ok(port) if port == server_port => {
                    problem(&mut errors, INTERNAL_PORT, "must differ from SERVER_PORT");
                    None
                }
                _ => {
                    problem(
                        &mut errors,
                        INTERNAL_PORT,
                        "must be an integer from 1 to 65535",
                    );
                    None
                }
            },
        };
        let tls_roots =
            match crate::tls::from_file(raw(vars, EXTRA_CA_FILE).map(std::path::Path::new)) {
                Ok(roots) => Some(roots),
                Err(text) => {
                    problem(&mut errors, EXTRA_CA_FILE, text);
                    None
                }
            };
        let module_call_jwks_url = match raw(vars, MODULE_CALL_JWKS_URL) {
            Some(value) => {
                let parsed = base(value);
                if parsed.is_none() {
                    problem(
                        &mut errors,
                        MODULE_CALL_JWKS_URL,
                        "must be an absolute HTTP(S) URL without userinfo, query or fragment",
                    );
                }
                parsed
            }
            None => None,
        };
        let web_push = match core_vault::web_push::provider::Providers::from_vars(
            raw(vars, WEB_PUSH_STANDIN),
            raw(vars, ISSUER_URI),
        ) {
            Ok(providers) => Some(providers),
            Err(text) => {
                problem(&mut errors, WEB_PUSH_STANDIN, text);
                None
            }
        };
        match (core_url, internal_port, tls_roots, web_push) {
            (Some(core_url), Some(internal_port), Some(tls_roots), Some(web_push))
                if errors.is_empty() =>
            {
                Ok(Self {
                    core_url,
                    internal_port,
                    tls_roots,
                    module_call_jwks_url,
                    web_push,
                })
            }
            _ => Err(ConfigErrors(errors)),
        }
    }
    /// What `service()` logs once at startup, as `warn` lines: each names a variable, never its
    /// value. A module-call JWKS other than core's means core's own calls are refused.
    pub fn warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        if self.module_call_jwks_url.is_some() {
            warnings.push(format!(
                "{MODULE_CALL_JWKS_URL} is set: module calls are verified against its key set, not core's"
            ));
        }
        if self.web_push.is_stand_in() {
            warnings.push(format!(
                "{WEB_PUSH_STANDIN} is set: browser push goes to a test stand-in only"
            ));
        }
        warnings
    }
    /// Reads the process environment once; shared Bootstrap still rejects undeclared KN_* names.
    pub fn from_env(
        topology: Topology,
        server_port: u16,
        core_loopback: Option<Url>,
    ) -> Result<Self, ConfigErrors> {
        Self::from_vars(
            &std::env::vars().collect(),
            topology,
            server_port,
            core_loopback,
        )
    }
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn split_requires_both_values_and_distinct_ports() {
        let errors = Config::from_vars(&BTreeMap::new(), Topology::Split, 8080, None)
            .err()
            .unwrap()
            .to_string();
        assert!(errors.contains(CORE_URL) && errors.contains(INTERNAL_PORT));
        let vars = BTreeMap::from([
            (CORE_URL.to_owned(), "http://kn-core:8081".to_owned()),
            (INTERNAL_PORT.to_owned(), "8080".to_owned()),
        ]);
        assert!(Config::from_vars(&vars, Topology::Split, 8080, None).is_err());
        let mut vars = vars;
        vars.insert(INTERNAL_PORT.to_owned(), "8081".to_owned());
        let config = Config::from_vars(&vars, Topology::Split, 8080, None).unwrap();
        assert_eq!(config.internal_port, Some(8081));
    }
    /// Kn-dev spec p4/15 C6: unset, the keys are core's internal route and nothing is logged; set,
    /// its URL is the key source and one warning names the variable, never the URL.
    #[test]
    fn module_call_jwks_url_defaults_to_core_and_warns_when_set() {
        let core = Url::parse("http://127.0.0.1:9090/").unwrap();
        let config = Config::from_vars(
            &BTreeMap::new(),
            Topology::AllInOne,
            8080,
            Some(core.clone()),
        )
        .unwrap();
        assert!(config.module_call_jwks_url.is_none());
        assert!(config.warnings().is_empty());
        let kit = "http://kn-conformance:9000/internal/modules/module-call-jwks";
        let vars = BTreeMap::from([(MODULE_CALL_JWKS_URL.to_owned(), kit.to_owned())]);
        let config =
            Config::from_vars(&vars, Topology::AllInOne, 8080, Some(core.clone())).unwrap();
        assert_eq!(
            config.module_call_jwks_url.as_ref().map(Url::as_str),
            Some(kit)
        );
        let warnings = config.warnings();
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].contains(MODULE_CALL_JWKS_URL) && !warnings[0].contains("kn-conformance")
        );
        assert!(!format!("{config:?}").contains("kn-conformance"));
        for bad in [
            "not a url",
            "ftp://kit/jwks",
            "http://u:SECRET@kit/jwks",
            "http://kit/jwks?SECRET",
        ] {
            let vars = BTreeMap::from([(MODULE_CALL_JWKS_URL.to_owned(), bad.to_owned())]);
            let text = Config::from_vars(&vars, Topology::AllInOne, 8080, Some(core.clone()))
                .err()
                .unwrap()
                .to_string();
            assert!(
                text.contains(MODULE_CALL_JWKS_URL) && !text.contains("SECRET"),
                "{bad}"
            );
        }
    }
    #[test]
    fn errors_do_not_expose_url_credentials_or_other_values() {
        let vars = BTreeMap::from([
            (
                CORE_URL.to_owned(),
                "https://user:SECRET@core.test/?token=SECRET".to_owned(),
            ),
            (INTERNAL_PORT.to_owned(), "SECRET".to_owned()),
        ]);
        let text = Config::from_vars(&vars, Topology::Split, 8080, None)
            .err()
            .unwrap()
            .to_string();
        assert!(text.contains(CORE_URL) && text.contains(INTERNAL_PORT));
        assert!(!text.contains("SECRET"));
    }
    #[test]
    fn all_in_one_uses_shared_core_loopback_without_separate_listener() {
        let core = Url::parse("http://127.0.0.1:9090/").unwrap();
        let config = Config::from_vars(
            &BTreeMap::new(),
            Topology::AllInOne,
            8080,
            Some(core.clone()),
        )
        .unwrap();
        assert_eq!(config.core_url, core);
        assert!(config.internal_port.is_none());
        let vars = BTreeMap::from([(INTERNAL_PORT.to_owned(), "8081".to_owned())]);
        assert!(Config::from_vars(&vars, Topology::AllInOne, 8080, Some(core)).is_err());
    }
    fn standin(issuer: Option<&str>, value: &str) -> Result<Config, ConfigErrors> {
        let mut vars = BTreeMap::from([(WEB_PUSH_STANDIN.to_owned(), value.to_owned())]);
        if let Some(issuer) = issuer {
            vars.insert(ISSUER_URI.to_owned(), issuer.to_owned());
        }
        let core = Url::parse("http://127.0.0.1:9090/").unwrap();
        Config::from_vars(&vars, Topology::AllInOne, 8080, Some(core))
    }
    const STANDIN: &str = concat!(
        "https://push.stand-in.test,",
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/ca.test-only.pem"
    );
    /// Kn-dev spec p6/14 R16: the stand-in is the whole list, so no real service is ever called.
    #[test]
    fn the_standin_replaces_the_list() {
        let config = standin(Some("http://auth.app.localhost:8080"), STANDIN).unwrap();
        assert_eq!(config.web_push.origins(), ["https://push.stand-in.test"]);
        let warnings = config.warnings();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains(WEB_PUSH_STANDIN) && !warnings[0].contains("push.stand-in"));
        // Unset or blank is the reviewed list, on any issuer.
        let config = standin(Some("https://id.example.com"), " ").unwrap();
        assert_eq!(
            config.web_push.origins(),
            core_vault::web_push::provider::PROVIDERS
        );
        assert!(config.warnings().is_empty());
        for bad in [
            "https://push.stand-in.test",
            "https://push.stand-in.test,/nonexistent/SECRET.pem",
            "http://push.stand-in.test,/SECRET.pem",
            "https://push.stand-in.test/SECRET,/ca.pem",
            "https://a.test,https://b.test,/SECRET.pem",
        ] {
            let text = standin(Some("http://localhost:8080/auth"), bad)
                .err()
                .unwrap()
                .to_string();
            assert!(
                text.contains(WEB_PUSH_STANDIN) && !text.contains("SECRET"),
                "{bad}"
            );
        }
    }
    /// Kn-dev spec p6/14 R16: a process with a public issuer, or none it can check, does not start.
    #[test]
    fn the_standin_is_refused_on_a_public_issuer() {
        for issuer in [
            Some("https://id.example.com"),
            Some("https://localhost.example.com"),
            Some("https://id.latest"),
            Some("http://10.0.0.1"),
            Some("not a url"),
            None,
        ] {
            let text = standin(issuer, STANDIN).err().unwrap().to_string();
            assert!(text.contains(WEB_PUSH_STANDIN), "{issuer:?}");
        }
    }
    #[test]
    fn the_extra_ca_file_is_read_once_and_a_bad_one_refuses_startup() {
        let core = Url::parse("http://127.0.0.1:9090/").unwrap();
        let fixture = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/ca.test-only.pem"
        );
        let vars = BTreeMap::from([(EXTRA_CA_FILE.to_owned(), fixture.to_owned())]);
        let config =
            Config::from_vars(&vars, Topology::AllInOne, 8080, Some(core.clone())).unwrap();
        assert_eq!(config.tls_roots.extra().len(), 1);
        let none = Config::from_vars(
            &BTreeMap::new(),
            Topology::AllInOne,
            8080,
            Some(core.clone()),
        )
        .unwrap();
        assert_eq!(none.tls_roots.extra().len(), 0);
        let key = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/localhost-key.test-only.pem"
        );
        for path in [key, "/nonexistent/kn-notify-ca.pem"] {
            let vars = BTreeMap::from([(EXTRA_CA_FILE.to_owned(), path.to_owned())]);
            let text = Config::from_vars(&vars, Topology::AllInOne, 8080, Some(core.clone()))
                .err()
                .unwrap()
                .to_string();
            assert!(text.contains(EXTRA_CA_FILE));
            assert!(!text.contains("PRIVATE KEY"));
        }
        assert!(kn_config::check_declared(&[VARS]).is_empty());
    }
}
