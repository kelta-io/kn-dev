//! A menu link's `count` under its author's read scope (kn-dev spec p3/12 C10; a security path:
//! it answers what an author may learn about collections and fields).
//!
//! core-metadata's menu rules check a count's shape, and the reference guard (G1) reports a
//! collection that does not exist. This hook adds what only the author's bundle decides, for each
//! count a write adds or changes: a collection the author cannot read answers as an unknown one
//! (`reference` at `…/count/collection`), and a filter `field` the collection does not serve to
//! the author, hides from them, or does not filter by `eq` answers as an unknown attribute
//! (`unknownAttribute` at `…/count/filters/<m>/field`). Packages and the other platform writers
//! are trusted, as everywhere else.

use std::collections::BTreeMap;
use std::sync::Arc;

use core_catalogs::filter::Operator;
use core_metadata::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::Value;

use crate::access::{Action, Visibility};
use crate::compiler::Subject;
use crate::runtime::TenantAuthorization;

/// The collection.
const UI_MENUS: &str = "ui-menus";
/// The hook name in the binding snapshot.
const NAME: &str = "ui-menu-counts";

/// Every `count` of `items` by its attribute path (`items/<n>[/children/<m>]/count`).
pub(crate) fn counts_of(items: Option<&Value>) -> BTreeMap<String, &Value> {
    let mut out = BTreeMap::new();
    let list = items.and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    for (index, item) in list.iter().enumerate() {
        let at = format!("items/{index}");
        if let Some(count) = item.get("count") {
            out.insert(format!("{at}/count"), count);
        }
        let children = item.get("children").and_then(Value::as_array).map(Vec::as_slice);
        for (child, entry) in children.unwrap_or_default().iter().enumerate() {
            if let Some(count) = entry.get("count") {
                out.insert(format!("{at}/children/{child}/count"), count);
            }
        }
    }
    out
}

/// Whether `field` of `collection` (as the bundle serves it) is one a reader with `hidden` may
/// filter by `op` (`eq`, or `isnull`, kn-dev spec p8/27 R14).
pub(crate) fn filterable(collection: &Collection, field: &str, op: Operator, hidden: &dyn Fn(&str) -> bool) -> bool {
    if hidden(field) {
        return false;
    }
    core_query::grammar::query_field(collection, field)
        .is_some_and(|found| op.applies_to_column(found.storage, found.config.many))
}

fn converging() -> WriteError {
    WriteError::Unavailable {
        code: "DATABASE_BUSY",
        detail: "Authorization is converging; retry shortly".into(),
        retry_after_secs: 1,
    }
}

/// The hook.
pub struct MenuCounts(Arc<TenantAuthorization>);

impl std::fmt::Debug for MenuCounts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MenuCounts").finish_non_exhaustive()
    }
}

impl MenuCounts {
    /// Binds the hook on `ui-menus`, after its shape rules.
    pub fn bind(builder: HooksBuilder, authorization: &Arc<TenantAuthorization>) -> HooksBuilder {
        builder.validator(UI_MENUS, NAME, Arc::new(Self(authorization.clone())))
    }
}

impl ValidatorHook for MenuCounts {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let old = counts_of(before.and_then(|row| row.get("items")));
            let changed: Vec<(String, &Value)> = counts_of(after.get("items"))
                .into_iter()
                .filter(|(at, count)| old.get(at) != Some(count))
                .collect();
            if changed.is_empty() {
                return Ok(Vec::new());
            }
            let Tx::Tenant(tenant_tx) = tx else {
                return Ok(Vec::new());
            };
            let Some((principal, stamp)) = crate::records::writer_of(&context, tenant_tx).await? else {
                return Ok(Vec::new());
            };
            let tenant = principal.tenant_id;
            let subject = Subject::User(&principal);
            let mut errors = Vec::new();
            for (at, count) in changed {
                let Some(name) = count.get("collection").and_then(Value::as_str) else {
                    continue;
                };
                // An unknown collection is the reference guard's (G1).
                let Some(target) = self
                    .0
                    .target_decision(tenant, subject, stamp, name)
                    .ok_or_else(converging)?
                else {
                    continue;
                };
                let decided = self
                    .0
                    .subject_decision(tenant, subject, stamp, &target.collection, Action::Read)
                    .ok_or_else(converging)?;
                if !decided.read {
                    errors.push(FieldError::new(
                        &format!("{at}/collection"),
                        core_metadata::guards::references::REFERENCE,
                        format!("collections '{name}' does not exist"),
                    ));
                    continue;
                }
                let hidden = |field: &str| decided.access.visibility(field) == Visibility::Hidden;
                let filters = count.get("filters").and_then(Value::as_array).map(Vec::as_slice);
                for (index, filter) in filters.unwrap_or_default().iter().enumerate() {
                    let Some(field) = filter.get("field").and_then(Value::as_str) else {
                        continue;
                    };
                    let op = match filter.get("op").and_then(Value::as_str) {
                        Some("isnull") => Operator::IsNull,
                        _ => Operator::Eq,
                    };
                    if !filterable(&target.collection, field, op, &hidden) {
                        errors.push(FieldError::new(
                            &format!("{at}/filters/{index}/field"),
                            core_metadata::pipeline::UNKNOWN_ATTRIBUTE,
                            format!("Collection '{name}' has no attribute '{field}' to count by"),
                        ));
                    }
                }
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `before` holds the stored tree, so an unchanged count asks nothing.
        StoredRead::each(&Trigger::AnyUpdate, UI_MENUS, &["items"])
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    /// Every count is found by its attribute path, children included.
    #[test]
    fn counts_are_found_by_path() {
        let items = json!([
            { "key": "a", "route": "r", "count": { "collection": "x" } },
            { "key": "g", "label": "G", "children": [{ "key": "b", "route": "r" }, { "key": "c", "route": "r", "count": { "collection": "y" } }] },
        ]);
        let found = counts_of(Some(&items));
        assert_eq!(
            found.keys().cloned().collect::<Vec<_>>(),
            ["items/0/count", "items/1/children/1/count"]
        );
    }
}
