//! A tenant's own relay (kn-dev spec p5/12 C4–C8, a security path): the session runs over a
//! stream from kn-egress's TCP connector (C6), so the address guard of every tenant-chosen
//! destination applies, and it is always TLS: required STARTTLS or TLS from connect, the
//! certificate verified against `notify.relay.host` (C4). With a credential the session
//! authenticates with AUTH PLAIN or LOGIN; a `535`, or a relay that offers neither, is
//! [`Failure::RelayAuthRejected`]. Without one, no AUTH is sent. Relay text never leaves here.
use super::{Failure, Login, Prepared, Settings, Tls, classify};
use crate::{core_client, settings::Route, tls::Roots};
use kn_egress::{Egress, EgressError};
use lettre::transport::smtp::{
    authentication::{Credentials, Mechanism},
    client::{AsyncSmtpConnection, AsyncTokioStream},
    extension::ClientId,
};
use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpStream,
};
use uuid::Uuid;

/// The mechanisms a tenant relay may offer, in order of preference.
const MECHANISMS: [Mechanism; 2] = [Mechanism::Plain, Mechanism::Login];
/// The relay's reply to a refused login (RFC 4954).
const AUTH_REJECTED: u16 = 535;

/// Where a tenant relay session goes.
pub struct Destination<'a> {
    /// `notify.relay.host` (an attempt) or the credential's bound host (a test).
    pub host: &'a str,
    /// `notify.relay.port`.
    pub port: u16,
    /// `notify.relay.tls`.
    pub tls: Tls,
    /// `notify.relay.allowed-ports` and the `net.egress.*` policy.
    pub route: &'a Route,
}

impl Destination<'_> {
    /// C5: the port is in `notify.relay.allowed-ports`, checked before the vault or a connection.
    pub fn port_allowed(&self) -> bool {
        self.route.allowed_ports.contains(&self.port)
    }
}

/// One delivery attempt through a tenant relay (C8 steps 3–8, after [`super::prepare`] checked
/// steps 1–2): the port, the login through core's `notify.relay` (bounded by `core_timeout`),
/// then the session within `settings.timeout`.
#[allow(clippy::too_many_arguments)]
pub async fn attempt(
    settings: &Settings<'_>,
    route: &Route,
    tenant: Uuid,
    egress: &Egress,
    roots: &Roots,
    core: &core_client::Client,
    core_timeout: Duration,
    prepared: Prepared,
) -> Result<String, Failure> {
    let host = settings
        .host
        .filter(|host| !host.is_empty())
        .ok_or(Failure::RelayNotConfigured)?;
    if settings.timeout.is_zero() {
        return Err(Failure::RelayNotConfigured);
    }
    let destination = Destination {
        host,
        port: settings.port,
        tls: settings.tls,
        route,
    };
    if !destination.port_allowed() {
        return Err(Failure::DestinationBlocked);
    }
    let login = match settings.credential {
        None => None,
        Some(_) => Some(core.relay_login(tenant, core_timeout).await.map_err(
            |error| match error {
                core_client::VaultError::Unavailable => Failure::VaultUnavailable,
                core_client::VaultError::Refused(refusal) => refusal.failure(),
            },
        )?),
    };
    let timeout = settings.timeout;
    tokio::time::timeout(timeout, async {
        let mut connection = session(&destination, egress, roots, timeout, login.as_ref()).await?;
        let sent = connection
            .send(prepared.message.envelope(), &prepared.message.formatted())
            .await
            .map_err(classify);
        let _ = connection.quit().await;
        sent.map(|_| prepared.message_id)
    })
    .await
    .map_err(|_| Failure::Timeout)?
}

/// The credential test's session (C11): connect, TLS, EHLO, AUTH, NOOP, QUIT within `timeout`.
pub async fn verify(
    destination: &Destination<'_>,
    egress: &Egress,
    roots: &Roots,
    timeout: Duration,
    login: &Login,
) -> Result<(), Failure> {
    if timeout.is_zero() {
        return Err(Failure::Timeout);
    }
    if !destination.port_allowed() {
        return Err(Failure::DestinationBlocked);
    }
    tokio::time::timeout(timeout, async {
        let mut connection = session(destination, egress, roots, timeout, Some(login)).await?;
        let alive = connection.test_connected().await;
        let _ = connection.quit().await;
        if alive {
            Ok(())
        } else {
            Err(Failure::Protocol)
        }
    })
    .await
    .map_err(|_| Failure::Timeout)?
}

/// Connects through kn-egress, secures the session and, with `login`, authenticates.
async fn session(
    destination: &Destination<'_>,
    egress: &Egress,
    roots: &Roots,
    timeout: Duration,
    login: Option<&Login>,
) -> Result<AsyncSmtpConnection, Failure> {
    let policy = destination
        .route
        .policy
        .as_ref()
        .ok_or(Failure::DestinationBlocked)?;
    let tcp = egress
        .connect_tcp(
            policy,
            destination.host,
            destination.port,
            &destination.route.allowed_ports,
            timeout,
        )
        .await
        .map_err(|error| match error {
            EgressError::Blocked(_) => Failure::DestinationBlocked,
            EgressError::Timeout => Failure::Timeout,
            _ => Failure::Connection,
        })?;
    let client = ClientId::default();
    let mut connection = match destination.tls {
        Tls::Tls => {
            let stream = implicit(tcp, destination.host, roots).await?;
            AsyncSmtpConnection::connect_with_transport(Box::new(stream), &client)
                .await
                .map_err(classify)?
        }
        // There is no `none` for a tenant relay: anything but `tls` is required STARTTLS.
        Tls::StartTls | Tls::None => {
            let mut connection =
                AsyncSmtpConnection::connect_with_transport(Box::new(tcp), &client)
                    .await
                    .map_err(classify)?;
            if !connection.can_starttls() {
                connection.abort().await;
                return Err(Failure::Tls);
            }
            let parameters =
                crate::tls::parameters(roots, destination.host).map_err(|_| Failure::Tls)?;
            connection
                .starttls(parameters, &client)
                .await
                .map_err(|error| {
                    if error.status().is_some() {
                        classify(error)
                    } else {
                        Failure::Tls
                    }
                })?;
            connection
        }
    };
    if let Some(login) = login {
        if connection
            .server_info()
            .get_auth_mechanism(&MECHANISMS)
            .is_none()
        {
            connection.abort().await;
            return Err(Failure::RelayAuthRejected);
        }
        let credentials = Credentials::new(login.username.clone(), login.password.expose().clone());
        if let Err(error) = connection.auth(&MECHANISMS, &credentials).await {
            let failure = match error.status().map(u16::from) {
                Some(AUTH_REJECTED) => Failure::RelayAuthRejected,
                _ => classify(error),
            };
            connection.abort().await;
            return Err(failure);
        }
    }
    Ok(connection)
}

/// TLS from connect over `tcp`, verified against `host` with `roots`.
async fn implicit(tcp: TcpStream, host: &str, roots: &Roots) -> Result<Implicit, Failure> {
    let config = roots.client_config().map_err(|_| Failure::Tls)?;
    let name = rustls_pki_types::ServerName::try_from(host.to_owned()).map_err(|_| Failure::Tls)?;
    let stream = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
        .map_err(|_| Failure::Tls)?;
    Ok(Implicit(stream))
}

/// A TLS stream lettre reads its greeting from (lettre has no implicit TLS over a given stream).
struct Implicit(tokio_rustls::client::TlsStream<TcpStream>);

impl std::fmt::Debug for Implicit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Implicit")
    }
}

impl AsyncRead for Implicit {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl AsyncWrite for Implicit {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

impl AsyncTokioStream for Implicit {
    fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.0.get_ref().0.peer_addr()
    }
}
