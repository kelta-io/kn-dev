//! Declared split/all-in-one bootstrap values. Errors name variables without their contents.
use kn_config::{ConfigError, ConfigErrors, ServiceVars, VarSpec};
use std::collections::BTreeMap;
use url::Url;
/// Core's authenticated internal listener.
pub const CORE_URL: &str = "KN_CORE_URL";
/// The split service's internal listener, separate from SERVER_PORT.
pub const INTERNAL_PORT: &str = "KN_NOTIFY_INTERNAL_PORT";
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
}
impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("core_url", &"[configured]")
            .field("internal_port", &self.internal_port)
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
        match (core_url, internal_port) {
            (Some(core_url), Some(internal_port)) if errors.is_empty() => Ok(Self {
                core_url,
                internal_port,
            }),
            _ => Err(ConfigErrors(errors)),
        }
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
}
