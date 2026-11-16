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
    let mut tx = stack.db.begin_tenant(&scope).await.unwrap();
    let store::Claim::Send(attempt) = store::claim(&mut tx, id, Duration::from_secs(60), 5)
        .await
        .unwrap()
    else {
        panic!("claim");
    };
    tx.commit().await.unwrap();
    let prepared =
        smtp::prepare(settings, &attempt.recipient, &attempt.rendered, attempt.id).unwrap();
    let failure = smtp::attempt(settings, &trusted(), &core.client, core_timeout, prepared)
        .await
        .unwrap_err();
    let mut tx = stack.db.begin_tenant(&scope).await.unwrap();
    let outcome = store::failed(
        &mut tx,
        attempt.id,
        attempt.fence,
        failure,
        5,
        Duration::from_secs(60),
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
