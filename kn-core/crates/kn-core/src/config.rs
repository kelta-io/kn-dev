//! kn-core's one bootstrap value outside `kn_config::Bootstrap` (spec p1/10 Q7, spec p1/06 C6):
//! the optional issuer base `KELTA_AUTH_ISSUER_URI`. Core reads it only for the first segment of
//! its path, which the edge serves (base `issuer`) and so no tenant slug may take
//! ([`crate::tenancy::CoreSegments`]). `kn_config::Bootstrap` ignores a variable outside `KN_*`
//! that it does not list, so this crate parses it itself, with spec p1/09a's rules (kn-identity's
//! `IssuerBase`). `serve` and `migrate` read it; unset or blank, nothing is added. A malformed
//! value is a config error (exit `78`) that names the variable, never the value.

use std::env::VarError;
use std::net::IpAddr;

use kn_config::{ConfigError, ConfigErrors};
use url::Url;

/// The issuer base: each tenant's issuer is `{issuer base}/{slug}` (spec p1/09a).
pub const ISSUER_URI: &str = "KELTA_AUTH_ISSUER_URI";

/// The issuer base (`KELTA_AUTH_ISSUER_URI`), checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssuerBase {
    url: Url,
}

impl IssuerBase {
    /// Checks the rules of spec p1/09a → Bootstrap config (as kn-identity does): absolute;
    /// `https`, or `http` only on a loopback host (`localhost`, `*.localhost`, `127.0.0.0/8`,
    /// `[::1]`); no userinfo, query, fragment or trailing slash. A path is allowed. The problem
    /// never carries the value.
    pub fn parse(value: &str) -> Result<Self, String> {
        let url = Url::parse(value).map_err(|_| "must be an absolute http:// or https:// URL".to_owned())?;
        match url.scheme() {
            "https" => {}
            "http" if is_loopback_host(&url) => {}
            "http" => return Err("must be https; http is allowed only on a loopback host".into()),
            _ => return Err("must be an absolute http:// or https:// URL".into()),
        }
        if url.host_str().is_none_or(str::is_empty) {
            return Err("must name a host".into());
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err("must not carry userinfo".into());
        }
        if url.query().is_some() || url.fragment().is_some() || value.contains('?') || value.contains('#') {
            return Err("must not carry a query or a fragment".into());
        }
        if value.ends_with('/') {
            return Err("must not end with a slash".into());
        }
        Ok(Self { url })
    }

    /// The base's path, `""` when it has none (`https://auth.example.test`), else e.g. `/auth`.
    pub fn path(&self) -> &str {
        let path = self.url.path();
        if path == "/" { "" } else { path.trim_end_matches('/') }
    }
}

/// `localhost`, `*.localhost`, `127.0.0.0/8` or `[::1]`.
fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => {
            let d = d.to_ascii_lowercase();
            d == "localhost" || d.ends_with(".localhost")
        }
        Some(url::Host::Ipv4(ip)) => IpAddr::V4(ip).is_loopback(),
        Some(url::Host::Ipv6(ip)) => IpAddr::V6(ip).is_loopback(),
        None => false,
    }
}

/// `KELTA_AUTH_ISSUER_URI` from `value` (the variable's value, `None` when unset): `None` when
/// unset or blank, else the trimmed value checked by [`IssuerBase::parse`].
pub fn issuer_from(value: Option<&str>) -> Result<Option<IssuerBase>, ConfigErrors> {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(None),
        Some(v) => IssuerBase::parse(v).map(Some).map_err(problem),
    }
}

/// [`issuer_from`] on the process environment; a value that is not UTF-8 is a config error.
pub fn issuer_from_env() -> Result<Option<IssuerBase>, ConfigErrors> {
    match std::env::var(ISSUER_URI) {
        Ok(value) => issuer_from(Some(&value)),
        Err(VarError::NotPresent) => Ok(None),
        Err(VarError::NotUnicode(_)) => Err(problem("is not valid UTF-8".to_owned())),
    }
}

fn problem(problem: String) -> ConfigErrors {
    ConfigErrors(vec![ConfigError {
        variable: ISSUER_URI.to_owned(),
        problem,
    }])
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// Spec p1/09a's rules, as kn-identity's `IssuerBase` applies them.
    #[test]
    fn issuer_base_rules() {
        for ok in [
            "https://auth.example.test",
            "https://example.test/auth",
            "http://localhost:8080",
            "http://app.localhost:5173/auth",
            "http://127.0.0.1:9000",
            "http://[::1]:9000",
        ] {
            assert!(IssuerBase::parse(ok).is_ok(), "{ok}");
        }
        for bad in [
            "auth.example.test",
            "http://auth.example.test",
            "https://auth.example.test/",
            "https://example.test/auth/",
            "https://auth.example.test?x=1",
            "https://auth.example.test#f",
            "https://user@auth.example.test",
            "ftp://auth.example.test",
        ] {
            assert!(IssuerBase::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(IssuerBase::parse("https://example.test/auth").unwrap().path(), "/auth");
        assert_eq!(
            IssuerBase::parse("https://example.test/auth/v1").unwrap().path(),
            "/auth/v1"
        );
        assert_eq!(IssuerBase::parse("http://localhost:8080").unwrap().path(), "");
    }

    /// Q7: the value is optional; a blank one is unset; it is trimmed like kn-identity's.
    #[test]
    fn issuer_is_optional() {
        assert_eq!(issuer_from(None).unwrap(), None);
        assert_eq!(issuer_from(Some("  ")).unwrap(), None);
        let base = issuer_from(Some(" https://example.test/auth ")).unwrap().unwrap();
        assert_eq!(base.path(), "/auth");
    }

    /// A malformed value is a config error naming the variable, never the value.
    #[test]
    fn a_malformed_issuer_is_a_config_error() {
        for bad in [
            "http://sekrit.example.test/auth",
            "https://sekrit.example.test/auth/",
            "not a sekrit url",
        ] {
            let errors = issuer_from(Some(bad)).unwrap_err();
            assert_eq!(errors.0.len(), 1, "{bad}");
            assert_eq!(errors.0[0].variable, ISSUER_URI);
            let text = errors.to_string();
            assert!(text.starts_with("KELTA_AUTH_ISSUER_URI: "), "{text}");
            assert!(!text.contains("sekrit"), "printed the value: {text}");
        }
    }
}
