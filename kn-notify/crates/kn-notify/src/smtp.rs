//! Bounded SMTP transport. Relay text, credentials and rendered content never enter errors.
use crate::{
    core_client,
    delivery::{Failure, reserved_recipient},
    template::Rendered,
    tls::Roots,
};
use kn_config::Secret;
use lettre::{
    Address, AsyncSmtpTransport, AsyncTransport as _, Message, Tokio1Executor,
    message::{
        Mailbox, MultiPart, SinglePart,
        header::{ContentType, HeaderName, HeaderValue},
    },
    transport::smtp::{
        authentication::{Credentials, Mechanism},
        client::Tls as Transport,
    },
};
use std::time::Duration;

pub mod tenant;

/// Relay TLS mode from the validated module setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tls {
    /// Explicit development/plain SMTP. A credential is never sent over it.
    None,
    /// Require a successful STARTTLS upgrade; a relay that does not offer it fails.
    StartTls,
    /// TLS from the beginning of the connection.
    Tls,
}
/// Per-attempt settings, sampled live before connecting. Deliberately not Debug.
pub struct Settings<'a> {
    /// Configured relay hostname; absence is a terminal configuration failure.
    pub host: Option<&'a str>,
    /// Relay port.
    pub port: u16,
    /// TLS policy; never silently downgraded.
    pub tls: Tls,
    /// The platform credential's name (`notify.smtp.credential`). When set, each attempt reads
    /// the credential through core's `notify.smtp` vault capability and authenticates.
    pub credential: Option<&'a str>,
    /// Sender addr-spec.
    pub from_address: Option<&'a str>,
    /// Optional sender display name.
    pub from_name: Option<&'a str>,
    /// Bounded connect and complete SMTP attempt deadline.
    pub timeout: Duration,
    /// Complete encoded MIME byte ceiling.
    pub max_bytes: usize,
}

/// An opened `smtp-login` credential, kept for one attempt or one test only. No Debug, no
/// Serialize: the password is a [`Secret`].
pub struct Login {
    /// The relay the credential is bound to; the session connects to and verifies this host.
    pub host: String,
    /// The account on the relay.
    pub username: String,
    /// The password, never logged or stored.
    pub password: Secret<String>,
}

/// Validates a single addr-spec without accepting display names or line breaks.
pub fn address(value: &str) -> Option<Address> {
    if value.len() > 254 || value.contains(['\r', '\n']) {
        return None;
    }
    value.parse().ok()
}

/// Constructed MIME plus its generated identifier; neither exposes content through Debug.
pub struct Prepared {
    message: Message,
    /// Stable identifier emitted to the relay, safe to retain as the relay-message identifier.
    pub message_id: String,
}

/// Builds and bounds the complete MIME representation before any SMTP I/O.
pub fn prepare(
    settings: &Settings<'_>,
    recipient: &Secret<String>,
    rendered: &Rendered,
    message: uuid::Uuid,
    unsubscribe: Option<&str>,
) -> Result<Prepared, Failure> {
    if reserved_recipient(recipient.expose()) {
        return Err(Failure::ReservedRecipient);
    }
    if settings.host.is_none_or(str::is_empty) || settings.from_address.is_none_or(str::is_empty) {
        return Err(Failure::RelayNotConfigured);
    }
    if settings.timeout.is_zero() || settings.max_bytes == 0 {
        return Err(Failure::RelayNotConfigured);
    }
    let from = address(settings.from_address.ok_or(Failure::RelayNotConfigured)?)
        .ok_or(Failure::RelayNotConfigured)?;
    let to = address(recipient.expose()).ok_or(Failure::Protocol)?;
    if rendered.subject.expose().contains(['\r', '\n'])
        || settings
            .from_name
            .is_some_and(|name| name.contains(['\r', '\n']))
    {
        return Err(Failure::Protocol);
    }
    let source_bytes = rendered
        .subject
        .expose()
        .len()
        .saturating_add(rendered.html.expose().len())
        .saturating_add(rendered.text.as_ref().map_or(0, |text| text.expose().len()));
    if source_bytes > settings.max_bytes {
        return Err(Failure::TooLarge);
    }
    let message_id = format!("<{message}@{}>", from.domain());
    let builder = Message::builder()
        .from(Mailbox::new(settings.from_name.map(str::to_owned), from))
        .to(Mailbox::new(None, to))
        .subject(rendered.subject.expose())
        .message_id(Some(message_id.clone()))
        .raw_header(HeaderValue::new(
            HeaderName::new_from_ascii_str("Auto-Submitted"),
            "auto-generated".to_owned(),
        ));
    // Bulk mail's one-click unsubscribe (kn-dev spec p5/13 C6, RFC 8058). The URL is built by
    // `delivery::unsubscribe_link` from a base URL and a base64url token.
    let builder = match unsubscribe {
        Some(url) => {
            if url.contains(['\r', '\n', '<', '>']) {
                return Err(Failure::Protocol);
            }
            builder
                .raw_header(HeaderValue::new(
                    HeaderName::new_from_ascii_str("List-Unsubscribe"),
                    format!("<{url}>"),
                ))
                .raw_header(HeaderValue::new(
                    HeaderName::new_from_ascii_str("List-Unsubscribe-Post"),
                    "List-Unsubscribe=One-Click".to_owned(),
                ))
        }
        None => builder,
    };
    let html = SinglePart::builder()
        .header(ContentType::TEXT_HTML)
        .body(rendered.html.expose().clone());
    let message = if let Some(text) = &rendered.text {
        builder.multipart(
            MultiPart::alternative()
                .singlepart(SinglePart::plain(text.expose().clone()))
                .singlepart(html),
        )
    } else {
        builder.singlepart(html)
    }
    .map_err(|_| Failure::Protocol)?;
    if message.formatted().len() > settings.max_bytes {
        return Err(Failure::TooLarge);
    }
    Ok(Prepared {
        message,
        message_id,
    })
}

/// The lettre text of a Required STARTTLS refused because the relay does not offer it. lettre's
/// own static message, never relay text.
const STARTTLS_MISSING: &str = "STARTTLS is not supported on this server";

/// A TLS failure anywhere in the chain: lettre reports a failed rustls handshake as a connection
/// error wrapping an `io::Error` that holds the `rustls::Error`.
fn tls_failure(error: &lettre::transport::smtp::Error) -> bool {
    use std::error::Error as _;
    if error.is_tls() {
        return true;
    }
    let mut source = error.source();
    while let Some(current) = source {
        if current.is::<rustls::Error>()
            || current
                .downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::get_ref)
                .is_some_and(|inner| inner.is::<rustls::Error>())
        {
            return true;
        }
        if error.is_client() && current.to_string() == STARTTLS_MISSING {
            return true;
        }
        source = current.source();
    }
    false
}

fn classify(error: lettre::transport::smtp::Error) -> Failure {
    if let Some(status) = error.status() {
        return Failure::smtp_status(u16::from(status));
    }
    if error.is_timeout() {
        Failure::Timeout
    } else if tls_failure(&error) {
        Failure::Tls
    } else if error.is_client() || error.is_response() {
        Failure::Protocol
    } else {
        Failure::Connection
    }
}

/// One verified session's transport. A credential requires STARTTLS or TLS: with `Tls::None` the
/// call refuses before any connection, so a password never crosses a plaintext session.
fn transport(
    host: &str,
    port: u16,
    tls: Tls,
    timeout: Duration,
    roots: &Roots,
    login: Option<&Login>,
) -> Result<AsyncSmtpTransport<Tokio1Executor>, Failure> {
    if host.is_empty() {
        return Err(Failure::RelayNotConfigured);
    }
    let builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host);
    let builder = match tls {
        Tls::None if login.is_some() => return Err(Failure::CredentialNeedsTls),
        Tls::None => builder,
        Tls::StartTls => builder.tls(Transport::Required(
            crate::tls::parameters(roots, host).map_err(|_| Failure::Tls)?,
        )),
        Tls::Tls => builder.tls(Transport::Wrapper(
            crate::tls::parameters(roots, host).map_err(|_| Failure::Tls)?,
        )),
    };
    let builder = match login {
        Some(login) => builder
            .credentials(Credentials::new(
                login.username.clone(),
                login.password.expose().clone(),
            ))
            .authentication(vec![Mechanism::Plain, Mechanism::Login]),
        None => builder,
    };
    Ok(builder.port(port).timeout(Some(timeout)).build())
}

/// Delivers one prepared message. The outer deadline also bounds DNS and async I/O which
/// individual SMTP command timeouts may not cover. Untrusted relay response text is discarded.
/// With a `login`, the session connects to the credential's host and authenticates there.
pub async fn send(
    settings: &Settings<'_>,
    roots: &Roots,
    login: Option<&Login>,
    prepared: Prepared,
) -> Result<String, Failure> {
    if settings.timeout.is_zero() {
        return Err(Failure::RelayNotConfigured);
    }
    let host = match login {
        Some(login) => login.host.as_str(),
        None => settings
            .host
            .filter(|host| !host.is_empty())
            .ok_or(Failure::RelayNotConfigured)?,
    };
    let transport = transport(
        host,
        settings.port,
        settings.tls,
        settings.timeout,
        roots,
        login,
    )?;
    tokio::time::timeout(settings.timeout, transport.send(prepared.message))
        .await
        .map_err(|_| Failure::Timeout)?
        .map_err(classify)?;
    Ok(prepared.message_id)
}

/// One delivery attempt: with `notify.smtp.credential` set, read the credential through core's
/// `notify.smtp` capability (bounded by `core_timeout`), then send. The opened secret lives only
/// for this attempt. A credential over `Tls::None` fails before core is asked.
pub async fn attempt(
    settings: &Settings<'_>,
    roots: &Roots,
    core: &core_client::Client,
    core_timeout: Duration,
    prepared: Prepared,
) -> Result<String, Failure> {
    let login = match settings.credential {
        None => None,
        Some(_) if settings.tls == Tls::None => return Err(Failure::CredentialNeedsTls),
        Some(_) => Some(
            core.smtp_login(core_timeout)
                .await
                .map_err(|error| match error {
                    core_client::VaultError::Unavailable => Failure::VaultUnavailable,
                    core_client::VaultError::Refused(refusal) => refusal.failure(),
                })?,
        ),
    };
    send(settings, roots, login.as_ref(), prepared).await
}

/// One attempt through the relay in effect (kn-dev spec p5/12 C3): the tenant relay when
/// `relay` is one, through kn-egress (`egress` `None` fails `TLS_FAILED`), else the platform
/// relay. A tenant relay's failure is its own: there is no fallback.
#[allow(clippy::too_many_arguments)]
pub async fn deliver(
    relay: &crate::settings::Relay,
    tenant: uuid::Uuid,
    egress: Option<&kn_egress::Egress>,
    roots: &Roots,
    core: &core_client::Client,
    core_timeout: Duration,
    prepared: Prepared,
) -> Result<String, Failure> {
    let settings = relay.settings();
    match relay.tenant() {
        None => attempt(&settings, roots, core, core_timeout, prepared).await,
        Some(route) => {
            let egress = egress.ok_or(Failure::Tls)?;
            tenant::attempt(
                &settings,
                route,
                tenant,
                egress,
                roots,
                core,
                core_timeout,
                prepared,
            )
            .await
        }
    }
}

/// Connects, upgrades, authenticates and quits, within `timeout` (the credential test, spec
/// p3/05 C17). Only categorized failures come back.
pub async fn verify(
    port: u16,
    tls: Tls,
    timeout: Duration,
    roots: &Roots,
    login: &Login,
) -> Result<(), Failure> {
    if timeout.is_zero() {
        return Err(Failure::Timeout);
    }
    let transport = transport(&login.host, port, tls, timeout, roots, Some(login))?;
    match tokio::time::timeout(timeout, transport.test_connection()).await {
        Err(_) => Err(Failure::Timeout),
        Ok(Err(error)) => Err(classify(error)),
        Ok(Ok(true)) => Ok(()),
        Ok(Ok(false)) => Err(Failure::Protocol),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    fn settings() -> Settings<'static> {
        Settings {
            host: Some("127.0.0.1"),
            port: 1025,
            tls: Tls::None,
            credential: None,
            from_address: Some("sender@example.com"),
            from_name: Some("Kelta"),
            timeout: Duration::from_secs(1),
            max_bytes: 1_048_576,
        }
    }
    fn rendered() -> Rendered {
        Rendered {
            subject: Secret::new("Welcome".to_owned()),
            html: Secret::new("<p>SECRET-LINK</p>".to_owned()),
            text: Some(Secret::new("SECRET-LINK".to_owned())),
        }
    }
    #[test]
    fn mime_has_required_headers_and_alternative_parts() {
        let mail = prepare(
            &settings(),
            &Secret::new("ada@example.com".to_owned()),
            &rendered(),
            uuid::Uuid::nil(),
            None,
        )
        .unwrap();
        let mime = String::from_utf8(mail.message.formatted()).unwrap();
        assert!(mime.contains("Auto-Submitted: auto-generated"));
        assert!(mime.contains("Date:"));
        assert!(mime.contains("Message-ID: <00000000-0000-0000-0000-000000000000@example.com>"));
        assert!(mime.contains("multipart/alternative"));
        assert!(mime.contains("text/plain"));
        assert!(mime.contains("text/html"));
        assert!(!mime.contains("List-Unsubscribe"));
    }
    #[test]
    fn bulk_mail_carries_one_click_unsubscribe() {
        let link = "https://kelta.example.com/acme/notify/unsubscribe?t=abc_-";
        let mail = prepare(
            &settings(),
            &Secret::new("ada@example.com".to_owned()),
            &rendered(),
            uuid::Uuid::nil(),
            Some(link),
        )
        .unwrap();
        let mime = String::from_utf8(mail.message.formatted()).unwrap();
        assert!(mime.contains(&format!("List-Unsubscribe: <{link}>")));
        assert!(mime.contains("List-Unsubscribe-Post: List-Unsubscribe=One-Click"));
        for bad in [
            "https://x.example.com/\r\nBcc: y",
            "https://x.example.com/>",
        ] {
            assert!(matches!(
                prepare(
                    &settings(),
                    &Secret::new("ada@example.com".to_owned()),
                    &rendered(),
                    uuid::Uuid::nil(),
                    Some(bad)
                ),
                Err(Failure::Protocol)
            ));
        }
    }
    #[test]
    fn encoded_mime_limit_and_configuration_fail_before_network() {
        let recipient = Secret::new("ada@example.com".to_owned());
        let mut settings = settings();
        settings.max_bytes = 10;
        assert!(matches!(
            prepare(&settings, &recipient, &rendered(), uuid::Uuid::nil(), None),
            Err(Failure::TooLarge)
        ));
        settings.host = None;
        assert!(matches!(
            prepare(&settings, &recipient, &rendered(), uuid::Uuid::nil(), None),
            Err(Failure::RelayNotConfigured)
        ));
        assert!(matches!(
            prepare(
                &settings,
                &Secret::new("ada@sub.invalid".to_owned()),
                &rendered(),
                uuid::Uuid::nil(),
                None
            ),
            Err(Failure::ReservedRecipient)
        ));
        assert!(address("Ada <ada@example.com>").is_none());
        assert!(address("ada@example.com\r\nBcc:x@example.com").is_none());
    }
    #[tokio::test]
    async fn unresponsive_relay_is_bounded_by_complete_attempt_deadline() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut settings = settings();
        settings.port = listener.local_addr().unwrap().port();
        settings.timeout = Duration::from_millis(20);
        let task = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
            drop(socket);
        });
        let prepared = prepare(
            &settings,
            &Secret::new("ada@example.com".to_owned()),
            &rendered(),
            uuid::Uuid::nil(),
            None,
        )
        .unwrap();
        assert_eq!(
            send(&settings, &Roots::webpki(), None, prepared).await,
            Err(Failure::Timeout)
        );
        task.await.unwrap();
    }
}
