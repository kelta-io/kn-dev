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
