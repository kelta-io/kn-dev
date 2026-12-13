//! SMTP authentication through the vault (kn-dev spec p3/05 C14, C20; §6 R10, C14, C20): a local
//! relay with STARTTLS, implicit TLS and AUTH, and a stand-in for core's `notify.smtp`
//! capability.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use crate::{
    smtp::{self, Settings, Tls},
    store,
    template::Rendered,
    test_smtp::{Accept, CA, Core, Mode, Relay, Vault},
    tls::Roots,
};
use kn_config::Secret;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

const CORE_TIMEOUT: Duration = Duration::from_secs(2);

fn settings(port: u16, tls: Tls, credential: bool) -> Settings<'static> {
    Settings {
        host: Some("localhost"),
        port,
        tls,
        credential: credential.then_some("relay-login"),
        from_address: Some("sender@example.com"),
        from_name: None,
        timeout: Duration::from_secs(5),
        max_bytes: 1_048_576,
    }
}
fn prepared(settings: &Settings<'_>) -> smtp::Prepared {
    let rendered = Rendered {
        subject: Secret::new("Welcome".to_owned()),
        html: Secret::new("<p>Hello</p>".to_owned()),
        text: Some(Secret::new("Hello".to_owned())),
    };
    smtp::prepare(
        settings,
        &Secret::new("ada@example.com".to_owned()),
        &rendered,
        uuid::Uuid::now_v7(),
        None,
    )
    .unwrap()
}
fn trusted() -> Roots {
    Roots::with_extra_pem(CA).unwrap()
}
fn login(password: &'static str) -> Vault {
    Vault::Login {
        host: "localhost",
        username: "kelta",
        password,
    }
}

#[tokio::test]
async fn smtp_auth_uses_the_vault_credential() {
    // Required STARTTLS, AUTH PLAIN offered first.
    let relay = Relay::start(
        Mode::Plain { starttls: true },
        "PLAIN LOGIN",
        Accept::Password("pw-1"),
    )
    .await;
    let core = Core::start(login("pw-1")).await;
    let settings = settings(relay.port, Tls::StartTls, true);
    let sent = smtp::attempt(
        &settings,
        &trusted(),
        &core.client,
        CORE_TIMEOUT,
        prepared(&settings),
    )
    .await;
    assert!(sent.is_ok(), "{sent:?}");
    let session = relay.sessions(1).await.remove(0);
    assert!(session.encrypted && session.delivered && session.quit);
    assert_eq!(session.mechanism.as_deref(), Some("PLAIN"));
    assert_eq!(session.login, Some(("kelta".to_owned(), "pw-1".to_owned())));
    assert_eq!(core.reads(), 1);

    // Implicit TLS with only AUTH LOGIN offered.
    let relay = Relay::start(Mode::Implicit, "LOGIN", Accept::Password("pw-1")).await;
    let settings = self::settings(relay.port, Tls::Tls, true);
    let sent = smtp::attempt(
        &settings,
        &trusted(),
        &core.client,
        CORE_TIMEOUT,
        prepared(&settings),
    )
    .await;
    assert!(sent.is_ok(), "{sent:?}");
    let session = relay.sessions(1).await.remove(0);
    assert!(session.encrypted && session.delivered);
    assert_eq!(session.mechanism.as_deref(), Some("LOGIN"));
    assert_eq!(session.login, Some(("kelta".to_owned(), "pw-1".to_owned())));
    assert_eq!(core.reads(), 2);

    // A wrong password is the relay's permanent 535; no reply text is kept.
    let relay = Relay::start(
        Mode::Plain { starttls: true },
        "PLAIN",
        Accept::Password("other"),
    )
    .await;
    let settings = self::settings(relay.port, Tls::StartTls, true);
    let failure = smtp::attempt(
        &settings,
        &trusted(),
        &core.client,
        CORE_TIMEOUT,
        prepared(&settings),
    )
    .await
    .unwrap_err();
    assert_eq!(failure, Failure::RelayRejected(535));
    assert!(!failure.retryable());
    assert!(!failure.diagnostic().contains("SECRET-REPLY"));
    assert!(!relay.sessions(1).await[0].delivered);
}

#[tokio::test]
async fn tls_none_never_sends_auth() {
    let relay = Relay::start(Mode::Plain { starttls: false }, "PLAIN LOGIN", Accept::Any).await;
    let core = Core::start(login("pw-1")).await;
    let settings = settings(relay.port, Tls::None, true);
    let failure = smtp::attempt(
        &settings,
        &trusted(),
        &core.client,
        CORE_TIMEOUT,
        prepared(&settings),
    )
    .await
    .unwrap_err();
    assert_eq!(failure, Failure::CredentialNeedsTls);
    assert_eq!(
        after_failure(failure, 1, 5, 60),
        AfterFailure::Failed(Failure::CredentialNeedsTls)
    );
    assert!(failure.diagnostic().starts_with("CREDENTIAL_NEEDS_TLS: "));
    // The secret is never opened and the relay never sees a connection.
    assert_eq!(core.reads(), 0);
    assert!(relay.settled().await.is_empty());
    // Plaintext without a credential still delivers (the development sink), without AUTH.
    let settings = self::settings(relay.port, Tls::None, false);
    let sent = smtp::attempt(
        &settings,
        &trusted(),
        &core.client,
        CORE_TIMEOUT,
        prepared(&settings),
    )
    .await;
    assert!(sent.is_ok(), "{sent:?}");
    let session = relay.sessions(1).await.remove(0);
    assert!(session.delivered && !session.auth_attempted && !session.encrypted);
    assert_eq!(core.reads(), 0);
}

#[tokio::test]
async fn starttls_not_offered_fails() {
    let relay = Relay::start(Mode::Plain { starttls: false }, "PLAIN LOGIN", Accept::Any).await;
    let core = Core::start(login("pw-1")).await;
    for credential in [true, false] {
        let settings = settings(relay.port, Tls::StartTls, credential);
        let failure = smtp::attempt(
            &settings,
            &trusted(),
            &core.client,
            CORE_TIMEOUT,
            prepared(&settings),
        )
        .await
        .unwrap_err();
        assert_eq!(failure, Failure::Tls, "never a plaintext fallback");
    }
    let sessions = relay.sessions(2).await;
    assert!(
        sessions
            .iter()
            .all(|session| !session.auth_attempted && !session.delivered)
    );
}

#[tokio::test]
async fn a_bad_certificate_fails() {
    let relay = Relay::start(Mode::Plain { starttls: true }, "PLAIN LOGIN", Accept::Any).await;
    let core = Core::start(login("pw-1")).await;
    // The relay's CA is not among the webpki roots.
    let settings = settings(relay.port, Tls::StartTls, true);
    let failure = smtp::attempt(
        &settings,
        &Roots::webpki(),
        &core.client,
        CORE_TIMEOUT,
        prepared(&settings),
    )
    .await
    .unwrap_err();
    assert_eq!(failure, Failure::Tls);
    // A trusted certificate for another name: the credential's host is what is verified.
    core.answer(Vault::Login {
        host: "127.0.0.1",
        username: "kelta",
        password: "pw-1",
    });
    let failure = smtp::attempt(
        &settings,
        &trusted(),
        &core.client,
        CORE_TIMEOUT,
        prepared(&settings),
    )
    .await
    .unwrap_err();
    assert_eq!(failure, Failure::Tls);
    // Implicit TLS verifies the same way.
    let implicit = Relay::start(Mode::Implicit, "PLAIN", Accept::Any).await;
    let settings = self::settings(implicit.port, Tls::Tls, false);
    let failure = smtp::attempt(
        &settings,
        &Roots::webpki(),
        &core.client,
        CORE_TIMEOUT,
        prepared(&settings),
    )
    .await
    .unwrap_err();
    assert_eq!(failure, Failure::Tls);
    let mut sessions = relay.sessions(2).await;
    sessions.extend(implicit.settled().await);
    assert!(
        sessions
            .iter()
            .all(|session| !session.auth_attempted && !session.delivered)
    );
}

/// Claims `id`, runs one attempt and records its failure as the worker does.
async fn attempt_and_record(
    stack: &store::tests::Stack,
    id: uuid::Uuid,
    settings: &Settings<'_>,
    core: &Core,
    core_timeout: Duration,
) -> (Failure, Option<AfterFailure>) {
    let scope = store::scope(stack.a.id());
    let mut tx = stack
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let store::Claim::Send(attempt) = store::claim(&mut tx, id, Duration::from_secs(60), 5)
        .await
        .unwrap()
    else {
        panic!("claim");
    };
    tx.commit().await.unwrap();
    let prepared = smtp::prepare(
        settings,
        &attempt.recipient,
        &attempt.rendered,
        attempt.id,
        None,
    )
    .unwrap();
    let failure = smtp::attempt(settings, &trusted(), &core.client, core_timeout, prepared)
        .await
        .unwrap_err();
    let mut tx = stack
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let outcome = store::failed(
        &mut tx,
        attempt.id,
        attempt.fence,
        failure,
        5,
        Duration::from_secs(60),
        "platform",
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    (failure, outcome)
}

async fn row(stack: &store::tests::Stack, id: uuid::Uuid) -> (String, Option<String>, bool) {
    let mut admin = stack.tdb.admin().await;
    sqlx::query_as(
        "SELECT status,last_error,body_html IS NOT NULL FROM notify.email_message WHERE id=$1",
    )
    .bind(id)
    .fetch_one(&mut admin)
    .await
    .unwrap()
}

#[sqlx::test(migrations = false)]
async fn a_core_timeout_is_transient(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = store::tests::setup(pool, connect).await;
    let relay = Relay::start(Mode::Plain { starttls: true }, "PLAIN", Accept::Any).await;
    let core = Core::start(Vault::Hang).await;
    let settings = settings(relay.port, Tls::StartTls, true);
    let id = store::tests::add(&stack, &stack.a, "api", None).await;
    let started = std::time::Instant::now();
    let (failure, outcome) =
        attempt_and_record(&stack, id, &settings, &core, Duration::from_millis(200)).await;
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the core call is bounded"
    );
    assert_eq!(failure, Failure::VaultUnavailable);
    assert_eq!(outcome, Some(AfterFailure::Retry(Duration::from_secs(60))));
    let (status, error, bodies) = row(&stack, id).await;
    assert_eq!(status, "QUEUED");
    assert!(bodies, "a retried message keeps its parts");
    assert_eq!(
        error.as_deref(),
        Some("CREDENTIAL_UNAVAILABLE: The vault did not answer; the attempt is retried")
    );
    // A 5xx from core is transient too.
    core.answer(Vault::Status(503));
    let id = store::tests::add(&stack, &stack.a, "api", Some("second")).await;
    let (failure, outcome) = attempt_and_record(&stack, id, &settings, &core, CORE_TIMEOUT).await;
    assert_eq!(failure, Failure::VaultUnavailable);
    assert!(matches!(outcome, Some(AfterFailure::Retry(_))));
    assert_eq!(row(&stack, id).await.0, "QUEUED");
    assert!(
        relay.settled().await.is_empty(),
        "no SMTP without the secret"
    );
    stack.db.close().await;
}

#[sqlx::test(migrations = false)]
async fn a_refusal_is_permanent_with_its_code(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = store::tests::setup(pool, connect).await;
    let relay = Relay::start(Mode::Plain { starttls: true }, "PLAIN", Accept::Any).await;
    let core = Core::start(Vault::Refuse("CREDENTIAL_UNAVAILABLE")).await;
    let settings = settings(relay.port, Tls::StartTls, true);
    for (index, (code, expected)) in [
        ("CREDENTIAL_UNAVAILABLE", Failure::CredentialUnavailable),
        ("CREDENTIAL_NEEDS_TLS", Failure::CredentialNeedsTls),
        (
            "CREDENTIAL_BINDING_MISMATCH",
            Failure::CredentialBindingMismatch,
        ),
        ("SOMETHING_NEW", Failure::CredentialUnavailable),
    ]
    .into_iter()
    .enumerate()
    {
        core.answer(Vault::Refuse(code));
        let key = format!("refusal-{index}");
        let id = store::tests::add(&stack, &stack.a, "api", Some(&key)).await;
        let (failure, outcome) =
            attempt_and_record(&stack, id, &settings, &core, CORE_TIMEOUT).await;
        assert_eq!(failure, expected);
        assert_eq!(outcome, Some(AfterFailure::Failed(expected)));
        let (status, error, bodies) = row(&stack, id).await;
        assert_eq!(status, "FAILED");
        assert!(!bodies, "a terminal message clears its parts");
        let error = error.unwrap();
        assert!(error.starts_with(&format!("{}: ", expected.code())));
        assert!(!error.contains('@') && !error.contains("relay-login"));
    }
    assert!(
        relay.settled().await.is_empty(),
        "no SMTP without the secret"
    );
    stack.db.close().await;
}

#[tokio::test]
async fn a_rotated_secret_is_used_on_the_next_attempt() {
    let relay = Relay::start(Mode::Plain { starttls: true }, "PLAIN", Accept::Any).await;
    let core = Core::start(login("pw-1")).await;
    let settings = settings(relay.port, Tls::StartTls, true);
    for password in ["pw-1", "pw-2"] {
        core.answer(login(password));
        let sent = smtp::attempt(
            &settings,
            &trusted(),
            &core.client,
            CORE_TIMEOUT,
            prepared(&settings),
        )
        .await;
        assert!(sent.is_ok(), "{sent:?}");
    }
    let sessions = relay.sessions(2).await;
    let mut passwords: Vec<_> = sessions
        .iter()
        .map(|session| session.login.clone().unwrap().1)
        .collect();
    passwords.sort();
    assert_eq!(passwords, ["pw-1", "pw-2"]);
    assert_eq!(
        core.reads(),
        2,
        "each attempt reads the credential; nothing is cached"
    );
}

// Kn-dev spec p5/12: a tenant's own relay, reached through kn-egress, always TLS.

use crate::settings::{Relay as RelayValues, Values};
use serde_json::{Value, json};

const TENANT: uuid::Uuid = uuid::Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0042);

/// A tenant's values: its relay on `host:port` with `tls`, `notify.relay.allowed-ports` `[port]`,
/// and a platform relay on `platform_port`.
fn tenant_values(
    host: Option<&str>,
    port: u16,
    tls: &str,
    credential: bool,
    platform_port: u16,
) -> Values {
    let mut tenant: Vec<(&str, Value)> = vec![
        ("notify.relay.port", json!(port)),
        ("notify.relay.tls", json!(tls)),
        ("notify.relay.from-address", json!("mail@example.com")),
    ];
    if let Some(host) = host {
        tenant.push(("notify.relay.host", json!(host)));
    }
    if credential {
        tenant.push(("notify.relay.credential", json!("relay-login")));
    }
    Values::testing(
        crate::test_smtp::egress_definitions(),
        &[
            ("notify.relay.allowed-ports", json!([port])),
            ("notify.smtp.host", json!("localhost")),
            ("notify.smtp.port", json!(platform_port)),
            ("notify.smtp.tls", json!("none")),
            ("notify.from.address", json!("platform@example.com")),
        ],
        &tenant,
    )
}

fn egress() -> kn_egress::Egress {
    kn_egress::Egress::new(&trusted()).unwrap()
}

/// One attempt through the relay in effect of `values`.
async fn deliver(
    values: &Values,
    roots: &Roots,
    core: &Core,
    core_timeout: Duration,
) -> Result<String, Failure> {
    let relay: RelayValues = values.relay();
    let prepared = smtp::prepare(
        &relay.settings(),
        &Secret::new("ada@example.com".to_owned()),
        &Rendered {
            subject: Secret::new("Welcome".to_owned()),
            html: Secret::new("<p>Hello</p>".to_owned()),
            text: None,
        },
        uuid::Uuid::now_v7(),
        None,
    )?;
    smtp::deliver(
        &relay,
        TENANT,
        Some(&egress()),
        roots,
        &core.client,
        core_timeout,
        prepared,
    )
    .await
}

/// C4: `starttls` is required STARTTLS: a relay that does not offer it fails `TLS_FAILED` before
/// any AUTH or message; one that does is encrypted before AUTH.
#[tokio::test]
async fn tenant_relay_requires_starttls() {
    let core = Core::start(login("pw-1")).await;
    let plain = Relay::start(Mode::Plain { starttls: false }, "PLAIN LOGIN", Accept::Any).await;
    for credential in [true, false] {
        let values = tenant_values(Some("localhost"), plain.port, "starttls", credential, 1);
        assert_eq!(
            deliver(&values, &trusted(), &core, CORE_TIMEOUT).await,
            Err(Failure::Tls)
        );
    }
    assert!(
        plain
            .sessions(2)
            .await
            .iter()
            .all(|s| !s.auth_attempted && !s.delivered)
    );
    let relay = Relay::start(
        Mode::Plain { starttls: true },
        "PLAIN LOGIN",
        Accept::Password("pw-1"),
    )
    .await;
    let values = tenant_values(Some("localhost"), relay.port, "starttls", true, 1);
    let sent = deliver(&values, &trusted(), &core, CORE_TIMEOUT).await;
    assert!(sent.is_ok(), "{sent:?}");
    let session = relay.sessions(1).await.remove(0);
    assert!(session.encrypted && session.delivered && session.quit);
    assert_eq!(session.login, Some(("kelta".to_owned(), "pw-1".to_owned())));
    assert!(core.relay_reads().iter().all(|tenant| *tenant == TENANT));
    assert_eq!(core.reads(), 0, "a tenant relay never reads notify.smtp");
}

/// C4: `tls` is TLS from connect.
#[tokio::test]
async fn tenant_relay_tls_from_connect() {
    let core = Core::start(login("pw-1")).await;
    let relay = Relay::start(Mode::Implicit, "LOGIN", Accept::Password("pw-1")).await;
    let values = tenant_values(Some("localhost"), relay.port, "tls", true, 1);
    let sent = deliver(&values, &trusted(), &core, CORE_TIMEOUT).await;
    assert!(sent.is_ok(), "{sent:?}");
    let session = relay.sessions(1).await.remove(0);
    assert!(session.encrypted && session.delivered);
    assert_eq!(session.mechanism.as_deref(), Some("LOGIN"));
    assert_eq!(core.relay_reads(), [TENANT]);
}

/// C4: the certificate is verified against `notify.relay.host`, with the webpki roots plus the
/// extra CA file only.
#[tokio::test]
async fn tenant_relay_verifies_the_certificate_against_the_host() {
    let core = Core::start(login("pw-1")).await;
    let starttls = Relay::start(Mode::Plain { starttls: true }, "PLAIN", Accept::Any).await;
    let implicit = Relay::start(Mode::Implicit, "PLAIN", Accept::Any).await;
    for (port, tls) in [(starttls.port, "starttls"), (implicit.port, "tls")] {
        // The relay's CA is not among the webpki roots.
        let values = tenant_values(Some("localhost"), port, tls, false, 1);
        assert_eq!(
            deliver(&values, &Roots::webpki(), &core, CORE_TIMEOUT).await,
            Err(Failure::Tls),
            "{tls}"
        );
        // A trusted certificate for another name: `localhost` is not `127.0.0.1`.
        let values = tenant_values(Some("127.0.0.1"), port, tls, false, 1);
        assert_eq!(
            deliver(&values, &trusted(), &core, CORE_TIMEOUT).await,
            Err(Failure::Tls),
            "{tls}"
        );
    }
    let mut sessions = starttls.settled().await;
    sessions.extend(implicit.settled().await);
    assert!(sessions.iter().all(|s| !s.auth_attempted && !s.delivered));
}

/// C3, D5: the relay in effect follows the tenant's values at each attempt: with
/// `notify.relay.host` set it is the tenant's, with its From address; unset, the platform's.
#[tokio::test]
async fn relay_is_chosen_per_attempt() {
    let core = Core::start(login("pw-1")).await;
    let tenant = Relay::start(Mode::Plain { starttls: true }, "PLAIN", Accept::Any).await;
    let platform = Relay::start(Mode::Plain { starttls: false }, "PLAIN", Accept::Any).await;
    let with = tenant_values(
        Some("localhost"),
        tenant.port,
        "starttls",
        false,
        platform.port,
    );
    let relay = with.relay();
    assert_eq!(relay.kind(), "tenant");
    assert_eq!(relay.settings().from_address, Some("mail@example.com"));
    assert!(
        deliver(&with, &trusted(), &core, CORE_TIMEOUT)
            .await
            .is_ok()
    );
    let without = tenant_values(None, tenant.port, "starttls", false, platform.port);
    let relay = without.relay();
    assert_eq!(relay.kind(), "platform");
    assert_eq!(relay.settings().from_address, Some("platform@example.com"));
    assert!(
        deliver(&without, &trusted(), &core, CORE_TIMEOUT)
            .await
            .is_ok()
    );
    assert!(tenant.sessions(1).await[0].delivered);
    assert!(platform.sessions(1).await[0].delivered);
}

/// C3, C5, C8: a tenant relay that fails, fails with its code: an unreachable relay, a port
/// outside `notify.relay.allowed-ports`, a denied address or no From address never reach the
/// platform relay.
#[tokio::test]
async fn a_tenant_relay_failure_never_uses_the_platform_relay() {
    let core = Core::start(login("pw-1")).await;
    let platform = Relay::start(Mode::Plain { starttls: false }, "PLAIN", Accept::Any).await;
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let values = tenant_values(Some("127.0.0.1"), port, "starttls", false, platform.port);
    let failure = deliver(&values, &trusted(), &core, CORE_TIMEOUT)
        .await
        .unwrap_err();
    assert_eq!(failure, Failure::Connection);
    assert!(failure.retryable());
    // The port outside the allowed ports: before the vault or a connection.
    let blocked = Values::testing(
        crate::test_smtp::egress_definitions(),
        &[
            ("notify.relay.allowed-ports", json!([587])),
            ("notify.smtp.host", json!("localhost")),
            ("notify.smtp.port", json!(platform.port)),
            ("notify.smtp.tls", json!("none")),
            ("notify.from.address", json!("platform@example.com")),
        ],
        &[
            ("notify.relay.host", json!("localhost")),
            ("notify.relay.port", json!(port)),
            ("notify.relay.credential", json!("relay-login")),
            ("notify.relay.from-address", json!("mail@example.com")),
        ],
    );
    let failure = deliver(&blocked, &trusted(), &core, CORE_TIMEOUT)
        .await
        .unwrap_err();
    assert_eq!(failure, Failure::DestinationBlocked);
    assert!(!failure.retryable());
    assert!(
        core.relay_reads().is_empty(),
        "no secret for a blocked destination"
    );
    // A denied address (kn-egress, C6).
    let relay = Relay::start(Mode::Plain { starttls: true }, "PLAIN", Accept::Any).await;
    let denied = Values::testing(
        crate::test_smtp::egress_definitions(),
        &[
            ("notify.relay.allowed-ports", json!([relay.port])),
            ("net.egress.denied-cidrs", json!(["127.0.0.0/8", "::1/128"])),
        ],
        &[
            ("notify.relay.host", json!("localhost")),
            ("notify.relay.port", json!(relay.port)),
            ("notify.relay.from-address", json!("mail@example.com")),
        ],
    );
    assert_eq!(
        deliver(&denied, &trusted(), &core, CORE_TIMEOUT).await,
        Err(Failure::DestinationBlocked)
    );
    // No From address: RELAY_NOT_CONFIGURED, never the platform's address.
    let no_from = Values::testing(
        crate::test_smtp::egress_definitions(),
        &[
            ("notify.from.address", json!("platform@example.com")),
            ("notify.smtp.host", json!("localhost")),
        ],
        &[("notify.relay.host", json!("localhost"))],
    );
    assert_eq!(
        deliver(&no_from, &trusted(), &core, CORE_TIMEOUT).await,
        Err(Failure::RelayNotConfigured)
    );
    assert!(relay.settled().await.is_empty());
    assert!(
        platform.settled().await.is_empty(),
        "the platform relay is never used"
    );
}

/// C7, C8: a core timeout or `5xx` on the `notify.relay` read is transient
/// `CREDENTIAL_UNAVAILABLE`, and nothing reaches the relay.
#[tokio::test]
async fn a_core_timeout_on_the_relay_read_is_transient() {
    let relay = Relay::start(Mode::Plain { starttls: true }, "PLAIN", Accept::Any).await;
    let core = Core::start(Vault::Hang).await;
    let values = tenant_values(Some("localhost"), relay.port, "starttls", true, 1);
    let started = std::time::Instant::now();
    let failure = deliver(&values, &trusted(), &core, Duration::from_millis(200))
        .await
        .unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the core call is bounded"
    );
    assert_eq!(failure, Failure::VaultUnavailable);
    assert!(failure.retryable());
    core.answer(Vault::Status(503));
    assert_eq!(
        deliver(&values, &trusted(), &core, CORE_TIMEOUT).await,
        Err(Failure::VaultUnavailable)
    );
    assert_eq!(core.relay_reads(), [TENANT, TENANT]);
    assert!(
        relay.settled().await.is_empty(),
        "no SMTP without the secret"
    );
}

/// C7, C8: core's refusal is permanent with its code.
#[tokio::test]
async fn a_relay_read_refusal_is_permanent_with_its_code() {
    let relay = Relay::start(Mode::Plain { starttls: true }, "PLAIN", Accept::Any).await;
    let core = Core::start(Vault::Refuse("CREDENTIAL_UNAVAILABLE")).await;
    let values = tenant_values(Some("localhost"), relay.port, "starttls", true, 1);
    for (code, expected) in [
        ("CREDENTIAL_UNAVAILABLE", Failure::CredentialUnavailable),
        (
            "CREDENTIAL_BINDING_MISMATCH",
            Failure::CredentialBindingMismatch,
        ),
        ("SOMETHING_NEW", Failure::CredentialUnavailable),
    ] {
        core.answer(Vault::Refuse(code));
        let failure = deliver(&values, &trusted(), &core, CORE_TIMEOUT)
            .await
            .unwrap_err();
        assert_eq!(failure, expected);
        assert_eq!(
            after_failure(failure, 1, 5, 60),
            AfterFailure::Failed(expected)
        );
    }
    assert!(
        relay.settled().await.is_empty(),
        "no SMTP without the secret"
    );
}

/// C8: without `notify.relay.credential` no AUTH is sent and the vault is not asked.
#[tokio::test]
async fn no_auth_without_a_credential() {
    let core = Core::start(login("pw-1")).await;
    let relay = Relay::start(Mode::Plain { starttls: true }, "PLAIN LOGIN", Accept::Any).await;
    let values = tenant_values(Some("localhost"), relay.port, "starttls", false, 1);
    let sent = deliver(&values, &trusted(), &core, CORE_TIMEOUT).await;
    assert!(sent.is_ok(), "{sent:?}");
    let session = relay.sessions(1).await.remove(0);
    assert!(session.delivered && session.encrypted && !session.auth_attempted);
    assert!(core.relay_reads().is_empty());
}

/// C8: a relay that offers neither AUTH PLAIN nor LOGIN is `RELAY_AUTH_REJECTED`, permanent, and
/// no login is sent.
#[tokio::test]
async fn relay_offering_no_auth_is_auth_rejected() {
    let core = Core::start(login("pw-1")).await;
    let relay = Relay::start(Mode::Plain { starttls: true }, "XOAUTH2", Accept::Any).await;
    let values = tenant_values(Some("localhost"), relay.port, "starttls", true, 1);
    let failure = deliver(&values, &trusted(), &core, CORE_TIMEOUT)
        .await
        .unwrap_err();
    assert_eq!(failure, Failure::RelayAuthRejected);
    assert!(!failure.retryable());
    let session = relay.sessions(1).await.remove(0);
    assert!(!session.auth_attempted && !session.delivered);
}

/// C8: a wrong password is `RELAY_AUTH_REJECTED`; `last_error` holds the code and static text,
/// never the reply, the host, an address or the secret; the log names the relay.
#[sqlx::test(migrations = false)]
async fn last_error_holds_no_reply_text(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = store::tests::setup(pool, connect).await;
    let relay = Relay::start(
        Mode::Plain { starttls: true },
        "PLAIN",
        Accept::Password("other"),
    )
    .await;
    let core = Core::start(login("pw-secret-1")).await;
    let values = tenant_values(Some("localhost"), relay.port, "starttls", true, 1);
    let id = store::tests::add(&stack, &stack.a, "api", None).await;
    let scope = store::scope(stack.a.id());
    let mut tx = stack
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let store::Claim::Send(attempt) = store::claim(&mut tx, id, Duration::from_secs(60), 5)
        .await
        .unwrap()
    else {
        panic!("claim");
    };
    tx.commit().await.unwrap();
    let relay_values = values.relay();
    let prepared = smtp::prepare(
        &relay_values.settings(),
        &attempt.recipient,
        &attempt.rendered,
        attempt.id,
        None,
    )
    .unwrap();
    let failure = smtp::deliver(
        &relay_values,
        TENANT,
        Some(&egress()),
        &trusted(),
        &core.client,
        CORE_TIMEOUT,
        prepared,
    )
    .await
    .unwrap_err();
    assert_eq!(failure, Failure::RelayAuthRejected);
    let mut tx = stack
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let outcome = store::failed(
        &mut tx,
        attempt.id,
        attempt.fence,
        failure,
        5,
        Duration::from_secs(60),
        relay_values.kind(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        outcome,
        Some(AfterFailure::Failed(Failure::RelayAuthRejected))
    );
    let (status, error, bodies) = row(&stack, id).await;
    assert_eq!(status, "FAILED");
    assert!(!bodies);
    let error = error.unwrap();
    assert_eq!(error, "RELAY_AUTH_REJECTED: The relay refused the login");
    for leak in ["SECRET-REPLY", "localhost", "@", "pw-secret-1", "535"] {
        assert!(!error.contains(leak), "{leak}");
    }
    let relay_column: Option<String> =
        sqlx::query_scalar("SELECT relay FROM notify.email_message WHERE id=$1")
            .bind(id)
            .fetch_one(&mut stack.tdb.admin().await)
            .await
            .unwrap();
    assert_eq!(relay_column.as_deref(), Some("tenant"));
    stack.db.close().await;
}
