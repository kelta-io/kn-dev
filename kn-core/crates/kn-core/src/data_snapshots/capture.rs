//! Capture (kn-dev spec p10/07 R8-R13, R24, R28, R29): the checks in R9's order, one consistent
//! read as the caller, the size limits, then one write transaction.

use std::collections::BTreeMap;
use tokio::time::Instant;

use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use bytes::Bytes;
use core_api::Gate as _;
use core_api::error::ApiError;
use core_authz::records::{Identity, RecordCaller};
use core_metadata::snapshots::{Item, Kind, Setting, Spec, snapshot_digest};
use core_settings::api::RequestHead;
use kn_db::TenantTx;
use kn_service::RequestId;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::store::{self, Snap};
use super::{SnapshotSettings, Snapshots, codes, invalid, meta, no_store, not_found, unprocessable};

/// The permission every API call needs.
const API_ACCESS: &str = "API_ACCESS";

/// A capture's body (R8).
pub(crate) struct Body {
    pub(crate) spec: String,
    pub(crate) params: Map<String, Value>,
    pub(crate) label: Option<String>,
    pub(crate) retain_days: Option<u64>,
    pub(crate) subject: Option<(String, String)>,
}

/// R9 (1): the body's members, each refusal `400` at its pointer.
pub(crate) fn body(bytes: &[u8]) -> Result<Body, ApiError> {
    let document: Value = serde_json::from_slice(bytes).map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD",
            "the body is not a JSON document",
        )
    })?;
    if document.pointer("/data/type").and_then(Value::as_str) != Some(super::DATA_SNAPSHOTS) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "TYPE_MISMATCH",
            "the resource's type is data-snapshots",
        ));
    }
    let attributes = document
        .pointer("/data/attributes")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("spec", "required", "spec is required"))?;
    let spec = match attributes.get("spec") {
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        None | Some(Value::Null) => return Err(invalid("spec", "required", "spec is required")),
        Some(_) => return Err(invalid("spec", "type", "spec is a string")),
    };
    let params = match attributes.get("params") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(m)) => m.clone(),
        Some(_) => return Err(invalid("params", "type", "params is an object")),
    };
    let label = match attributes.get("label") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.chars().count() <= 200 => Some(s.clone()),
        Some(_) => {
            return Err(invalid(
                "label",
                "maxLength",
                "label is a string of at most 200 characters",
            ));
        }
    };
    let retain_days = match attributes.get("retainDays") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .ok_or_else(|| invalid("retainDays", "type", "retainDays is a whole number"))?,
        ),
    };
    let subject = match document.pointer("/data/relationships/subject/data") {
        None | Some(Value::Null) => None,
        Some(Value::Object(m)) => {
            let collection = m.get("type").and_then(Value::as_str);
            let id = m
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| core_api::body::stored_uuid(id).is_some());
            match (collection, id) {
                (Some(c), Some(id)) => Some((c.to_owned(), id.to_owned())),
                _ => return Err(invalid("subject", "format", "subject is {type, id} of a record")),
            }
        }
        Some(_) => return Err(invalid("subject", "type", "subject is a resource identifier")),
    };
    Ok(Body {
        spec,
        params,
        label,
        retain_days,
        subject,
    })
}

/// What a read of a spec's items needs.
pub(crate) struct Reading<'a> {
    pub(crate) state: &'a Snapshots,
    pub(crate) identity: &'a Identity,
    pub(crate) caller: &'a RecordCaller,
    pub(crate) ready: &'a core_api::records::ToolReady,
    pub(crate) view: &'a kn_settings::View,
    pub(crate) slug: &'a str,
    pub(crate) request: Uuid,
    pub(crate) limits: &'a SnapshotSettings,
    /// A flow run's read: the collection needs `flowAccess` (kn-dev spec p3/06 C12, R22).
    pub(crate) flow: bool,
}

fn hidden(item: &str) -> ApiError {
    unprocessable(
        codes::ITEM_HIDDEN,
        "an item the spec names is not readable",
        meta(&[("item", json!(item))]),
    )
}

fn too_large(limit: &str, value: u64) -> ApiError {
    unprocessable(
        codes::TOO_LARGE,
        "the snapshot is too large",
        meta(&[("limit", json!(limit)), ("value", json!(value))]),
    )
}

/// A served resource as an item's value (R12): attributes, with references as ids.
pub(crate) fn value_of(resource: &Value) -> (Map<String, Value>, Option<i64>) {
    let mut value = resource
        .get("attributes")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(rels) = resource.get("relationships").and_then(Value::as_object) {
        for (name, rel) in rels {
            match rel.get("data") {
                Some(Value::Object(m)) => {
                    if let Some(id) = m.get("id") {
                        value.insert(name.clone(), id.clone());
                    }
                }
                Some(Value::Array(list)) => {
                    let ids: Vec<Value> = list.iter().filter_map(|m| m.get("id").cloned()).collect();
                    value.insert(name.clone(), Value::Array(ids));
                }
                _ => {}
            }
        }
    }
    let version = resource
        .pointer("/meta/version")
        .or_else(|| resource.pointer("/attributes/version"))
        .and_then(Value::as_i64);
    (value, version)
}

impl Reading<'_> {
    async fn read(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &str,
        id: Option<&str>,
        params: Vec<(String, String)>,
    ) -> Result<Value, ApiError> {
        if self.flow {
            let engine = crate::documents::access::engine_of(&self.state.records, self.identity, self.caller);
            let resolved = engine
                .resolve(tx, collection, core_query::engine::Fresh::Registry)
                .await
                .map_err(ApiError::from)?;
            if !resolved.collection.spec.flow_access.reads() {
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    core_api::records::FLOW_ACCESS_DENIED,
                    format!("Flows may not read {collection} records"),
                ));
            }
        }
        let read = core_api::records::SnapshotRead {
            slug: self.slug,
            collection,
            id,
            params,
            request: self.request,
        };
        core_api::records::snapshot_read(&self.state.records, self.identity, self.ready, tx, &read).await
    }

    /// One record by id, or the item `None` when the caller cannot read it (R10).
    pub(crate) async fn one(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &str,
        id: &str,
        fields: &[String],
    ) -> Result<Option<Item>, ApiError> {
        let mut params = Vec::new();
        if !fields.is_empty() {
            params.push((format!("fields[{collection}]"), fields.join(",")));
        }
        let wire_id = self.state.records.engine().wire_id(tx.tenant(), collection, id);
        let answer = match self.read(tx, collection, Some(&wire_id), params).await {
            Ok(answer) => answer,
            Err(error)
                if error.code() == "NOT_FOUND"
                    || (error.status() == StatusCode::FORBIDDEN
                        && error.code() != core_api::records::FLOW_ACCESS_DENIED) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let data = answer.get("data").cloned().unwrap_or(Value::Null);
        let (value, version) = value_of(&data);
        let omitted: Vec<String> = fields.iter().filter(|f| !value.contains_key(*f)).cloned().collect();
        let mut key = Map::new();
        key.insert("collection".to_owned(), json!(collection));
        key.insert(
            "id".to_owned(),
            json!(data.get("id").and_then(Value::as_str).unwrap_or(id)),
        );
        Ok(Some(Item::new(
            Kind::Record,
            key,
            version,
            Value::Object(value),
            omitted,
        )))
    }

    /// Every item of the spec bound to `args`, in selector order (R9 step 5).
    pub(crate) async fn items(
        &self,
        tx: &mut TenantTx<'_>,
        spec: &Spec,
        args: &BTreeMap<String, Value>,
    ) -> Result<(Vec<Item>, Vec<String>), ApiError> {
        let mut items: Vec<Item> = Vec::new();
        let mut empty = Vec::new();
        let max = usize::try_from(self.limits.max_items).unwrap_or(usize::MAX);
        let mut bytes = 0usize;
        let mut push = |items: &mut Vec<Item>, item: Item| -> Result<(), ApiError> {
            bytes += item.value.to_string().len();
            if items.len() + 1 > max {
                return Err(too_large("max-items", self.limits.max_items));
            }
            if u64::try_from(bytes).unwrap_or(u64::MAX) > self.limits.max_bytes {
                return Err(too_large("max-bytes", self.limits.max_bytes));
            }
            items.push(item);
            Ok(())
        };
        for selector in &spec.settings {
            let keys: Vec<String> = match selector {
                Setting::Key(key) => vec![key.clone()],
                Setting::Prefix(prefix) => {
                    let mut keys: Vec<String> = self
                        .view
                        .registry()
                        .definitions()
                        .filter(|d| d.key.starts_with(prefix.as_str()))
                        .map(|d| d.key.clone())
                        .collect();
                    keys.sort();
                    if keys.is_empty() {
                        empty.push(prefix.clone());
                    }
                    keys
                }
            };
            for key in keys {
                let readable = match self.view.definition(&key) {
                    None => false,
                    Some(d) => match d.exposure {
                        kn_settings::Exposure::Client => true,
                        kn_settings::Exposure::Admin => {
                            self.state.records.gate().permission_result(self.caller, "VIEW_SETUP")?
                        }
                        kn_settings::Exposure::Platform => false,
                    },
                };
                if !readable {
                    if matches!(selector, Setting::Prefix(_)) {
                        continue;
                    }
                    return Err(hidden(&key));
                }
                let effective = self.view.effective(&key).map_err(|_| hidden(&key))?;
                let source = kn_settings::SourceDoc::from(effective.source);
                let mut k = Map::new();
                k.insert("key".to_owned(), json!(key));
                push(
                    &mut items,
                    Item::new(
                        Kind::Setting,
                        k,
                        None,
                        json!({"value": effective.value, "source": {"scope": source.scope, "scopeId": source.scope_id}}),
                        Vec::new(),
                    ),
                )?;
            }
        }
        for (kind, name) in &spec.config {
            let Some(item) = self.one(tx, kind, name, &[]).await? else {
                return Err(hidden(&format!("{kind}/{name}")));
            };
            let mut k = Map::new();
            k.insert("type".to_owned(), json!(kind));
            k.insert("name".to_owned(), json!(name));
            push(
                &mut items,
                Item::new(Kind::Config, k, item.version, item.value, item.fields_omitted),
            )?;
        }
        for selector in &spec.records {
            let bound = selector.bind(args);
            if let Some(id) = &bound.id {
                match self.one(tx, &bound.collection, id, &selector.fields).await? {
                    Some(item) => push(&mut items, item)?,
                    None => return Err(hidden(&format!("{}/{}", bound.collection, id))),
                }
                continue;
            }
            let cap = bound
                .limit
                .unwrap_or(self.limits.max_records_per_selector)
                .min(self.limits.max_records_per_selector);
            let mut query: Vec<(String, String)> =
                bound.query.iter().filter(|(k, _)| k != "page[size]").cloned().collect();
            query.push(("page[size]".to_owned(), cap.to_string()));
            let answer = self.read(tx, &bound.collection, None, query).await?;
            let rows = answer
                .get("data")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for row in rows.iter().take(usize::try_from(cap).unwrap_or(usize::MAX)) {
                let (value, version) = value_of(row);
                let id = row.get("id").and_then(Value::as_str).unwrap_or_default();
                let omitted: Vec<String> = selector
                    .fields
                    .iter()
                    .filter(|f| !value.contains_key(*f))
                    .cloned()
                    .collect();
                let mut k = Map::new();
                k.insert("collection".to_owned(), json!(bound.collection));
                k.insert("id".to_owned(), json!(id));
                push(
                    &mut items,
                    Item::new(Kind::Record, k, version, Value::Object(value), omitted),
                )?;
            }
        }
        Ok((items, empty))
    }
}

fn timeout() -> ApiError {
    ApiError::new(
        StatusCode::GATEWAY_TIMEOUT,
        "REQUEST_TIMEOUT",
        "the capture took too long; nothing was written",
    )
}

/// The audit event of a capture or a delete on `snap` (R24, R20, R18).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn audit(
    state: &Snapshots,
    tx: &mut TenantTx<'_>,
    identity: &Identity,
    actor: &core_metadata::Actor,
    correlation: &str,
    head: Option<&RequestHead>,
    name: &str,
    snap: &Snap,
    details: &Value,
) -> Result<kn_outbox::PendingReceipt, ApiError> {
    let queue = state
        .emitter
        .audit()
        .ok_or_else(|| ApiError::internal(&"snapshots need the audit queue"))?;
    let agent = head
        .and_then(|h| h.headers.get(header::USER_AGENT))
        .and_then(|v| v.to_str().ok());
    let ip = state.records.gate().client_ip(identity);
    let client = (ip.is_some() || agent.is_some()).then(|| kn_audit::Client::new(ip, agent));
    let event = core_metadata::audit::builder(name, actor, Some(correlation), client.as_ref())
        .target(Some(kn_audit::Target::new("data-snapshot", snap.id.to_string(), None)))
        .details(details)
        .build()
        .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))?;
    kn_audit::enqueue(queue, tx, event)
        .await
        .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))
}

/// R9 steps 1-6: everything before the write.
pub(crate) struct Prepared {
    pub(crate) snap: Snap,
    pub(crate) items: Vec<Item>,
    pub(crate) empty: Vec<String>,
    pub(crate) node: Uuid,
    pub(crate) user: Uuid,
    pub(crate) actor: core_metadata::Actor,
}

/// R9 steps 1-6 for an already parsed body, in a read-only transaction at snapshot isolation.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn prepare(
    state: &Snapshots,
    identity: &Identity,
    scope: &kn_db::TenantScope,
    slug: &str,
    body: Body,
    limits: &SnapshotSettings,
    view: &kn_settings::View,
    flow: bool,
) -> Result<Prepared, ApiError> {
    let started = Instant::now();
    let records = &state.records;
    let gate = records.gate();
    if gate.subject(identity).is_none() {
        return Err(ApiError::no_credential());
    }
    let binding = gate.binding(identity);
    let ready = core_api::records::tool_ready(records, identity).await?;
    // R10: one read-only transaction at snapshot isolation.
    let mut tx = records
        .db()
        .begin_tenant_read(scope, binding)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    tx.bound_statements(Some(started + limits.deadline.min(limits.request_timeout)))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let caller = gate.caller(identity, &mut tx).await?;
    let user = match &caller {
        RecordCaller::User(p) => p.user_id,
        _ => return Err(ApiError::unauthorized()),
    };
    let actor = gate.actor(&caller).ok_or_else(ApiError::unauthorized)?;
    // R9 (1): the spec.
    let row = store::spec(&mut tx, &body.spec)
        .await
        .map_err(|e| ApiError::internal(&e))?
        .filter(|s| s.active)
        .ok_or_else(|| invalid("spec", "reference", "no such active spec"))?;
    let max_selectors = usize::try_from(limits.max_selectors).unwrap_or(50);
    let spec = Spec::parse(&row.attributes, max_selectors)
        .map_err(|_| invalid("spec", "snapshotSpec", "the spec is not valid"))?;
    let args = spec.arguments(&body.params).map_err(|problems| {
        let first = problems.into_iter().next();
        let member = first
            .as_ref()
            .and_then(|p| p.pointer.strip_prefix("/data/attributes/"))
            .unwrap_or("params")
            .to_owned();
        invalid(
            &member,
            "invalid",
            first.as_ref().map_or("invalid params", |p| p.message.as_str()),
        )
    })?;
    let spec_days = row
        .retain_days
        .and_then(|d| u64::try_from(d).ok())
        .filter(|d| *d > 0)
        .unwrap_or(limits.default_retain_days);
    let days = match body.retain_days {
        Some(d) if d < spec_days => {
            return Err(invalid("retainDays", "minValue", "retainDays is at least the spec's"));
        }
        Some(d) => d,
        None => spec_days,
    };
    if limits.max_retain_days > 0 && days > limits.max_retain_days {
        return Err(invalid(
            "retainDays",
            "maxValue",
            "retainDays is past snapshots.max-retain-days",
        ));
    }
    // R9 (2).
    if let Some(permission) = &row.permission
        && !gate.permission_result(&caller, permission)?
    {
        return Err(ApiError::forbidden("capture", super::DATA_SNAPSHOTS));
    }
    if !gate.permission_result(&caller, API_ACCESS)? {
        return Err(ApiError::forbidden("capture", super::DATA_SNAPSHOTS));
    }
    let reading = Reading {
        state,
        identity,
        caller: &caller,
        ready: &ready,
        view,
        slug,
        request: Uuid::now_v7(),
        limits,
        flow,
    };
    // R9 (3).
    let subject = if let Some((collection, id)) = body.subject {
        let stored = super::subject_id(state, &mut tx, &collection, &id)
            .await?
            .ok_or_else(not_found)?;
        if reading
            .one(&mut tx, &collection, &id, &["id".to_owned()])
            .await?
            .is_none()
        {
            return Err(not_found());
        }
        Some((collection, stored))
    } else {
        None
    };
    let node = tx.node();
    let captured_micros = store::transaction_micros(&mut tx)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    // R9 (5), (6).
    let (items, empty) = tokio::time::timeout(limits.deadline, reading.items(&mut tx, &spec, &args))
        .await
        .map_err(|_| timeout())??;
    drop(tx);
    let digest = snapshot_digest(&row.name, &items);
    let bytes: usize = items.iter().map(|i| i.value.to_string().len()).sum();
    let snap = Snap {
        id: Uuid::now_v7(),
        spec: row.name.clone(),
        spec_version: row.version,
        label: body.label,
        parameters: Value::Object(body.params),
        algorithm: core_metadata::snapshots::ALGORITHM.to_owned(),
        digest,
        item_count: i32::try_from(items.len()).unwrap_or(i32::MAX),
        byte_size: i32::try_from(bytes).unwrap_or(i32::MAX),
        captured_micros,
        captured_by: Some(user),
        subject,
        retain_micros: (days > 0)
            .then(|| captured_micros.saturating_add(i64::try_from(days).unwrap_or(0).saturating_mul(86_400_000_000))),
    };
    Ok(Prepared {
        snap,
        items,
        empty,
        node,
        user,
        actor,
    })
}

/// R9 step 7 in `tx`: the lock, the budget, the rows, the audit event and `record.created`.
/// The caller commits with the receipts.
pub(crate) async fn write(
    state: &Snapshots,
    tx: &mut TenantTx<'_>,
    identity: &Identity,
    correlation: &str,
    head: Option<&RequestHead>,
    limits: &SnapshotSettings,
    prepared: &Prepared,
) -> Result<Vec<kn_outbox::PendingReceipt>, ApiError> {
    let Prepared {
        snap,
        items,
        node,
        user,
        actor,
        ..
    } = prepared;
    let (node, user) = (*node, *user);
    store::lock_tenant(tx).await.map_err(|e| ApiError::internal(&e))?;
    let used = store::usage(tx).await.map_err(|e| ApiError::internal(&e))?;
    let max = i64::try_from(limits.max_tenant_bytes).unwrap_or(i64::MAX);
    if used.saturating_add(i64::from(snap.byte_size)) > max {
        return Err(unprocessable(
            codes::STORAGE_FULL,
            "the tenant's snapshot storage is full",
            meta(&[("limit", json!(limits.max_tenant_bytes))]),
        ));
    }
    store::insert(
        tx,
        &store::New {
            snap,
            org_node: node,
            items,
            user,
        },
    )
    .await
    .map_err(|e| ApiError::internal(&e))?;
    let mut counts = Map::new();
    for kind in [Kind::Setting, Kind::Config, Kind::Record] {
        counts.insert(
            kind.as_str().to_owned(),
            json!(items.iter().filter(|i| i.kind == kind).count()),
        );
    }
    let (subject_collection, subject_id) = match &snap.subject {
        Some((c, id)) => (json!(c), json!(id.to_string())),
        None => (Value::Null, Value::Null),
    };
    let details = json!({
        "spec": snap.spec,
        "digest": snap.digest,
        "settings": counts["setting"],
        "config": counts["config"],
        "records": counts["record"],
        "subjectCollection": subject_collection,
        "subjectId": subject_id,
    });
    let captured = audit(
        state,
        tx,
        identity,
        actor,
        correlation,
        head,
        super::events::CAPTURED,
        snap,
        &details,
    )
    .await?;
    // R28: the ordinary `record.created`.
    let record: core_outbox::Record = resource_record(snap);
    let context = kn_nats::EventContext {
        correlation_id: Some(correlation.to_owned()),
        user_id: Some(user),
        org_node: Some(node),
    };
    let created = state
        .emitter
        .emit_record_changed(
            tx,
            &context,
            core_outbox::RecordWrite {
                collection: super::DATA_SNAPSHOTS,
                record_id: snap.id,
                change: core_outbox::RecordChange::Created { record: &record },
                withheld: &[],
                written_protected: &[],
                contains_masked_fields: false,
                owner_scoped: false,
                flow_run: None,
                approval_request: None,
                bulk_job: None,
                via: None,
                org_node: Some(node),
                previous_org_node: None,
            },
        )
        .await
        .map_err(|e| ApiError::internal(&e))?;
    Ok(vec![captured, created])
}

/// The snapshot's stored form as an event's record: ids and counts, no content.
fn resource_record(snap: &Snap) -> core_outbox::Record {
    let mut record = core_outbox::Record::new();
    record.insert("id".to_owned(), json!(snap.id.to_string()));
    record.insert("spec".to_owned(), json!(snap.spec));
    record.insert("digest".to_owned(), json!(snap.digest));
    record.insert("itemCount".to_owned(), json!(snap.item_count));
    record
}

/// `POST /{slug}/api/data-snapshots`.
pub(crate) async fn capture(
    State(state): State<Snapshots>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Response {
    let records = &state.records;
    let ctx = core_api::records::context(request_id.clone(), &head, records.settings());
    let gate = records.gate();
    let identity = match gate.identify(&head).await {
        Ok(identity) => identity,
        Err(error) => return no_store(ctx.error(error)),
    };
    let scope = gate.scope(&identity);
    let view = match records.settings().tenant(scope.id()).await {
        Ok(view) => view,
        Err(_) => records.settings().platform(),
    };
    let limits = SnapshotSettings::of_view(&view);
    let answer = async {
        // A caller with no subject is refused before the body is parsed, like every record route.
        if gate.subject(&identity).is_none() {
            return Err(ApiError::no_credential());
        }
        let body = body(&bytes)?;
        let prepared = prepare(&state, &identity, &scope, &slug, body, &limits, &view, false).await?;
        // R9 (7): one transaction.
        let mut tx = records
            .db()
            .begin_tenant(&scope, gate.binding(&identity))
            .await
            .map_err(|e| ApiError::internal(&e))?;
        let pending = write(
            &state,
            &mut tx,
            &identity,
            request_id.as_str(),
            Some(&head),
            &limits,
            &prepared,
        )
        .await?;
        state
            .emitter
            .outbox()
            .commit(tx, pending)
            .await
            .map_err(|e| ApiError::internal(&e))?;
        Ok::<_, ApiError>(prepared)
    }
    .await;
    match answer {
        Err(error) => no_store(ctx.error(error)),
        Ok(done) => {
            let mut document = json!({
                "links": {"self": format!("/{slug}/api/data-snapshots/{}", done.snap.id)},
                "data": super::resource(&slug, &done.snap),
                "meta": {"digest": done.snap.digest, "context": {"node": done.node.to_string()}},
            });
            if !done.empty.is_empty() {
                document["meta"]["empty"] = json!(done.empty);
            }
            let mut response = ctx.document(StatusCode::CREATED, &document);
            if let Ok(location) = HeaderValue::from_str(&format!("/{slug}/api/data-snapshots/{}", done.snap.id)) {
                response.headers_mut().insert(header::LOCATION, location);
            }
            no_store(response)
        }
    }
}
