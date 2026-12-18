//! The snapshots' reads and their refusals (kn-dev spec p10/07 R14-R19): who sees a row (R16),
//! who sees its content (R17, always against current policy), `_verify` and `_diff`.

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::Gate as _;
use core_api::error::ApiError;
use core_authz::records::{Identity, RecordCaller};
use core_metadata::snapshots::{Item, Kind, Spec, diff, verify as recompute};
use core_settings::api::RequestHead;
use kn_db::TenantTx;
use kn_service::RequestId;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::capture::Reading;
use super::store::{self, Snap};
use super::{MANAGE_SNAPSHOTS, SnapshotSettings, Snapshots, codes, meta, no_store, not_found, unprocessable};

/// One request's reader: identity, read transaction, caller, and what a read of content needs.
pub(crate) struct Opened<'db> {
    pub(crate) identity: Identity,
    pub(crate) caller: RecordCaller,
    pub(crate) tx: TenantTx<'db>,
    pub(crate) ready: core_api::records::ToolReady,
    pub(crate) view: kn_settings::View,
    pub(crate) limits: SnapshotSettings,
}

pub(crate) async fn open<'db>(state: &'db Snapshots, head: &RequestHead, write: bool) -> Result<Opened<'db>, ApiError> {
    let gate = state.records.gate();
    let identity = gate.identify(head).await?;
    if gate.subject(&identity).is_none() {
        return Err(ApiError::no_credential());
    }
    let scope = gate.scope(&identity);
    let view = match state.records.settings().tenant(scope.id()).await {
        Ok(view) => view,
        Err(_) => state.records.settings().platform(),
    };
    let binding = gate.binding(&identity);
    let db = state.records.db();
    let mut tx = if write {
        db.begin_tenant(&scope, binding).await
    } else {
        db.begin_tenant_read(&scope, binding).await
    }
    .map_err(|e| ApiError::internal(&e))?;
    let caller = gate.caller(&identity, &mut tx).await?;
    let ready = core_api::records::tool_ready(&state.records, &identity).await?;
    Ok(Opened {
        identity,
        caller,
        tx,
        ready,
        view: view.clone(),
        limits: SnapshotSettings::of_view(&view),
    })
}

/// Opens a read transaction as `identity` and finds snapshot `id` visible to it (R16).
async fn open_visible<'db>(
    state: &'db Snapshots,
    identity: Identity,
    scope: &kn_db::TenantScope,
    id: Uuid,
) -> Result<(Opened<'db>, Snap, String), ApiError> {
    let gate = state.records.gate();
    let view = match state.records.settings().tenant(scope.id()).await {
        Ok(view) => view,
        Err(_) => state.records.settings().platform(),
    };
    let mut tx = state
        .records
        .db()
        .begin_tenant_read(scope, gate.binding(&identity))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let caller = gate.caller(&identity, &mut tx).await?;
    let ready = core_api::records::tool_ready(&state.records, &identity).await?;
    let slug = identity.slug().to_owned();
    let mut opened = Opened {
        identity,
        caller,
        tx,
        ready,
        view: view.clone(),
        limits: SnapshotSettings::of_view(&view),
    };
    let snap = visible(state, &mut opened, &slug, &id.to_string()).await?;
    Ok((opened, snap, slug))
}

/// R25: snapshot `id` as a document's pin: visible to `identity` (R16) and its content readable
/// (R17); its id and digest.
pub(crate) async fn pin(
    state: &Snapshots,
    identity: &Identity,
    scope: &kn_db::TenantScope,
    id: Uuid,
) -> Result<(Uuid, String), ApiError> {
    let (mut opened, snap, slug) = open_visible(state, identity.clone(), scope, id).await?;
    let everything = all_items(&mut opened, &snap).await?;
    if !content_visible(state, &mut opened, &slug, &everything).await? {
        return Err(withheld());
    }
    Ok((id, snap.digest.clone()))
}

/// A calculation's configuration pin, projected in the transaction that checks its visibility.
pub(crate) async fn pinned_document(
    state: &Snapshots,
    identity: Identity,
    scope: &kn_db::TenantScope,
    id: Uuid,
) -> Result<Value, ApiError> {
    let (mut opened, snap, slug) = open_visible(state, identity, scope, id).await?;
    let items = all_items(&mut opened, &snap).await?;
    if !content_visible(state, &mut opened, &slug, &items).await? {
        return Err(withheld());
    }
    Ok(json!({
        "snapshot": id,
        "digest": snap.digest,
        "items": items.iter().map(|item| json!({
            "kind": item.kind.as_str(), "key": item.key, "value": item.value,
        })).collect::<Vec<_>>(),
    }))
}

/// `snapshot.read` (R23): the items of snapshot `id` the identity may read, under R16 and R17.
/// `Err(404)` for a snapshot the identity may not see, `403 SNAPSHOT_CONTENT_WITHHELD` for content
/// it may not read.
pub(crate) async fn read_items(
    state: &Snapshots,
    identity: Identity,
    scope: &kn_db::TenantScope,
    id: Uuid,
    kind: Option<&str>,
    collection: Option<&str>,
) -> Result<Vec<Item>, ApiError> {
    let (mut opened, snap, slug) = open_visible(state, identity, scope, id).await?;
    let everything = all_items(&mut opened, &snap).await?;
    if !content_visible(state, &mut opened, &slug, &everything).await? {
        return Err(withheld());
    }
    let max = usize::try_from(opened.limits.max_items).unwrap_or(usize::MAX);
    Ok(everything
        .into_iter()
        .filter(|i| kind.is_none_or(|k| i.kind.as_str() == k))
        .filter(|i| collection.is_none_or(|c| i.key.get("collection").and_then(Value::as_str) == Some(c)))
        .take(max)
        .collect())
}

impl Opened<'_> {
    fn user(&self) -> Option<Uuid> {
        match &self.caller {
            RecordCaller::User(p) => Some(p.user_id),
            _ => None,
        }
    }
}

/// R16: the capturer, a reader of the subject, or a holder of `MANAGE_SNAPSHOTS`.
async fn row_visible(state: &Snapshots, opened: &mut Opened<'_>, slug: &str, snap: &Snap) -> Result<bool, ApiError> {
    if snap.captured_by.is_some() && snap.captured_by == opened.user() {
        return Ok(true);
    }
    if state
        .records
        .gate()
        .permission_result(&opened.caller, MANAGE_SNAPSHOTS)?
    {
        return Ok(true);
    }
    let Some((collection, id)) = &snap.subject else {
        return Ok(false);
    };
    let (identity, caller, ready, view, limits) = (
        &opened.identity,
        &opened.caller,
        &opened.ready,
        &opened.view,
        &opened.limits,
    );
    let reading = Reading {
        state,
        identity,
        caller,
        ready,
        view,
        slug,
        request: Uuid::now_v7(),
        limits,
        flow: false,
    };
    Ok(reading
        .one(&mut opened.tx, collection, &id.to_string(), &["id".to_owned()])
        .await?
        .is_some())
}

/// R17: the viewer can read everything the snapshot holds, now.
async fn content_visible(
    state: &Snapshots,
    opened: &mut Opened<'_>,
    slug: &str,
    items: &[Item],
) -> Result<bool, ApiError> {
    for item in items.iter().filter(|i| !i.redacted) {
        let current = match item.kind {
            Kind::Setting => {
                let key = item.key.get("key").and_then(Value::as_str).unwrap_or_default();
                let ok = match opened.view.definition(key) {
                    None => false,
                    Some(d) => match d.exposure {
                        kn_settings::Exposure::Client => true,
                        kn_settings::Exposure::Admin => {
                            state.records.gate().permission_result(&opened.caller, "VIEW_SETUP")?
                        }
                        kn_settings::Exposure::Platform => false,
                    },
                };
                if !ok {
                    return Ok(false);
                }
                continue;
            }
            Kind::Config => {
                let kind = item
                    .key
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let name = item
                    .key
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                (kind, name)
            }
            Kind::Record => (
                item.key
                    .get("collection")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                item.key
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            ),
        };
        let stored: Vec<String> = item
            .value
            .as_object()
            .map(|m| m.iter().filter(|(_, v)| !v.is_null()).map(|(k, _)| k.clone()).collect())
            .unwrap_or_default();
        let fields: Vec<String> = if stored.is_empty() {
            vec!["id".to_owned()]
        } else {
            stored.clone()
        };
        let (identity, caller, ready, view, limits) = (
            &opened.identity,
            &opened.caller,
            &opened.ready,
            &opened.view,
            &opened.limits,
        );
        let reading = Reading {
            state,
            identity,
            caller,
            ready,
            view,
            slug,
            request: Uuid::now_v7(),
            limits,
            flow: false,
        };
        let Some(now) = reading.one(&mut opened.tx, &current.0, &current.1, &fields).await? else {
            return Ok(false);
        };
        let served = now.value.as_object().cloned().unwrap_or_default();
        if stored.iter().any(|f| !served.contains_key(f)) {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn item_json(item: &Item) -> Value {
    json!({
        "kind": item.kind.as_str(),
        "key": item.key,
        "version": item.version,
        "value": if item.redacted { Value::Null } else { item.value.clone() },
        "fieldsOmitted": item.fields_omitted,
        "redacted": item.redacted,
        "digest": item.digest,
    })
}

fn withheld() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        codes::CONTENT_WITHHELD,
        "the snapshot holds content the caller may not read",
    )
}

fn parse_id(state: &Snapshots, id: &str) -> Result<Uuid, ApiError> {
    state
        .records
        .stored_id(super::DATA_SNAPSHOTS, id)
        .or_else(|| Uuid::try_parse(id).ok())
        .ok_or_else(not_found)
}

fn query_pairs(raw: Option<&str>) -> Vec<(String, String)> {
    raw.map(|r| url::form_urlencoded::parse(r.as_bytes()).into_owned().collect())
        .unwrap_or_default()
}

fn param<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

fn page_size(pairs: &[(String, String)], max: usize) -> usize {
    param(pairs, "page[size]")
        .and_then(|s| s.parse::<usize>().ok())
        .map_or(50, |n| n.clamp(1, max))
}

/// The snapshot `id` as its reader may see it, `404` otherwise (R16).
async fn visible(state: &Snapshots, opened: &mut Opened<'_>, slug: &str, id: &str) -> Result<Snap, ApiError> {
    let id = parse_id(state, id)?;
    let snap = store::by_id(&mut opened.tx, id)
        .await
        .map_err(|e| ApiError::internal(&e))?
        .ok_or_else(not_found)?;
    if !row_visible(state, opened, slug, &snap).await? {
        return Err(not_found());
    }
    Ok(snap)
}

async fn all_items(opened: &mut Opened<'_>, snap: &Snap) -> Result<Vec<Item>, ApiError> {
    store::items(&mut opened.tx, snap.id, None, None, 0, i64::MAX)
        .await
        .map_err(|e| ApiError::internal(&e))
}

/// `GET /{slug}/api/data-snapshots`.
pub(crate) async fn list(
    State(state): State<Snapshots>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    RawQuery(raw): RawQuery,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, state.records.settings());
    let answer = async {
        let mut opened = open(&state, &head, false).await?;
        let pairs = query_pairs(raw.as_deref());
        let size = page_size(&pairs, 100);
        let manager = state
            .records
            .gate()
            .permission_result(&opened.caller, MANAGE_SNAPSHOTS)?;
        let mut filter = store::Filter {
            spec: param(&pairs, "filter[spec]").map(str::to_owned),
            digest: param(&pairs, "filter[digest]").map(str::to_owned),
            subject: match (param(&pairs, "filter[subjectType]"), param(&pairs, "filter[subject]")) {
                (Some(collection), Some(id)) => {
                    let stored = super::subject_id(&state, &mut opened.tx, collection, id).await?;
                    let id = stored.ok_or_else(|| {
                        ApiError::of(
                            kn_jsonapi::ErrorObject::new(
                                StatusCode::BAD_REQUEST,
                                kn_jsonapi::INVALID_QUERY,
                                "Invalid subject id",
                            )
                            .with_source(kn_jsonapi::Source::Parameter("filter[subject]".into())),
                        )
                    })?;
                    Some((collection.to_owned(), id))
                }
                (None, None) => None,
                (None, Some(_)) => {
                    return Err(ApiError::required_parameter(
                        "filter[subjectType]",
                        "The subject type is required",
                    ));
                }
                (Some(_), None) => {
                    return Err(ApiError::required_parameter(
                        "filter[subject]",
                        "The subject id is required",
                    ));
                }
            },
            candidates_for: if manager { None } else { opened.user() },
            after: None,
        };
        if let Some(after) = param(&pairs, "page[after]") {
            let id = parse_id(&state, after)?;
            let row = store::by_id(&mut opened.tx, id)
                .await
                .map_err(|e| ApiError::internal(&e))?;
            filter.after = row.map(|r| (r.captured_micros, r.id));
        }
        let mut page: Vec<Snap> = Vec::new();
        let mut more = false;
        loop {
            let batch = store::list(&mut opened.tx, &filter, i64::try_from(size + 1).unwrap_or(101))
                .await
                .map_err(|e| ApiError::internal(&e))?;
            let fetched = batch.len();
            let Some(last) = batch.last() else { break };
            filter.after = Some((last.captured_micros, last.id));
            for snap in batch {
                if !row_visible(&state, &mut opened, &slug, &snap).await? {
                    continue;
                }
                if page.len() == size {
                    more = true;
                    break;
                }
                page.push(snap);
            }
            if more || fetched <= size {
                break;
            }
        }
        let mut links = Map::new();
        links.insert("self".to_owned(), json!(format!("/{slug}/api/data-snapshots")));
        if more && let Some(last) = page.last() {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query.extend_pairs(pairs.iter().filter(|(name, _)| name.starts_with("filter[")));
            query.append_pair("page[after]", &last.id.to_string());
            query.append_pair("page[size]", &size.to_string());
            links.insert(
                "next".to_owned(),
                json!(format!("/{slug}/api/data-snapshots?{}", query.finish())),
            );
        }
        Ok(json!({"links": links, "data": page.iter().map(|s| super::resource(&slug, s)).collect::<Vec<_>>()}))
    }
    .await;
    no_store(match answer {
        Ok(body) => ctx.document(StatusCode::OK, &body),
        Err(error) => ctx.error(error),
    })
}

/// `GET /{slug}/api/data-snapshots/{id}`.
pub(crate) async fn get(
    State(state): State<Snapshots>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, state.records.settings());
    let answer = async {
        let mut opened = open(&state, &head, false).await?;
        let snap = visible(&state, &mut opened, &slug, &id).await?;
        let items = all_items(&mut opened, &snap).await?;
        let mut data = super::resource(&slug, &snap);
        let mut document = json!({"links": {"self": data["links"]["self"].clone()}});
        if content_visible(&state, &mut opened, &slug, &items).await? {
            data["attributes"]["items"] = Value::Array(items.iter().map(item_json).collect());
        } else {
            document["meta"] = json!({"contentWithheld": true});
        }
        document["data"] = data;
        Ok(document)
    }
    .await;
    no_store(match answer {
        Ok(body) => ctx.document(StatusCode::OK, &body),
        Err(error) => ctx.error(error),
    })
}

/// `GET /{slug}/api/data-snapshots/{id}/items`.
pub(crate) async fn items(
    State(state): State<Snapshots>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, state.records.settings());
    let answer = async {
        let mut opened = open(&state, &head, false).await?;
        let snap = visible(&state, &mut opened, &slug, &id).await?;
        let everything = all_items(&mut opened, &snap).await?;
        if !content_visible(&state, &mut opened, &slug, &everything).await? {
            return Err(withheld());
        }
        let pairs = query_pairs(raw.as_deref());
        let size = page_size(&pairs, 500);
        let offset = param(&pairs, "page[after]")
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0);
        let kind = param(&pairs, "filter[kind]");
        let collection = param(&pairs, "filter[collection]");
        let kept: Vec<&Item> = everything
            .iter()
            .filter(|i| kind.is_none_or(|k| i.kind.as_str() == k))
            .filter(|i| collection.is_none_or(|c| i.key.get("collection").and_then(Value::as_str) == Some(c)))
            .collect();
        let page: Vec<Value> = kept.iter().skip(offset).take(size).map(|i| item_json(i)).collect();
        let mut links = Map::new();
        links.insert(
            "self".to_owned(),
            json!(format!("/{slug}/api/data-snapshots/{}/items", snap.id)),
        );
        if offset + size < kept.len() {
            links.insert(
                "next".to_owned(),
                json!(format!(
                    "/{slug}/api/data-snapshots/{}/items?page[after]={}&page[size]={size}",
                    snap.id,
                    offset + size
                )),
            );
        }
        Ok(json!({"links": links, "data": page, "meta": {"itemCount": kept.len()}}))
    }
    .await;
    no_store(match answer {
        Ok(body) => ctx.document(StatusCode::OK, &body),
        Err(error) => ctx.error(error),
    })
}

/// `GET /{slug}/api/data-snapshots/{id}/_verify` (R18).
pub(crate) async fn verify_route(
    State(state): State<Snapshots>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.records.settings());
    let answer = async {
        let mut opened = open(&state, &head, false).await?;
        let snap = visible(&state, &mut opened, &slug, &id).await?;
        let stored = all_items(&mut opened, &snap).await?;
        if !content_visible(&state, &mut opened, &slug, &stored).await? {
            return Err(withheld());
        }
        let result = recompute(&snap.spec, &snap.algorithm, &snap.digest, &stored);
        let failing: Vec<Value> = result
            .failing
            .iter()
            .map(|(kind, key)| json!({"kind": kind.as_str(), "key": key, "ok": false}))
            .collect();
        let body = json!({
            "data": {
                "type": "data-snapshot-verifications",
                "id": snap.id.to_string(),
                "attributes": {
                    "matches": result.matches,
                    "algorithm": result.algorithm,
                    "items": failing,
                    "redacted": result.redacted,
                },
            }
        });
        if !result.matches {
            // R18: a mismatch is audited, in its own write transaction.
            let gate = state.records.gate();
            if let Some(actor) = gate.actor(&opened.caller) {
                let scope = gate.scope(&opened.identity);
                let mut tx = state
                    .records
                    .db()
                    .begin_tenant(&scope, gate.binding(&opened.identity))
                    .await
                    .map_err(|e| ApiError::internal(&e))?;
                let pending = super::capture::audit(
                    &state,
                    &mut tx,
                    &opened.identity,
                    &actor,
                    request_id.as_str(),
                    Some(&head),
                    super::events::VERIFY_FAILED,
                    &snap,
                    &json!({"spec": snap.spec, "failing": result.failing.len()}),
                )
                .await?;
                state
                    .emitter
                    .outbox()
                    .commit(tx, vec![pending])
                    .await
                    .map_err(|e| ApiError::internal(&e))?;
            }
        }
        Ok(body)
    }
    .await;
    no_store(match answer {
        Ok(body) => ctx.document(StatusCode::OK, &body),
        Err(error) => ctx.error(error),
    })
}

/// `GET /{slug}/api/data-snapshots/{id}/_diff[?withSnapshot=]` (R19).
pub(crate) async fn diff_route(
    State(state): State<Snapshots>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, state.records.settings());
    let answer = async {
        let mut opened = open(&state, &head, false).await?;
        let left = visible(&state, &mut opened, &slug, &id).await?;
        let left_items = all_items(&mut opened, &left).await?;
        if !content_visible(&state, &mut opened, &slug, &left_items).await? {
            return Err(withheld());
        }
        let pairs = query_pairs(raw.as_deref());
        let (right_items, against) = if let Some(other) = param(&pairs, "withSnapshot") {
            let right = visible(&state, &mut opened, &slug, other).await?;
            let items = all_items(&mut opened, &right).await?;
            if !content_visible(&state, &mut opened, &slug, &items).await? {
                return Err(withheld());
            }
            (items, json!(right.id.to_string()))
        } else {
            // Live: the same selectors, read as the caller reads now.
            let row = store::spec(&mut opened.tx, &left.spec)
                .await
                .map_err(|e| ApiError::internal(&e))?
                .ok_or_else(|| {
                    unprocessable("SNAPSHOT_SPEC_GONE", "the snapshot's spec no longer exists", Map::new())
                })?;
            let max = usize::try_from(opened.limits.max_selectors).unwrap_or(50);
            let spec = Spec::parse(&row.attributes, max)
                .map_err(|_| unprocessable("SNAPSHOT_SPEC_GONE", "the spec is not valid", Map::new()))?;
            let supplied = left.parameters.as_object().cloned().unwrap_or_default();
            let args = spec.arguments(&supplied).map_err(|_| {
                unprocessable(
                    "SNAPSHOT_SPEC_GONE",
                    "the parameters no longer fit the spec",
                    Map::new(),
                )
            })?;
            let (identity, caller, ready, view, limits) = (
                &opened.identity,
                &opened.caller,
                &opened.ready,
                &opened.view,
                &opened.limits,
            );
            let reading = Reading {
                state: &state,
                identity,
                caller,
                ready,
                view,
                slug: &slug,
                request: Uuid::now_v7(),
                limits,
                flow: false,
            };
            let (items, _) = reading.items(&mut opened.tx, &spec, &args).await?;
            (items, json!("live"))
        };
        let result = diff::compare(&left_items, &right_items);
        let mut data = diff::to_json(&result);
        data.insert("type".to_owned(), json!("data-snapshot-diffs"));
        data.insert("id".to_owned(), json!(left.id.to_string()));
        Ok(json!({"data": data, "meta": {"identical": result.identical, "against": against}}))
    }
    .await;
    no_store(match answer {
        Ok(body) => ctx.document(StatusCode::OK, &body),
        Err(error) => ctx.error(error),
    })
}

/// `PATCH`: a snapshot never changes (R14).
pub(crate) async fn patch(
    State(state): State<Snapshots>,
    request_id: RequestId,
    head: RequestHead,
    Path((_slug, _id)): Path<(String, String)>,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, state.records.settings());
    // A caller with no subject is refused first, like every record route (spec p2/25).
    let gate = state.records.gate();
    match gate.identify(&head).await {
        Ok(identity) if gate.subject(&identity).is_none() => return no_store(ctx.error(ApiError::no_credential())),
        Err(error) => return no_store(ctx.error(error)),
        Ok(_) => {}
    }
    no_store(
        ctx.error(
            ApiError::new(StatusCode::FORBIDDEN, "FORBIDDEN", "a snapshot never changes")
                .with_meta(meta(&[("reason", json!("immutable"))])),
        ),
    )
}

/// `DELETE` (R14, R21): `MANAGE_SNAPSHOTS`, past the minimum age; never a referenced snapshot.
pub(crate) async fn delete(
    State(state): State<Snapshots>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.records.settings());
    let answer = async {
        let mut opened = open(&state, &head, true).await?;
        let gate = state.records.gate();
        if !gate.permission_result(&opened.caller, MANAGE_SNAPSHOTS)? {
            let _ = parse_id(&state, &id)?;
            return Err(not_found());
        }
        let snap = visible(&state, &mut opened, &slug, &id).await?;
        let age_micros = i64::try_from(opened.limits.min_age_days)
            .unwrap_or(0)
            .saturating_mul(86_400_000_000);
        let now = store::transaction_micros(&mut opened.tx)
            .await
            .map_err(|e| ApiError::internal(&e))?;
        if snap.captured_micros.saturating_add(age_micros) > now {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "the snapshot is younger than snapshots.min-age-before-delete-days",
            ));
        }
        if store::held(&mut opened.tx, snap.id)
            .await
            .map_err(|e| ApiError::internal(&e))?
        {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "IN_USE",
                "a record references the snapshot",
            ));
        }
        let actor = gate.actor(&opened.caller).ok_or_else(ApiError::unauthorized)?;
        store::delete(&mut opened.tx, snap.id)
            .await
            .map_err(|e| ApiError::internal(&e))?;
        let pending = super::capture::audit(
            &state,
            &mut opened.tx,
            &opened.identity,
            &actor,
            request_id.as_str(),
            Some(&head),
            super::events::DELETED,
            &snap,
            &json!({"spec": snap.spec, "digest": snap.digest, "reason": "manual"}),
        )
        .await?;
        state
            .emitter
            .outbox()
            .commit(opened.tx, vec![pending])
            .await
            .map_err(|e| ApiError::internal(&e))?;
        Ok(())
    }
    .await;
    no_store(match answer {
        Ok(()) => axum::response::IntoResponse::into_response(StatusCode::NO_CONTENT),
        Err(error) => ctx.error(error),
    })
}
