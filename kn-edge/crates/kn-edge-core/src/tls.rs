//! The TLS listener's handshake for custom hosts (kn-dev spec p9/10 R22, C5).
//!
//! The adapter's TLS listener reads PROXY first, then hands the stream to [`Certificates::accept`]:
//!
//! - It reads the ClientHello (rustls's `Acceptor`, tokio-rustls's `StartHandshake`) before it
//!   chooses a certificate. TLS 1.2 and 1.3, ALPN `http/1.1` only. The SNI is normalized as `Host`
//!   is (lower case, no trailing dot).
//! - **A host's certificate.** An SNI that is a host of the registry ([`crate::hosts`]) gets that
//!   host's certificate, read from core's `GET /internal/custom-hosts/{host}/certificate` with an
//!   edge call ([`crate::assertion::Signer::sign_edge_call`]) on first use, one read per host in
//!   flight. The entry is cached only when the read's `generation` is still the registry's, at most
//!   `edge.tls.certificate-cache-entries` entries (the one used longest ago goes first). The host's
//!   next delivery drops it ([`Certificates::drop_hosts`]). One host's key is read at most once per
//!   `edge.tls.key-read-min-interval-seconds`; a handshake that would need a read inside it fails.
//!   A certificate past its `notAfter` is never presented.
//! - **The ACME challenge.** A ClientHello with ALPN `acme-tls/1` and the SNI of a registry host gets
//!   RFC 8737's challenge certificate, built from core's digest
//!   (`GET /internal/custom-hosts/{host}/acme-challenge`), read on each such handshake (one read per
//!   host in flight) and never cached.
//! - Any other SNI, no SNI, or a failed read: the handshake fails with the alert `unrecognized_name`.
//!   No default certificate exists.
//!
//! Every read is bounded by `edge.custom-hosts.read-timeout-ms` (rule 8). No key, chain or digest is
//! ever logged.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures::FutureExt as _;
use futures::future::{BoxFuture, Shared};
use jiff::Timestamp;
use kn_config::{Live, Secret};
use rustls::ServerConfig;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{Accepted, Acceptor, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use serde::{Deserialize, Deserializer};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
pub use tokio_rustls::server::TlsStream;

use crate::assertion::Signer;
use crate::clients::{CallError, CoreApi};
use crate::hosts::{CustomHost, HostRegistry, Touched};

/// The ALPN protocol of RFC 8737's challenge.
pub const ACME_TLS_ALPN: &[u8] = b"acme-tls/1";

/// The one application protocol of the TLS listener.
pub const HTTP1_ALPN: &[u8] = b"http/1.1";

/// A fatal TLS alert `unrecognized_name` (RFC 6066 §3, description 112) as one record: what the
/// listener sends for an unknown, missing or unreadable SNI.
pub const UNRECOGNIZED_NAME_ALERT: [u8; 7] = [0x15, 0x03, 0x03, 0x00, 0x02, 0x02, 0x70];

/// The most bytes read while waiting for a ClientHello (a ClientHello is at most 16 KiB of
/// handshake data in practice; a few records more is plenty).
const MAX_HELLO_BYTES: usize = 64 * 1024;

/// The certificate route's path for `host` (the edge call's `htu`).
pub fn certificate_path(host: &str) -> String {
    format!("/internal/custom-hosts/{host}/certificate")
}

/// `GET /internal/custom-hosts/{host}/certificate`'s answer. `Debug` never shows the key.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CertificateDoc {
    /// The host.
    pub host: String,
    /// The host's generation the certificate was issued for.
    pub generation: i64,
    /// The chain, leaf first, as PEM.
    pub chain_pem: String,
    /// The private key, as PEM.
    #[serde(deserialize_with = "secret")]
    pub key_pem: Secret<String>,
    /// The leaf's `notAfter`.
    pub not_after: Timestamp,
}

fn secret<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Secret<String>, D::Error> {
    String::deserialize(deserializer).map(Secret::new)
}

/// `GET /internal/custom-hosts/{host}/acme-challenge`'s answer.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChallengeDoc {
    /// The host.
    pub host: String,
    /// The host's generation the order belongs to.
    pub generation: i64,
    /// base64url (no padding) of the SHA-256 of the key authorization (RFC 8737 §3).
    pub digest: String,
}

/// Why a handshake gets `unrecognized_name`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The ClientHello named no host.
    NoSni,
    /// The SNI is not a custom host.
    UnknownHost,
    /// The read failed, timed out or answered nothing usable.
    Unavailable,
    /// The host's key was read less than `edge.tls.key-read-min-interval-seconds` ago.
    Spaced,
    /// The certificate is past its `notAfter`.
    Expired,
}

impl Refusal {
    /// The reason, for the log and the metric.
    pub fn as_str(self) -> &'static str {
        match self {
            Refusal::NoSni => "no-sni",
            Refusal::UnknownHost => "unknown-host",
            Refusal::Unavailable => "unavailable",
            Refusal::Spaced => "key-read-spaced",
            Refusal::Expired => "expired",
        }
    }
}

/// Why [`Certificates::accept`] gave no stream.
#[derive(Debug, thiserror::Error)]
pub enum AcceptError {
    /// The handshake was refused with `unrecognized_name`.
    #[error("handshake refused: {}", .0.as_str())]
    Refused(Refusal),
    /// The client sent no ClientHello or broke the handshake.
    #[error("handshake failed: {0}")]
    Io(#[from] std::io::Error),
}

/// The live settings the handshake reads.
#[derive(Clone)]
pub struct TlsSettings {
    /// `edge.tls.certificate-cache-entries`.
    pub cache_entries: Live<usize>,
    /// `edge.tls.key-read-min-interval-seconds`.
    pub key_read_interval: Live<Duration>,
    /// `edge.custom-hosts.read-timeout-ms`.
    pub read_timeout: Live<Duration>,
}

struct Entry {
    generation: i64,
    not_after: Timestamp,
    config: Arc<ServerConfig>,
    used: u64,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<String, Entry>,
    clock: u64,
}

type Flight = Shared<BoxFuture<'static, Result<Arc<ServerConfig>, Refusal>>>;

struct Inner {
    core: Arc<dyn CoreApi>,
    hosts: HostRegistry,
    signer: Signer,
    settings: TlsSettings,
    provider: Arc<CryptoProvider>,
    cache: Mutex<Cache>,
    flights: Mutex<HashMap<String, Flight>>,
    challenges: Mutex<HashMap<String, Flight>>,
    last_read: Mutex<HashMap<String, Instant>>,
}

/// The custom hosts' certificates and the handshake.
#[derive(Clone)]
pub struct Certificates(Arc<Inner>);

impl std::fmt::Debug for Certificates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Certificates")
            .field("cached", &self.cached_hosts().len())
            .finish_non_exhaustive()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The SNI normalized as `Host` is: lower case, one trailing dot removed. `None` for an empty
/// name.
pub fn normalize_sni(name: &str) -> Option<String> {
    let name = name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase();
    (!name.is_empty()).then_some(name)
}

impl Certificates {
    /// The handshake over the registry `hosts` and core, signing edge calls with `signer`.
    pub fn new(core: Arc<dyn CoreApi>, hosts: HostRegistry, signer: Signer, settings: TlsSettings) -> Self {
        Self(Arc::new(Inner {
            core,
            hosts,
            signer,
            settings,
            provider: Arc::new(rustls::crypto::aws_lc_rs::default_provider()),
            cache: Mutex::new(Cache::default()),
            flights: Mutex::new(HashMap::new()),
            challenges: Mutex::new(HashMap::new()),
            last_read: Mutex::new(HashMap::new()),
        }))
    }

    /// The hosts whose certificate is cached, sorted.
    pub fn cached_hosts(&self) -> Vec<String> {
        let mut hosts: Vec<String> = lock(&self.0.cache).entries.keys().cloned().collect();
        hosts.sort();
        hosts
    }

    /// Drops what a registry delivery touched (called only from the `custom-hosts` handler).
    pub fn drop_touched(&self, touched: &Touched) {
        match touched {
            Touched::All => lock(&self.0.cache).entries.clear(),
            Touched::Hosts(hosts) => self.drop_hosts(hosts),
        }
    }

    /// Drops the cached certificates of `hosts`.
    pub fn drop_hosts(&self, hosts: &[String]) {
        let mut cache = lock(&self.0.cache);
        for host in hosts {
            cache.entries.remove(host);
        }
    }

    /// Reads the ClientHello from `io`, chooses the configuration and completes the handshake.
    /// A refusal writes the alert `unrecognized_name` and answers [`AcceptError::Refused`]. On
    /// success, the stream and the normalized SNI.
    pub async fn accept<IO>(&self, mut io: IO) -> Result<(TlsStream<IO>, String), AcceptError>
    where
        IO: AsyncRead + AsyncWrite + Unpin,
    {
        let accepted = read_client_hello(&mut io).await?;
        let hello = accepted.client_hello();
        let sni = hello.server_name().and_then(normalize_sni);
        let challenge = hello.alpn().is_some_and(|mut alpn| alpn.any(|p| p == ACME_TLS_ALPN));
        let chosen = match &sni {
            None => Err(Refusal::NoSni),
            Some(sni) => self.config_for(sni, challenge).await,
        };
        let config = match chosen {
            Ok(config) => config,
            Err(refusal) => {
                tracing::debug!(reason = refusal.as_str(), "TLS handshake refused");
                let _ = io.write_all(&UNRECOGNIZED_NAME_ALERT).await;
                let _ = io.flush().await;
                return Err(AcceptError::Refused(refusal));
            }
        };
        let stream = tokio_rustls::StartHandshake::from_parts(accepted, io)
            .into_stream(config)
            .await?;
        Ok((stream, sni.unwrap_or_default()))
    }

    /// The configuration for `sni` (normalized): the challenge certificate when the client offers
    /// `acme-tls/1`, else the host's certificate.
    pub async fn config_for(&self, sni: &str, challenge: bool) -> Result<Arc<ServerConfig>, Refusal> {
        let Some(host) = self.0.hosts.get(sni) else {
            return Err(Refusal::UnknownHost);
        };
        if challenge {
            return self.challenge(host).await;
        }
        if let Some(config) = self.cached(&host.host, host.generation) {
            return Ok(config);
        }
        let flight = {
            let mut flights = lock(&self.0.flights);
            match flights.get(&host.host) {
                Some(flight) => flight.clone(),
                None => {
                    let this = self.clone();
                    let name = host.host.clone();
                    let key = name.clone();
                    let flight = async move {
                        let answer = this.read_certificate(&host).await;
                        lock(&this.0.flights).remove(&name);
                        answer
                    }
                    .boxed()
                    .shared();
                    flights.insert(key, flight.clone());
                    flight
                }
            }
        };
        flight.await
    }

    fn cached(&self, host: &str, generation: i64) -> Option<Arc<ServerConfig>> {
        let mut cache = lock(&self.0.cache);
        cache.clock += 1;
        let clock = cache.clock;
        let entry = cache.entries.get_mut(host)?;
        if entry.generation != generation || entry.not_after <= Timestamp::now() {
            cache.entries.remove(host);
            return None;
        }
        entry.used = clock;
        Some(entry.config.clone())
    }

    /// One certificate read (the flight's leader).
    async fn read_certificate(&self, host: &CustomHost) -> Result<Arc<ServerConfig>, Refusal> {
        let interval = self.0.settings.key_read_interval.get();
        {
            let mut last = lock(&self.0.last_read);
            if let Some(at) = last.get(&host.host)
                && at.elapsed() < interval
            {
                return Err(Refusal::Spaced);
            }
            last.retain(|_, at| at.elapsed() < interval);
            last.insert(host.host.clone(), Instant::now());
        }
        let path = certificate_path(&host.host);
        let call = self
            .0
            .signer
            .sign_edge_call(&path, Timestamp::now().as_second())
            .ok_or(Refusal::Unavailable)?;
        let timeout = self.0.settings.read_timeout.get();
        let doc = match tokio::time::timeout(timeout, self.0.core.custom_host_certificate(&host.host, &call)).await {
            Ok(Ok(doc)) => doc,
            Ok(Err(CallError::NotFound)) => return Err(Refusal::Unavailable),
            Ok(Err(error)) => {
                tracing::warn!(%error, "custom host certificate read failed");
                return Err(Refusal::Unavailable);
            }
            Err(_) => {
                tracing::warn!(
                    timeout_ms = timeout.as_millis(),
                    "custom host certificate read timed out"
                );
                return Err(Refusal::Unavailable);
            }
        };
        if doc.host != host.host {
            return Err(Refusal::Unavailable);
        }
        if doc.not_after <= Timestamp::now() {
            return Err(Refusal::Expired);
        }
        let config = self.server_config(&doc).ok_or(Refusal::Unavailable)?;
        // Only a read of the registry's current generation is kept: an older one is presented
        // once and read again next time.
        let current = self.0.hosts.get(&host.host).map(|h| h.generation);
        if current == Some(doc.generation) && host.generation == doc.generation {
            self.insert(&host.host, doc.generation, doc.not_after, config.clone());
        }
        Ok(config)
    }

    fn insert(&self, host: &str, generation: i64, not_after: Timestamp, config: Arc<ServerConfig>) {
        let cap = self.0.settings.cache_entries.get().max(1);
        let mut cache = lock(&self.0.cache);
        cache.clock += 1;
        let used = cache.clock;
        while cache.entries.len() >= cap && !cache.entries.contains_key(host) {
            let Some(oldest) = cache.entries.iter().min_by_key(|(_, e)| e.used).map(|(h, _)| h.clone()) else {
                break;
            };
            cache.entries.remove(&oldest);
        }
        cache.entries.insert(
            host.to_owned(),
            Entry {
                generation,
                not_after,
                config,
                used,
            },
        );
    }

    fn builder(&self) -> Option<rustls::ConfigBuilder<ServerConfig, rustls::WantsVerifier>> {
        ServerConfig::builder_with_provider(self.0.provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
            .ok()
    }

    fn server_config(&self, doc: &CertificateDoc) -> Option<Arc<ServerConfig>> {
        let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(doc.chain_pem.as_bytes())
            .collect::<Result<_, _>>()
            .ok()?;
        if chain.is_empty() {
            return None;
        }
        let key = PrivateKeyDer::from_pem_slice(doc.key_pem.expose().as_bytes()).ok()?;
        let mut config = self
            .builder()?
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .ok()?;
        config.alpn_protocols = vec![HTTP1_ALPN.to_vec()];
        Some(Arc::new(config))
    }

    /// RFC 8737's challenge configuration: read on each handshake, one read per host in flight,
    /// never cached.
    async fn challenge(&self, host: CustomHost) -> Result<Arc<ServerConfig>, Refusal> {
        let flight = {
            let mut flights = lock(&self.0.challenges);
            match flights.get(&host.host) {
                Some(flight) => flight.clone(),
                None => {
                    let this = self.clone();
                    let name = host.host.clone();
                    let key = name.clone();
                    let flight = async move {
                        let answer = this.read_challenge(&host).await;
                        lock(&this.0.challenges).remove(&name);
                        answer
                    }
                    .boxed()
                    .shared();
                    flights.insert(key, flight.clone());
                    flight
                }
            }
        };
        flight.await
    }

    async fn read_challenge(&self, host: &CustomHost) -> Result<Arc<ServerConfig>, Refusal> {
        let timeout = self.0.settings.read_timeout.get();
        let doc = match tokio::time::timeout(timeout, self.0.core.custom_host_challenge(&host.host)).await {
            Ok(Ok(doc)) => doc,
            Ok(Err(_)) | Err(_) => return Err(Refusal::Unavailable),
        };
        if doc.host != host.host || doc.generation != host.generation {
            return Err(Refusal::Unavailable);
        }
        let digest = URL_SAFE_NO_PAD
            .decode(doc.digest.as_bytes())
            .map_err(|_| Refusal::Unavailable)?;
        let (chain, key) = challenge_certificate(&host.host, &digest).ok_or(Refusal::Unavailable)?;
        // rustls's own certificate check refuses the critical acmeIdentifier extension it does
        // not know, so the challenge certificate is served through a fixed resolver.
        let signing = self
            .0
            .provider
            .key_provider
            .load_private_key(key)
            .map_err(|_| Refusal::Unavailable)?;
        let resolver = Arc::new(Fixed(Arc::new(CertifiedKey::new(chain, signing))));
        let mut config = self
            .builder()
            .ok_or(Refusal::Unavailable)?
            .with_no_client_auth()
            .with_cert_resolver(resolver);
        config.alpn_protocols = vec![ACME_TLS_ALPN.to_vec()];
        Ok(Arc::new(config))
    }
}

/// One certificate whatever the ClientHello says.
#[derive(Debug)]
struct Fixed(Arc<CertifiedKey>);

impl ResolvesServerCert for Fixed {
    fn resolve(&self, _hello: rustls::server::ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }
}

/// RFC 8737 §3's self-signed certificate for `host`: a fresh P-256 key, one `dNSName` (the host)
/// and the critical `acmeIdentifier` extension (id-pe-acmeIdentifier, 1.3.6.1.5.5.7.1.31) holding
/// the 32-byte SHA-256 `digest` of the key authorization. `None` for a digest of another size.
pub fn challenge_certificate(
    host: &str,
    digest: &[u8],
) -> Option<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)> {
    if digest.len() != 32 {
        return None;
    }
    let mut params = rcgen::CertificateParams::new(vec![host.to_owned()]).ok()?;
    params.custom_extensions = vec![rcgen::CustomExtension::new_acme_identifier(digest)];
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).ok()?;
    let certificate = params.self_signed(&key).ok()?;
    let key = PrivateKeyDer::try_from(key.serialize_der()).ok()?;
    Some((vec![certificate.der().clone()], key))
}

/// Reads records until rustls's `Acceptor` holds a whole ClientHello.
async fn read_client_hello<IO>(io: &mut IO) -> Result<Accepted, AcceptError>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    let mut acceptor = Acceptor::default();
    let mut buffer = vec![0u8; 16 * 1024];
    let mut total = 0usize;
    loop {
        let n = io.read(&mut buffer).await?;
        if n == 0 {
            return Err(AcceptError::Io(std::io::ErrorKind::UnexpectedEof.into()));
        }
        total += n;
        let mut bytes = &buffer[..n];
        while !bytes.is_empty() {
            acceptor.read_tls(&mut bytes)?;
        }
        match acceptor.accept() {
            Ok(Some(accepted)) => return Ok(accepted),
            Ok(None) if total < MAX_HELLO_BYTES => {}
            Ok(None) => return Err(AcceptError::Io(std::io::ErrorKind::InvalidData.into())),
            Err((error, mut alert)) => {
                let mut out = Vec::new();
                let _ = alert.write_all(&mut out);
                let _ = io.write_all(&out).await;
                return Err(AcceptError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    error.to_string(),
                )));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use jiff::SignedDuration;
    use uuid::Uuid;

    use super::*;
    use crate::testing::{self, CUSTOM_HOST, EdgeBuilder};

    /// The DER of id-pe-acmeIdentifier (1.3.6.1.5.5.7.1.31), critical, holding a 32-byte
    /// OCTET STRING: RFC 8737 §3's extension, as it must appear in the certificate.
    fn acme_extension(digest: &[u8]) -> Vec<u8> {
        let mut der = vec![0x06, 0x08, 0x2B, 0x06, 0x01, 0x05, 0x05, 0x07, 0x01, 0x1F];
        der.extend_from_slice(&[0x01, 0x01, 0xFF, 0x04, 0x22, 0x04, 0x20]);
        der.extend_from_slice(digest);
        der
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|w| w == needle)
    }

    fn digest_of(key_authorization: &str) -> (Vec<u8>, String) {
        let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, key_authorization.as_bytes());
        (digest.as_ref().to_vec(), URL_SAFE_NO_PAD.encode(digest.as_ref()))
    }

    /// One handshake against `certificates`: the leaf the client was shown and the protocol
    /// agreed, or the client's error.
    async fn handshake(
        certificates: &Certificates,
        sni: Option<&str>,
        alpn: &[&[u8]],
    ) -> Result<(Vec<u8>, Option<Vec<u8>>), std::io::Error> {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let connector = testing::tls_client(alpn);
        let (server, client) = tokio::join!(
            certificates.accept(server_io),
            connector.connect(testing::server_name(sni), client_io)
        );
        let client = client?;
        let (_stream, presented) = server.unwrap();
        assert_eq!(Some(presented.as_str()), sni);
        let connection = client.get_ref().1;
        Ok((
            connection.peer_certificates().unwrap()[0].to_vec(),
            connection.alpn_protocol().map(<[u8]>::to_vec),
        ))
    }

    async fn edge_with_host() -> (EdgeBuilder, crate::pipeline::Edge) {
        let builder = EdgeBuilder::new();
        builder.core.add_custom_host(CUSTOM_HOST, builder.tenant);
        let edge = builder.build_loaded().await;
        (builder, edge)
    }

    /// R22, RFC 8737 §3: a ClientHello offering `acme-tls/1` for a custom host gets a certificate
    /// for that host with the critical acmeIdentifier extension holding core's digest, and agrees
    /// on `acme-tls/1`; without the protocol it gets the host's own certificate. A host outside
    /// the registry, another generation's challenge or a digest of the wrong size gets nothing.
    #[tokio::test]
    async fn alpn_challenge_certificate_matches_rfc_8737() {
        let (builder, edge) = edge_with_host().await;
        let (digest, encoded) = digest_of("token.thumbprint");
        builder.core.set_challenge(CUSTOM_HOST, 1, &encoded);
        builder
            .core
            .set_certificate(CUSTOM_HOST, 1, Timestamp::now() + SignedDuration::from_hours(24));

        let (leaf, alpn) = handshake(edge.certificates(), Some(CUSTOM_HOST), &[ACME_TLS_ALPN])
            .await
            .unwrap();
        assert!(contains(&leaf, &acme_extension(&digest)));
        assert!(contains(&leaf, CUSTOM_HOST.as_bytes()));
        assert_eq!(alpn.as_deref(), Some(ACME_TLS_ALPN));

        // The host's own certificate otherwise, on `http/1.1`.
        let (leaf, alpn) = handshake(edge.certificates(), Some(CUSTOM_HOST), &[HTTP1_ALPN])
            .await
            .unwrap();
        assert!(!contains(&leaf, &acme_extension(&digest)));
        assert_eq!(alpn.as_deref(), Some(HTTP1_ALPN));

        // Another generation's order, or an unknown host: `unrecognized_name`.
        builder.core.set_challenge(CUSTOM_HOST, 2, &encoded);
        let error = handshake(edge.certificates(), Some(CUSTOM_HOST), &[ACME_TLS_ALPN])
            .await
            .unwrap_err();
        assert!(testing::is_unrecognized_name(&error), "{error}");
        let error = handshake(edge.certificates(), Some("other.example.test"), &[ACME_TLS_ALPN])
            .await
            .unwrap_err();
        assert!(testing::is_unrecognized_name(&error), "{error}");

        assert!(challenge_certificate(CUSTOM_HOST, &digest[..31]).is_none());
        assert!(challenge_certificate(CUSTOM_HOST, &digest).is_some());
    }

    /// R22: the challenge digest is read on every `acme-tls/1` handshake and never cached, so a
    /// new order's digest is presented at once.
    #[tokio::test]
    async fn challenge_digest_is_never_cached() {
        let (builder, edge) = edge_with_host().await;
        let (first, encoded) = digest_of("first.thumbprint");
        builder.core.set_challenge(CUSTOM_HOST, 1, &encoded);
        let (leaf, _) = handshake(edge.certificates(), Some(CUSTOM_HOST), &[ACME_TLS_ALPN])
            .await
            .unwrap();
        assert!(contains(&leaf, &acme_extension(&first)));

        let (second, encoded) = digest_of("second.thumbprint");
        builder.core.set_challenge(CUSTOM_HOST, 1, &encoded);
        let (leaf, _) = handshake(edge.certificates(), Some(CUSTOM_HOST), &[ACME_TLS_ALPN])
            .await
            .unwrap();
        assert!(contains(&leaf, &acme_extension(&second)));
        assert!(!contains(&leaf, &acme_extension(&first)));
        assert_eq!(builder.core.challenge_reads(), 2);
        assert!(edge.certificates().cached_hosts().is_empty());
        assert_eq!(builder.core.certificate_reads(), 0);
    }

    /// R22: the SNI is compared as `Host` is: lower case, without one trailing dot.
    #[test]
    fn sni_is_normalized() {
        assert_eq!(
            normalize_sni("Portal.Example.TEST.").as_deref(),
            Some("portal.example.test")
        );
        assert_eq!(
            normalize_sni("portal.example.test").as_deref(),
            Some("portal.example.test")
        );
        assert_eq!(normalize_sni("."), None);
        assert_eq!(normalize_sni(""), None);
    }

    /// R22: the edge call names the certificate route exactly and lives at most 60 seconds.
    #[tokio::test]
    async fn the_certificate_read_carries_an_edge_call() {
        let (builder, edge) = edge_with_host().await;
        builder
            .core
            .set_certificate(CUSTOM_HOST, 1, Timestamp::now() + SignedDuration::from_hours(24));
        handshake(edge.certificates(), Some(CUSTOM_HOST), &[HTTP1_ALPN])
            .await
            .unwrap();
        let calls = builder.core.edge_calls();
        assert_eq!(calls.len(), 1);
        let mut parts = calls[0].split('.');
        let header: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts.next().unwrap()).unwrap()).unwrap();
        let claims: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts.next().unwrap()).unwrap()).unwrap();
        assert_eq!(header["alg"], "ES256");
        assert_eq!(header["typ"], "kn-edge-call+jwt");
        assert!(header["kid"].is_string());
        assert_eq!(claims["iss"], "kn-edge");
        assert_eq!(claims["sub"], "kn-edge");
        assert_eq!(claims["aud"], crate::assertion::EDGE_CALL_AUDIENCE);
        assert_eq!(claims["htm"], "GET");
        assert_eq!(claims["htu"], certificate_path(CUSTOM_HOST));
        assert!(claims.get("tid").is_none());
        let lifetime = claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap();
        assert!((1..=60).contains(&lifetime), "{lifetime}");
        assert!(Uuid::parse_str(claims["jti"].as_str().unwrap()).is_ok());
    }
}
