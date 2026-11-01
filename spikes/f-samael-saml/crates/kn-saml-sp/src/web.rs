//! One explicit router. URL shapes match today's kelta-auth.

use crate::acs::{self, AcsError};
use crate::config::{Binding, BootstrapConfig};
use crate::keys::SpKeys;
use crate::mapping::map_user;
use crate::provider::{ResolvedProvider, resolve};
use crate::slo::{self, CommonChecks, Kind};
use crate::store::{PENDING_TTL, PendingAuthn, PendingLogout, Session, Stores};
use crate::urls::SpUrls;
use crate::xml::{escape, peek, random_id};
use axum::extract::{Form, Path, Query, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Duration;
use samael::schema::{LogoutRequest, LogoutResponse};
use samael::traits::ToXml;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Instant;

const SID_COOKIE: &str = "kn_sp_sid";
const PENDING_COOKIE: &str = "kn_saml_req";

pub struct AppState {
    pub cfg: BootstrapConfig,
    pub keys: SpKeys,
    pub urls: SpUrls,
    pub providers: RwLock<HashMap<String, Arc<ResolvedProvider>>>,
    pub stores: Stores,
    pub http: reqwest::Client,
}

type St = State<Arc<AppState>>;

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/saml2/authenticate/{reg}", get(authenticate))
        .route("/login/saml2/sso/{reg}", post(acs_post))
        .route("/saml2/metadata/{reg}", get(metadata))
        .route("/saml2/service-provider-metadata/{reg}", get(metadata))
        .route("/logout/saml2/initiate", get(logout_initiate))
        .route("/logout/saml2/slo/{reg}", get(slo_get).post(slo_post))
        .route("/__spike/whoami", get(whoami))
        .route("/__spike/providers", get(list_providers))
        .route("/__spike/providers/{reg}/reload", post(reload_provider))
        .route("/healthz", get(|| async { "ok" }))
        .route("/login", get(|| async { "login page" }))
        .route("/done", get(|| async { "done" }))
        .route("/", get(|| async { "home" }))
        .route("/app/{*rest}", get(|| async { "app" }))
        .with_state(state)
}

fn err(status: StatusCode, e: AcsError) -> Response {
    tracing::warn!(code = e.code, detail = %e.detail, "saml rejected");
    let body = serde_json::json!({"errors": [{"status": status.as_str(), "code": e.code, "detail": e.detail}]});
    (status, Json(body)).into_response()
}

fn cookies(h: &HeaderMap) -> HashMap<String, String> {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[allow(clippy::result_large_err)] // the Err is the ready-to-send HTTP response
fn provider(s: &AppState, reg: &str) -> Result<Arc<ResolvedProvider>, Response> {
    s.providers
        .read()
        .expect("lock")
        .get(reg)
        .cloned()
        .ok_or_else(|| err(StatusCode::NOT_FOUND, AcsError::new("saml_unknown_registration", reg)))
}

/// Only a same-site relative path is a valid post-login target.
fn safe_path(p: Option<&str>) -> Option<String> {
    let p = p?;
    (p.starts_with('/') && !p.starts_with("//") && !p.contains('\\') && !p.contains("://")).then(|| p.to_string())
}

/// `post_logout_redirect_uri` must be on our own origin (today's `SamlLogoutSupport`).
fn same_origin(base: &str, candidate: Option<&str>) -> Option<String> {
    let c = url::Url::parse(candidate?).ok()?;
    let b = url::Url::parse(base).ok()?;
    (c.scheme() == b.scheme() && c.host_str() == b.host_str() && c.port_or_known_default() == b.port_or_known_default())
        .then(|| c.to_string())
}

#[derive(Deserialize)]
struct AuthnQuery {
    return_to: Option<String>,
    binding: Option<Binding>,
}

async fn authenticate(State(s): St, Path(reg): Path<String>, Query(q): Query<AuthnQuery>, h: HeaderMap) -> Response {
    let p = match provider(&s, &reg) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let binding = q.binding.unwrap_or(p.cfg.authn_request_binding);
    let dest = match binding {
        Binding::Redirect => p.sso_redirect.clone(),
        Binding::Post => p.sso_post.clone(),
    };
    let Some(dest) = dest else {
        return err(StatusCode::BAD_REQUEST, AcsError::new("saml_binding_unsupported", "IdP has no SSO endpoint for that binding"));
    };
    let sp = acs::build_sp(&p, &s.keys, &s.urls, false);
    let mut req = match sp.make_authentication_request(&dest) {
        Ok(r) => r,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, AcsError::new("saml_internal", e.to_string())),
    };
    // samael's ids are `id-` + a random u32 (32 bits); use 160 bits.
    req.id = random_id();
    let relay_state = random_id();
    s.stores.put_pending(PendingAuthn {
        id: req.id.clone(),
        reg: reg.clone(),
        relay_state: relay_state.clone(),
        return_to: safe_path(q.return_to.as_deref()).unwrap_or_else(|| "/".into()),
        expires: Instant::now() + PENDING_TTL,
    });
    // Browser binding: the ACS only accepts responses to requests this browser started.
    let mut ids: Vec<String> = cookies(&h)
        .get(PENDING_COOKIE)
        .map(|v| v.split('.').filter(|x| !x.is_empty()).map(String::from).collect())
        .unwrap_or_default();
    ids.insert(0, req.id.clone());
    ids.truncate(5);
    let set_cookie = format!("{PENDING_COOKIE}={}; Path=/; HttpOnly; SameSite=None", ids.join("."));

    let mut resp = match binding {
        Binding::Redirect => {
            let url = if p.cfg.sign_authn_requests {
                req.signed_redirect(&relay_state, &s.keys.signing_key)
            } else {
                req.redirect(&relay_state)
            };
            match url {
                Ok(Some(u)) => Redirect::to(u.as_str()).into_response(),
                Ok(None) => return err(StatusCode::INTERNAL_SERVER_ERROR, AcsError::new("saml_internal", "no destination")),
                Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, AcsError::new("saml_internal", e.to_string())),
            }
        }
        Binding::Post => {
            let xml = if p.cfg.sign_authn_requests {
                req.signature = Some(crate::xml::sha256_signature_template(&req.id, &s.keys.signing_cert));
                req.to_signed_xml(&s.keys.signing_key_der)
            } else {
                req.to_string()
            };
            let xml = match xml {
                Ok(x) => x,
                Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, AcsError::new("saml_internal", e.to_string())),
            };
            use base64::Engine as _;
            let b64 = base64::engine::general_purpose::STANDARD.encode(xml.as_bytes());
            Html(format!(
                r#"<!DOCTYPE html><html><body onload="document.forms[0].submit()"><form method="post" action="{}"><input type="hidden" name="SAMLRequest" value="{}"/><input type="hidden" name="RelayState" value="{}"/><noscript><button type="submit">Continue</button></noscript></form></body></html>"#,
                escape(&dest),
                escape(&b64),
                escape(&relay_state)
            ))
            .into_response()
        }
    };
    resp.headers_mut().append(header::SET_COOKIE, HeaderValue::from_str(&set_cookie).expect("cookie"));
    resp
}

async fn acs_post(State(s): St, Path(reg): Path<String>, h: HeaderMap, Form(form): Form<HashMap<String, String>>) -> Response {
    let p = match provider(&s, &reg) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let Some(saml_response) = form.get("SAMLResponse") else {
        return err(StatusCode::BAD_REQUEST, AcsError::new("saml_malformed", "SAMLResponse missing"));
    };
    let relay = form.get("RelayState").map(String::as_str);
    let browser_ids: Vec<String> = cookies(&h)
        .get(PENDING_COOKIE)
        .map(|v| v.split('.').map(String::from).collect())
        .unwrap_or_default();
    let pending_ids: Vec<String> = s.stores.pending_for(&reg, &browser_ids).into_iter().map(|p| p.id).collect();

    let login = match acs::validate(&p, &s.keys, &s.urls, saml_response, &pending_ids) {
        Ok(l) => l,
        Err(e) => return err(StatusCode::UNAUTHORIZED, e),
    };
    // samael has no replay cache. Record (issuer, assertion id) until NotOnOrAfter + skew.
    if !s.stores.replay_insert(&p.idp_entity_id, &login.assertion_id, login.replay_until) {
        return err(StatusCode::UNAUTHORIZED, AcsError::new("saml_replay", login.assertion_id));
    }
    let target = if let Some(irt) = &login.in_response_to {
        let Some(pa) = s.stores.take_pending(irt) else {
            return err(StatusCode::UNAUTHORIZED, AcsError::new("saml_no_matching_request", "request already used"));
        };
        if relay != Some(pa.relay_state.as_str()) {
            return err(StatusCode::UNAUTHORIZED, AcsError::new("saml_relay_state_mismatch", "RelayState differs from the one sent"));
        }
        pa.return_to
    } else {
        // Unsolicited: RelayState is IdP-chosen and untrusted; accept a relative path only.
        safe_path(relay).unwrap_or_else(|| "/".into())
    };
    let user = map_user(&p.cfg, &login.name_id, &login.attributes);
    let sid = random_id();
    tracing::info!(reg = %reg, name_id = %login.name_id, encrypted = login.encrypted, "saml login");
    s.stores.put_session(Session {
        sid: sid.clone(),
        reg: reg.clone(),
        name_id: login.name_id,
        name_id_format: login.name_id_format,
        session_index: login.session_index,
        assertion_id: login.assertion_id,
        encrypted_assertion: login.encrypted,
        user,
    });
    let remaining: Vec<&String> = browser_ids.iter().filter(|i| Some(*i) != login.in_response_to.as_ref()).collect();
    let mut resp = Redirect::to(&target).into_response();
    let hs = resp.headers_mut();
    hs.append(header::SET_COOKIE, HeaderValue::from_str(&format!("{SID_COOKIE}={sid}; Path=/; HttpOnly; SameSite=Lax")).expect("cookie"));
    let pending_cookie = format!(
        "{PENDING_COOKIE}={}; Path=/; HttpOnly; SameSite=None",
        remaining.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(".")
    );
    hs.append(header::SET_COOKIE, HeaderValue::from_str(&pending_cookie).expect("cookie"));
    resp
}

async fn metadata(State(s): St, Path(reg): Path<String>) -> Response {
    let p = match provider(&s, &reg) {
        Ok(p) => p,
        Err(r) => return r,
    };
    match crate::metadata::sp_metadata_xml(&p, &s.keys, &s.urls) {
        Ok(xml) => ([(header::CONTENT_TYPE, "application/samlmetadata+xml")], xml).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, AcsError::new("saml_internal", e)),
    }
}

#[derive(Deserialize)]
struct InitiateQuery {
    post_logout_redirect_uri: Option<String>,
}

async fn logout_initiate(State(s): St, Query(q): Query<InitiateQuery>, h: HeaderMap) -> Response {
    let post_logout = same_origin(&s.urls.base, q.post_logout_redirect_uri.as_deref());
    let passthrough = |pl: &Option<String>| Redirect::to(pl.as_deref().unwrap_or("/login?logout")).into_response();
    let Some(session) = cookies(&h).get(SID_COOKIE).and_then(|sid| s.stores.remove_session(sid)) else {
        return passthrough(&post_logout);
    };
    let Ok(p) = provider(&s, &session.reg) else { return passthrough(&post_logout) };
    let Some(dest) = p.slo_redirect.clone() else { return passthrough(&post_logout) };
    let (id, xml) = slo::logout_request_xml(
        &s.urls.entity_id(&p.reg),
        &dest,
        &session.name_id,
        session.name_id_format.as_deref(),
        session.session_index.as_deref(),
    );
    s.stores.put_logout(PendingLogout { id, reg: p.reg.clone(), post_logout, expires: Instant::now() + PENDING_TTL });
    match slo::signed_redirect(&dest, "SAMLRequest", &xml, Some(&random_id()), &s.keys.signing_key) {
        Ok(u) => Redirect::to(u.as_str()).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, AcsError::new("saml_internal", e)),
    }
}

async fn slo_get(State(s): St, Path(reg): Path<String>, RawQuery(q): RawQuery) -> Response {
    let q = q.unwrap_or_default();
    let p = match provider(&s, &reg) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let pairs: HashMap<String, String> = url::form_urlencoded::parse(q.as_bytes()).into_owned().collect();
    let relay = pairs.get("RelayState").cloned();
    if pairs.contains_key("SAMLRequest") {
        match slo::verify_redirect(&q, &p.signing_certs, Kind::Request) {
            Ok(xml) => handle_logout_request(&s, &p, &xml, relay),
            Err(e) => err(StatusCode::UNAUTHORIZED, e),
        }
    } else if pairs.contains_key("SAMLResponse") {
        match slo::verify_redirect(&q, &p.signing_certs, Kind::Response) {
            Ok(xml) => handle_logout_response(&s, &p, &xml),
            Err(e) => err(StatusCode::UNAUTHORIZED, e),
        }
    } else {
        err(StatusCode::BAD_REQUEST, AcsError::new("saml_malformed", "no SAML message"))
    }
}

async fn slo_post(State(s): St, Path(reg): Path<String>, Form(form): Form<HashMap<String, String>>) -> Response {
    let p = match provider(&s, &reg) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let relay = form.get("RelayState").cloned();
    if let Some(m) = form.get("SAMLRequest") {
        match slo::verify_post(m, &p.signing_certs, Kind::Request) {
            Ok(xml) => handle_logout_request(&s, &p, &xml, relay),
            Err(e) => err(StatusCode::UNAUTHORIZED, e),
        }
    } else if let Some(m) = form.get("SAMLResponse") {
        match slo::verify_post(m, &p.signing_certs, Kind::Response) {
            Ok(xml) => handle_logout_response(&s, &p, &xml),
            Err(e) => err(StatusCode::UNAUTHORIZED, e),
        }
    } else {
        err(StatusCode::BAD_REQUEST, AcsError::new("saml_malformed", "no SAML message"))
    }
}

fn checks<'a>(p: &'a ResolvedProvider, slo_url: &'a str) -> CommonChecks<'a> {
    CommonChecks {
        idp_entity_id: &p.idp_entity_id,
        our_slo_url: slo_url,
        skew: Duration::seconds(p.cfg.clock_skew_seconds),
        max_age: Duration::seconds(p.cfg.max_issue_delay_seconds),
    }
}

/// IdP-initiated logout: end the subject's sessions here, answer with a signed LogoutResponse.
fn handle_logout_request(s: &AppState, p: &ResolvedProvider, xml: &str, relay: Option<String>) -> Response {
    let req: LogoutRequest = match xml.parse() {
        Ok(r) => r,
        Err(e) => return err(StatusCode::BAD_REQUEST, AcsError::new("saml_malformed", e.to_string())),
    };
    let slo_url = s.urls.slo(&p.reg);
    let issuer = req.issuer.as_ref().and_then(|i| i.value.as_deref());
    if let Err(e) = slo::check_common(issuer, req.destination.as_deref(), req.issue_instant, &checks(p, &slo_url)) {
        return err(StatusCode::UNAUTHORIZED, e);
    }
    let pk = peek(xml).unwrap_or_default();
    if let Some(noa) = pk.root_attrs.get("NotOnOrAfter").and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
        && noa.with_timezone(&chrono::Utc) + Duration::seconds(p.cfg.clock_skew_seconds) < chrono::Utc::now()
    {
        return err(StatusCode::UNAUTHORIZED, AcsError::new("saml_expired", "LogoutRequest NotOnOrAfter passed"));
    }
    let (Some(id), Some(name_id)) = (req.id.clone(), req.name_id.as_ref().map(|n| n.value.trim().to_string())) else {
        return err(StatusCode::BAD_REQUEST, AcsError::new("saml_malformed", "LogoutRequest needs ID and NameID"));
    };
    let ended = s.stores.remove_subject(&p.reg, &name_id, pk.session_index.as_deref());
    tracing::info!(reg = %p.reg, name_id = %name_id, ended, "idp-initiated logout");
    let Some(dest) = p.slo_redirect.clone() else {
        return err(StatusCode::NOT_IMPLEMENTED, AcsError::new("saml_binding_unsupported", "IdP has no redirect SLO endpoint"));
    };
    let resp_xml = slo::logout_response_xml(&s.urls.entity_id(&p.reg), &dest, &id, slo::STATUS_SUCCESS);
    match slo::signed_redirect(&dest, "SAMLResponse", &resp_xml, relay.as_deref(), &s.keys.signing_key) {
        Ok(u) => Redirect::to(u.as_str()).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, AcsError::new("saml_internal", e)),
    }
}

/// SP-initiated logout completion.
fn handle_logout_response(s: &AppState, p: &ResolvedProvider, xml: &str) -> Response {
    let resp: LogoutResponse = match xml.parse() {
        Ok(r) => r,
        Err(e) => return err(StatusCode::BAD_REQUEST, AcsError::new("saml_malformed", e.to_string())),
    };
    let slo_url = s.urls.slo(&p.reg);
    let issuer = resp.issuer.as_ref().and_then(|i| i.value.as_deref());
    if let Err(e) = slo::check_common(issuer, resp.destination.as_deref(), resp.issue_instant, &checks(p, &slo_url)) {
        return err(StatusCode::UNAUTHORIZED, e);
    }
    let Some(pending) = resp.in_response_to.as_deref().and_then(|id| s.stores.take_logout(id)) else {
        return err(StatusCode::UNAUTHORIZED, AcsError::new("saml_in_response_to_invalid", "no pending LogoutRequest"));
    };
    if pending.reg != p.reg {
        return err(StatusCode::UNAUTHORIZED, AcsError::new("saml_in_response_to_invalid", "wrong registration"));
    }
    let status = resp.status.as_ref().and_then(|st| st.status_code.value.clone());
    if status.as_deref() != Some(slo::STATUS_SUCCESS) {
        return err(StatusCode::UNAUTHORIZED, AcsError::new("saml_status_not_success", format!("{status:?}")));
    }
    Redirect::to(pending.post_logout.as_deref().unwrap_or("/login?logout")).into_response()
}

async fn whoami(State(s): St, h: HeaderMap) -> Response {
    match cookies(&h).get(SID_COOKIE).and_then(|sid| s.stores.session(sid)) {
        Some(sess) => Json(sess).into_response(),
        None => err(StatusCode::UNAUTHORIZED, AcsError::new("no_session", "not signed in")),
    }
}

async fn list_providers(State(s): St) -> Response {
    let m = s.providers.read().expect("lock");
    let list: Vec<_> = m
        .values()
        .map(|p| {
            serde_json::json!({
                "reg": p.reg, "name": p.cfg.name, "source": p.source, "idp_entity_id": p.idp_entity_id,
                "signing_certs": p.signing_certs.len(), "sso_redirect": p.sso_redirect, "sso_post": p.sso_post,
                "slo_redirect": p.slo_redirect, "slo_post": p.slo_post, "sessions_total": s.stores.session_count(),
            })
        })
        .collect();
    Json(list).into_response()
}

/// Stand-in for the `ConfigChanged` broadcast: re-resolve one provider (re-fetch metadata).
async fn reload_provider(State(s): St, Path(reg): Path<String>) -> Response {
    let Some(cfg) = s.cfg.providers.iter().find(|p| p.registration_key() == reg).cloned() else {
        return err(StatusCode::NOT_FOUND, AcsError::new("saml_unknown_registration", reg));
    };
    match resolve(&cfg, &s.http).await {
        Ok(p) => {
            let n = p.signing_certs.len();
            s.providers.write().expect("lock").insert(reg, Arc::new(p));
            Json(serde_json::json!({"signing_certs": n})).into_response()
        }
        Err(e) => err(StatusCode::BAD_GATEWAY, AcsError::new("saml_metadata_failed", e)),
    }
}
