//! The platform-owned origin and guarded DNS policy shared by both enrollment authorities and
//! delivery (kn-dev spec p6/14 R5, R12, R16). [`Providers`] is the process's list, fixed at
//! startup: the three reviewed origins, or a test stack's one stand-in.
use super::Subscription;
use kn_config::VarSpec;
use kn_egress::{Egress, EgressError, Policy, Roots};
use std::{net::IpAddr, path::Path, sync::Arc, time::Duration};
use url::{Host, Url};

/// The push services a browser may be enrolled at, as exact origins (kn-dev spec p6/14 R12). The
/// one list: enrollment, core's own check and the delivery worker read it through [`Providers`].
/// No setting, tenant value, request or `net.egress.allowed-hosts` adds to it.
pub const PROVIDERS: &[&str] = &[
    "https://fcm.googleapis.com",
    "https://updates.push.services.mozilla.com",
    "https://web.push.apple.com",
];

/// `KN_WEB_PUSH_STANDIN` (kn-dev spec p6/14 R16): a test stack's push service. kn-core and
/// kn-notify both declare it.
pub const STANDIN_VAR: VarSpec = VarSpec {
    name: "KN_WEB_PUSH_STANDIN",
    required: false,
    secret: false,
    default: None,
    format: "<https origin>,<path of its PEM CA file>; test stacks only: refused unless KELTA_AUTH_ISSUER_URI is on localhost, a loopback address, .localhost or .test",
};

/// The push services of this process, chosen once at startup (rule 6).
#[derive(Clone, Debug)]
pub struct Providers {
    origins: Arc<[String]>,
    stand_in: Option<StandIn>,
}

#[derive(Clone, Debug)]
struct StandIn {
    /// The one `host:port` that may resolve to a private address.
    host: String,
    roots: Roots,
}

impl Providers {
    /// The reviewed list ([`PROVIDERS`]).
    pub fn reviewed() -> Self {
        Self {
            origins: PROVIDERS.iter().map(|origin| (*origin).to_owned()).collect(),
            stand_in: None,
        }
    }

    /// The list for the bootstrap values `KN_WEB_PUSH_STANDIN` and `KELTA_AUTH_ISSUER_URI`. Unset
    /// or blank is the reviewed list. A stand-in is the whole list, so a test stack never calls a
    /// real push service, and is refused on an issuer that is not local. The problem never holds
    /// a value.
    pub fn from_vars(stand_in: Option<&str>, issuer: Option<&str>) -> Result<Self, &'static str> {
        let Some(value) = stand_in.map(str::trim).filter(|value| !value.is_empty()) else {
            return Ok(Self::reviewed());
        };
        if !issuer.is_some_and(is_local) {
            return Err(
                "is for test stacks: the host of KELTA_AUTH_ISSUER_URI must be localhost, a loopback address, or under .localhost or .test",
            );
        }
        let (origin, file) = value
            .split_once(',')
            .map(|(origin, file)| (origin.trim(), file.trim()))
            .filter(|(origin, file)| super::origin(origin) && !file.is_empty())
            .ok_or("must be <https origin>,<path of its PEM CA file>, the origin on the default port")?;
        let host = Url::parse(origin)
            .ok()
            .and_then(|url| url.host_str().map(|host| format!("{host}:443")))
            .ok_or("must name an https origin")?;
        let roots = Roots::from_file(Some(Path::new(file)))
            .map_err(|_| "names a file that cannot be read or holds no usable CA certificate (PEM)")?;
        Ok(Self {
            origins: Arc::from([origin.to_owned()]),
            stand_in: Some(StandIn { host, roots }),
        })
    }

    /// The exact origins.
    pub fn origins(&self) -> &[String] {
        &self.origins
    }

    /// Whether this is a test stack's stand-in.
    pub fn is_stand_in(&self) -> bool {
        self.stand_in.is_some()
    }

    /// The TLS roots of a delivery: the stand-in's CA, else the service's own `roots`.
    pub fn roots<'a>(&'a self, roots: &'a Roots) -> &'a Roots {
        self.stand_in.as_ref().map_or(roots, |stand_in| &stand_in.roots)
    }

    /// The guard of one enrollment or delivery under the platform's current denied ranges.
    pub fn policy(&self, platform_denied: &[String]) -> Result<ProviderPolicy, Error> {
        let private: Vec<&str> = self.stand_in.iter().map(|stand_in| stand_in.host.as_str()).collect();
        ProviderPolicy::new(&self.origins, &private, platform_denied)
    }

    /// A list of synthetic origins that must resolve publicly, for isolated tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn synthetic(origins: &[&str]) -> Self {
        Self {
            origins: origins.iter().map(|origin| (*origin).to_owned()).collect(),
            stand_in: None,
        }
    }
}

/// Whether an issuer base is a local or test installation's (kn-dev spec p6/14 R16).
fn is_local(issuer: &str) -> bool {
    let Ok(url) = Url::parse(issuer.trim()) else {
        return false;
    };
    match url.host() {
        Some(Host::Domain(name)) => {
            let name = name.strip_suffix('.').unwrap_or(name);
            name == "localhost" || name.ends_with(".localhost") || name.ends_with(".test")
        }
        Some(Host::Ipv4(ip)) => IpAddr::V4(ip).is_loopback(),
        Some(Host::Ipv6(ip)) => IpAddr::V6(ip).is_loopback(),
        None => false,
    }
}

const DENIED: &[&str] = &[
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.0.0.0/24",
    "192.0.2.0/24",
    "192.168.0.0/16",
    "192.88.99.0/24",
    "198.18.0.0/15",
    "198.51.100.0/24",
    "203.0.113.0/24",
    "224.0.0.0/4",
    "240.0.0.0/4",
    "::/128",
    "::1/128",
    "100::/64",
    "2001:db8::/32",
    "fc00::/7",
    "fe80::/10",
    "fec0::/10",
    "ff00::/8",
];
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Sanitized provider preflight outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// A well-formed subscription at a push service that is not on the list.
    #[error("Web Push provider unsupported")]
    Unsupported,
    /// A malformed subscription or a forbidden DNS result.
    #[error("Web Push destination refused")]
    Destination,
    /// Invalid policy or guarded lookup unavailable.
    #[error("Web Push provider policy unavailable")]
    Unavailable,
}

/// Transport's immutable approved origin set and fail-closed address policy. The mandatory
/// reserved/private range set cannot be overridden by configuration; platform ranges can only
/// enlarge it. Only a test stack's stand-in is exempt from the address check, by exact host.
pub struct ProviderPolicy {
    origins: Vec<String>,
    addresses: Policy,
}

impl ProviderPolicy {
    fn new(origins: &[String], private: &[&str], platform_denied: &[String]) -> Result<Self, Error> {
        if !origins.iter().all(|value| super::origin(value)) {
            return Err(Error::Destination);
        }
        let denied: Vec<&str> = DENIED
            .iter()
            .copied()
            .chain(platform_denied.iter().map(String::as_str))
            .collect();
        let addresses = Policy::new(&[443], private, &denied).map_err(|_| Error::Unavailable)?;
        Ok(Self {
            origins: origins.to_vec(),
            addresses,
        })
    }

    /// Isolated test-only policy ([`Providers::synthetic`]).
    #[cfg(any(test, feature = "testing"))]
    pub fn synthetic(origins: &[&str], platform_denied: &[String]) -> Result<Self, Error> {
        Providers::synthetic(origins).policy(platform_denied)
    }

    /// The address guard used for pinning the actual provider call.
    pub fn addresses(&self) -> &Policy {
        &self.addresses
    }

    /// The exact list to revalidate a protected subscription while opening its stored envelope.
    pub fn origins(&self) -> &[String] {
        &self.origins
    }

    /// Revalidate the provider origin against this exact policy.
    pub fn endpoint(&self, subscription: &Subscription) -> Result<Url, Error> {
        let url = Url::parse(subscription.endpoint().expose()).map_err(|_| Error::Destination)?;
        if !self.origins.contains(&url.origin().ascii_serialization()) {
            return Err(Error::Unsupported);
        }
        Ok(url)
    }

    /// Validate the complete browser subscription and its DNS addresses before enrollment.
    /// No HTTP call is made. Delivery must repeat the guarded lookup and pin its own addresses.
    pub async fn enrollment(
        &self,
        egress: &Egress,
        endpoint: String,
        p256dh: String,
        auth: String,
    ) -> Result<Subscription, Error> {
        if !Subscription::valid_format(&endpoint, &p256dh, &auth) {
            return Err(Error::Destination);
        }
        let subscription = Subscription::checked(endpoint, p256dh, auth, &self.origins).ok_or(Error::Unsupported)?;
        let url = self.endpoint(&subscription)?;
        egress
            .validate_destination(&self.addresses, &url, CONNECT_TIMEOUT)
            .await
            .map_err(|error| match error {
                EgressError::Blocked(_) => Error::Destination,
                _ => Error::Unavailable,
            })?;
        Ok(subscription)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const POINT: &str = "BGsX0fLhLEJH-Lzm5WOkQPJ3A32BLeszoPShOUXYmMKWT-NC4v4af5uO5-tKfA-eFivOM1drMV7Oy7ZAaDe_UfU";
    const AUTH: &str = "BTBZMqHH6r4Tts7J_aSIgg";

    fn checked(endpoint: &str) -> bool {
        Subscription::checked(
            endpoint.into(),
            POINT.into(),
            AUTH.into(),
            Providers::reviewed().origins(),
        )
        .is_some()
    }

    /// R12: three exact origins; a sibling host, a suffix, a port or a scheme is another origin.
    #[test]
    fn the_list_is_three_exact_origins() {
        assert_eq!(
            Providers::reviewed().origins(),
            [
                "https://fcm.googleapis.com",
                "https://updates.push.services.mozilla.com",
                "https://web.push.apple.com",
            ]
        );
        assert!(Providers::reviewed().policy(&[]).is_ok());
        for origin in PROVIDERS {
            assert!(super::super::origin(origin), "{origin}");
            assert!(checked(&format!("{origin}/send/one")), "{origin}");
        }
        for other in [
            "https://other.googleapis.com/send",
            "https://sub.web.push.apple.com/send",
            "https://web.push.apple.com.example.test/send",
            "https://web.push.apple.com:8443/send",
            "http://web.push.apple.com/send",
            "https://push.example.test/send",
        ] {
            assert!(!checked(other), "{other}");
        }
    }

    /// R16: only a local or test issuer may have a stand-in.
    #[test]
    fn only_a_local_issuer_is_local() {
        for local in [
            "http://localhost:8080/auth",
            "http://127.0.0.1:8080",
            "http://[::1]:8080",
            "http://auth.app.localhost:8080",
            "https://id.example.test",
            "https://id.example.test.",
        ] {
            assert!(is_local(local), "{local}");
        }
        for public in [
            "https://id.example.com",
            "https://localhost.example.com",
            "https://test",
            "https://mylocalhost",
            "https://attest",
            "http://10.0.0.1",
            "http://[::ffff:10.0.0.1]",
            "not a url",
            "",
        ] {
            assert!(!is_local(public), "{public}");
        }
    }

    struct Private;
    impl kn_egress::Lookup for Private {
        fn lookup(
            &self,
            _host: String,
            port: u16,
        ) -> futures::future::BoxFuture<'static, std::io::Result<Vec<IpAddr>>> {
            assert_eq!(port, 443);
            Box::pin(async { Ok(vec![IpAddr::from([10, 0, 0, 9])]) })
        }
    }

    /// R12, R5: an unlisted service is told apart from a malformed subscription, and a listed
    /// service that resolves privately is refused. Only the stand-in's own host may.
    #[tokio::test]
    async fn refusals_are_told_apart_and_only_the_standin_is_private() {
        let egress = Egress::new(&Roots::webpki()).unwrap().with_lookup(Private);
        let enroll = |providers: Providers, endpoint: &'static str| {
            let egress = &egress;
            async move {
                providers
                    .policy(&[])
                    .unwrap()
                    .enrollment(egress, endpoint.into(), POINT.into(), AUTH.into())
                    .await
                    .map(|_| ())
            }
        };
        let listed = "https://web.push.apple.com/one";
        let stand_in = Providers {
            origins: Arc::from(["https://push.stand-in.test".to_owned()]),
            stand_in: Some(StandIn {
                host: "push.stand-in.test:443".into(),
                roots: Roots::webpki(),
            }),
        };
        assert_eq!(
            enroll(Providers::reviewed(), "https://push.example.test/one").await,
            Err(Error::Unsupported)
        );
        assert_eq!(
            enroll(Providers::reviewed(), "http://web.push.apple.com/one").await,
            Err(Error::Destination)
        );
        assert_eq!(enroll(Providers::reviewed(), listed).await, Err(Error::Destination));
        assert_eq!(enroll(stand_in.clone(), "https://push.stand-in.test/one").await, Ok(()));
        assert_eq!(enroll(stand_in, listed).await, Err(Error::Unsupported));
    }
}
