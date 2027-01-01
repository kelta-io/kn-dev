//! Bounded SMTP transport. Relay text, credentials and rendered content never enter errors.
use crate::{
    admission::{AutoSubmitted, Headers},
    attachments::File,
    core_client,
    delivery::{Failure, reserved_recipient},
    template::Rendered,
    tls::Roots,
};
use kn_config::Secret;
use lettre::{
    Address, AsyncSmtpTransport, AsyncTransport as _, Message, Tokio1Executor,
    message::{
        Attachment, Body, Mailbox, MultiPart, SinglePart,
        header::{ContentTransferEncoding, ContentType, HeaderName, HeaderValue},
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

/// Builds and bounds the complete MIME representation before any SMTP I/O, with the default
/// headers (`Auto-Submitted: auto-generated`, the Message-ID derived from the From address).
pub fn prepare(
    settings: &Settings<'_>,
    recipient: &Secret<String>,
    rendered: &Rendered,
    message: uuid::Uuid,
    unsubscribe: Option<&str>,
) -> Result<Prepared, Failure> {
    prepare_with(
        settings,
        recipient,
        rendered,
        message,
        unsubscribe,
        &Headers::default(),
        None,
        &[],
    )
}

/// [`prepare`] with a message's stored headers (kn-dev spec p6/06 C13): `fromAddress` is the From
/// and so the envelope sender, `fromName` the display name in place of `notify.from.name`;
/// `Reply-To`, `In-Reply-To` and `References` are written when set; `Auto-Submitted` is the stored
/// value, none for `no`; `message_id` (fixed when queued) is the Message-ID, else it is derived
/// from the From domain. Every value is checked against its grammar again: a stored value outside
/// it fails `RELAY_PROTOCOL`, never a header. `files` are attached (kn-dev spec p11/05 R21): what the
/// mail itself may have, `max_bytes`, they do not use. One the text shows travels with the HTML in a
/// `multipart/related` (RFC 2387), under its content id (kn-dev spec p11/06 R17).
#[allow(clippy::too_many_arguments)]
pub fn prepare_with(
    settings: &Settings<'_>,
    recipient: &Secret<String>,
    rendered: &Rendered,
    message: uuid::Uuid,
    unsubscribe: Option<&str>,
    headers: &Headers,
    message_id: Option<&str>,
    files: &[File],
) -> Result<Prepared, Failure> {
    let from_address = headers.from_address.as_deref().or(settings.from_address);
    let from_name = headers.from_name.as_deref().or(settings.from_name);
    if reserved_recipient(recipient.expose()) {
        return Err(Failure::ReservedRecipient);
    }
    if settings.host.is_none_or(str::is_empty) || from_address.is_none_or(str::is_empty) {
        return Err(Failure::RelayNotConfigured);
    }
    if settings.timeout.is_zero() || settings.max_bytes == 0 {
        return Err(Failure::RelayNotConfigured);
    }
    let from = address(from_address.ok_or(Failure::RelayNotConfigured)?)
        .ok_or(Failure::RelayNotConfigured)?;
    let to = address(recipient.expose()).ok_or(Failure::Protocol)?;
    if rendered.subject.expose().contains(['\r', '\n'])
        || from_name.is_some_and(|name| name.contains(['\r', '\n']))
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
    let message_id = match message_id {
        Some(fixed) if crate::admission::msg_id(fixed) => fixed.to_owned(),
        Some(_) => return Err(Failure::Protocol),
        None => format!("<{message}@{}>", from.domain()),
    };
    let mut builder = Message::builder()
        .from(Mailbox::new(from_name.map(str::to_owned), from))
        .to(Mailbox::new(None, to))
        .subject(rendered.subject.expose())
        .message_id(Some(message_id.clone()));
    if let Some(reply_to) = headers.reply_to.as_deref() {
        builder = builder.reply_to(Mailbox::new(
            None,
            address(reply_to).ok_or(Failure::Protocol)?,
        ));
    }
    if let Some(in_reply_to) = headers.in_reply_to.as_deref() {
        if !crate::admission::msg_id(in_reply_to) {
            return Err(Failure::Protocol);
        }
        builder = builder.in_reply_to(in_reply_to.to_owned());
    }
    if let Some(references) = headers.references.as_deref() {
        if references.len() > 998 || !references.split(' ').all(crate::admission::msg_id) {
            return Err(Failure::Protocol);
        }
        builder = builder.references(references.to_owned());
    }
    if headers.auto_submitted != AutoSubmitted::No {
        builder = builder.raw_header(HeaderValue::new(
            HeaderName::new_from_ascii_str("Auto-Submitted"),
            headers.auto_submitted.as_str().to_owned(),
        ));
    }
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
    let (shown, beside): (Vec<&File>, Vec<&File>) =
        files.iter().partition(|file| file.shown_as.is_some());
    let html = if shown.is_empty() {
        Words::One(html)
    } else {
        let related = MultiPart::related().singlepart(html);
        Words::Many(attach(related, &shown)?)
    };
    let words = match &rendered.text {
        Some(text) => {
            let plain = SinglePart::plain(text.expose().clone());
            Words::Many(html.within(MultiPart::alternative().singlepart(plain)))
        }
        None => html,
    };
    let words = if beside.is_empty() {
        words
    } else {
        Words::Many(attach(words.within(MultiPart::mixed().build()), &beside)?)
    };
    let message = match words {
        Words::One(part) => builder.singlepart(part),
        Words::Many(parts) => builder.multipart(parts),
    }
    .map_err(|_| Failure::Protocol)?;
    let room = files.iter().fold(settings.max_bytes, |room, file| {
        room.saturating_add(encoded(file))
    });
    if message.formatted().len() > room {
        return Err(Failure::TooLarge);
    }
    Ok(Prepared {
        message,
        message_id,
    })
}

/// A mail's words so far: its HTML alone, or that with what belongs to it.
enum Words {
    One(SinglePart),
    Many(MultiPart),
}

impl Words {
    /// These as the last part of `outer`.
    fn within(self, outer: MultiPart) -> MultiPart {
        match self {
            Self::One(part) => outer.singlepart(part),
            Self::Many(parts) => outer.multipart(parts),
        }
    }
}

fn attach(to: MultiPart, files: &[&File]) -> Result<MultiPart, Failure> {
    files
        .iter()
        .try_fold(to, |to, file| part(file).map(|part| to.singlepart(part)))
}

/// `file` as a part of a mail, in base64 whatever it is, its name as RFC 2231 has it. One the text
/// shows has a content id and no name to save it by.
fn part(file: &File) -> Result<SinglePart, Failure> {
    let kind = ContentType::parse(file.media_type).map_err(|_| Failure::Protocol)?;
    let body = Body::new_with_encoding(file.bytes.clone(), ContentTransferEncoding::Base64)
        .map_err(|_| Failure::Protocol)?;
    let file = match file.shown_as {
        Some(id) => Attachment::new_inline(id.to_owned()),
        None => Attachment::new(file.name.clone()),
    };
    Ok(file.body(body, kind))
}

/// The bytes `file` may take in a mail: base64 in lines of 76, and its headers, whose name may be
/// escaped.
fn encoded(file: &File) -> usize {
    let base64 = file.bytes.len().div_ceil(3).saturating_mul(4);
    base64 + base64.div_ceil(76) * 2 + file.name.len() * 4 + 320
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
pub(crate) mod tests {
    use super::*;
    /// The MIME text a prepared message sends.
    pub(crate) fn formatted(prepared: Prepared) -> String {
        String::from_utf8(prepared.message.formatted()).unwrap()
    }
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
    /// Kn-dev spec p11/05 R21, R24: files follow the mail in `multipart/mixed`, in base64, named as
    /// RFC 2231 has it. What the mail itself may have they do not use, and it may not use theirs.
    #[test]
    fn files_are_attached() {
        let file = |name: &str, bytes: &[u8]| File {
            name: name.to_owned(),
            media_type: "text/csv; charset=utf-8",
            bytes: bytes.to_vec(),
            shown_as: None,
        };
        let prepared = |settings: &Settings<'_>, files: &[File]| {
            prepare_with(
                settings,
                &Secret::new("ada@example.com".to_owned()),
                &rendered(),
                uuid::Uuid::nil(),
                None,
                &Headers::default(),
                None,
                files,
            )
        };
        let long = vec![b'a'; 3 * settings().max_bytes];
        let files = [
            file("Umsätze nach Region.csv", b"a,b\r\n1,2\r\n"),
            file("big.csv", &long),
        ];
        let mime = formatted(prepared(&settings(), &files).unwrap());
        let mixed = mime.find("multipart/mixed").unwrap();
        assert!(
            mixed < mime.find("multipart/alternative").unwrap(),
            "{mime}"
        );
        assert_eq!(mime.matches("Content-Disposition: attachment;").count(), 2);
        assert_eq!(mime.matches("Content-Transfer-Encoding: base64").count(), 2);
        assert!(
            mime.contains("utf-8''Ums%C3%A4tze%20nach%20Region.csv"),
            "{}",
            &mime[..2000]
        );
        assert!(mime.contains("YSxiDQoxLDINCg=="), "the bytes as they are");
        let mut small = settings();
        small.max_bytes = 200;
        assert!(
            matches!(prepared(&small, &files), Err(Failure::TooLarge)),
            "the room of a file is not the mail's"
        );
    }
    /// Kn-dev spec p11/06 R17: the picture travels with the HTML that shows it, in `multipart/related`
    /// (RFC 2387) inside `multipart/alternative`, with no name; the files stay beside the words.
    #[test]
    fn a_shown_picture_is_related_to_the_html() {
        let picture = File {
            name: "Chart".to_owned(),
            media_type: "image/png",
            bytes: b"PICTURE".to_vec(),
            shown_as: Some("chart"),
        };
        let paper = File {
            name: "Won deals.pdf".to_owned(),
            media_type: "application/pdf",
            bytes: b"%PDF-1.7".to_vec(),
            shown_as: None,
        };
        let mime = |files: &[File], text: bool| {
            let mut words = rendered();
            if !text {
                words.text = None;
            }
            let mail = prepare_with(
                &settings(),
                &Secret::new("ada@example.com".to_owned()),
                &words,
                uuid::Uuid::nil(),
                None,
                &Headers::default(),
                None,
                files,
            );
            formatted(mail.unwrap())
        };
        let in_order = |mime: &str, parts: &[&str]| {
            let mut at = 0;
            for part in parts {
                let found = mime[at..].find(part);
                at += found.unwrap_or_else(|| panic!("no {part} after {at} in {mime}"));
            }
        };
        let all = mime(&[paper, picture], true);
        in_order(
            &all,
            &[
                "multipart/mixed",
                "multipart/alternative",
                "text/plain",
                "multipart/related",
                "text/html",
                "Content-ID: <chart>",
                "image/png",
                "application/pdf",
            ],
        );
        assert!(all.contains("Content-Disposition: inline"), "{all}");
        assert_eq!(all.matches("Content-Disposition: attachment;").count(), 1);
        let picture = File {
            name: "Chart".to_owned(),
            media_type: "image/png",
            bytes: b"PICTURE".to_vec(),
            shown_as: Some("chart"),
        };
        let alone = mime(&[picture], false);
        in_order(
            &alone,
            &["multipart/related", "text/html", "Content-ID: <chart>"],
        );
        assert!(!alone.contains("multipart/mixed"), "{alone}");
    }
    /// kn-dev spec p6/06 C13: a version 2 send's stored headers are written: From and its name,
    /// Reply-To, In-Reply-To, References, Auto-Submitted and the Message-ID fixed when queued;
    /// a stored value outside its grammar fails before any header is written.
    #[test]
    fn reply_headers_written() {
        let headers = Headers {
            reply_to: Some("support+r.k1@reply.example.com".to_owned()),
            from_name: Some("Example Support".to_owned()),
            from_address: Some("help@example.com".to_owned()),
            in_reply_to: Some("<CAF1x2y3@mail.example.net>".to_owned()),
            references: Some("<0a1b@mail.example.net> <CAF1x2y3@mail.example.net>".to_owned()),
            auto_submitted: AutoSubmitted::Replied,
        };
        let fixed = "<019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0b02@example.com>";
        let mail = prepare_with(
            &settings(),
            &Secret::new("ada@example.com".to_owned()),
            &rendered(),
            uuid::Uuid::nil(),
            None,
            &headers,
            Some(fixed),
            &[],
        )
        .unwrap();
        assert_eq!(mail.message_id, fixed);
        assert_eq!(
            mail.message.envelope().from().map(ToString::to_string),
            Some("help@example.com".to_owned()),
            "fromAddress is the envelope sender"
        );
        let mime = String::from_utf8(mail.message.formatted()).unwrap();
        assert!(
            mime.contains("From: \"Example Support\" <help@example.com>"),
            "{mime}"
        );
        assert!(
            mime.contains("Reply-To: support+r.k1@reply.example.com"),
            "{mime}"
        );
        assert!(
            mime.contains("In-Reply-To: <CAF1x2y3@mail.example.net>"),
            "{mime}"
        );
        assert!(
            mime.contains("References: <0a1b@mail.example.net> <CAF1x2y3@mail.example.net>"),
            "{mime}"
        );
        assert!(mime.contains("Auto-Submitted: auto-replied"), "{mime}");
        assert!(mime.contains(&format!("Message-ID: {fixed}")), "{mime}");
        assert!(
            !mime.contains("Kelta"),
            "fromName replaces notify.from.name"
        );
        // A stored value outside its grammar is never a header.
        for bad in [
            Headers {
                in_reply_to: Some("<a@b>\r\nBcc: x@example.com".to_owned()),
                ..Headers::default()
            },
            Headers {
                references: Some("<a@b>  <c@d>".to_owned()),
                ..Headers::default()
            },
            Headers {
                reply_to: Some("Ada <ada@example.com>".to_owned()),
                ..Headers::default()
            },
        ] {
            assert!(matches!(
                prepare_with(
                    &settings(),
                    &Secret::new("ada@example.com".to_owned()),
                    &rendered(),
                    uuid::Uuid::nil(),
                    None,
                    &bad,
                    None,
                    &[]
                ),
                Err(Failure::Protocol)
            ));
        }
        assert!(matches!(
            prepare_with(
                &settings(),
                &Secret::new("ada@example.com".to_owned()),
                &rendered(),
                uuid::Uuid::nil(),
                None,
                &Headers::default(),
                Some("<no-at>"),
                &[]
            ),
            Err(Failure::Protocol)
        ));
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
