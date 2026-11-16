//! The `write` record one capability sees (kn-dev spec p4/11 → The input, C7).
//!
//! `before` and `after` hold only the fields the install's principal may read: they are projected
//! through its read scope, and `changed` is filtered the same way, so a hook can neither branch on
//! a field it may not read nor echo it. **Protected fields never reach a guest**, whatever the
//! principal may read: the write's `Record` holds no protected value (spec p2/21 R5), and the
//! projection keeps no encrypted, server-only or computed field.
//!
//! A record is its JSON:API `attributes` object in the wire form the API answers, plus `id`, with
//! each to-one reference as its id string.

use core_api::records::ToolProjection;
use core_metadata::actor::{Actor, Amr};
use core_metadata::store::Record;
use core_wasm::{Caller, CallerKind};
use serde_json::{Map, Value};
use uuid::Uuid;

/// The fields a write sets or changes, sorted (the unprojected list: a validator's `fields` are
/// gated on it before the principal's projection). On create every field set to a value counts;
/// on update, every field of `body` whose value differs from the stored one.
pub fn changed_fields(before: Option<&Record>, body: &Record) -> Vec<String> {
    let mut changed: Vec<String> = body
        .iter()
        .filter(|(name, value)| match before {
            None => !value.is_null(),
            Some(before) => before.get(*name) != Some(*value),
        })
        .map(|(name, _)| name.clone())
        .collect();
    changed.sort();
    changed
}

/// The record a write stores: the stored one overlaid by `body`.
pub fn merged(before: Option<&Record>, body: &Record) -> Record {
    let mut after = before.cloned().unwrap_or_default();
    after.extend(body.iter().map(|(k, v)| (k.clone(), v.clone())));
    after
}

/// `values` as one capability reads them: the projected attributes, each reference as its id,
/// and `id`. Without a projection (the principal reads none of the collection) only `id`.
pub fn record_json(projection: Option<&ToolProjection>, values: &Record) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(projection) = projection {
        // A record about to be created has no id yet; the projection needs one to build its
        // resource, and it is not part of what the guest reads.
        let placed;
        let resource = if values.get("id").is_some_and(|id| !id.is_null()) {
            projection.resource(values)
        } else {
            let mut with_id = values.clone();
            with_id.insert("id".to_owned(), Value::String(uuid::Uuid::nil().to_string()));
            placed = with_id;
            projection.resource(&placed)
        };
        if let Some(attributes) = resource.get("attributes").and_then(Value::as_object) {
            out.extend(attributes.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        if let Some(references) = resource.get("references").and_then(Value::as_object) {
            for (field, linkage) in references {
                out.insert(field.clone(), linkage.get("id").cloned().unwrap_or(Value::Null));
            }
        }
    }
    if let Some(id) = values.get("id").filter(|id| !id.is_null()) {
        out.insert("id".to_owned(), id.clone());
    }
    out
}

/// A resource object of the record entry (`{type, id, attributes, relationships}`) in the same
/// form: what a host read answers.
pub fn resource_json(resource: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(attributes) = resource.get("attributes").and_then(Value::as_object) {
        out.extend(attributes.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    if let Some(relationships) = resource.get("relationships").and_then(Value::as_object) {
        for (field, relationship) in relationships {
            // A to-one linkage is an object or null; a to-many one is not part of a record.
            match relationship.get("data") {
                Some(Value::Object(linkage)) => {
                    out.insert(field.clone(), linkage.get("id").cloned().unwrap_or(Value::Null));
                }
                Some(Value::Null) => {
                    out.insert(field.clone(), Value::Null);
                }
                _ => {}
            }
        }
    }
    if let Some(id) = resource.get("id").filter(|id| !id.is_null()) {
        out.insert("id".to_owned(), id.clone());
    }
    out
}

/// `changed` as the capability reads it: only the fields its principal may read.
pub fn visible_changed(projection: Option<&ToolProjection>, changed: &[String]) -> Vec<String> {
    match projection {
        Some(projection) => changed.iter().filter(|f| projection.reads(f)).cloned().collect(),
        None => Vec::new(),
    }
}

/// Who writes, as the guest reads it. `acting` is the user the write is stamped for: the caller,
/// or an approval outcome's acting user.
pub fn caller(actor: &Actor, amr: Option<Amr>, acting: Option<Uuid>) -> Caller {
    let user = |id: Uuid| Some(id.to_string());
    match actor {
        Actor::User { user_id, .. } => Caller {
            kind: if amr == Some(Amr::Service) {
                CallerKind::Service
            } else {
                CallerKind::User
            },
            user_id: user(*user_id),
        },
        Actor::PlatformAdmin { user_id, .. } => Caller {
            kind: CallerKind::PlatformAdmin,
            user_id: user(*user_id),
        },
        Actor::Guest { .. } => Caller {
            kind: CallerKind::Guest,
            user_id: None,
        },
        // An approval's outcome carries the acting user.
        Actor::Platform(_) => Caller {
            kind: CallerKind::User,
            user_id: acting.and_then(user),
        },
    }
}
