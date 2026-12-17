//! `ledger.post` and `ledger.reverse` (kn-dev spec p10/04 R10, R16-R19): a balanced group of
//! ledger entries posted, or reversed by contra entries, in one flow step's transaction.
//!
//! The step's own transaction is the group, as in `record.transaction` ([`super::transaction`]):
//! every entry goes through the record entry as `record.create` does (flow access, the run's
//! actor, every stage), stamped as the `_postings` route stamps it (`core_api::atomic::ledger`
//! builds the stamps and reads a replay, one code path for both), the group's registered checks
//! (the balance of R9 among them) run once after the last entry, and a refusal fails the task
//! as the flow error its code names: `Ledger.Unbalanced`, `Ledger.KeyConflict`,
//! `Ledger.AlreadyReversed`, `Ledger.Invalid`, `Ledger.Busy`, else the record tools' own.

use std::collections::BTreeSet;

use core_api::atomic::ledger::{self as group, Posted};
use core_api::atomic::{self, Aborted, Finished, Style};
use core_api::records::{self as entry, ToolOperation, ToolReady};
use core_api::{ApiError, RecordsState};
use core_authz::records::{Identity, RecordGate};
use core_flow_runs::errors::FlowError;
use core_flow_runs::{Prepared, StepAnswer, StepTool, ToolCall};
use core_metadata::extensions::WriteSession;
use core_model::ledger as names;
use core_query::engine::Fresh;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::transaction::{FlowRunner, acting};
use super::{BUSY, INVALID, refusal};

/// `ledger.post`.
pub const POST: &str = "ledger.post";

/// `ledger.reverse`.
pub const REVERSE: &str = "ledger.reverse";

/// `Ledger.Unbalanced`: a group whose currency sums are not zero (`409 LEDGER_UNBALANCED`).
pub const UNBALANCED: &str = "Ledger.Unbalanced";

/// `Ledger.Invalid`: an entry or a request the ledger refuses (`400`, `422`).
pub const LEDGER_INVALID: &str = "Ledger.Invalid";

/// `Ledger.KeyConflict`: the posting key holds a group with other content (`409 LEDGER_KEY_CONFLICT`).
pub const KEY_CONFLICT: &str = "Ledger.KeyConflict";

/// `Ledger.AlreadyReversed`: the group has a reversal (`409 LEDGER_ALREADY_REVERSED`).
pub const ALREADY_REVERSED: &str = "Ledger.AlreadyReversed";

/// `Ledger.Busy`: authorization or the database is not ready (`503`, `429`).
pub const LEDGER_BUSY: &str = "Ledger.Busy";

/// Every name the two tools raise besides the record tools' (`Record.*`).
pub const NAMES: [&str; 5] = [UNBALANCED, LEDGER_INVALID, KEY_CONFLICT, ALREADY_REVERSED, LEDGER_BUSY];

/// The two tools, over the record entry.
pub(super) struct Ledger {
    pub(super) records: std::sync::Arc<RecordsState<RecordGate>>,
    pub(super) reverse: bool,
}

/// The flow error `error` names for a ledger tool: the ledger's own names, else the record
/// tools' (C6) with `Record.Invalid` and `Record.Busy` as `Ledger.Invalid` and `Ledger.Busy`.
fn flow_error(error: &ApiError) -> FlowError {
    let mut flow = refusal(error);
    let name = match error.code() {
        core_metadata::error::LEDGER_UNBALANCED => Some(UNBALANCED),
        group::KEY_CONFLICT => Some(KEY_CONFLICT),
        group::ALREADY_REVERSED => Some(ALREADY_REVERSED),
        _ => match flow.name.as_str() {
            INVALID => Some(LEDGER_INVALID),
            BUSY => Some(LEDGER_BUSY),
            _ => None,
        },
    };
    if let Some(name) = name {
        flow.name = name.to_owned();
    }
    flow
}

/// The tool's input, read.
struct Request {
    collection: String,
    key: String,
    /// The entries of a post.
    entries: Vec<group::Entry>,
    /// The group a reverse reverses, and its optional date and reason.
    reversed: Option<(String, Option<String>, Option<String>)>,
}

fn request(parameters: &Value, reverse: bool) -> Result<Request, ApiError> {
    let invalid = |detail: &str, pointer: &str| {
        ApiError::new(axum::http::StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail)
            .with_source(kn_jsonapi::Source::Pointer(pointer.to_owned()))
    };
    let parameters = parameters
        .as_object()
        .ok_or_else(|| invalid("The tool's parameters are an object", ""))?;
    let collection = parameters
        .get("collection")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("A ledger tool names its collection", "/collection"))?
        .to_owned();
    let key = group::posting_key(&Map::from_iter(
        parameters
            .get("postingKey")
            .map(|key| ("postingKey".to_owned(), key.clone())),
    ))
    .map_err(|error| tool_pointers(error, "/data/attributes/postingKey", "/postingKey"))?;
    if reverse {
        let id = parameters
            .get("group")
            .and_then(Value::as_str)
            .filter(|id| Uuid::parse_str(id).is_ok())
            .ok_or_else(|| invalid("A reversal names the group to reverse", "/group"))?
            .to_owned();
        let text = |name: &str| parameters.get(name).and_then(Value::as_str).map(str::to_owned);
        return Ok(Request {
            collection,
            key,
            entries: Vec::new(),
            reversed: Some((id, text("effectiveDate"), text("reason"))),
        });
    }
    let entries =
        group::entries_of(parameters).map_err(|error| tool_pointers(error, "/data/attributes/entries", "/entries"))?;
    Ok(Request {
        collection,
        key,
        entries,
        reversed: None,
    })
}

/// `error` with pointers under the route's `from` as the tool's input's `to`.
fn tool_pointers(error: ApiError, from: &str, to: &str) -> ApiError {
    let status = error.status();
    let objects = error
        .error_objects()
        .iter()
        .cloned()
        .map(|mut object| {
            if let Some(kn_jsonapi::Source::Pointer(pointer)) = object.source().cloned() {
                let mapped = pointer
                    .strip_prefix(from)
                    .map_or(pointer.clone(), |rest| format!("{to}{rest}"));
                *object.source_mut() = Some(kn_jsonapi::Source::Pointer(mapped));
            }
            object
        })
        .collect();
    ApiError::from_objects(status, objects)
}

struct Ready<'a> {
    records: &'a RecordsState<RecordGate>,
    identity: Identity,
    ready: ToolReady,
    request: Request,
    limits: atomic::Limits,
    run: Uuid,
    root: Uuid,
}

impl StepTool for Ledger {
    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>> {
        async move {
            let request = request(call.parameters, self.reverse).map_err(|error| flow_error(&error))?;
            let (identity, ready, limits) = acting(&self.records, &call).await?;
            if request.entries.len() > limits.operations {
                return Err(FlowError::new(
                    LEDGER_INVALID,
                    format!("a posting holds at most {} entries", limits.operations),
                ));
            }
            let prepared: Box<dyn Prepared + 'a> = Box::new(Ready {
                records: &self.records,
                identity,
                ready,
                request,
                limits,
                run: call.run_id,
                root: call.root_run_id,
            });
            Ok(prepared)
        }
        .boxed()
    }
}

impl Ready<'_> {
    /// The tool call of a read of the ledger as the run's actor.
    async fn read(&self, tx: &mut TenantTx<'_>, params: Vec<(String, String)>) -> Result<Value, ApiError> {
        let literal = BTreeSet::new();
        let call = entry::ToolCall {
            slug: self.identity.slug(),
            collection: &self.request.collection,
            operation: ToolOperation::List(params),
            run: self.run,
            correlation_id: self.root,
            literal: &literal,
            module_read: false,
        };
        let answer = entry::grouped_tool_call(self.records, &self.identity, &self.ready, tx, &call).await?;
        Ok(answer.document.unwrap_or(Value::Null))
    }

    async fn post(&self, tx: &mut TenantTx<'_>) -> Result<(Posted, bool, Vec<kn_outbox::PendingReceipt>), ApiError> {
        let Request {
            collection,
            key,
            entries,
            ..
        } = &self.request;
        let resolved = self
            .records
            .engine()
            .resolve(tx, collection, Fresh::Registry)
            .await
            .map_err(ApiError::from)?;
        if resolved.collection.ledger.is_none() {
            return Err(ApiError::new(
                axum::http::StatusCode::NOT_FOUND,
                "NOT_FOUND",
                format!("Collection '{collection}' is not a ledger"),
            ));
        }
        let session = WriteSession::new();
        let prepared = group::prepare(collection, key, entries, &session);
        // R14: a key already posted with this content answers its group and writes nothing.
        if let Some(posted) = group::replay(tx, &resolved.collection, key, &prepared.hash).await? {
            return Ok((posted, true, Vec::new()));
        }
        let mut runner = FlowRunner {
            records: self.records,
            identity: &self.identity,
            ready: &self.ready,
            run: self.run,
            root: self.root,
            tx,
            pending: Vec::new(),
            literal: BTreeSet::new(),
            ledger: Some((&session, &prepared.stamps)),
        };
        let count = prepared.operations.len();
        let finished = match atomic::run(&prepared.operations, self.limits, &mut runner).await {
            Ok(finished) => finished,
            Err(Aborted::TooLarge { limit }) => return Err(atomic::too_large(limit)),
            Err(Aborted::Fault { index, error }) => {
                let located = prepared
                    .operations
                    .iter()
                    .find(|operation| operation.index == index)
                    .map_or(error.clone(), |operation| atomic::locate(operation, error, Style::Tool));
                return Err(group::tool_entry_pointers(located, count));
            }
        };
        let pending = std::mem::take(&mut runner.pending);
        let tx = runner.tx;
        let Finished {
            ids, failed, touched, ..
        } = finished;
        if let Some(error) = atomic::failure(&prepared.operations, failed, Style::Tool) {
            return Err(group::tool_entry_pointers(error, count));
        }
        if let Err(refused) = entry::run_group_checks(self.records, tx, &touched).await {
            return Err(group::tool_entry_pointers(
                atomic::refusal(refused, &prepared.operations, Style::Tool),
                count,
            ));
        }
        let ids = ids.into_iter().flatten().collect();
        Ok((
            Posted {
                group: prepared.group,
                ids,
            },
            false,
            pending,
        ))
    }

    /// The contra entries of the group `reversed` names (R16, R17), as the caller reads it.
    async fn contra(
        &self,
        tx: &mut TenantTx<'_>,
        reversed: &(String, Option<String>, Option<String>),
    ) -> Result<Vec<group::Entry>, ApiError> {
        let (id, date, reason) = reversed;
        let collection = &self.request.collection;
        let resolved = self
            .records
            .engine()
            .resolve(tx, collection, Fresh::Registry)
            .await
            .map_err(ApiError::from)?;
        if resolved.collection.ledger.is_none() {
            return Err(ApiError::new(
                axum::http::StatusCode::NOT_FOUND,
                "NOT_FOUND",
                format!("Collection '{collection}' is not a ledger"),
            ));
        }
        let page = self
            .read(
                tx,
                vec![
                    (format!("filter[{}]", names::ENTRY_GROUP), id.clone()),
                    ("sort".to_owned(), names::LINE.to_owned()),
                    ("page[size]".to_owned(), "200".to_owned()),
                ],
            )
            .await?;
        let originals = page.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
        if originals.is_empty() {
            return Err(ApiError::new(
                axum::http::StatusCode::NOT_FOUND,
                "NOT_FOUND",
                format!("Group '{id}' not found in collection '{collection}'"),
            ));
        }
        // R17: once. The first entry's reversal stands for the group's.
        if let Some(first) = originals.first().and_then(|o| o.get("id")).and_then(Value::as_str) {
            let found = self
                .read(
                    tx,
                    vec![
                        (format!("filter[{}]", names::REVERSES), first.to_owned()),
                        ("page[size]".to_owned(), "1".to_owned()),
                    ],
                )
                .await?;
            if let Some(found) = found.get("data").and_then(Value::as_array).and_then(|d| d.first()) {
                return Err(group::already_reversed(found));
            }
        }
        group::contra_entries(&resolved.collection, &originals, date.as_deref(), reason.as_deref())
    }
}

impl Prepared for Ready<'_> {
    fn call<'t, 'db>(self: Box<Self>, tx: &'t mut TenantTx<'db>) -> BoxFuture<'t, Result<StepAnswer, FlowError>>
    where
        Self: 't,
    {
        async move {
            let mut ready = self;
            if let Some(reversed) = ready.request.reversed.clone() {
                ready.request.entries = ready.contra(tx, &reversed).await.map_err(|e| flow_error(&e))?;
            }
            let (posted, replayed, pending) = ready.post(tx).await.map_err(|error| flow_error(&error))?;
            let mut output = json!({
                "group": posted.group,
                "postingKey": ready.request.key,
                "entryIds": posted.ids,
                "replayed": replayed,
            });
            if let Some((reversed, ..)) = &ready.request.reversed {
                output["reversed"] = json!(reversed);
            }
            Ok(StepAnswer { output, pending })
        }
        .boxed()
    }
}
