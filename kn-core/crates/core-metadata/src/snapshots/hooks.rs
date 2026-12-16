//! The `snapshot-specs` save hooks (kn-dev spec p10/07 R2, R5-R7): the whole spec is checked on
//! every write (`400 snapshotSpec` at the member), and every write and delete is audited as
//! `snapshot-spec.changed`, with the spec's name and how it changed, never a selector.

use std::sync::Arc;

use futures::{FutureExt as _, future::BoxFuture};
use kn_audit::Target;
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde_json::{Map, Value, json};

use super::spec::{SNAPSHOT_SPEC, Spec};
use crate::error::{FieldError, WriteError};
use crate::hooks::{DeleteGuard, EffectHook, HookContext, HooksBuilder, StoredRead, ValidatorHook};
use crate::store::{Record, Tx};

/// The collection of the specs.
pub const SNAPSHOT_SPECS: &str = "snapshot-specs";
/// The audit event of a spec's write (R7).
pub const CHANGED: &str = "snapshot-spec.changed";
/// The selector limit (R6), seeded 50.
pub const MAX_SELECTORS: &str = "snapshots.max-selectors";
const DEFAULT_MAX_SELECTORS: u64 = 50;
const NAME: &str = "snapshot-spec";
/// The attributes whose change is a change of what a capture pins.
const ATTRIBUTES: [&str; 8] = [
    "description",
    "params",
    "settings",
    "config",
    "records",
    "permission",
    "retainDays",
    "active",
];

/// Binds the spec hooks on `builder`.
pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
    let rules = Arc::new(Rules {
        settings: settings.clone(),
    });
    let audit = Arc::new(Audit);
    builder
        .validator(SNAPSHOT_SPECS, NAME, rules)
        .effect(SNAPSHOT_SPECS, NAME, audit.clone())
        .delete_guard(SNAPSHOT_SPECS, NAME, audit)
}

struct Rules {
    settings: Settings,
}

/// The attributes a spec's checks read, from a stored-form record.
fn attributes(record: &Record) -> Map<String, Value> {
    ["params", "settings", "config", "records"]
        .iter()
        .filter_map(|name| record.get(*name).map(|v| ((*name).to_owned(), v.clone())))
        .collect()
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
            let view = match tx.tenant() {
                Some(tenant) => match self.settings.tenant(tenant).await {
                    Ok(view) => view,
                    Err(_) => self.settings.platform(),
                },
                None => self.settings.platform(),
            };
            let max = usize::try_from(view.u64_or(MAX_SELECTORS, DEFAULT_MAX_SELECTORS)).unwrap_or(50);
            Ok(match Spec::parse(&attributes(after), max) {
                Ok(_) => Vec::new(),
                Err(problems) => problems
                    .into_iter()
                    .map(|p| {
                        let rest = p
                            .pointer
                            .strip_prefix("/data/attributes")
                            .unwrap_or("")
                            .trim_start_matches('/');
                        let field = rest.split('/').next().filter(|f| !f.is_empty()).unwrap_or("_record");
                        let message = if rest.contains('/') {
                            format!("{}: {}", rest, p.message)
                        } else {
                            p.message
                        };
                        FieldError::new(field, SNAPSHOT_SPEC, message)
                    })
                    .collect(),
            })
        }
        .boxed()
    }

    fn reads(&self, _collection: &core_model::Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

struct Audit;

async fn audit(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    record: &Record,
    change: &str,
) -> Result<PendingReceipt, WriteError> {
    let id = record.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
    let name = record.get("name").and_then(Value::as_str).map(str::to_owned);
    let queue = crate::audit::queue(context)?;
    let event = crate::audit::builder(CHANGED, context.actor, context.correlation_id, context.client)
        .target(Some(Target::new("snapshot-spec", id, name.clone())))
        .details(&json!({"spec": name.unwrap_or_default(), "change": change}))
        .build()
        .map_err(crate::audit::refused)?;
    crate::audit::record(queue, tx, event).await
}

impl EffectHook for Audit {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let change = match previous {
                None => "created",
                Some(previous) if ATTRIBUTES.iter().any(|a| previous.get(*a) != stored.get(*a)) => "updated",
                Some(_) => return Ok(Vec::new()),
            };
            Ok(vec![audit(&context, tx, stored, change).await?])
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

    fn reads(&self, _collection: &core_model::Collection) -> Vec<StoredRead> {
        Vec::new()
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move { Ok(vec![audit(&context, tx, record, "deleted").await?]) }.boxed()
    }
}
