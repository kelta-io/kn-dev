//! The `smtp-login` credential test (kn-dev spec p3/05 C17, p4/07 C23), served on
//! `POST /modules/kn-notify/credential-tests/smtp-login` as core's native call. Core sends an opened credential; this module
//! connects to its host with the relay's TLS rules, authenticates and quits, and answers a code.
//! A platform-scope call tests a platform credential against `notify.smtp.port` and `.tls`; a
//! tenant-scope call tests a tenant credential against the tenant's `notify.relay.port` and
//! `.tls`, through the port check and kn-egress's connector (kn-dev spec p5/12 C11).
//! Neither the request nor the relay's reply text is logged, stored or answered.
use crate::{
    credential_types,
    delivery::Failure,
    smtp::{self, Login, Tls},
    tls::Roots,
};
use kn_config::Secret;
use serde::Deserialize;
use std::time::{Duration, Instant};

/// The request body's bounds (kn-protocol `credential-test-call.v1`).
pub const TIMEOUT_MS: std::ops::RangeInclusive<u64> = 1000..=30000;

/// The test's outcome code, a member of `schemas/vault/credential-test.v1.schema.json#/$defs/code`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    /// Authenticated.
    Ok,
    /// `notify.smtp.tls` is `none`: nothing was sent.
    TlsRequired,
    /// No connection.
    Unreachable,
    /// Past `timeoutMs`.
    Timeout,
    /// The handshake or the certificate failed, or the relay did not offer STARTTLS.
    TlsFailed,
    /// The relay refused the login (SMTP `535`).
    Rejected,
    /// A tenant relay's port or address is not allowed (kn-dev spec p5/12 C5, C6).
    DestinationBlocked,
    /// Accepted without the access the type needs (FCM `403`).
    InsufficientAccess,
    /// Any other answer.
    UnexpectedAnswer,
}
impl Code {
    /// The contract spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::TlsRequired => "TLS_REQUIRED",
            Self::Unreachable => "UNREACHABLE",
            Self::Timeout => "TIMEOUT",
            Self::TlsFailed => "TLS_FAILED",
            Self::Rejected => "REJECTED",
            Self::DestinationBlocked => "DESTINATION_BLOCKED",
            Self::InsufficientAccess => "INSUFFICIENT_ACCESS",
            Self::UnexpectedAnswer => "UNEXPECTED_ANSWER",
        }
    }
    /// `PASSED` for `OK`, else `FAILED`.
    pub fn status(self) -> &'static str {
        if self == Self::Ok { "PASSED" } else { "FAILED" }
    }
    fn of(failure: Failure) -> Self {
        match failure {
            Failure::CredentialNeedsTls => Self::TlsRequired,
            Failure::Timeout => Self::Timeout,
            Failure::Tls => Self::TlsFailed,
            Failure::Connection => Self::Unreachable,
            Failure::RelayRejected(535) | Failure::RelayAuthRejected => Self::Rejected,
            Failure::DestinationBlocked => Self::DestinationBlocked,
            _ => Self::UnexpectedAnswer,
        }
    }
}

/// A parsed test request. No Debug: it holds the password.
pub struct Request {
    /// The credential to test; `host` is where the test connects.
    pub login: Login,
    /// The whole test's deadline.
    pub timeout: Duration,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Body {
    credential_type: String,
    properties: Properties,
    secret: SecretBody,
    timeout_ms: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Properties {
    host: String,
    username: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretBody {
    #[serde(deserialize_with = "secret")]
    password: Secret<String>,
}
fn secret<'de, D: serde::Deserializer<'de>>(value: D) -> Result<Secret<String>, D::Error> {
    String::deserialize(value).map(Secret::new)
}

/// Parses the request. A refusal is a static reason: never a value or a parser message.
pub fn parse(bytes: &[u8]) -> Result<Request, &'static str> {
    let body: Body =
        serde_json::from_slice(bytes).map_err(|_| "The credential test request is invalid")?;
    if body.credential_type != credential_types::SMTP_LOGIN {
        return Err("Only smtp-login credentials are tested here");
    }
    if !TIMEOUT_MS.contains(&body.timeout_ms) {
        return Err("timeoutMs must be from 1000 to 30000");
    }
    let login = Login {
        host: body.properties.host,
        username: body.properties.username,
        password: body.secret.password,
    };
    if !credential_types::valid(&login) {
        return Err("The credential's properties or secret are invalid");
    }
    Ok(Request {
        login,
        timeout: Duration::from_millis(body.timeout_ms),
    })
}

/// Runs the test against `request.login.host` on the relay's port with the relay's TLS mode.
/// `Tls::None` answers `TLS_REQUIRED` without connecting.
pub async fn run(request: &Request, port: u16, tls: Tls, roots: &Roots) -> (Code, Duration) {
    let started = Instant::now();
    if tls == Tls::None {
        return (Code::TlsRequired, Duration::ZERO);
    }
    let code = match smtp::verify(port, tls, request.timeout, roots, &request.login).await {
        Ok(()) => Code::Ok,
        Err(failure) => Code::of(failure),
    };
    (code, started.elapsed())
}

/// Runs a tenant credential's test (kn-dev spec p5/12 C11): `request.login.host` on the tenant's
/// `notify.relay.port` with its `notify.relay.tls`, the port in `notify.relay.allowed-ports`,
/// connected through kn-egress (`egress` `None` fails `TLS_FAILED`).
pub async fn run_tenant(
    request: &Request,
    port: u16,
    tls: Tls,
    route: &crate::settings::Route,
    egress: Option<&kn_egress::Egress>,
    roots: &Roots,
) -> (Code, Duration) {
    let started = Instant::now();
    let destination = smtp::tenant::Destination {
        host: &request.login.host,
        port,
        tls,
        route,
    };
    let outcome = match egress {
        None => Err(Failure::Tls),
        Some(egress) => {
            smtp::tenant::verify(&destination, egress, roots, request.timeout, &request.login).await
        }
    };
    let code = match outcome {
        Ok(()) => Code::Ok,
        Err(failure) => Code::of(failure),
    };
    (code, started.elapsed())
}

/// The answer body (`$defs/answer`).
pub fn answer(code: Code, duration: Duration) -> serde_json::Value {
    serde_json::json!({
        "status": code.status(),
        "code": code.as_str(),
        "durationMs": u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
    })
}

#[cfg(test)]
mod it;

/// The `fcm-service-account` credential test (kn-dev spec p10/13 R40, p4/07 C23): exchanges a
/// token with the service account, then sends a `validate_only` message to a token that is not
/// one, so FCM validates the credential's access without delivering anything. Neither the
/// request, the token nor FCM's reply text is logged, stored or answered.
pub mod fcm {
    use super::{Code, TIMEOUT_MS};
    use crate::push::fcm::{Account, Client, Outcome, Parts, message};
    use kn_config::Secret;
    use serde::Deserialize;
    use std::time::{Duration, Instant};

    /// A parsed test request. No Debug: it holds the private key.
    pub struct Request {
        account: Account,
        /// The whole test's deadline.
        pub timeout: Duration,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Body {
        credential_type: String,
        properties: Properties,
        secret: SecretBody,
        timeout_ms: u64,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Properties {
        project_id: String,
        client_email: String,
        #[serde(default, rename = "appId")]
        _app_id: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct SecretBody {
        #[serde(deserialize_with = "super::secret")]
        private_key: Secret<String>,
    }

    /// Parses the request. A refusal is a static reason: never a value or a parser message.
    pub fn parse(bytes: &[u8]) -> Result<Request, &'static str> {
        let body: Body =
            serde_json::from_slice(bytes).map_err(|_| "The credential test request is invalid")?;
        if body.credential_type != crate::credential_types::FCM_SERVICE_ACCOUNT {
            return Err("Only fcm-service-account credentials are tested here");
        }
        if !TIMEOUT_MS.contains(&body.timeout_ms) {
            return Err("timeoutMs must be from 1000 to 30000");
        }
        let account = Account::new(
            body.properties.project_id,
            body.properties.client_email,
            &body.secret.private_key,
        )
        .ok_or("The credential's properties or secret are invalid")?;
        Ok(Request {
            account,
            timeout: Duration::from_millis(body.timeout_ms),
        })
    }

    /// The code an FCM answer to the validate-only send means (R40).
    pub fn code_of(outcome: Outcome) -> Code {
        match outcome {
            Outcome::Delivered | Outcome::Unregistered => Code::Ok,
            Outcome::TokenRefused => Code::InsufficientAccess,
            Outcome::Temporary => Code::Unreachable,
            Outcome::Rejected => Code::UnexpectedAnswer,
        }
    }

    /// Runs the test against `fcm_url` and `token_url` (the platform's settings).
    pub async fn run(
        request: &Request,
        fcm_url: &str,
        token_url: &str,
        client: &Client,
    ) -> (Code, Duration) {
        let started = Instant::now();
        let code = async {
            let access = match client
                .exchange(
                    "credential-test",
                    &request.account,
                    token_url,
                    request.timeout,
                )
                .await
            {
                Ok(access) => access,
                Err(Outcome::Rejected | Outcome::TokenRefused) => return Code::Rejected,
                Err(_) => return Code::Unreachable,
            };
            client.drop_token("credential-test");
            let params = serde_json::json!({});
            let probe = message(
                &Parts {
                    title: "test",
                    body: "test",
                    template_key: "credential.test",
                    workspace: "",
                    notification_id: uuid::Uuid::nil(),
                    route: "",
                    params: &params,
                    collapse_key: None,
                },
                "credential-test-not-a-device-token",
                true,
            );
            let (outcome, _) = client
                .send(
                    fcm_url,
                    &request.account.project_id,
                    &access,
                    &probe,
                    request.timeout,
                )
                .await;
            code_of(outcome)
        };
        let code = tokio::time::timeout(request.timeout, code)
            .await
            .unwrap_or(Code::Timeout);
        (code, started.elapsed())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// R40: only the type, the shape and the deadline pass; the answers map to codes.
        #[test]
        fn requests_and_answers() {
            assert!(parse(b"{}").is_err());
            let wrong = br#"{"credentialType":"smtp-login","properties":{"projectId":"p","clientEmail":"a@b"},"secret":{"privateKey":"x"},"timeoutMs":5000}"#;
            assert_eq!(
                parse(wrong).err(),
                Some("Only fcm-service-account credentials are tested here")
            );
            let slow = br#"{"credentialType":"fcm-service-account","properties":{"projectId":"p","clientEmail":"a@b"},"secret":{"privateKey":"x"},"timeoutMs":50}"#;
            assert_eq!(
                parse(slow).err(),
                Some("timeoutMs must be from 1000 to 30000")
            );
            let bad_key = br#"{"credentialType":"fcm-service-account","properties":{"projectId":"p","clientEmail":"a@b"},"secret":{"privateKey":"x"},"timeoutMs":5000}"#;
            assert_eq!(
                parse(bad_key).err(),
                Some("The credential's properties or secret are invalid")
            );
            assert_eq!(code_of(Outcome::Unregistered), Code::Ok);
            assert_eq!(code_of(Outcome::Delivered), Code::Ok);
            assert_eq!(code_of(Outcome::TokenRefused), Code::InsufficientAccess);
            assert_eq!(code_of(Outcome::Temporary), Code::Unreachable);
            assert_eq!(code_of(Outcome::Rejected), Code::UnexpectedAnswer);
        }
    }
}
