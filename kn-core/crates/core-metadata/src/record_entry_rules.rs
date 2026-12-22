//! The field rules of `record-entries` (kn-dev spec p8/25 R2, R4, R5, R7, R9, R12, R15), one hook
//! set named `record-entry-rules`. Who may write is core-authz's (`record_entries::judge`), run
//! before these: here a create copies its record's org node and a task's `status`, the values are
//! checked against the entry's type, its record's composer and the limits, the server stamps
//! `completedAt`, `completedBy` and `editedAt`, and a record that moves takes its entries along
//! (the hook `record-entries-follow`, on every collection).

use std::sync::Arc;

use core_model::tree::ORG_NODE_FIELD;
use core_model::{Collection, Origin};
use core_storage::definition;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::definitions::{tenant_tx, text};
use crate::error::{FieldError, WriteError};
use crate::hooks::{
    DefaultsHook, EffectHook, HookContext, HooksBuilder, PreStoreHook, StoredRead, Trigger, ValidatorHook,
};
use crate::store::{self, Record, Tx};
use kn_outbox::PendingReceipt;

/// The collection.
pub const RECORD_ENTRIES: &str = "record-entries";
/// The hook name in the binding snapshot.
pub const NAME: &str = "record-entry-rules";
/// The effect that moves a record's entries with it.
pub const FOLLOW: &str = "record-entries-follow";
/// `400`: the member does not belong to the entry's type (R2).
pub const FIELD_NOT_FOR_TYPE: &str = "entryFieldNotForType";
/// `409`: the record's collection does not take this type (R9).
pub const TYPE_NOT_ENABLED: &str = "ENTRY_TYPE_NOT_ENABLED";
/// `422`: the body is over `entries.max-body-bytes` (R4).
pub const TOO_LARGE: &str = "ENTRY_TOO_LARGE";
/// `422`: the record holds `entries.max-per-record` entries (R7).
pub const LIMIT_REACHED: &str = "ENTRY_LIMIT_REACHED";

/// `entries.max-body-bytes` and its default.
pub const MAX_BODY_KEY: &str = "entries.max-body-bytes";
const DEFAULT_MAX_BODY: u64 = 32_768;
/// `entries.max-per-record` and its default.
pub const MAX_PER_RECORD_KEY: &str = "entries.max-per-record";
const DEFAULT_MAX_PER_RECORD: u64 = 500;

/// The members only a task has.
const TASK_ONLY: [&str; 3] = ["assignee", "dueDate", "status"];
/// The members whose change is an edit (R11).
const EDITS: [&str; 4] = ["title", "body", "assignee", "dueDate"];

/// The hooks of `record-entries`.
pub struct Rules {
    settings: Settings,
}

impl Rules {
    /// Binds the rules to `record-entries` and the follow effect to every collection.
    pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
        let rules = Arc::new(Self {
            settings: settings.clone(),
        });
        builder
            .defaults(RECORD_ENTRIES, NAME, rules.clone())
            .validator(RECORD_ENTRIES, NAME, rules.clone())
            .pre_store(RECORD_ENTRIES, NAME, rules)
            .effect_every(FOLLOW, Arc::new(Follow))
    }
}

fn filled(record: &Record, field: &str) -> bool {
    record.get(field).is_some_and(|value| !value.is_null())
}

fn id_of(record: &Record, field: &str) -> Option<Uuid> {
    text(record, field).and_then(|id| Uuid::parse_str(id).ok())
}

/// R2 and R4: the problems of an entry's values, beside its type. `size` caps the canonical body.
pub fn value_problems(after: &Record) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let task = text(after, "entryType") == Some("task");
    if !task {
        errors.extend(
            TASK_ONLY
                .iter()
                .filter(|field| filled(after, field))
                .map(|field| FieldError::new(field, FIELD_NOT_FOR_TYPE, format!("A note has no {field}"))),
        );
        let body = after.get("body").map(kn_rich_text::value_text).unwrap_or_default();
        if body.trim().is_empty() {
            errors.push(FieldError::new("body", "minLength", "A note needs a body"));
        }
    } else if text(after, "title").is_none_or(|title| title.trim().is_empty()) {
        errors.push(FieldError::new("title", "required", "A task needs a title"));
    }
    errors
}

/// The stored size of a body.
fn body_bytes(after: &Record) -> usize {
    after
        .get("body")
        .filter(|body| !body.is_null())
        .map_or(0, |body| body.to_string().len())
}

fn unprocessable(field: &str, code: &str, detail: String) -> WriteError {
    WriteError::View {
        status: 422,
        errors: vec![FieldError::new(field, code, detail)],
    }
}

/// The user collection `name`, `None` for a system collection or an unknown one.
async fn parent_collection(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    name: &str,
) -> Result<Option<Collection>, WriteError> {
    if context.registry.get(name).is_some() {
        return Ok(None);
    }
    let Some(user) = definition::load_by_name(tenant_tx(tx)?, name, false).await? else {
        return Ok(None);
    };
    let collection = user
        .resolve(context.registry)
        .map_err(|problems| WriteError::Internal(problems.join("; ")))?;
    Ok((collection.origin == Origin::User).then_some(collection))
}

impl Rules {
    async fn limit(&self, tx: &Tx<'_, '_>, key: &str, default: u64) -> u64 {
        match tx.tenant() {
            Some(tenant) => self
                .settings
                .tenant(tenant)
                .await
                .unwrap_or_else(|_| self.settings.platform())
                .u64_or(key, default),
            None => default,
        }
    }

    /// The checks of a create against its record: the composer (R9) and the per-record limit (R7).
    async fn record_checks(&self, tx: &mut Tx<'_, '_>, after: &Record) -> Result<(), WriteError> {
        let (Some(name), Some(record), Some(kind)) = (
            text(after, "recordCollection"),
            id_of(after, "record"),
            text(after, "entryType"),
        ) else {
            return Ok(());
        };
        let max = self.limit(tx, MAX_PER_RECORD_KEY, DEFAULT_MAX_PER_RECORD).await;
        store::advisory_lock(tx, &format!("record-entries/{record}")).await?;
        let tenant = tenant_tx(tx)?;
        let id = tenant.tenant().as_uuid();
        let composer: Option<Value> =
            sqlx::query_scalar("SELECT composer FROM collection WHERE tenant_id = $1 AND name = $2")
                .bind(id)
                .bind(name)
                .fetch_optional(tenant.conn())
                .await
                .map_err(WriteError::Database)?;
        let enabled = composer
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|types| types.iter().any(|t| t.as_str() == Some(kind)));
        if !enabled {
            return Err(WriteError::Conflict {
                code: TYPE_NOT_ENABLED,
                detail: format!("Records of '{name}' do not take a {kind}"),
                meta: Map::from_iter([("entryType".to_owned(), json!(kind))]),
            });
        }
        let held: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM record_entry WHERE tenant_id = $1 AND record_collection = $2 AND record_id = $3",
        )
        .bind(id)
        .bind(name)
        .bind(record)
        .fetch_one(tenant.conn())
        .await
        .map_err(WriteError::Database)?;
        if u64::try_from(held).unwrap_or(u64::MAX) >= max {
            return Err(unprocessable(
                "record",
                LIMIT_REACHED,
                format!("A record holds at most {max} entries"),
            ));
        }
        Ok(())
    }
}

impl DefaultsHook for Rules {
    fn fill<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if text(record, "entryType") == Some("task") && !filled(record, "status") {
                record.insert("status".into(), json!("open"));
            }
            // R5: the entry sits at its record's node (a shared collection's record at the root).
            let (Some(name), Some(id)) = (text(record, "recordCollection"), id_of(record, "record")) else {
                return Ok(());
            };
            let Some(parent) = parent_collection(&context, tx, name).await? else {
                return Err(WriteError::NotFound);
            };
            let Some(row) = store::find(tx, &parent, id, true).await? else {
                return Err(WriteError::NotFound);
            };
            let node = id_of(&row, ORG_NODE_FIELD).or_else(|| tx.tenant().map(|t| t.as_uuid()));
            record.insert(
                ORG_NODE_FIELD.into(),
                node.map_or(Value::Null, |node| json!(node.to_string())),
            );
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::AnyCreate, "collections", &["name", "composer"])
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let errors = value_problems(after);
            if !errors.is_empty() {
                return Ok(errors);
            }
            let changed = |field: &str| before.is_none_or(|before| before.get(field) != after.get(field));
            if changed("body") {
                let max = self.limit(tx, MAX_BODY_KEY, DEFAULT_MAX_BODY).await;
                if u64::try_from(body_bytes(after)).unwrap_or(u64::MAX) > max {
                    return Err(unprocessable(
                        "body",
                        TOO_LARGE,
                        format!("The body is over {max} bytes"),
                    ));
                }
            }
            // R15: an assignee is an active person of the tenant.
            if let Some(assignee) = id_of(after, "assignee")
                && changed("assignee")
            {
                let tenant = tenant_tx(tx)?;
                let id = tenant.tenant().as_uuid();
                let usable: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM platform_user WHERE tenant_id = $1 AND id = $2 \
                     AND status = 'ACTIVE' AND user_type IN ('INTERNAL', 'PORTAL'))",
                )
                .bind(id)
                .bind(assignee)
                .fetch_one(tenant.conn())
                .await
                .map_err(WriteError::Database)?;
                if !usable {
                    return Ok(vec![FieldError::new(
                        "assignee",
                        crate::guards::references::REFERENCE,
                        "The assignee is no active user",
                    )]);
                }
            }
            if before.is_none() {
                self.record_checks(tx, after).await?;
            }
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

impl PreStoreHook for Rules {
    fn before_store<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let Some(user) = tx.tenant().and_then(|tenant| context.actor.stamp(tenant)) else {
                return Ok(Vec::new());
            };
            let now = json!(jiff::Timestamp::now().to_string());
            let status = body.get("status").and_then(Value::as_str);
            let was = before.and_then(|before| text(before, "status"));
            if status.is_some() && status != was {
                let done = status == Some("done");
                body.insert("completedAt".into(), if done { now.clone() } else { Value::Null });
                body.insert(
                    "completedBy".into(),
                    if done { json!(user.to_string()) } else { Value::Null },
                );
            }
            let edited = before.is_some_and(|before| {
                EDITS
                    .iter()
                    .any(|field| body.get(*field).is_some_and(|value| before.get(*field) != Some(value)))
            });
            if edited {
                body.insert("editedAt".into(), now);
            }
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

/// R5: a record's move moves its entries, in the move's transaction (a cascade's child moves are
/// writes of their own, so each takes its own).
struct Follow;

impl EffectHook for Follow {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let Some(previous) = previous else {
                return Ok(Vec::new());
            };
            if context.collection.origin != Origin::User {
                return Ok(Vec::new());
            }
            let (Some(from), Some(to), Some(id)) = (
                id_of(previous, ORG_NODE_FIELD),
                id_of(stored, ORG_NODE_FIELD),
                id_of(stored, "id"),
            ) else {
                return Ok(Vec::new());
            };
            if from == to {
                return Ok(Vec::new());
            }
            let tenant = tenant_tx(tx)?;
            let tenant_id = tenant.tenant().as_uuid();
            sqlx::query(
                "UPDATE record_entry SET org_node_id = $4 \
                 WHERE tenant_id = $1 AND record_collection = $2 AND record_id = $3",
            )
            .bind(tenant_id)
            .bind(context.collection.name())
            .bind(id)
            .bind(to)
            .execute(tenant.conn())
            .await
            .map_err(WriteError::Database)?;
            Ok(Vec::new())
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn record(value: Value) -> Record {
        value.as_object().unwrap().clone()
    }

    fn codes(after: Value) -> Vec<(String, String)> {
        value_problems(&record(after))
            .into_iter()
            .map(|e| (e.field.clone().unwrap(), e.code().to_owned()))
            .collect()
    }

    fn doc(text: &str) -> Value {
        kn_rich_text::coerce(json!(format!("<p>{text}</p>")))
    }

    #[test]
    fn a_note_has_no_task_member() {
        let found = codes(json!({
            "entryType": "note", "body": doc("x"), "assignee": "a", "dueDate": "2026-01-01", "status": "open"
        }));
        assert_eq!(
            found,
            TASK_ONLY
                .map(|f| (f.to_owned(), FIELD_NOT_FOR_TYPE.to_owned()))
                .to_vec()
        );
    }

    #[test]
    fn a_note_needs_a_body_and_a_task_a_title() {
        let empty = [("body".to_owned(), "minLength".to_owned())];
        assert_eq!(codes(json!({"entryType": "note"})), empty);
        assert_eq!(codes(json!({"entryType": "note", "body": doc(" ")})), empty);
        assert!(codes(json!({"entryType": "note", "body": doc("hello")})).is_empty());
        assert_eq!(
            codes(json!({"entryType": "task", "title": "  "})),
            [("title".to_owned(), "required".to_owned())]
        );
        assert!(codes(json!({"entryType": "task", "title": "t", "status": "open"})).is_empty());
    }

    #[test]
    fn the_body_size_is_its_canonical_form() {
        let entry = record(json!({"body": doc("abc")}));
        assert_eq!(body_bytes(&entry), doc("abc").to_string().len());
        assert_eq!(body_bytes(&record(json!({"body": null}))), 0);
    }
}
