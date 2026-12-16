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
    if let Some(timeout) = operation.get("timeoutSeconds") {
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

/// What `credential`s say about a named credential: active, secret set, type, properties.
struct Credential {
    kind: String,
    active: bool,
    secret_set: bool,
    properties: Value,
}

async fn credential(tx: &mut Tx<'_, '_>, name: &str) -> Result<Option<Credential>, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(None);
    };
    let name = name.to_owned();
    let found: Option<(String, bool, Value, bool)> = on_conn!(tx, |conn| {
        sqlx::query_as(
            "SELECT c.credential_type, c.active, c.properties, \
                    EXISTS (SELECT 1 FROM credential_secret s WHERE s.tenant_id = c.tenant_id AND s.credential_id = c.id) \
             FROM credential c WHERE c.tenant_id = $1 AND c.name = $2",
        )
        .bind(tenant.as_uuid())
        .bind(&name)
        .fetch_optional(conn)
        .await?
    });
    Ok(found.map(|(kind, active, properties, secret_set)| Credential {
        kind,
        active,
        secret_set,
        properties,
    }))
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
pub struct Rules(Settings);

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules").finish_non_exhaustive()
    }
}

impl Rules {
    /// Binds the rules on `connectors`.
    pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
        builder.validator(COLLECTION, NAME, Arc::new(Self(settings.clone())))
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
                            credential(tx, name).await?,
                            Some(c) if c.active && c.secret_set
                        );
                    }
                }
                if let Some(inbound) = connector.inbound.as_ref().filter(|i| i.enabled) {
                    facts.inbound_secret_ready = match &inbound.secret {
                        Some(name) => matches!(
                            credential(tx, name).await?,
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

/// The members an api-backed connector's settings add to an `apis` operation (R3).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct OperationSettings<'a> {
    reference: &'a Option<String>,
    record: &'a core_connectors::record::Policy,
    awaits_callback: bool,
    poll: &'a Option<core_connectors::config::Poll>,
    error_code_path: &'a Option<String>,
    safe_to_test: bool,
    test_input: &'a Option<Value>,
}

impl<'a> From<&'a Operation> for OperationSettings<'a> {
    fn from(op: &'a Operation) -> Self {
        Self {
            reference: &op.reference,
            record: &op.record,
            awaits_callback: op.awaits_callback,
            poll: &op.poll,
            error_code_path: &op.error_code_path,
            safe_to_test: op.safe_to_test,
            test_input: &op.test_input,
        }
    }
}

/// The record of an operation's settings by key, for tests.
pub fn settings_by_key(connector: &Connector) -> BTreeMap<String, Operation> {
    connector.operation_settings.clone()
}

#[cfg(test)]
mod tests;
