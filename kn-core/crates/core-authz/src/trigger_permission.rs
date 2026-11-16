//! A flow built on a catalog row that names a `readPermission` needs its writer to hold that
//! permission (kn-dev spec p3/09 C3, D3). An event flow puts the event's payload in its runs (for
//! an audit entry, the client address and agent too), and the writer decides what the flow does
//! with it, so every write that leaves the flow's trigger naming such a row (a create, a change
//! of trigger, an activation, any other edit) is `400 eventNotPermitted` at the trigger config's
//! member when the writer's profile does not give the permission.
//!
//! The rows are found as the `flows` rules find them: the trigger type's `configSchema` names
//! them by `x-kn-ref` (Phase 3: the `event` type's `event`, an `event-types` entry). A PAT
//! applying a plan is checked against its pinned permissions (spec p2/31 R37); a package write
//! (`Actor::Platform`) is not checked.

use std::sync::Arc;

use core_metadata::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Actor, FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::runtime::TenantAuthorization;

/// The hook name in the binding snapshot.
pub const NAME: &str = "trigger-permission";

/// `400`: the writer's profile does not give the row's `readPermission`.
pub const EVENT_NOT_PERMITTED: &str = "eventNotPermitted";

/// The flows collection.
const FLOWS: &str = "flows";
/// The trigger types catalog.
const TRIGGER_TYPES: &str = "trigger-types";
/// The annotation of a config member that names a catalog row.
const REF: &str = "x-kn-ref";
/// The attribute of a catalog row that names the permission.
const READ_PERMISSION: &str = "readPermission";

/// The check on `flows`.
#[derive(Debug)]
pub struct TriggerPermission(Arc<TenantAuthorization>);

impl TriggerPermission {
    /// Binds the check on `flows`.
    pub fn bind(builder: HooksBuilder, authorization: &Arc<TenantAuthorization>) -> HooksBuilder {
        builder.validator(FLOWS, NAME, Arc::new(Self(authorization.clone())))
    }
}

fn collection<'r>(context: &HookContext<'r>, name: &str) -> Result<&'r Collection, WriteError> {
    context
        .registry
        .get(name)
        .ok_or_else(|| WriteError::Internal(format!("the registry has no {name}")))
}

async fn first(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    field: &str,
    key: &str,
) -> Result<Option<Record>, WriteError> {
    Ok(store::find_by(tx, collection, field, &json!(key))
        .await?
        .into_iter()
        .next())
}

/// The permissions each config member's row asks for, as `(member, permission)`.
async fn asked(
    context: HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    trigger: &Value,
) -> Result<Vec<(String, String)>, WriteError> {
    let Some(key) = trigger.get("type").and_then(Value::as_str) else {
        return Ok(Vec::new());
    };
    let Some(row) = first(tx, collection(&context, TRIGGER_TYPES)?, "key", key).await? else {
        return Ok(Vec::new());
    };
    let config = trigger.get("config").cloned().unwrap_or_else(|| json!({}));
    let members = row
        .get("configSchema")
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut asked = Vec::new();
    for (member, schema) in members {
        let (Some(target), Some(value)) = (schema.get(REF), config.get(&member).and_then(Value::as_str)) else {
            continue;
        };
        let (Some(name), Some(by)) = (
            target.get("type").and_then(Value::as_str),
            target.get("by").and_then(Value::as_str),
        ) else {
            continue;
        };
        // Only a catalog whose rows carry a `readPermission` asks one (a record trigger's
        // `collection`, kn-dev spec p3/07, names a catalog without it).
        let catalog = collection(&context, name)?;
        if catalog.field(READ_PERMISSION).is_none() {
            continue;
        }
        // A row that does not exist is the reference guard's `reference` check.
        let Some(found) = first(tx, catalog, by, value).await? else {
            continue;
        };
        if let Some(permission) = found.get(READ_PERMISSION).and_then(Value::as_str) {
            asked.push((member, permission.to_owned()));
        }
    }
    Ok(asked)
}

/// The system permissions of the writer's profile: the pinned ones under an apply, else the
/// tenant's compiled bundle.
pub(crate) async fn permissions(
    authorization: &TenantAuthorization,
    context: HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    writer: Uuid,
) -> Result<std::collections::BTreeSet<String>, WriteError> {
    if let Some(pinned) = context
        .user_authorization
        .and_then(|evidence| evidence.pinned_permissions())
    {
        return Ok(pinned.clone());
    }
    let Actor::User { tenant_id, .. } = context.actor else {
        return Ok(Default::default());
    };
    let user = store::find(tx, collection(&context, "users")?, writer, false).await?;
    let profile = user
        .as_ref()
        .and_then(|row| row.get("profileId"))
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok());
    authorization
        .with_input(*tenant_id, |input| {
            profile
                .and_then(|id| input.profiles.get(&id))
                .map(|profile| profile.permissions.clone())
                .unwrap_or_default()
        })
        .ok_or_else(|| WriteError::Unavailable {
            code: "DATABASE_BUSY",
            detail: "Authorization is converging; retry shortly".into(),
            retry_after_secs: 1,
        })
}

impl ValidatorHook for TriggerPermission {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Actor::User { user_id, .. } = context.actor else {
                return Ok(Vec::new());
            };
            let Some(trigger) = after.get("trigger") else {
                return Ok(Vec::new());
            };
            let asked = asked(context, tx, trigger).await?;
            if asked.is_empty() {
                return Ok(Vec::new());
            }
            let held = permissions(&self.0, context, tx, *user_id).await?;
            Ok(asked
                .into_iter()
                .filter(|(_, permission)| !held.contains(permission))
                .map(|(member, permission)| {
                    FieldError::new(
                        &format!("trigger/config/{member}"),
                        EVENT_NOT_PERMITTED,
                        format!("A flow on this trigger needs the {permission} permission"),
                    )
                })
                .collect())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored trigger on an edit that does not send it; the trigger type,
        // the row it names and the writer's profile are read.
        [Trigger::AnyCreate, Trigger::AnyUpdate]
            .iter()
            .flat_map(|trigger| {
                let mut reads = StoredRead::each(trigger, FLOWS, &["trigger"]);
                reads.extend(StoredRead::each(trigger, TRIGGER_TYPES, &["key", "configSchema"]));
                reads.extend(StoredRead::each(trigger, "event-types", &["name", READ_PERMISSION]));
                reads.extend(StoredRead::each(trigger, "users", &["profileId"]));
                reads
            })
            .collect()
    }
}
