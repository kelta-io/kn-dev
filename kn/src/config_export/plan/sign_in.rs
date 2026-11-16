//! `kn config approve`'s sign-in (spec p2/31 R46): the code flow with PKCE on a loopback port, with
//! the CLI client. The access token stays in memory; it is never printed or stored. The CLI client
//! has refresh tokens (spec p5/19 C11), which approve does not keep: once it is done, it revokes
//! the grant at the discovery document's `revocation_endpoint` (RFC 7009, spec p5/19 C12), so no
//! unused refresh family is left.

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::Url;
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::config_export::{ConfigFailure, client};

/// Discovery and token answers are small documents.
const MAX_ISSUER_RESPONSE_BYTES: usize = 1_048_576;
const POLL: Duration = Duration::from_millis(50);
const CALLBACK_READ: Duration = Duration::from_secs(5);
const SIGNED_IN_PAGE: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\n\r\nYou can close this window.\n";
const REFUSED_PAGE: &str = "HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\n\r\nThis is not the expected sign-in.\n";

fn failed(detail: &str) -> ConfigFailure {
    ConfigFailure::Api(format!("the sign-in failed: {detail}"))
}

/// A sign-in on the issuer.
#[derive(Debug, Clone, Copy)]
pub(super) struct SignIn<'a> {
    pub(super) issuer: &'a str,
    pub(super) client_id: &'a str,
    pub(super) slug: &'a str,
    pub(super) deadline: Duration,
}

/// A signed-in grant: the access token, and what ends the grant when the caller is done with it.
pub(super) struct Session {
    pub(super) access_token: String,
    /// The answer's refresh token and the endpoint that revokes it; `None` when the answer held
    /// no refresh token.
    refresh: Option<(String, Option<Url>)>,
    client_id: String,
    deadline: Duration,
}

impl Session {
    /// Revokes the grant (RFC 7009, `token_type_hint=refresh_token`): its refresh token and its
    /// live access tokens stop working. Nothing to do when the answer held no refresh token.
    pub(super) fn end(self) -> Result<(), ConfigFailure> {
        let Some((refresh_token, revocation)) = self.refresh else {
            return Ok(());
        };
        let revocation = revocation.ok_or_else(|| failed("discovery names no revocation endpoint"))?;
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("token", &refresh_token)
            .append_pair("token_type_hint", "refresh_token")
            .append_pair("client_id", &self.client_id)
            .finish();
        client::issuer(&revocation, Some(form), self.deadline, MAX_ISSUER_RESPONSE_BYTES).map(|_| ())
    }
}

/// The issuer's endpoints, from its discovery document.
struct Endpoints {
    authorize: Url,
    token: Url,
    revocation: Option<Url>,
}

impl SignIn<'_> {
    /// Hands `show` the URL for the person's browser and answers the signed-in grant.
    pub(super) fn run(&self, show: &mut dyn FnMut(&Url)) -> Result<Session, ConfigFailure> {
        let ends = Instant::now() + self.deadline;
        let Endpoints {
            authorize,
            token,
            revocation,
        } = self.endpoints()?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| failed("no loopback port"))?;
        let port = listener.local_addr().map_err(|_| failed("no loopback port"))?.port();
        let redirect = format!("http://127.0.0.1:{port}/{}/auth/callback", self.slug);
        let verifier = random();
        let state = random();
        let url = authorize_url(authorize, self.client_id, &redirect, &challenge(&verifier), &state);
        show(&url);
        let code = wait_for_code(&listener, &state, ends)?;
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "authorization_code")
            .append_pair("code", &code)
            .append_pair("redirect_uri", &redirect)
            .append_pair("client_id", self.client_id)
            .append_pair("code_verifier", &verifier)
            .finish();
        let answer = client::issuer(&token, Some(form), self.deadline, MAX_ISSUER_RESPONSE_BYTES)?;
        let document: Value = serde_json::from_slice(&answer).map_err(|_| failed("the token answer is not JSON"))?;
        let refresh = document["refresh_token"]
            .as_str()
            .map(|refresh_token| (refresh_token.to_owned(), revocation));
        let session = Session {
            access_token: String::new(),
            refresh,
            client_id: self.client_id.to_owned(),
            deadline: self.deadline,
        };
        match document["access_token"].as_str() {
            Some(access_token) => Ok(Session {
                access_token: access_token.to_owned(),
                ..session
            }),
            None => {
                // A grant without an access token is of no use: end it rather than leave it.
                let _ = session.end();
                Err(failed("no access token"))
            }
        }
    }

    /// The authorize, token and revocation endpoints, from the issuer's discovery document.
    fn endpoints(&self) -> Result<Endpoints, ConfigFailure> {
        let joined = format!("{}/.well-known/openid-configuration", self.issuer.trim_end_matches('/'));
        let discovery = Url::parse(&joined).map_err(|_| failed("the issuer is not a URL"))?;
        let answer = client::issuer(&discovery, None, self.deadline, MAX_ISSUER_RESPONSE_BYTES)?;
        let document: Value = serde_json::from_slice(&answer).map_err(|_| failed("discovery is not JSON"))?;
        let endpoint = |name: &str| {
            document[name]
                .as_str()
                .and_then(|url| Url::parse(url).ok())
                .ok_or_else(|| failed("discovery names no endpoint"))
        };
        Ok(Endpoints {
            authorize: endpoint("authorization_endpoint")?,
            token: endpoint("token_endpoint")?,
            revocation: endpoint("revocation_endpoint").ok(),
        })
    }
}

/// 244 random bits as 64 unreserved characters.
fn random() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

/// The S256 challenge of `verifier` (RFC 7636).
fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn authorize_url(mut endpoint: Url, client_id: &str, redirect: &str, challenge: &str, state: &str) -> Url {
    endpoint
        .query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", redirect)
        .append_pair("scope", "openid")
        .append_pair("state", state)
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "S256");
    endpoint
}

/// Waits for the redirect carrying `state`, answering anything else with a refusal page and
/// waiting on: a local process cannot end the sign-in by guessing the port.
fn wait_for_code(listener: &TcpListener, state: &str, ends: Instant) -> Result<String, ConfigFailure> {
    listener.set_nonblocking(true).map_err(|_| failed("no loopback port"))?;
    while Instant::now() < ends {
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(answer) = callback(stream, state) {
                    return answer;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(POLL),
            Err(_) => return Err(failed("the loopback port closed")),
        }
    }
    Err(failed("no answer before the deadline"))
}

/// One request on the loopback port: `None` when it is not the redirect of this sign-in.
fn callback(mut stream: TcpStream, state: &str) -> Option<Result<String, ConfigFailure>> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(CALLBACK_READ)).ok()?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).ok()?;
    let answer = target(&line).and_then(|target| code_of(&target, state));
    let page = if answer.is_some() { SIGNED_IN_PAGE } else { REFUSED_PAGE };
    // The browser's page is a courtesy: the code is already here.
    let _ = stream.write_all(page.as_bytes());
    answer
}

/// The request line's target, as a URL.
fn target(line: &str) -> Option<Url> {
    let target = line.strip_prefix("GET ")?.split(' ').next()?;
    Url::parse(&format!("http://127.0.0.1{target}")).ok()
}

/// The redirect's answer, when its `state` is this sign-in's.
fn code_of(target: &Url, state: &str) -> Option<Result<String, ConfigFailure>> {
    let value = |name: &str| {
        target
            .query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, v)| v.into_owned())
    };
    if value("state")?.as_str() != state {
        return None;
    }
    Some(match (value("code"), value("error")) {
        (Some(code), None) => Ok(code),
        _ => Err(failed("the issuer refused")),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn the_challenge_is_rfc_7636_s256() {
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn the_authorize_url_asks_for_pkce() {
        let url = authorize_url(
            Url::parse("https://i.example.com/a").unwrap(),
            "c",
            "http://r/",
            "ch",
            "st",
        );
        let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        assert!(pairs.contains(&("code_challenge_method".to_owned(), "S256".to_owned())));
        assert!(pairs.contains(&("code_challenge".to_owned(), "ch".to_owned())));
        assert!(pairs.contains(&("state".to_owned(), "st".to_owned())));
    }

    #[test]
    fn only_this_sign_ins_state_is_an_answer() {
        let at = |query: &str| target(&format!("GET /t/auth/callback?{query} HTTP/1.1\r\n")).unwrap();
        assert_eq!(code_of(&at("code=c&state=s"), "s").unwrap().unwrap(), "c");
        assert!(code_of(&at("code=c&state=other"), "s").is_none());
        assert!(code_of(&at("code=c"), "s").is_none());
        assert!(code_of(&at("error=access_denied&state=s"), "s").unwrap().is_err());
        assert!(target("POST /t HTTP/1.1\r\n").is_none());
    }

    /// One request the fake issuer answered.
    struct Seen {
        method: String,
        path: String,
        body: String,
    }

    /// An issuer on a loopback port: discovery, a token endpoint answering `tokens`, and a
    /// revocation endpoint. It reports every request it answers.
    fn fake_issuer(tokens: &'static str) -> (String, std::sync::mpsc::Receiver<Seen>) {
        use std::io::Read as _;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let issuer = format!("{base}/t");
        let (sender, receiver) = std::sync::mpsc::channel();
        let discovery = serde_json::json!({
            "issuer": issuer,
            "authorization_endpoint": format!("{issuer}/oauth2/authorize"),
            "token_endpoint": format!("{issuer}/oauth2/token"),
            "revocation_endpoint": format!("{issuer}/oauth2/revoke"),
        })
        .to_string();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let mut parts = line.split(' ');
                let method = parts.next().unwrap_or_default().to_owned();
                let path = parts.next().unwrap_or_default().to_owned();
                let mut length = 0;
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    if header.trim().is_empty() {
                        break;
                    }
                    if let Some((name, value)) = header.split_once(':')
                        && name.eq_ignore_ascii_case("content-length")
                    {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let answer = match path.as_str() {
                    "/t/.well-known/openid-configuration" => discovery.as_str(),
                    "/t/oauth2/token" => tokens,
                    _ => "",
                };
                // Reported before the answer, so the caller sees it once its call returns.
                let body = String::from_utf8(body).unwrap();
                let _ = sender.send(Seen { method, path, body });
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
            }
        });
        (issuer, receiver)
    }

    /// The person's browser: follows the authorize URL's redirect to the loopback port with a
    /// code and the request's state.
    fn browser(authorize: &Url) {
        let pairs: Vec<(String, String)> = authorize.query_pairs().into_owned().collect();
        let value = |name: &str| pairs.iter().find(|(key, _)| key == name).unwrap().1.clone();
        let redirect = Url::parse(&value("redirect_uri")).unwrap();
        let state = value("state");
        std::thread::spawn(move || {
            use std::io::Read as _;
            let mut stream = TcpStream::connect(("127.0.0.1", redirect.port().unwrap())).unwrap();
            let request = format!(
                "GET {}?code=c&state={state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
                redirect.path()
            );
            stream.write_all(request.as_bytes()).unwrap();
            let _ = stream.read_to_end(&mut Vec::new());
        });
    }

    fn sign_in_at(issuer: &str) -> Session {
        let sign_in = SignIn {
            issuer,
            client_id: "kelta-cli",
            slug: "t",
            deadline: Duration::from_secs(10),
        };
        sign_in.run(&mut browser).unwrap()
    }

    #[test]
    fn approve_revokes_the_grant_it_does_not_keep() {
        let (issuer, seen) = fake_issuer(r#"{"access_token":"at","refresh_token":"rt","token_type":"Bearer"}"#);
        let session = sign_in_at(&issuer);
        assert_eq!(session.access_token, "at");
        session.end().unwrap();
        let requests: Vec<Seen> = seen.try_iter().collect();
        let revoke = requests
            .iter()
            .find(|seen| seen.path == "/t/oauth2/revoke")
            .expect("the grant is revoked");
        assert_eq!(revoke.method, "POST");
        let form: Vec<(String, String)> = url::form_urlencoded::parse(revoke.body.as_bytes())
            .into_owned()
            .collect();
        assert_eq!(
            form,
            [
                ("token".to_owned(), "rt".to_owned()),
                ("token_type_hint".to_owned(), "refresh_token".to_owned()),
                ("client_id".to_owned(), "kelta-cli".to_owned()),
            ]
        );
    }

    #[test]
    fn a_grant_without_a_refresh_token_needs_no_revocation() {
        let (issuer, seen) = fake_issuer(r#"{"access_token":"at","token_type":"Bearer"}"#);
        let session = sign_in_at(&issuer);
        session.end().unwrap();
        assert!(seen.try_iter().all(|seen| seen.path != "/t/oauth2/revoke"));
    }
}
