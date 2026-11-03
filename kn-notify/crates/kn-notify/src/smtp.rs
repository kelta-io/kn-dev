//! Bounded SMTP transport. Relay text, credentials and rendered content never enter errors.
use crate::{
    delivery::{Failure, reserved_recipient},
    template::Rendered,
};
use kn_config::Secret;
use lettre::{
    Address, AsyncSmtpTransport, AsyncTransport as _, Message, Tokio1Executor,
    message::{
        Mailbox, MultiPart, SinglePart,
        header::{ContentType, HeaderName, HeaderValue},
    },
};
use std::time::Duration;

/// Relay TLS mode from the validated module setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tls {
    /// Explicit development/plain SMTP.
    None,
    /// Require a successful STARTTLS upgrade.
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
    /// Named credentials are not available until the credential-store slice.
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
) -> Result<Prepared, Failure> {
    if reserved_recipient(recipient.expose()) {
        return Err(Failure::ReservedRecipient);
    }
    if settings.host.is_none_or(str::is_empty) || settings.from_address.is_none_or(str::is_empty) {
        return Err(Failure::RelayNotConfigured);
    }
    if settings.credential.is_some() {
        return Err(Failure::CredentialUnavailable);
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

fn classify(error: lettre::transport::smtp::Error) -> Failure {
    if let Some(status) = error.status() {
        return Failure::smtp_status(u16::from(status));
    }
    if error.is_timeout() {
        Failure::Timeout
    } else if error.is_tls() {
        Failure::Tls
    } else if error.is_client() {
        Failure::Connection
    } else {
        Failure::Protocol
    }
}

/// Delivers one prepared message. The outer deadline also bounds DNS and async I/O which
/// individual SMTP command timeouts may not cover. Untrusted relay response text is discarded.
pub async fn send(settings: &Settings<'_>, prepared: Prepared) -> Result<String, Failure> {
    if settings.credential.is_some() {
        return Err(Failure::CredentialUnavailable);
    }
    if settings.timeout.is_zero() {
        return Err(Failure::RelayNotConfigured);
    }
    let host = settings
        .host
        .filter(|host| !host.is_empty())
        .ok_or(Failure::RelayNotConfigured)?;
    let builder = match settings.tls {
        Tls::None => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host),
        Tls::StartTls => {
            AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host).map_err(|_| Failure::Tls)?
        }
        Tls::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(host).map_err(|_| Failure::Tls)?,
    };
    let transport = builder
        .port(settings.port)
        .timeout(Some(settings.timeout))
        .build();
    tokio::time::timeout(settings.timeout, transport.send(prepared.message))
        .await
        .map_err(|_| Failure::Timeout)?
        .map_err(classify)?;
    Ok(prepared.message_id)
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
        )
        .unwrap();
        let mime = String::from_utf8(mail.message.formatted()).unwrap();
        assert!(mime.contains("Auto-Submitted: auto-generated"));
        assert!(mime.contains("Date:"));
        assert!(mime.contains("Message-ID: <00000000-0000-0000-0000-000000000000@example.com>"));
        assert!(mime.contains("multipart/alternative"));
        assert!(mime.contains("text/plain"));
        assert!(mime.contains("text/html"));
    }
    #[test]
    fn encoded_mime_limit_and_configuration_fail_before_network() {
        let recipient = Secret::new("ada@example.com".to_owned());
        let mut settings = settings();
        settings.max_bytes = 10;
        assert!(matches!(
            prepare(&settings, &recipient, &rendered(), uuid::Uuid::nil()),
            Err(Failure::TooLarge)
        ));
        settings.credential = Some("vault.named");
        assert!(matches!(
            prepare(&settings, &recipient, &rendered(), uuid::Uuid::nil()),
            Err(Failure::CredentialUnavailable)
        ));
        settings.host = None;
        assert!(matches!(
            prepare(&settings, &recipient, &rendered(), uuid::Uuid::nil()),
            Err(Failure::RelayNotConfigured)
        ));
        assert!(matches!(
            prepare(
                &settings,
                &Secret::new("ada@sub.invalid".to_owned()),
                &rendered(),
                uuid::Uuid::nil()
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
        )
        .unwrap();
        assert_eq!(send(&settings, prepared).await, Err(Failure::Timeout));
        task.await.unwrap();
    }
}
