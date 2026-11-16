//! A `ws` module route (kn-dev spec p4/06 C19).
//!
//! The edge tunnels the caller's socket to core. Core opens the module's socket first: a `GET`
//! handshake to `{baseUrl}/routes{rest}` through the guarded client's upgrade, signed with the
//! assertion (no principal token: a socket outlives any token), offering the caller's
//! subprotocol entries and no extension. It checks the module's answer as RFC 6455 §4.1 has a
//! client do; a valid `101` and its chosen subprotocol become core's `101` to the caller, and any
//! other answer is mapped as an ordinary one (C16). Core then relays messages both ways, each
//! leg with its own framing, pings and pongs.

use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::http::header::{
    CONNECTION, HeaderMap, HeaderName, HeaderValue, SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_EXTENSIONS, SEC_WEBSOCKET_KEY,
    SEC_WEBSOCKET_PROTOCOL, SEC_WEBSOCKET_VERSION, UPGRADE,
};
use axum::response::Response;
use base64::Engine as _;
use core_api::ApiError;
use core_modules::call::{CallClient, Install};
use core_modules::route_answer::{Invalid, Rules};
use core_settings::api::RequestHead;
use futures::{SinkExt as _, StreamExt as _};
use kn_egress::{StreamLimits, Upgrade, UpgradedIo};
use kn_routes::Kind;
use tokio::time::Instant;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame as ModuleClose, Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Error as ModuleError, Message as ModuleMessage};

use super::caps::Slot;
use super::metrics::Metrics;
use super::streams::{End, Registration};
use super::{Admission, Held, ModuleRoutes, Refusal, answer_of, call_of, count_of, expiry};

/// Close codes (RFC 6455 §7.4.1, and the realtime socket's `4001`, spec p2/02).
pub(crate) mod close {
    /// The stream ended with its install or route, or reached its idle or life limit.
    pub(crate) const GOING_AWAY: u16 = 1001;
    /// A message over `modules.routes.ws-max-message-bytes`.
    pub(crate) const TOO_BIG: u16 = 1009;
    /// A leg failed.
    pub(crate) const ERROR: u16 = 1011;
    /// Core is shutting down.
    pub(crate) const RESTART: u16 = 1012;
    /// The caller must authenticate again.
    pub(crate) const REAUTHENTICATE: u16 = 4001;
}

/// The subprotocol entries of a request, in order.
fn offered(headers: &HeaderMap) -> Vec<String> {
    headers
        .get_all(SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(|entry| entry.trim().to_owned())
        .filter(|entry| !entry.is_empty())
        .collect()
}

fn names_token(headers: &HeaderMap, name: HeaderName, token: &str) -> bool {
    headers
        .get_all(name)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|entry| entry.trim().eq_ignore_ascii_case(token))
}

/// RFC 6455 §4.1, as a client: the module's `101` upgrades to `websocket`, accepts `key`, picks
/// no extension (none was offered) and at most one subprotocol, one the caller offered.
pub(crate) fn accepted(headers: &HeaderMap, key: &str, offered: &[String]) -> Result<Option<String>, Invalid> {
    let upgraded = names_token(headers, UPGRADE, "websocket") && names_token(headers, CONNECTION, "upgrade");
    let accept = headers
        .get(SEC_WEBSOCKET_ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|accept| accept.trim() == derive_accept_key(key.as_bytes()));
    if !upgraded || !accept || headers.contains_key(SEC_WEBSOCKET_EXTENSIONS) {
        return Err(Invalid::Handshake);
    }
    let mut chosen = headers.get_all(SEC_WEBSOCKET_PROTOCOL).iter();
    match (chosen.next(), chosen.next()) {
        (None, _) => Ok(None),
        (Some(value), None) => match value.to_str().map(str::trim) {
            Ok(protocol) if offered.iter().any(|entry| entry == protocol) => Ok(Some(protocol.to_owned())),
            _ => Err(Invalid::Handshake),
        },
        _ => Err(Invalid::Handshake),
    }
}

/// The handshake, then the relay.
pub(crate) async fn serve(
    proxy: &ModuleRoutes,
    head: &RequestHead,
    upgrade: Option<WebSocketUpgrade>,
    admission: Admission,
    calls: &CallClient,
    install: &Install<'_>,
    path: &str,
) -> Result<Response, Refusal> {
    let Some(upgrade) = upgrade else {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "BAD_REQUEST", "WebSocket upgrade required").into());
    };
    let (admitted, expires_at) = admission
        .stream(proxy.gate())
        .ok_or_else(|| Refusal::from(ApiError::unauthorized()))?;
    let tenant = admitted.scope.id();
    let slot = proxy
        .open_streams()
        .take(tenant, admission.limits.streams, admission.limits.streams_per_tenant)
        .ok_or_else(Refusal::busy)?;
    let offered = offered(&head.headers);
    let key = base64::engine::general_purpose::STANDARD.encode(uuid::Uuid::new_v4().as_bytes());
    let mut handshake = vec![
        (CONNECTION, HeaderValue::from_static("Upgrade")),
        (UPGRADE, HeaderValue::from_static("websocket")),
        (SEC_WEBSOCKET_VERSION, HeaderValue::from_static("13")),
        (
            SEC_WEBSOCKET_KEY,
            HeaderValue::try_from(key.as_str()).map_err(|_| Refusal::invalid_path())?,
        ),
    ];
    if !offered.is_empty() {
        handshake.push((
            SEC_WEBSOCKET_PROTOCOL,
            HeaderValue::try_from(offered.join(", ")).map_err(|_| Refusal::invalid_path())?,
        ));
    }
    let call = call_of(&admission, head, path, true, handshake, None);
    let started = Instant::now();
    let limits = StreamLimits {
        connect: admission.timeout,
        head: admission.timeout,
        idle: admission.timeout,
        total: Some(admission.timeout),
        max_body: admission.limits.max_response,
    };
    let answer = calls.upgrade_route(install, call, limits).await;
    let status = answer.as_ref().map(|answer| match answer {
        Upgrade::Answered(answer) => answer.status,
        Upgrade::Switched(_) => StatusCode::SWITCHING_PROTOCOLS,
    });
    proxy.counted(&admission, count_of(status)).await;
    let answer = answer?;
    let Admission {
        limits, held, timeout, ..
    } = admission;
    let module = match answer {
        Upgrade::Answered(answer) => {
            // Not a socket: an ordinary answer (C16).
            let rules = Rules {
                sse: false,
                required: true,
                media_types: &limits.media_types,
                max_bytes: limits.max_response,
            };
            return answer_of(answer, rules, started + timeout, held, None, None).await;
        }
        Upgrade::Switched(module) => module,
    };
    let chosen = accepted(&module.headers, &key, &offered).map_err(Refusal::invalid)?;
    let registration = proxy.streams().register(admitted).ok_or_else(Refusal::busy)?;
    // One byte over the cap still arrives, so a message past it is this relay's `1009`, never
    // the library's error.
    let library_max = limits.ws_max_message.saturating_add(1);
    let config = WebSocketConfig::default()
        .max_message_size(Some(library_max))
        .max_frame_size(Some(library_max));
    let relay = Relay {
        registration,
        max_message: limits.ws_max_message,
        idle: limits.stream_idle,
        until: started + limits.stream_max,
        expires: expiry(expires_at),
        metrics: proxy.metrics().clone(),
        _slot: slot,
        _held: held,
    };
    let io = module.io;
    let upgrade = upgrade.max_message_size(library_max).max_frame_size(library_max);
    let upgrade = match chosen {
        Some(protocol) => upgrade.protocols([protocol]),
        None => upgrade,
    };
    Ok(upgrade.on_upgrade(move |caller| async move {
        let module = WebSocketStream::from_raw_socket(io, Role::Client, Some(config)).await;
        relay.run(caller, module).await;
    }))
}

struct Relay {
    registration: Registration,
    max_message: usize,
    idle: Duration,
    until: Instant,
    expires: Instant,
    metrics: Metrics,
    _slot: Slot,
    _held: Held,
}

/// How a relay ends: the close each leg gets.
struct Closing {
    caller: (u16, String),
    module: (u16, String),
}

impl Closing {
    fn both(code: u16, reason: &str) -> Self {
        Self {
            caller: (code, reason.to_owned()),
            module: (code, reason.to_owned()),
        }
    }
}

fn too_long(error: &ModuleError) -> bool {
    matches!(error, ModuleError::Capacity(_))
}

/// Whether the caller leg's error is the library's message-size refusal.
fn caller_too_long(error: axum::Error) -> bool {
    error.into_inner().downcast_ref::<ModuleError>().is_some_and(too_long)
}

fn left() -> Closing {
    Closing::both(close::GOING_AWAY, "caller left")
}

impl Relay {
    async fn run(mut self, mut caller: WebSocket, mut module: WebSocketStream<UpgradedIo>) {
        self.metrics.stream(Kind::Ws, 1);
        let closing = self.relay(&mut caller, &mut module).await;
        let (code, reason) = closing.caller;
        let _ = caller
            .send(Message::Close(Some(CloseFrame {
                code,
                reason: reason.into(),
            })))
            .await;
        let (code, reason) = closing.module;
        let _ = module
            .send(ModuleMessage::Close(Some(ModuleClose {
                code: CloseCode::from(code),
                reason: reason.into(),
            })))
            .await;
        // Each leg's close handshake, bounded: a peer that never answers is dropped.
        let _ = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(async { while let Some(Ok(_)) = caller.recv().await {} }, async {
                while let Some(Ok(_)) = module.next().await {}
            })
        })
        .await;
        self.metrics.stream(Kind::Ws, -1);
    }

    async fn relay(&mut self, caller: &mut WebSocket, module: &mut WebSocketStream<UpgradedIo>) -> Closing {
        let over = || Closing::both(close::TOO_BIG, "message too big");
        let mut idle_at = Instant::now() + self.idle;
        loop {
            tokio::select! {
                end = self.registration.ended() => return match end {
                    End::Caller => Closing {
                        caller: (close::REAUTHENTICATE, "reauthenticate".to_owned()),
                        module: (close::GOING_AWAY, "caller ended".to_owned()),
                    },
                    End::Install => Closing::both(close::GOING_AWAY, "route no longer served"),
                    End::Shutdown => Closing::both(close::RESTART, "service restart"),
                },
                () = tokio::time::sleep_until(self.expires) => return Closing {
                    caller: (close::REAUTHENTICATE, "token expired".to_owned()),
                    module: (close::GOING_AWAY, "caller ended".to_owned()),
                },
                () = tokio::time::sleep_until(self.until) => return Closing::both(close::GOING_AWAY, "stream limit"),
                () = tokio::time::sleep_until(idle_at) => return Closing::both(close::GOING_AWAY, "idle"),
                received = caller.recv() => match received {
                    Some(Ok(Message::Text(text))) => {
                        if text.len() > self.max_message {
                            return over();
                        }
                        idle_at = Instant::now() + self.idle;
                        if module.send(ModuleMessage::Text(text.as_str().into())).await.is_err() {
                            return Closing::both(close::ERROR, "module leg failed");
                        }
                    }
                    Some(Ok(Message::Binary(bytes))) => {
                        if bytes.len() > self.max_message {
                            return over();
                        }
                        idle_at = Instant::now() + self.idle;
                        if module.send(ModuleMessage::Binary(bytes)).await.is_err() {
                            return Closing::both(close::ERROR, "module leg failed");
                        }
                    }
                    // Each leg answers its own pings.
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Close(frame))) => {
                        let (code, reason) = frame
                            .map_or((1000, String::new()), |f| (f.code, f.reason.as_str().to_owned()));
                        return Closing { caller: (code, reason.clone()), module: (code, reason) };
                    }
                    Some(Err(error)) => return if caller_too_long(error) { over() } else { left() },
                    None => return left(),
                },
                received = module.next() => match received {
                    Some(Ok(ModuleMessage::Text(text))) => {
                        if text.len() > self.max_message {
                            return over();
                        }
                        idle_at = Instant::now() + self.idle;
                        if caller.send(Message::Text(text.as_str().into())).await.is_err() {
                            return Closing::both(close::GOING_AWAY, "caller left");
                        }
                    }
                    Some(Ok(ModuleMessage::Binary(bytes))) => {
                        if bytes.len() > self.max_message {
                            return over();
                        }
                        idle_at = Instant::now() + self.idle;
                        if caller.send(Message::Binary(bytes)).await.is_err() {
                            return Closing::both(close::GOING_AWAY, "caller left");
                        }
                    }
                    Some(Ok(ModuleMessage::Close(frame))) => {
                        let (code, reason) = frame
                            .map_or((1000, String::new()), |f| (u16::from(f.code), f.reason.as_str().to_owned()));
                        return Closing { caller: (code, reason.clone()), module: (code, reason) };
                    }
                    Some(Ok(_)) => {}
                    Some(Err(error)) if too_long(&error) => return over(),
                    Some(Err(_)) | None => return Closing::both(close::ERROR, "module leg failed"),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn answer(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(
                HeaderName::try_from(*name).unwrap(),
                HeaderValue::try_from(*value).unwrap(),
            );
        }
        map
    }

    #[test]
    fn a_module_handshake_is_checked_as_a_client_checks_it() {
        // RFC 6455 §1.3's example key and accept.
        let key = "dGhlIHNhbXBsZSBub25jZQ==";
        let accept = "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=";
        let offered = vec!["a.v1".to_owned(), "b.v1".to_owned()];
        let base = [("upgrade", "websocket"), ("connection", "Upgrade")];
        let with = |extra: &[(&str, &str)]| {
            let mut all = base.to_vec();
            all.extend_from_slice(extra);
            answer(&all)
        };
        assert_eq!(
            accepted(&with(&[("sec-websocket-accept", accept)]), key, &offered),
            Ok(None)
        );
        assert_eq!(
            accepted(
                &with(&[("sec-websocket-accept", accept), ("sec-websocket-protocol", "b.v1")]),
                key,
                &offered
            ),
            Ok(Some("b.v1".to_owned()))
        );
        for bad in [
            with(&[("sec-websocket-accept", "AAAAAAAAAAAAAAAAAAAAAAAAAAA=")]),
            with(&[]),
            with(&[("sec-websocket-accept", accept), ("sec-websocket-protocol", "c.v1")]),
            with(&[
                ("sec-websocket-accept", accept),
                ("sec-websocket-extensions", "permessage-deflate"),
            ]),
            with(&[
                ("sec-websocket-accept", accept),
                ("sec-websocket-protocol", "a.v1"),
                ("sec-websocket-protocol", "b.v1"),
            ]),
            answer(&[("sec-websocket-accept", accept)]),
        ] {
            assert_eq!(accepted(&bad, key, &offered), Err(Invalid::Handshake));
        }
    }
}
