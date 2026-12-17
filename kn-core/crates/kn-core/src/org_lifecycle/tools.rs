//! The flow tools of the node lifecycle (kn-dev spec p9/12 R20, R21, **security path**):
//! `org-node.provision`, `org-node.suspend`, `org-node.resume` and `org-node.offboard`.
//!
//! Each runs in its step's transaction (a savepoint of it), at the run's node, as the run's
//! identity (06 R18), and makes the decision its HTTP operation makes for that binding:
//!
//! - `org-node.provision`: [`super::provision::provision_in`] (R7–R15). A run has no signed-in
//!   caller, so a step that names `admin` is refused (`OrgNode.Forbidden` at
//!   `/data/attributes/admin`).
//! - `org-node.suspend` and `org-node.resume`: a status `PATCH` of `org-nodes` through the record
//!   entry ([`core_api::records::composed_update`]), with 01's, 02's and 07's rules; 07 R11's stamp
//!   is the run's node.
//! - `org-node.offboard`: [`super::offboardings::start_in`] (R22, R23), only in a run bound at the
//!   root and never in a run that acts as a flow's `runAs` (R20): both `OrgNode.Forbidden`.
//!
//! 06 R18's `root-collection` refusal does not apply: these are not record tools. A refusal is
//! named by its HTTP answer (R21): `OrgNode.Forbidden` (403), `OrgNode.NotFound` (404, or a
//! reference out of reach), `OrgNode.Conflict` (409), `OrgNode.Invalid` (400, 422), `OrgNode.Busy`
//! (429, 503), each with `details` `code` and `pointer`. A tree lock not granted in time leaves
//! the step's transaction unusable (kn-db `lock_org_tree`): the answer is `OrgNode.Busy`, and the
//! engine, which can only roll the step's transaction back, retries the step's job.

use std::sync::Arc;

use axum::body::Bytes;
use core_api::RecordsState;
use core_api::records::{self as entry, ComposedCall, ToolReady};
use core_authz::records::Identity;
use core_authz::{ApiError, RecordGate};
use core_flow_runs::errors::{self, Detail, FlowError};
use core_flow_runs::{Prepared, StepAnswer, StepTool, ToolCall, Tools};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{offboardings, provision};
use crate::record_tools::{ACTOR_UNAVAILABLE, spend};

/// `org-node.provision` (R20).
pub const PROVISION: &str = "org-node.provision";
/// `org-node.suspend` (R20).
pub const SUSPEND: &str = "org-node.suspend";
/// `org-node.resume` (R20).
pub const RESUME: &str = "org-node.resume";
/// `org-node.offboard` (R20).
pub const OFFBOARD: &str = "org-node.offboard";
/// The four keys, each a `flow-tools` core entry of kn-core's package.
pub const KEYS: [&str; 4] = [PROVISION, SUSPEND, RESUME, OFFBOARD];

/// A `403` answer.
pub const FORBIDDEN: &str = "OrgNode.Forbidden";
/// A `404` answer, or a reference out of the run's reach.
pub const NOT_FOUND: &str = "OrgNode.NotFound";
/// A `409` answer.
pub const CONFLICT: &str = "OrgNode.Conflict";
/// A `400` or `422` answer.
pub const INVALID: &str = "OrgNode.Invalid";
/// A `429` or `503` answer: the row's default `retry` catches it.
pub const BUSY: &str = "OrgNode.Busy";

/// Every name the tools raise besides the engine's: each row's `errors`.
pub const NAMES: [&str; 6] = [FORBIDDEN, NOT_FOUND, CONFLICT, INVALID, BUSY, ACTOR_UNAVAILABLE];

/// `flow_run.actor_source` of a run acting as its flow's `runAs` (06 R19).
const RUN_AS: &str = "RUN_AS";
/// The run tree's root's actor source: a child run acts as its root does.
const ACTOR_SOURCE: &str = "SELECT actor_source FROM flow_run WHERE tenant_id = $1 AND id = $2";
/// An `org-node-templates` item by its key (its natural key, `name`).
const TEMPLATE_BY_KEY: &str = "SELECT id FROM org_node_template WHERE tenant_id = $1 AND name = $2";

const ORG_NODES: &str = "org-nodes";

/// `tools` with the four lifecycle tools over `records`.
pub fn with_tools(tools: Tools, records: RecordsState<RecordGate>) -> Tools {
    let records = Arc::new(records);
    KEYS.into_iter().fold(tools, |tools, key| {
        let tool: Arc<dyn StepTool> = Arc::new(LifecycleTool {
            key,
            records: Arc::clone(&records),
        });
        tools.with_step(key, tool)
    })
}

struct LifecycleTool {
    key: &'static str,
    records: Arc<RecordsState<RecordGate>>,
}

/// A call ready for the step's transaction.
struct Ready<'a> {
    key: &'static str,
    records: &'a RecordsState<RecordGate>,
    identity: Identity,
    ready: ToolReady,
    parameters: Value,
    root_run: Uuid,
    /// The run's tenant and its binding below the root, if any: the tree gate's admission a step
    /// writes inside (D18).
    tenant: Uuid,
    binding: Option<kn_service::assertion::Binding>,
    /// A delegated run (`actor_via`): refused a `subtree-admin` operation below the root, as its
    /// HTTP request is (p9/07 R31).
    delegated: bool,
}

impl StepTool for LifecycleTool {
    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>> {
        async move {
            // 06 R18: a run below the root acts through its stored assignment, at its node.
            let binding = call.context.filter(|context| !context.is_system()).and_then(|context| {
                Some(kn_service::assertion::Binding {
                    node: context.node(),
                    assignment: context.assignment()?,
                })
            });
            let (actor, identity) = call
                .actor
                .and_then(|actor| {
                    let gate = self.records.gate();
                    let identity = match binding {
                        Some(binding) => gate.bound_run_identity(call.tenant.id(), actor, call.actor_via, binding),
                        None => gate.run_identity(call.tenant.id(), actor, call.actor_via),
                    }?;
                    Some((actor, identity))
                })
                .ok_or_else(|| FlowError::new(ACTOR_UNAVAILABLE, "the run has no user to act as"))?;
            spend(&self.records, call.tenant, actor, binding.map(|binding| binding.node))
                .await
                .map_err(|mut busy| {
                    BUSY.clone_into(&mut busy.name);
                    busy
                })?;
            let ready = entry::tool_ready(&self.records, &identity)
                .await
                .map_err(|error| refusal(&ApiError::from(error)))?;
            let prepared: Box<dyn Prepared + 'a> = Box::new(Ready {
                key: self.key,
                records: &self.records,
                identity,
                ready,
                parameters: call.parameters.clone(),
                root_run: call.root_run_id,
                tenant: call.tenant.id().as_uuid(),
                binding,
                delegated: call.actor_via.is_some(),
            });
            Ok(prepared)
        }
        .boxed()
    }
}

impl Prepared for Ready<'_> {
    fn call<'t, 'db>(self: Box<Self>, tx: &'t mut TenantTx<'db>) -> BoxFuture<'t, Result<StepAnswer, FlowError>>
    where
        Self: 't,
    {
        async move {
            // D18: a step's write runs inside the tree gate's admission of the run's binding
            // on the request the tool stands for, as that request would over HTTP.
            let slug = self.identity.slug().to_owned();
            let (method, path) = match self.key {
                PROVISION => (axum::http::Method::POST, format!("/{slug}/api/org-node-provisions")),
                SUSPEND | RESUME => {
                    let node = self.parameters.get("node").and_then(Value::as_str).unwrap_or_default();
                    (axum::http::Method::PATCH, format!("/{slug}/api/{ORG_NODES}/{node}"))
                }
                _ => (axum::http::Method::POST, format!("/{slug}/api/org-node-offboardings")),
            };
            let (tenant, binding, delegated) = (self.tenant, self.binding, self.delegated);
            let key = self.key;
            let run = async {
                match key {
                    PROVISION => self.provision(tx).await,
                    SUSPEND => self.status(tx, "SUSPENDED").await,
                    RESUME => self.status(tx, "ACTIVE").await,
                    _ => self.offboard(tx).await,
                }
            };
            let answer = core_authz::tree_gate::within_core_request(tenant, binding, delegated, &method, &path, run)
                .await
                .unwrap_or_else(|| Err(refusal(&ApiError::from(core_api::ApiError::org_node_not_enforced()))));
            // A tree lock not granted within `org-tree.lock-timeout-ms` leaves the step's
            // transaction to roll back whole (kn-db `lock_org_tree`), so the engine retries the
            // step's job; the answer is `OrgNode.Busy` whatever the entry made of it.
            answer.map_err(|error| {
                if tx.is_poisoned() {
                    busy().retry_after(std::time::Duration::from_secs(1))
                } else {
                    error
                }
            })
        }
        .boxed()
    }
}

impl Ready<'_> {
    fn node_id(&self, text: Option<&str>, member: &str) -> Result<Uuid, FlowError> {
        let text = text.ok_or_else(|| invalid_parameters(member))?;
        self.records
            .stored_id(ORG_NODES, text)
            .or_else(|| Uuid::try_parse(text).ok())
            .ok_or_else(|| FlowError::new(NOT_FOUND, format!("{member} names no org node")))
    }

    /// R20: R7–R15 as the run's identity; the template by its key.
    async fn provision(&self, tx: &mut TenantTx<'_>) -> Result<StepAnswer, FlowError> {
        let text = |member: &str| self.parameters.get(member).and_then(Value::as_str);
        let key = text("template").ok_or_else(|| invalid_parameters("template"))?;
        let parent = self.node_id(text("parent"), "parent")?;
        let template: Option<Uuid> = sqlx::query_scalar(TEMPLATE_BY_KEY)
            .bind(tx.tenant().as_uuid())
            .bind(key)
            .fetch_optional(tx.conn())
            .await
            .map_err(|_| busy())?;
        let template = template.ok_or_else(|| {
            FlowError::new(NOT_FOUND, "no org node template of that key").with_details(vec![Detail {
                code: core_metadata::guards::references::REFERENCE.to_owned(),
                pointer: Some("/template".to_owned()),
                parameter: None,
                rule: None,
            }])
        })?;
        let mut node = Map::new();
        for member in ["name", "description", "externalKey"] {
            if let Some(value) = self.parameters.get(member) {
                node.insert(member.to_owned(), value.clone());
            }
        }
        let body = provision::Body {
            node,
            admin: self.parameters.get("admin").and_then(Value::as_object).cloned(),
            template,
            parent,
        };
        let (provisioned, pending) = provision::provision_in(
            self.records,
            &self.identity,
            &self.ready,
            tx,
            self.identity.slug(),
            &body,
            self.root_run,
            None,
        )
        .await
        .map_err(|error| refusal(&error))?;
        Ok(StepAnswer {
            output: json!({
                "orgNode": provisioned.node.to_string(),
                "seedCount": provisioned.seeds,
                "settingCount": provisioned.settings,
                "invitation": provisioned.invitation.map(|id| id.to_string()),
            }),
            pending,
        })
    }

    /// R20: a status `PATCH` of the node through the record entry.
    async fn status(&self, tx: &mut TenantTx<'_>, to: &str) -> Result<StepAnswer, FlowError> {
        let node = self.node_id(self.parameters.get("node").and_then(Value::as_str), "node")?;
        let wire_id = self.records.wire_id(ORG_NODES, node);
        let document = json!({"data": {"type": ORG_NODES, "id": wire_id, "attributes": {"status": to}}});
        let answer = entry::composed_update(
            self.records,
            &self.identity,
            &self.ready,
            tx,
            &ComposedCall {
                slug: self.identity.slug(),
                collection: ORG_NODES,
                id: None,
                body: Bytes::from(document.to_string()),
                request: self.root_run,
            },
            &wire_id,
        )
        .await
        .map_err(|error| refusal(&ApiError::from(error)))?;
        let status = answer
            .document
            .as_ref()
            .and_then(|d| d.pointer("/data/attributes/status"))
            .cloned()
            .unwrap_or_else(|| json!(to));
        Ok(StepAnswer {
            output: json!({"orgNode": node.to_string(), "status": status}),
            pending: answer.pending,
        })
    }

    /// R20, R22, R23: only at the root, never as a `runAs`; the start as the run's identity.
    async fn offboard(&self, tx: &mut TenantTx<'_>) -> Result<StepAnswer, FlowError> {
        let node = self.node_id(self.parameters.get("node").and_then(Value::as_str), "node")?;
        if !tx.is_root() {
            return Err(FlowError::new(
                FORBIDDEN,
                "an offboarding starts only in a run bound at the root",
            ));
        }
        let source: Option<String> = sqlx::query_scalar(ACTOR_SOURCE)
            .bind(tx.tenant().as_uuid())
            .bind(self.root_run)
            .fetch_optional(tx.conn())
            .await
            .map_err(|_| busy())?;
        // A run with no stored root (none in practice) is refused too: the requester must be a
        // person who started the run.
        if source.as_deref().is_none_or(|source| source == RUN_AS) {
            return Err(FlowError::new(
                FORBIDDEN,
                "a run acting as its flow's runAs never starts an offboarding",
            ));
        }
        let (id, pending) = offboardings::start_in(self.records, &self.identity, tx, node, &self.root_run.to_string())
            .await
            .map_err(|error| refusal(&error))?;
        Ok(StepAnswer {
            output: json!({"offboarding": id.to_string()}),
            pending,
        })
    }
}

fn invalid_parameters(member: &str) -> FlowError {
    FlowError::new(errors::PARAMETERS_INVALID, format!("the parameters need {member}"))
}

fn busy() -> FlowError {
    FlowError::new(BUSY, "the database is busy")
}

/// R21: an HTTP answer as the tool's flow error, `details` its codes and pointers.
pub(crate) fn refusal(error: &ApiError) -> FlowError {
    let code = error.code();
    let name = match code {
        "QUERY_TIMEOUT" => return FlowError::new(errors::TIMEOUT, "a statement passed the task's timeout"),
        // A reference out of reach reads as no node (R21).
        core_metadata::guards::references::REFERENCE | "orgNodeNotInReach" => NOT_FOUND,
        _ => match error.status().as_u16() {
            401 => ACTOR_UNAVAILABLE,
            403 => FORBIDDEN,
            404 => NOT_FOUND,
            409 => CONFLICT,
            400 | 422 => INVALID,
            429 | 503 => BUSY,
            _ => errors::TASK_FAILED,
        },
    };
    let details: Vec<Detail> = error
        .errors()
        .iter()
        .map(|object| {
            let text = |pointer: &str| object.pointer(pointer).and_then(Value::as_str).map(str::to_owned);
            Detail {
                code: text("/code").unwrap_or_default(),
                pointer: text("/source/pointer"),
                parameter: text("/source/parameter"),
                rule: None,
            }
        })
        .collect();
    let cause = details
        .iter()
        .map(|detail| match &detail.pointer {
            Some(at) => format!("{} at {at}", detail.code),
            None => detail.code.clone(),
        })
        .collect::<Vec<_>>()
        .join("; ");
    FlowError::new(name, cause).with_details(details)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use axum::http::StatusCode;

    use super::*;

    /// R20, R21: the four rows are catalogued as core tools of core, idempotent, each listing every
    /// name the tools raise, `OrgNode.Busy` caught by the row's default `retry`, and `template` a
    /// restricting reference by key.
    #[test]
    fn org_node_tools_are_catalogued() {
        let package: Value =
            serde_json::from_str(include_str!("../../../../metadata/system/records/flow-tools.json")).unwrap();
        let rows = package["records"].as_array().unwrap();
        for key in KEYS {
            let row = rows
                .iter()
                .find(|row| row["key"] == key)
                .unwrap_or_else(|| panic!("{key} has no row"));
            assert_eq!(
                (row["kind"].as_str(), row["owner"].as_str()),
                (Some("core"), Some("core")),
                "{key}"
            );
            assert_eq!(row["idempotent"], json!(true), "{key}");
            assert_eq!(row["category"], json!("org-tree"), "{key}");
            let listed: Vec<&str> = row["errors"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .collect();
            for name in NAMES {
                assert!(listed.contains(&name), "{key} does not list {name}");
            }
            let retried = row["retry"][0]["errorEquals"].as_array().unwrap();
            assert_eq!(retried, &vec![json!(BUSY)], "{key}");
        }
        let provision = rows.iter().find(|row| row["key"] == PROVISION).unwrap();
        let reference = &provision["inputSchema"]["properties"]["template"]["x-kn-ref"];
        assert_eq!(
            (
                reference["type"].as_str(),
                reference["by"].as_str(),
                reference["onDelete"].as_str()
            ),
            (Some("org-node-templates"), Some("key"), Some("restrict"))
        );
        let required = |key: &str| {
            rows.iter().find(|row| row["key"] == key).unwrap()["outputSchema"]["required"]
                .as_array()
                .unwrap()
                .clone()
        };
        assert_eq!(
            required(PROVISION),
            vec![
                json!("orgNode"),
                json!("seedCount"),
                json!("settingCount"),
                json!("invitation")
            ]
        );
        assert_eq!(required(SUSPEND), vec![json!("orgNode"), json!("status")]);
        assert_eq!(required(RESUME), vec![json!("orgNode"), json!("status")]);
        assert_eq!(required(OFFBOARD), vec![json!("offboarding")]);
    }

    /// R21: each answer by its tool name, with its code and pointer.
    #[test]
    fn answers_map_to_their_tool_names() {
        let at = |status: StatusCode, code: &str| ApiError::at(status, code, "x", "/data/attributes/name");
        for (status, code, name) in [
            (StatusCode::FORBIDDEN, "ORG_NODE_NOT_ENFORCED", FORBIDDEN),
            (StatusCode::FORBIDDEN, "FORBIDDEN", FORBIDDEN),
            (StatusCode::NOT_FOUND, "NOT_FOUND", NOT_FOUND),
            (StatusCode::BAD_REQUEST, "reference", NOT_FOUND),
            (StatusCode::BAD_REQUEST, "orgNodeNotInReach", NOT_FOUND),
            (StatusCode::CONFLICT, "ORG_NODE_OFFBOARDING", CONFLICT),
            (StatusCode::BAD_REQUEST, "required", INVALID),
            (StatusCode::UNPROCESSABLE_ENTITY, "VALIDATION_RULE_FAILED", INVALID),
            (StatusCode::SERVICE_UNAVAILABLE, "DATABASE_BUSY", BUSY),
            (StatusCode::UNAUTHORIZED, "UNAUTHORIZED", ACTOR_UNAVAILABLE),
        ] {
            let refused = refusal(&at(status, code));
            assert_eq!(refused.name, name, "{code}");
            assert_eq!(refused.details[0].code, code);
            assert_eq!(refused.details[0].pointer.as_deref(), Some("/data/attributes/name"));
        }
    }
}
