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
