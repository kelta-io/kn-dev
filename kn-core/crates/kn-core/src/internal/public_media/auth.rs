//! Forwarded native media admission. A module's internal token or a signed unrelated route/job
//! never authorizes a Guest receipt. The module has already consumed the native-call replay jti;
//! reserve/register use that same jti again as a durable unique reservation key.

use core_authz::error::ApiError;
use kn_db::TenantId;
use kn_jose::KeySet;
use kn_jose::call::{CallClaims, ROUTES_PATH};
use kn_jose::guest_media::{GuestMediaAdmission, MODULE, PREFIX};
use kn_service::assertion::Binding;
use uuid::Uuid;

use super::contract::{self, Decision, Request};
use crate::internal::record_access::verify_native_claims;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Route {
    Intake,
    Completion(Uuid),
    List { collection: String, catalog_key: String },
    Content(Uuid),
    Publication,
    ReviewList { collection: String, published: bool },
    ReviewContent(Uuid),
    Approval(Uuid),
    Revocation(Uuid),
    Sweep,
}

#[derive(Clone, Copy)]
pub(super) struct Member {
    pub user: Uuid,
    pub binding: Binding,
}

pub(super) struct Verified {
    pub claims: CallClaims,
    pub tenant: TenantId,
    pub jti: Uuid,
    pub route: Route,
    pub member: Option<Member>,
}

fn forbidden() -> ApiError {
    ApiError::new(
        axum::http::StatusCode::FORBIDDEN,
        "RECORD_ACCESS_REFUSED",
        "The native media call may not ask this operation",
    )
}

fn id(text: &str) -> Option<Uuid> {
    let id = Uuid::parse_str(text).ok()?;
    (id.to_string() == text && !id.is_nil()).then_some(id)
}

fn public_id(text: &str) -> Option<Uuid> {
    id(text).filter(|id| id.get_version_num() == 4)
}

fn collection_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-'))
}

fn query_members(query: Option<&str>, list: bool) -> Option<(String, Option<String>)> {
    let mut collection = None;
    let mut catalog_key = None;
    let mut cursor = false;
    for (name, value) in url::form_urlencoded::parse(query?.as_bytes()) {
        match name.as_ref() {
            "collection" if collection.is_none() && collection_name(&value) => collection = Some(value.into_owned()),
            "catalogKey" if list && catalog_key.is_none() && kn_wire_id::is_wire_shaped(&value) => {
                catalog_key = Some(value.into_owned())
            }
            "cursor" if !cursor && !value.is_empty() && value.len() <= 2048 => cursor = true,
            _ => return None,
        }
    }
    if list != catalog_key.is_some() {
        return None;
    }
    Some((collection?, catalog_key))
}

fn review_query(query: Option<&str>) -> Option<(String, bool)> {
    let mut collection = None;
    let mut state = None;
    let mut cursor = false;
    for (key, value) in url::form_urlencoded::parse(query?.as_bytes()) {
        match key.as_ref() {
            "collection" if collection.is_none() && collection_name(&value) => collection = Some(value.into_owned()),
            "status" if state.is_none() && matches!(value.as_ref(), "pending" | "published") => {
                state = Some(value == "published")
            }
            "cursor" if !cursor && !value.is_empty() && value.len() <= 2048 => cursor = true,
            _ => return None,
        }
    }
    Some((collection?, state.unwrap_or(false)))
}

fn public_route(operation: GuestMediaAdmission, path: &str, query: Option<&str>) -> Option<Route> {
    Some(match operation {
        GuestMediaAdmission::Intake if query.is_none() => Route::Intake,
        GuestMediaAdmission::Completion if query.is_none() => Route::Completion(id(path
            .strip_prefix("/public-media-uploads/")?
            .strip_suffix("/completions")?)?),
        GuestMediaAdmission::List => {
            let (collection, catalog_key) = query_members(query, true)?;
            Route::List {
                collection,
                catalog_key: catalog_key?,
            }
        }
        GuestMediaAdmission::Content if query.is_none() => Route::Content(public_id(
            path.strip_prefix("/public-media/")?.strip_suffix("/content")?,
        )?),
        _ => return None,
    })
}

fn member_route(key: &str, method: &str, path: &str, query: Option<&str>) -> Option<Route> {
    Some(match (key, method, path, query) {
        ("public-media-publications", "POST", "/public-media-publications", None) => Route::Publication,
        ("public-media-review-list", "GET", "/public-media-uploads", query) => {
            let (collection, published) = review_query(query)?;
            Route::ReviewList { collection, published }
        }
        ("public-media-review-content", "GET", path, None) => Route::ReviewContent(id(path
            .strip_prefix("/public-media-uploads/")?
            .strip_suffix("/content")?)?),
        ("public-media-approvals", "POST", path, None) => Route::Approval(id(path
            .strip_prefix("/public-media-uploads/")?
            .strip_suffix("/approvals")?)?),
        ("public-media-revocation", "DELETE", path, None) => {
            Route::Revocation(public_id(path.strip_prefix("/public-media-publications/")?)?)
        }
        _ => return None,
    })
}

/// Pure verification; the current distribution, tenant and policy are read by the endpoint.
pub(super) fn verify(token: &str, keys: &KeySet, issuer: &str, now_ms: i64) -> Result<Verified, ApiError> {
    let claims =
        verify_native_claims(token, keys, issuer, now_ms.div_euclid(1000)).map_err(|_| ApiError::unauthorized())?;
    if claims.aud != "kn-native://kn-files" || claims.sub != MODULE || claims.ath.is_some() || claims.pth.is_some() {
        return Err(ApiError::unauthorized());
    }
    let tenant = claims
        .tenant_id
        .as_deref()
        .and_then(|id| TenantId::parse(id).ok())
        .ok_or_else(ApiError::unauthorized)?;
    let slug = claims
        .tenant_slug
        .as_deref()
        .filter(|slug| !slug.is_empty())
        .ok_or_else(ApiError::unauthorized)?;
    let jti = id(&claims.jti)
        .filter(|id| id.get_version_num() == 4)
        .ok_or_else(ApiError::unauthorized)?;
    let below = claims
        .htu
        .strip_prefix(&claims.aud)
        .ok_or_else(ApiError::unauthorized)?;
    if claims.htm == "POST" && below == "/jobs/sweep" && claims.route.is_none() && claims.caller.is_none() {
        return Ok(Verified {
            claims,
            tenant,
            jti,
            route: Route::Sweep,
            member: None,
        });
    }
    let route = claims.route.as_ref().ok_or_else(forbidden)?;
    if route.acts_for.is_some()
        || route.deadline.is_none_or(|deadline| {
            deadline < now_ms || deadline > claims.iat.saturating_mul(1000).saturating_add(16000)
        })
    {
        return Err(forbidden());
    }
    let rest = below.strip_prefix(ROUTES_PATH).ok_or_else(forbidden)?;
    let (path, query) = rest
        .split_once('?')
        .map_or((rest, None), |(path, query)| (path, Some(query)));
    let (operation, member) = if let Some(operation) = GuestMediaAdmission::for_key(&route.key) {
        if route.guest_media_admission != Some(operation)
            || claims.caller.is_some()
            || !route
                .client
                .as_deref()
                .is_some_and(|ip| ip.parse::<std::net::IpAddr>().is_ok())
            || !operation.native_target(&claims.htm, below, slug, &route.url)
        {
            return Err(forbidden());
        }
        (public_route(operation, path, query).ok_or_else(forbidden)?, None)
    } else {
        let caller = claims.caller.as_ref().ok_or_else(forbidden)?;
        let url = url::Url::parse(&route.url).map_err(|_| forbidden())?;
        if route.guest_media_admission.is_some()
            || route.client.is_some()
            || caller.source.is_some()
            || caller.via.is_some()
            || !matches!(caller.user_type.as_str(), "INTERNAL" | "PORTAL")
            || caller.node() != Some(tenant.as_uuid())
            || !matches!(url.scheme(), "http" | "https")
            || url.username() != ""
            || url.password().is_some()
            || url.fragment().is_some()
            || url.path() != format!("/{slug}{PREFIX}{path}")
            || url.query() != query
        {
            return Err(forbidden());
        }
        let user = id(&caller.sub).ok_or_else(forbidden)?;
        let assignment = caller.assignment().ok_or_else(forbidden)?;
        (
            member_route(&route.key, &claims.htm, path, query).ok_or_else(forbidden)?,
            Some(Member {
                user,
                binding: Binding {
                    node: tenant.as_uuid(),
                    assignment,
                },
            }),
        )
    };
    Ok(Verified {
        claims,
        tenant,
        jti,
        route: operation,
        member,
    })
}

/// Bind the request operation's target ids and, for every write whose original body authorizes
/// a decision, its exact signed body digest before touching records or receipts.
pub(super) fn admits(verified: &Verified, request: &Request) -> Result<(), ApiError> {
    let hash = &verified.claims.body_sha256;
    let admitted = match (&verified.route, request) {
        (Route::Intake, Request::PrepareIntake { body, .. }) => {
            contract::intake(body, hash)?;
            true
        }
        (Route::Publication, Request::PreparePublication { body, .. }) => {
            contract::publication(body, hash)?;
            true
        }
        (Route::Completion(id), Request::PrepareCompletion { upload_id, .. }) => id == upload_id,
        (
            Route::Intake,
            Request::Reserve {
                upload_id,
                attachment_id,
                public_id,
                body,
                ..
            },
        ) => {
            contract::intake(body, hash)?;
            upload_id != attachment_id && upload_id != public_id && attachment_id != public_id
        }
        (Route::Completion(id), Request::Commit { upload_id, body, .. }) => id == upload_id && body.is_none(),
        (
            Route::Approval(id),
            Request::Commit {
                upload_id,
                body: Some(body),
                ..
            },
        ) => id == upload_id && contract::approval(body, hash)? == Decision::Approve,
        (
            Route::Publication,
            Request::RegisterPublication {
                upload_id,
                public_id,
                attachment_id,
                collection,
                record,
                body,
                ..
            },
        ) => {
            let original = contract::publication(body, hash)?;
            let attachment = kn_wire_id::decode(&original.attachment_id)
                .ok()
                .filter(|(prefix, _)| prefix.as_str() == "att")
                .map(|(_, id)| id);
            original.collection == *collection
                && original.record == *record
                && attachment == Some(*attachment_id)
                && upload_id != public_id
                && public_id != attachment_id
                && upload_id != attachment_id
        }
        (Route::ReviewList { .. }, Request::ReviewIntent { .. }) => true,
        (Route::ReviewContent(id) | Route::Approval(id), Request::ReviewIntent { upload_ids, .. }) => {
            upload_ids.as_slice() == [*id]
        }
        (Route::Approval(id), Request::ApprovePublication { upload_id, body, .. }) => {
            contract::approval(body, hash)?;
            id == upload_id
        }
        (Route::List { .. }, Request::ReadPublishedParent { .. }) => true,
        (Route::Content(id), Request::ReadPublishedParent { public_ids, .. }) => public_ids.as_slice() == [*id],
        (Route::Completion(id), Request::Cancel { upload_id, body, .. }) => id == upload_id && body.is_none(),
        (
            Route::Approval(id),
            Request::Cancel {
                upload_id,
                body: Some(body),
                ..
            },
        ) => id == upload_id && contract::approval(body, hash)? == Decision::Reject,
        (Route::Sweep, Request::Cancel { body, .. }) => body.is_none(),
        (Route::Sweep, Request::CompensatePristine { .. } | Request::RevokePublication { .. }) => true,
        (Route::Revocation(id), Request::RevokePublication { public_id, .. }) => id == public_id,
        _ => false,
    };
    if admitted { Ok(()) } else { Err(forbidden()) }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use kn_jose::{
        SigningKey,
        call::{CALL_TYP, Caller, PROTOCOL_VERSION, RouteClaim},
    };
    use serde_json::json;
    const ISSUER: &str = "https://platform.test/api/modules";
    const NOW: i64 = 1_800_000_000;
    fn claims(
        tenant: Uuid,
        method: &str,
        path: &str,
        key: &str,
        marker: Option<GuestMediaAdmission>,
        body: &[u8],
    ) -> CallClaims {
        CallClaims {
            iss: ISSUER.into(),
            aud: "kn-native://kn-files".into(),
            sub: "kn-files".into(),
            tenant_id: Some(tenant.to_string()),
            tenant_slug: Some("test".into()),
            kpv: PROTOCOL_VERSION,
            htm: method.into(),
            htu: format!("kn-native://kn-files/routes{path}"),
            body_sha256: kn_jose::sha256_b64url(body),
            hct: None,
            idk: None,
            ath: None,
            pth: None,
            iat: NOW,
            exp: NOW + 15,
            jti: Uuid::new_v4().to_string(),
            caller: None,
            route: Some(RouteClaim {
                key: key.into(),
                url: format!("https://platform.test/test/modules/kn-files{path}"),
                client: marker.map(|_| "192.0.2.12".to_owned()),
                ui: None,
                settings: None,
                acts_for: None,
                deadline: Some((NOW + 15) * 1000),
                guest_media_admission: marker,
            }),
            scope: None,
        }
    }
    #[test]
    fn intake_assertion_and_original_body_are_bound() {
        let key = SigningKey::generate().unwrap().0;
        let keys = KeySet::new(vec![key.public_key().clone()]);
        let catalog = core_model::Prefixes::of([("fixture", "rec")]).wire("fixture", &Uuid::now_v7().to_string());
        let body=json!({"data":{"type":"public-media-uploads","attributes":{"collection":"photos","catalogKey":catalog,"name":"photo.png","contentType":"image/png","size":12,"sha256":"a".repeat(64)}}}).to_string();
        let tenant = Uuid::now_v7();
        let current = claims(
            tenant,
            "POST",
            "/public-media-uploads",
            "public-media-uploads",
            Some(GuestMediaAdmission::Intake),
            body.as_bytes(),
        );
        let verified = verify(&key.sign(CALL_TYP, &current).unwrap(), &keys, ISSUER, NOW * 1000).unwrap();
        assert_eq!(verified.tenant.as_uuid(), tenant);
        let request = Request::PrepareIntake {
            assertion: "unused".into(),
            body: URL_SAFE_NO_PAD.encode(&body),
        };
        assert!(admits(&verified, &request).is_ok());
        let tampered = Request::PrepareIntake {
            assertion: "unused".into(),
            body: URL_SAFE_NO_PAD.encode(b"{}"),
        };
        assert!(admits(&verified, &tampered).is_err());
        let mut missing = current.clone();
        missing.route.as_mut().unwrap().guest_media_admission = None;
        assert!(verify(&key.sign(CALL_TYP, &missing).unwrap(), &keys, ISSUER, NOW * 1000).is_err());
        let mut wrong = current.clone();
        wrong.htm = "GET".to_owned();
        assert!(verify(&key.sign(CALL_TYP, &wrong).unwrap(), &keys, ISSUER, NOW * 1000).is_err());
        let mut wrong = current.clone();
        wrong.route.as_mut().unwrap().url =
            "https://platform.test/foreign/modules/kn-files/public-media-uploads".into();
        assert!(verify(&key.sign(CALL_TYP, &wrong).unwrap(), &keys, ISSUER, NOW * 1000).is_err());
    }
    #[test]
    fn exact_completion_approval_and_sweep_are_closed() {
        let key = SigningKey::generate().unwrap().0;
        let keys = KeySet::new(vec![key.public_key().clone()]);
        let tenant = Uuid::now_v7();
        let upload = Uuid::new_v4();
        let receipt = Uuid::now_v7();
        let path = format!("/public-media-uploads/{upload}/completions");
        let completion = claims(
            tenant,
            "POST",
            &path,
            "public-media-completions",
            Some(GuestMediaAdmission::Completion),
            b"proof",
        );
        let verified = verify(&key.sign(CALL_TYP, &completion).unwrap(), &keys, ISSUER, NOW * 1000).unwrap();
        assert!(
            admits(
                &verified,
                &Request::PrepareCompletion {
                    assertion: String::new(),
                    upload_id: upload,
                    receipt_id: receipt
                }
            )
            .is_ok()
        );
        assert!(
            admits(
                &verified,
                &Request::PrepareCompletion {
                    assertion: String::new(),
                    upload_id: Uuid::new_v4(),
                    receipt_id: receipt
                }
            )
            .is_err()
        );
        let path = format!("/public-media-uploads/{upload}/approvals");
        let reject = json!({"data":{"type":"public-media-approvals","attributes":{"decision":"reject"}}}).to_string();
        let mut approval = claims(tenant, "POST", &path, "public-media-approvals", None, reject.as_bytes());
        approval.caller = Some(Caller {
            sub: Uuid::now_v7().to_string(),
            user_type: "INTERNAL".into(),
            source: None,
            via: None,
            nid: Some(tenant.to_string()),
            aid: Some(Uuid::now_v7().to_string()),
        });
        let verified = verify(&key.sign(CALL_TYP, &approval).unwrap(), &keys, ISSUER, NOW * 1000).unwrap();
        assert!(
            admits(
                &verified,
                &Request::Cancel {
                    assertion: String::new(),
                    upload_id: upload,
                    receipt_id: receipt,
                    body: Some(URL_SAFE_NO_PAD.encode(&reject))
                }
            )
            .is_ok()
        );
        let approve = reject.replace("reject", "approve");
        assert!(
            admits(
                &verified,
                &Request::ApprovePublication {
                    assertion: String::new(),
                    upload_id: upload,
                    receipt_id: receipt,
                    body: URL_SAFE_NO_PAD.encode(approve)
                }
            )
            .is_err()
        );
        let mut sweep = claims(tenant, "POST", "/jobs/sweep", "unused", None, b"");
        sweep.route = None;
        sweep.htu = "kn-native://kn-files/jobs/sweep".into();
        let verified = verify(&key.sign(CALL_TYP, &sweep).unwrap(), &keys, ISSUER, NOW * 1000).unwrap();
        assert!(
            admits(
                &verified,
                &Request::CompensatePristine {
                    assertion: String::new(),
                    upload_id: upload,
                    receipt_id: receipt
                }
            )
            .is_ok()
        );
        assert!(
            admits(
                &verified,
                &Request::PrepareIntake {
                    assertion: String::new(),
                    body: String::new()
                }
            )
            .is_err()
        );
    }
}
