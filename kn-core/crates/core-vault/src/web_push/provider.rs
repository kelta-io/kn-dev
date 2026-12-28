//! The platform-owned origin and guarded DNS policy shared by both enrollment authorities and
//! delivery. Production origin selection is immutable and starts empty.
use super::Subscription;
use kn_egress::{Egress, EgressError, Policy};
use std::time::Duration;
use url::Url;

// The approved production provider set is intentionally empty pending independent review.
// An exact origin will be added here only after approval and provider evidence. Never accept a
// provider list from a tenant, an enrollment request or net.egress.allowed-hosts.
const PROVIDERS: &[&str] = &[];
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
    /// Unapproved provider or forbidden DNS result.
    #[error("Web Push destination refused")]
    Destination,
    /// Invalid policy or guarded lookup unavailable.
    #[error("Web Push provider policy unavailable")]
    Unavailable,
}

/// Transport's immutable approved origin set and fail-closed address policy. The mandatory
/// reserved/private range set cannot be overridden by configuration; platform ranges can only
/// enlarge it. No allowed-host exemption is ever supplied to kn-egress.
pub struct ProviderPolicy {
    origins: Vec<String>,
    addresses: Policy,
}

impl ProviderPolicy {
    /// Construct the platform-owned policy. Until providers are reviewed this rejects all enrollment.
    pub fn production(platform_denied: &[String]) -> Result<Self, Error> {
        Self::new(PROVIDERS, platform_denied)
    }

    fn new(origins: &[&str], platform_denied: &[String]) -> Result<Self, Error> {
        if !origins.iter().all(|value| super::origin(value)) {
            return Err(Error::Destination);
        }
        let denied: Vec<&str> = DENIED
            .iter()
            .copied()
            .chain(platform_denied.iter().map(String::as_str))
            .collect();
        let addresses = Policy::new(&[443], &[] as &[&str], &denied).map_err(|_| Error::Unavailable)?;
        Ok(Self {
            origins: origins.iter().map(|s| (*s).to_owned()).collect(),
            addresses,
        })
    }

    /// Isolated test-only policy. The production constructor has no origin input.
    #[cfg(any(test, feature = "testing"))]
    pub fn synthetic(origins: &[&str], platform_denied: &[String]) -> Result<Self, Error> {
        Self::new(origins, platform_denied)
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
            return Err(Error::Destination);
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
        let subscription = Subscription::checked(endpoint, p256dh, auth, &self.origins).ok_or(Error::Destination)?;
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
