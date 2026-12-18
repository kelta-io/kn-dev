//! The rules of `connectors` (kn-dev spec p10/16 R1, R2, R3, R13, R14, R15, R17, R20, R35): a
//! named set of operations over an outside system, api-backed or module-backed. A security path
//! (`.github/security-paths.yaml`: an enabled connector calls outside systems with the tenant's
//! credentials).
//!
//! The hook `connector-rules` **validates** a save with `core_connectors::config::Connector::check`
//! over the resolved operations: an api-backed connector's operations are its `apis` item's (the
//! derived tool's input and output schemas carry the classification the record allowlist checks,
//! R17), a module-backed one's are its own data. Enabling a connector needs it complete
//! (`connectorIncomplete`, R2): its API's credential active with a secret set, and its inbound
//! secret (a `connector-webhook-secret` bound to this connector) active with a secret set when
//! `inbound.enabled`. A connector item holds no secret (rule 5).

use std::collections::BTreeMap;
use std::sync::Arc;

use kn_outbox::PendingReceipt;
use uuid::Uuid;

use crate::actor::PlatformWriter;
use crate::graph::NodeId;
use crate::hooks::{DeleteGuard, EffectHook};
use crate::pipeline::Request;

use core_connectors::config::{Bounds, Connector, Facts, Kind, Operation};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_settings::Settings;
use serde_json::{Map, Value, json};

use crate::error::{FieldError, WriteError};
use crate::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::store::{Record, Tx, on_conn};

/// The collection.
pub const COLLECTION: &str = "connectors";
/// The hook name in the binding snapshot.
pub const NAME: &str = "connector-rules";
/// The `flow-tools` kind of a connector operation's derived row (R25).
pub const TOOL_KIND: &str = "connector-operation";
/// The key prefix of every derived row, and of no other (R25).
pub const TOOL_PREFIX: &str = "connector.";
/// The derived row's member naming its connector.
pub const TOOL_CONNECTOR: &str = "connector";
/// The designer's group of connector tools.
pub const TOOL_CATEGORY: &str = "connector";
/// The audit hook's name in the binding snapshot.
pub const AUDIT_NAME: &str = "connector-audit";
/// R40: a connector enabled (a create with `enabled: true`, or a change to it).
pub const ENABLED: &str = "connector.enabled";
/// R40: a connector disabled, or deleted while enabled.
pub const DISABLED: &str = "connector.disabled";
/// R40: a connector's mode changed.
pub const MODE_CHANGED: &str = "connector.mode-changed";
/// `400`: enabling a connector that lacks a credential, a host or an inbound secret.
pub const CONNECTOR_INCOMPLETE: &str = "connectorIncomplete";

/// The settings a save reads.
const MAX_TIMEOUT: &str = "connectors.call.max-timeout-seconds";
const MAX_CALLBACK: &str = "connectors.callback.max-timeout-seconds";
const MIN_POLL: &str = "connectors.poll.min-seconds";
const MAX_TOLERANCE: &str = "connectors.inbound.max-tolerance-seconds";
const DOUBLE_ALLOWED: &str = "connectors.double.allowed";

/// The tool key of an operation (R25).
pub fn tool_key(connector: &str, operation: &str) -> String {
    format!("connector.{connector}.{operation}")
}

/// An `apis` operation as a connector operation (R3): the item's key, description and
/// idempotency; the derived tool's input and output schemas; and `settings`' additions.
pub fn api_operation(api: &str, operation: &Value, settings: Option<&Value>) -> Operation {
    let tool = crate::apis::derived_tool(api, operation);
    let mut merged = Map::new();
    if let Some(Value::Object(extra)) = settings {
        merged.extend(extra.clone());
    }
    merged.insert("key".into(), operation.get("key").cloned().unwrap_or(Value::Null));
    merged.insert(
        "inputSchema".into(),
        tool.get("inputSchema").cloned().unwrap_or(json!({})),
    );
    merged.insert(
        "outputSchema".into(),
        tool.get("outputSchema").cloned().unwrap_or(json!({})),
    );
    merged.insert("idempotent".into(), Value::Bool(crate::apis::idempotent(operation)));
    if merged.get("timeoutSeconds").is_none_or(Value::is_null)
        && let Some(timeout) = operation.get("timeoutSeconds")
    {
        merged.insert("timeoutSeconds".into(), timeout.clone());
    }
    let mut parsed: Operation = serde_json::from_value(Value::Object(merged)).unwrap_or_default();
    parsed.key = operation
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    // The api-backed key header is the apis item's (p6/10 C9): present when the operation sends one.
    parsed.idempotency_header = operation
        .get("idempotencyKey")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        .then(|| "Idempotency-Key".to_owned());
    parsed
}

/// An api-backed connector's operations (R3): the `apis` item's `items`, each with the connector's
/// `operationSettings` for its key.
pub fn resolve_api_operations(connector: &Connector, api: &str, items: &[Value]) -> Vec<Operation> {
    items
        .iter()
        .map(|op| {
            let key = op.get("key").and_then(Value::as_str).unwrap_or_default();
            let extra = connector
                .operation_settings
                .get(key)
                .and_then(|o| serde_json::to_value(OperationSettings::from(o)).ok());
            api_operation(api, op, extra.as_ref())
        })
        .collect()
}

/// The item as `core_connectors` reads it.
pub fn parse(record: &Record) -> Result<Connector, String> {
    let value = Value::Object(record.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
    // A null member is an unset one.
    let value = match value {
        Value::Object(map) => Value::Object(map.into_iter().filter(|(_, v)| !v.is_null()).collect()),
        other => other,
    };
    serde_json::from_value(value).map_err(|e| e.to_string())
}

/// The `flow-tools` row (item form) derived from `operation` of `connector` (R25): its input
/// schema is the operation's, its output `{requestId, status, output?, externalReference?,
/// replayed}`, its errors R16's, and `idempotent` and `retry` come from R14.
pub fn derived_tool(connector: &str, operation: &Operation) -> Record {
    let mut output = json!({
        "type": "object",
        "required": ["requestId", "status", "replayed"],
        "properties": {
            "requestId": {"type": "string"},
            "status": {"type": "string"},
            "externalReference": {"type": ["string", "null"]},
            "replayed": {"type": "boolean"},
            "double": {"type": "boolean"}
        }
    });
    if !operation.output_schema.is_null()
        && operation.output_schema.as_object().is_some_and(|o| !o.is_empty())
        && let Some(properties) = output.get_mut("properties").and_then(Value::as_object_mut)
    {
        properties.insert("output".to_owned(), operation.output_schema.clone());
    }
    let errors: Vec<&str> = core_connectors::errors::ALL.iter().map(|e| e.as_str()).collect();
    let repeat_safe = operation.repeat_safe();
    let mut row = Map::from_iter([
        ("key".to_owned(), json!(tool_key(connector, &operation.key))),
        ("kind".to_owned(), json!(TOOL_KIND)),
        ("owner".to_owned(), json!(crate::flows::CORE_OWNER)),
        ("category".to_owned(), json!(TOOL_CATEGORY)),
        ("displayName".to_owned(), json!(operation.key)),
        (TOOL_CONNECTOR.to_owned(), json!(connector)),
        (crate::apis::TOOL_OPERATION.to_owned(), json!(operation.key)),
        (
            "inputSchema".to_owned(),
            if operation.input_schema.as_object().is_some_and(|o| !o.is_empty()) {
                operation.input_schema.clone()
            } else {
                json!({"type": "object"})
            },
        ),
        ("outputSchema".to_owned(), output),
        ("errors".to_owned(), json!(errors)),
        ("idempotent".to_owned(), Value::Bool(repeat_safe)),
    ]);
    if !operation.description.is_empty() {
        row.insert("description".to_owned(), json!(operation.description));
    }
    if repeat_safe {
        row.insert(
            "retry".to_owned(),
            json!([{
                "errorEquals": [
                    "Connector.ServerError", "Connector.RateLimited", "Connector.Unreachable",
                    "Connector.Unavailable", "States.Timeout"
                ],
                "maxRetries": 2,
                "intervalSeconds": 2,
                "backoffRate": 2
            }]),
        );
    }
    row
}

/// The rows derived from `operations`, by key.
pub fn derived_tools(connector: &str, operations: &[Operation]) -> BTreeMap<String, Record> {
    operations
        .iter()
        .filter(|op| !op.key.is_empty())
        .map(|op| (tool_key(connector, &op.key), derived_tool(connector, op)))
        .collect()
}

/// The derived rows of `connector` stored now: key to id.
async fn stored_tools(tx: &mut Tx<'_, '_>, connector: &str) -> Result<BTreeMap<String, Uuid>, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(BTreeMap::new());
    };
    let connector = connector.to_owned();
    let rows: Vec<(String, Uuid)> = on_conn!(tx, |conn| {
        sqlx::query_as("SELECT key, id FROM flow_tool WHERE tenant_id = $1 AND kind = $2 AND connector = $3")
            .bind(tenant.as_uuid())
            .bind(TOOL_KIND)
            .bind(&connector)
            .fetch_all(conn)
            .await?
    });
    Ok(rows.into_iter().collect())
}

/// What a credential says about itself: active, secret set, type, properties.
#[derive(Clone, Debug)]
pub struct Credential {
    /// Its type key.
    pub kind: String,
    /// `active`.
    pub active: bool,
    /// Whether the vault holds a secret for it.
    pub secret_set: bool,
    /// Its non-secret properties.
    pub properties: Value,
}

/// Reads a named credential with the state of its secret. The vault owns the secret table, so the
/// reader is the vault's (kn-dev spec p3/05: no generic read selects a secret table).
pub trait CredentialReader: Send + Sync {
    /// The credential `name` of the transaction's tenant, `None` without one.
    fn read<'a>(
        &'a self,
        tx: &'a mut Tx<'_, '_>,
        name: &'a str,
    ) -> BoxFuture<'a, Result<Option<Credential>, WriteError>>;
}

async fn credential(
    reader: &dyn CredentialReader,
    tx: &mut Tx<'_, '_>,
    name: &str,
) -> Result<Option<Credential>, WriteError> {
    reader.read(tx, name).await
}

async fn api_item(tx: &mut Tx<'_, '_>, name: &str) -> Result<Option<(Option<String>, Value)>, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(None);
    };
    let name = name.to_owned();
    let found: Option<(Option<String>, Value)> = on_conn!(tx, |conn| {
        sqlx::query_as("SELECT credential, operations FROM api WHERE tenant_id = $1 AND name = $2")
            .bind(tenant.as_uuid())
            .bind(&name)
            .fetch_optional(conn)
            .await?
    });
    Ok(found)
}

fn field_of(pointer: &str) -> String {
    pointer
        .trim_start_matches('/')
        .split('/')
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// The validator and its binding.
pub struct Rules(Settings, Arc<dyn CredentialReader>);

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules").finish_non_exhaustive()
    }
}

impl Rules {
    /// Binds the rules on `connectors`.
    pub fn bind(builder: HooksBuilder, settings: &Settings, credentials: Arc<dyn CredentialReader>) -> HooksBuilder {
        let rules = Arc::new(Self(settings.clone(), credentials));
        let audit = Arc::new(Audit);
        builder
            .validator(COLLECTION, NAME, rules.clone())
            .effect(COLLECTION, NAME, rules)
            .effect(COLLECTION, AUDIT_NAME, audit.clone())
            .delete_guard(COLLECTION, AUDIT_NAME, audit)
    }

    async fn bounds(&self, tx: &Tx<'_, '_>) -> Result<Bounds, WriteError> {
        let tenant = tx
            .tenant()
            .ok_or_else(|| WriteError::Internal("a connector is written in a tenant transaction".into()))?;
        let view = self
            .0
            .tenant(tenant)
            .await
            .map_err(|e| WriteError::Internal(e.to_string()))?;
        let seeded = Bounds::default();
        Ok(Bounds {
            max_timeout: view.u64_or(MAX_TIMEOUT, seeded.max_timeout),
            max_callback_timeout: view.u64_or(MAX_CALLBACK, seeded.max_callback_timeout),
            min_poll: view.u64_or(MIN_POLL, seeded.min_poll),
            max_tolerance: view.u64_or(MAX_TOLERANCE, seeded.max_tolerance),
            double_allowed: view.get(DOUBLE_ALLOWED).unwrap_or(seeded.double_allowed),
        })
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let connector = match parse(after) {
                Ok(connector) => connector,
                Err(detail) => {
                    return Ok(vec![FieldError::new("_record", "type", format!("a member has the wrong shape: {detail}"))]);
                }
            };
            let bounds = self.bounds(tx).await?;
            let mut errors = Vec::new();
            let mut api_credential: Option<String> = None;
            let mut api_found = false;
            let operations: Vec<Operation> = match connector.kind {
                Some(Kind::Api) => match &connector.api {
                    Some(api) => match api_item(tx, api).await? {
                        Some((credential, operations)) => {
                            api_found = true;
                            api_credential = credential;
                            let items = operations.as_array().cloned().unwrap_or_default();
                            let known: Vec<&str> = items.iter().filter_map(|o| o.get("key").and_then(Value::as_str)).collect();
                            for key in connector.operation_settings.keys() {
                                if !known.contains(&key.as_str()) {
                                    errors.push(FieldError::new(
                                        "operationSettings",
                                        "reference",
                                        format!("{key} is not an operation of the API {api}"),
                                    ));
                                }
                            }
                            resolve_api_operations(&connector, api, &items)
                        }
                        None => Vec::new(),
                    },
                    None => Vec::new(),
                },
                _ => connector.operations.clone(),
            };
            for violation in connector.check(&operations, &bounds) {
                errors.push(FieldError::new(&field_of(&violation.pointer), violation.code, format!("at {}", violation.pointer)));
            }
            if connector.enabled {
                let mut facts = Facts { credential_ready: true, host_approved: true, inbound_secret_ready: true };
                if connector.kind == Some(Kind::Api) {
                    facts.host_approved = api_found;
                    if let Some(name) = &api_credential {
                        facts.credential_ready = matches!(
                            credential(self.1.as_ref(), tx, name).await?,
                            Some(c) if c.active && c.secret_set
                        );
                    }
                }
                if let Some(inbound) = connector.inbound.as_ref().filter(|i| i.enabled) {
                    facts.inbound_secret_ready = match &inbound.secret {
                        Some(name) => matches!(
                            credential(self.1.as_ref(), tx, name).await?,
                            Some(c) if c.kind == core_vault::capabilities::WEBHOOK_SECRET_TYPE
                                && c.active
                                && c.secret_set
                                && c.properties.get("connector").and_then(Value::as_str) == Some(connector.name.as_str())
                        ),
                        None => false,
                    };
                }
                let missing = connector.missing(&facts);
                if !missing.is_empty() {
                    let meta = Map::from_iter([("missing".to_owned(), json!(missing))]);
                    errors.push(
                        FieldError::new("enabled", CONNECTOR_INCOMPLETE, format!("the connector lacks: {}", missing.join(", ")))
                            .with_meta(meta),
                    );
                }
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // An update checks the merged row.
        StoredRead::each(
            &Trigger::AnyUpdate,
            COLLECTION,
            &[
                "kind",
                "api",
                "module",
                "port",
                "operations",
                "operationSettings",
                "enabled",
                "mode",
                "retry",
                "limits",
                "record",
                "inbound",
                "callbackTimeoutSeconds",
                "timeoutSeconds",
            ],
        )
    }
}

impl EffectHook for Rules {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let connector = parse(stored).map_err(|e| WriteError::Internal(format!("a stored connector: {e}")))?;
            let operations: Vec<Operation> = match (connector.kind, &connector.api) {
                (Some(Kind::Api), Some(api)) => match api_item(tx, api).await? {
                    Some((_, operations)) => {
                        let items = operations.as_array().cloned().unwrap_or_default();
                        resolve_api_operations(&connector, api, &items)
                    }
                    None => Vec::new(),
                },
                _ => connector.operations.clone(),
            };
            let wanted = derived_tools(&connector.name, &operations);
            let mut have = stored_tools(tx, &connector.name).await?;
            let tools = context
                .registry
                .get(crate::flows::FLOW_TOOLS)
                .ok_or_else(|| WriteError::Internal("no flow-tools collection".into()))?;
            let request = Request::platform(PlatformWriter::API_TOOLS, context.correlation_id, context.client);
            let apply = context.pipeline.apply();
            if let Some(apply) = apply {
                let id = stored
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|id| Uuid::parse_str(id).ok())
                    .ok_or_else(|| WriteError::Internal("a connector without an id".into()))?;
                apply.stored(NodeId::new(COLLECTION, &connector.name), id);
            }
            let mut pending = Vec::new();
            let removed: Vec<(String, Uuid)> = have
                .iter()
                .filter(|(key, _)| !wanted.contains_key(*key))
                .map(|(k, id)| (k.clone(), *id))
                .collect();
            for (key, id) in removed {
                have.remove(&key);
                let written = context.pipeline.delete(tx, &request, tools, id, true).await?;
                if let Some(apply) = apply {
                    apply.removed(crate::flows::FLOW_TOOLS, id);
                }
                pending.extend(written.pending);
            }
            for (key, mut row) in wanted {
                let written = match have.get(&key) {
                    Some(id) => {
                        row.remove("key");
                        row.remove("kind");
                        for member in ["description", "retry"] {
                            row.entry(member.to_owned()).or_insert(Value::Null);
                        }
                        context.pipeline.update(tx, &request, tools, *id, row).await?
                    }
                    None => context.pipeline.create(tx, &request, tools, row).await?,
                };
                if let (Some(apply), Some(id)) = (apply, written.record.get("id").and_then(Value::as_str))
                    && let Ok(id) = Uuid::parse_str(id)
                {
                    apply.stored(NodeId::new(crate::flows::FLOW_TOOLS, &key), id);
                }
                pending.extend(written.pending);
            }
            Ok(pending)
        }
        .boxed()
    }
}

fn flag(record: &Record, field: &str) -> bool {
    record.get(field).and_then(Value::as_bool).unwrap_or(false)
}

fn mode_of(record: &Record) -> &str {
    record.get("mode").and_then(Value::as_str).unwrap_or("live")
}

/// Enqueues `name` for `record` (target `connector`), with `details` besides its name.
async fn audit(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    name: &str,
    record: &Record,
    extra: Value,
) -> Result<PendingReceipt, WriteError> {
    let id = record.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
    let connector = record
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut details = json!({"connector": connector});
    if let (Some(map), Value::Object(more)) = (details.as_object_mut(), extra) {
        map.extend(more);
    }
    let queue = crate::audit::queue(context)?;
    let event = crate::audit::builder(name, context.actor, context.correlation_id, context.client)
        .target(Some(kn_audit::Target::new("connector", id, Some(connector))))
        .details(&details)
        .build()
        .map_err(crate::audit::refused)?;
    crate::audit::record(queue, tx, event).await
}

/// R40's audit of enablement and mode: a security event in the write's transaction.
#[derive(Debug, Default)]
pub struct Audit;

impl EffectHook for Audit {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let mut pending = Vec::new();
            let (was, now) = (previous.is_some_and(|p| flag(p, "enabled")), flag(stored, "enabled"));
            if was != now {
                let name = if now { ENABLED } else { DISABLED };
                pending.push(audit(&context, tx, name, stored, json!({})).await?);
            }
            if let Some(previous) = previous
                && mode_of(previous) != mode_of(stored)
            {
                let change = json!({"from": mode_of(previous), "to": mode_of(stored)});
                pending.push(audit(&context, tx, MODE_CHANGED, stored, change).await?);
            }
            Ok(pending)
        }
        .boxed()
    }
}

impl DeleteGuard for Audit {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async { Ok(()) })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::Delete, COLLECTION, &["name", "enabled"])
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            if flag(record, "enabled") {
                Ok(vec![audit(&context, tx, DISABLED, record, json!({})).await?])
            } else {
                Ok(Vec::new())
            }
        }
        .boxed()
    }
}

/// The members an api-backed connector's settings add to an `apis` operation (R3).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct OperationSettings<'a> {
    timeout_seconds: Option<u64>,
    reference: &'a Option<String>,
    record: &'a core_connectors::record::Policy,
    awaits_callback: bool,
    poll: &'a Option<core_connectors::config::Poll>,
    error_code_path: &'a Option<String>,
    safe_to_test: bool,
    test_input: &'a Option<Value>,
    double: &'a Option<core_connectors::double::Double>,
}

impl<'a> From<&'a Operation> for OperationSettings<'a> {
    fn from(op: &'a Operation) -> Self {
        Self {
            timeout_seconds: op.timeout_seconds,
            reference: &op.reference,
            record: &op.record,
            awaits_callback: op.awaits_callback,
            poll: &op.poll,
            error_code_path: &op.error_code_path,
            safe_to_test: op.safe_to_test,
            test_input: &op.test_input,
            double: &op.double,
        }
    }
}

/// The record of an operation's settings by key, for tests.
pub fn settings_by_key(connector: &Connector) -> BTreeMap<String, Operation> {
    connector.operation_settings.clone()
}

#[cfg(test)]
mod tests;
