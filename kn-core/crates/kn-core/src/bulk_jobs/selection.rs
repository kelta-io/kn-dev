//! A selection job's create (kn-dev spec p8/26 R12–R19): `POST /{slug}/api/bulk-jobs` with
//! `{action, source}` in place of a file. In order, the first failure answering and nothing
//! written: the body's shape; as the caller in one read-only `TenantTx` the permission
//! `RUN_BULK_ACTIONS`, the action's row (active, `selection` scope, its profile), the collection,
//! the kind's grants and the action's values against the caller's view of the fields (the same
//! column checks a file's columns meet, pointed at `/data/attributes/action`), a flow the caller
//! may launch and the active-job counts; that closed, the source frozen to ids and versions
//! (`source`); then the generic create with those rows as input-only values, so the hooks, the
//! batches and the results are a file job's (`hooks`, `batch`).

use axum::body::Bytes;
use core_api::error::ApiError;
use core_api::{Gate, Operation};
use core_authz::flow_launch::FlowRow;
use core_metadata::{Actor, InputOnly};
use core_model::Origin;
use core_query::{EngineError, Fresh};
use core_settings::api::RequestHead;
use kn_config::Secret;
use kn_service::RequestId;
use kn_service::assertion::Credential;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

use super::create::{Checked, Op, check_columns, credential_of, invalid};
use super::source::{Source, freeze};
use super::{BULK_JOBS, BulkJobs, BulkSettings, RUN_BULK_ACTIONS, input};

/// The most fields one action sets (kn-dev spec p8/26 R10).
const MAX_SET: usize = 50;

/// A selection create's body, checked for shape.
pub(crate) struct SelectionRequest {
    pub(crate) action: String,
    pub(crate) source: Source,
    /// The body without `action` and `source`: what the generic create reads.
    pub(crate) rest: Value,
}

/// Parses the body's shape (R13): `action` and `source` together, and none of a file job's own
/// attributes (`bulkSourceOrFile`).
pub(crate) fn request(mut body: Value) -> Result<SelectionRequest, ApiError> {
    let attributes = body
        .pointer_mut("/data/attributes")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| invalid("action", "required", "a bulk job needs its attributes"))?;
    for name in ["file", "operation", "collection", "matchField", "delimiter"] {
        if attributes.contains_key(name) {
            return Err(invalid(
                "source",
                "bulkSourceOrFile",
                "a job takes a file or a source, and a source takes no file, operation or collection",
            ));
        }
    }
    let action = match attributes.remove("action") {
        Some(Value::String(name)) if !name.is_empty() && name.len() <= 100 => name,
        Some(_) => return Err(invalid("action", "type", "action is the name of a record action")),
        None => return Err(invalid("action", "required", "a source needs the action to run")),
    };
    let source = match attributes.remove("source") {
        Some(source) => Source::parse(&source).map_err(|(field, code, message)| invalid(field, code, message))?,
        None => return Err(invalid("source", "required", "an action needs the source of its rows")),
    };
    Ok(SelectionRequest {
        action,
        source,
        rest: body,
    })
}

/// The `ui-record-actions` row as the create reads it.
#[derive(sqlx::FromRow)]
struct ActionRow {
    kind: String,
    collection: String,
    profile: Option<String>,
    config: Value,
    confirm: Option<Value>,
    active: bool,
    scope: String,
}

/// What the read-only checks learned.
struct SelectionChecked {
    checked: Checked,
    kind: &'static str,
    config: Value,
    columns: Vec<String>,
    selection_max: u64,
}

fn unknown_action() -> ApiError {
    invalid("action", "reference", "no selection action of that name can be run")
}

async fn checks(
    state: &BulkJobs,
    head: &RequestHead,
    request: &SelectionRequest,
) -> Result<SelectionChecked, ApiError> {
    let records = &state.records;
    let gate = records.gate();
    let identity = gate.identify(head).await?;
    let scope = gate.scope(&identity);
    let limits = BulkSettings::of(records.settings(), scope.id()).await;
    let view = match records.settings().tenant(scope.id()).await {
        Ok(view) => view,
        Err(_) => records.settings().platform(),
    };
    let selection_max = view.u64_or("list.selection.max", 10_000).clamp(1, 100_000);
    let mut tx = records
        .db()
        .begin_tenant_read(&scope, gate.binding(&identity))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let caller = gate.caller(&identity, &mut tx).await?;
    match gate.actor(&caller) {
        Some(Actor::User { via: None, .. }) => {}
        Some(Actor::User { via: Some(_), .. }) => return Err(ApiError::forbidden("create", BULK_JOBS)),
        _ => return Err(ApiError::unauthorized()),
    }
    // R9: a selection job needs `RUN_BULK_ACTIONS`, and the collection's own write rule.
    if !gate.permission_result(&caller, RUN_BULK_ACTIONS)? {
        return Err(ApiError::forbidden("create", BULK_JOBS));
    }
    let authorization = gate.authorization(&identity, &caller);
    let engine = records.engine().with_user_authorization(authorization.clone());
    let jobs = engine
        .resolve(&mut tx, BULK_JOBS, Fresh::Registry)
        .await?
        .collection
        .clone();
    gate.access(&caller, &mut tx, &jobs, Operation::Create).await?;
    // R8: the action is active, of the selection scope and the caller's profile.
    let row: Option<ActionRow> = sqlx::query_as(
        "SELECT kind, collection, profile, config, confirm, active, scope FROM ui_record_action \
         WHERE tenant_id = $1 AND name = $2",
    )
    .bind(scope.id().as_uuid())
    .bind(&request.action)
    .fetch_optional(tx.conn())
    .await
    .map_err(|e| ApiError::internal(&e))?;
    let profile = gate.profile_name(&caller);
    let row = row
        .filter(|row| {
            row.active
                && row.scope == "selection"
                && row
                    .profile
                    .as_deref()
                    .is_none_or(|named| profile.as_deref() == Some(named))
        })
        .ok_or_else(unknown_action)?;
    let kind = match row.kind.as_str() {
        "update" => "update",
        "flow" => "flow",
        _ => return Err(unknown_action()),
    };
    let unknown = || invalid("action", "reference", "the action's collection cannot be read");
    let collection = match engine.resolve(&mut tx, &row.collection, Fresh::Registry).await {
        Ok(resolved) => resolved.collection.clone(),
        Err(EngineError::CollectionNotFound(_)) => return Err(unknown()),
        Err(e) => return Err(e.into()),
    };
    if collection.origin != Origin::User {
        return Err(invalid(
            "action",
            "bulkCollectionNotAllowed",
            "a bulk job writes a user collection",
        ));
    }
    let read = match gate.access(&caller, &mut tx, &collection, Operation::Read).await {
        Ok(read) => read,
        Err(e) if e.is_denial() => return Err(unknown()),
        Err(e) => return Err(e),
    };
    let mut restricted = BTreeSet::new();
    let mut columns = Vec::new();
    let mut config = json!({"kind": kind, "confirm": row.confirm});
    match kind {
        "update" => {
            gate.access(&caller, &mut tx, &collection, Operation::Update).await?;
            let admissions = gate.admissions(&caller, &collection, Operation::Update)?;
            if let Some(entry) = admissions.entry(collection.name()) {
                for field in &collection.fields {
                    if entry.restricts(field.name()) {
                        restricted.insert(field.name().to_owned());
                    }
                }
            }
            let set = row
                .config
                .get("set")
                .and_then(Value::as_object)
                .filter(|set| (1..=MAX_SET).contains(&set.len()))
                .ok_or_else(|| invalid("action", "bulkActionInvalid", "an update action sets 1 to 50 fields"))?;
            columns = std::iter::once("id".to_owned()).chain(set.keys().cloned()).collect();
            config["set"] = Value::Object(set.clone());
        }
        _ => {
            let name = row
                .config
                .get("flow")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("action", "bulkActionInvalid", "a flow action names its flow"))?;
            let flow: Option<FlowRow> = sqlx::query_as(
                "SELECT id, name, display_name, description, active, trigger, input_schema \
                 FROM flow WHERE tenant_id = $1 AND name = $2",
            )
            .bind(scope.id().as_uuid())
            .bind(name)
            .fetch_optional(tx.conn())
            .await
            .map_err(|e| ApiError::internal(&e))?;
            // R19: a flow the owner could not launch at all fails the create, not each row.
            let flow_id = match flow {
                Some(flow) if gate.may_launch(&caller, &flow)? => flow.id,
                _ => return Err(ApiError::forbidden("create", "flow-runs")),
            };
            config["flow"] = json!(name);
            // The row's launch names the flow by id, as a launch body does.
            config["flowId"] = json!(flow_id.to_string());
        }
    }
    let owner = gate.subject(&identity).ok_or_else(ApiError::unauthorized)?;
    let counts = super::hooks::active_counts(&mut tx, owner)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    if let Some(refusal) = super::hooks::limit_reached(&limits, counts) {
        return Err(refusal.into());
    }
    drop(tx);
    let pat = match gate.credential(&identity) {
        Some(Credential::Pat { id, .. }) => Some(id),
        _ => None,
    };
    let credential = credential_of(authorization.as_ref().map(|a| a.amr()), pat, identity.assertion_app())?;
    let checked = Checked {
        collection,
        read,
        restricted,
        match_field: "id".to_owned(),
        limits,
        credential,
    };
    if kind == "update" {
        // R10: the values meet the same column rules a file's columns do.
        check_columns(Op::Update, &columns, &checked, "action")?;
    }
    Ok(SelectionChecked {
        checked,
        kind,
        config,
        columns,
        selection_max,
    })
}

/// Everything before the write: the checks, the frozen source, the input-only values and the
/// body the generic create reads.
pub(crate) async fn prepare(
    state: &BulkJobs,
    request_id: &RequestId,
    head: &RequestHead,
    request: SelectionRequest,
) -> Result<(InputOnly, Bytes), ApiError> {
    let SelectionRequest {
        action,
        source,
        mut rest,
    } = request;
    let checked = checks(
        state,
        head,
        &SelectionRequest {
            action: action.clone(),
            source: source.clone(),
            rest: Value::Null,
        },
    )
    .await?;
    let collection = &checked.checked.collection;
    let frozen = freeze(
        &state.records,
        request_id,
        head,
        collection.name(),
        &source,
        checked.selection_max,
    )
    .await?;
    let collection_ref = collection
        .id
        .map(|id| id.to_string())
        .ok_or_else(|| ApiError::internal(&"a user collection without its row id"))?;
    let attributes = rest
        .pointer_mut("/data/attributes")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| ApiError::internal(&"a selection body without attributes"))?;
    attributes.insert("operation".to_owned(), json!(checked.kind));
    attributes.insert("collection".to_owned(), json!(collection.name()));
    attributes.insert("matchField".to_owned(), json!("id"));
    let set_columns: Vec<&String> = checked.columns.iter().filter(|c| *c != "id").collect();
    let rows: Vec<Value> = frozen.iter().map(super::source::Frozen::cells).collect();
    let values: BTreeMap<String, Secret<Value>> = [
        (input::FORMAT, json!("selection")),
        (input::FILE_BYTES, json!(0)),
        (input::FILE_NAME, json!(action)),
        (input::COLUMNS, json!(set_columns)),
        (input::ROWS_TOTAL, json!(rows.len())),
        (input::COLLECTION_REF, json!(collection_ref)),
        (input::CREDENTIAL, checked.checked.credential.clone()),
        (input::ROWS, Value::Array(rows)),
        (input::ACTION, json!(action)),
        (input::SOURCE_KIND, json!(source.kind())),
        (input::ACTION_CONFIG, checked.config.clone()),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), Secret::new(value)))
    .collect();
    let rest = serde_json::to_vec(&rest).map_err(|e| ApiError::internal(&e))?;
    Ok((InputOnly::new(BULK_JOBS, values), Bytes::from(rest)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(attributes: Value) -> Value {
        json!({"data": {"type": "bulk-jobs", "attributes": attributes}})
    }

    #[test]
    fn a_selection_body_is_an_action_and_a_source() {
        let ok = request(body(
            json!({"action": "close", "source": {"ids": ["a"]}, "dryRun": true}),
        ))
        .unwrap();
        assert_eq!(ok.action, "close");
        assert_eq!(ok.source, Source::Ids(vec!["a".into()]));
        assert_eq!(ok.rest.pointer("/data/attributes"), Some(&json!({"dryRun": true})));
        let code = |attributes: Value| request(body(attributes)).err().map(|e| e.errors()[0]["code"].clone());
        assert_eq!(
            code(json!({"action": "close", "source": {"ids": ["a"]}, "file": {}})),
            Some(json!("bulkSourceOrFile"))
        );
        assert_eq!(
            code(json!({"action": "close", "source": {"ids": ["a"]}, "operation": "update"})),
            Some(json!("bulkSourceOrFile"))
        );
        assert_eq!(code(json!({"source": {"ids": ["a"]}})), Some(json!("required")));
        assert_eq!(code(json!({"action": "close"})), Some(json!("required")));
        assert_eq!(
            code(json!({"action": "close", "source": {"ids": []}})),
            Some(json!("bulkSourceEmpty"))
        );
        assert_eq!(
            code(json!({"action": "close", "source": {"ids": ["a"], "query": "x"}})),
            Some(json!("bulkSourceOrFile"))
        );
    }
}
