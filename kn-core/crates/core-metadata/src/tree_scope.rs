//! A collection's tree settings (kn-dev spec p9/03 R13, R14, R17), called by
//! [`crate::collections`]' hooks:
//!
//! - [`normalize`] (stage 6): a user collection is `node` (default) or `tenant`, never `root`
//!   (`400 enum`); `treeReads` is `down` (default) or `down-and-up` on a `node` collection and
//!   `null` otherwise (`400 notApplicable` for a value); a system collection's settings come from
//!   its package (`400 immutable`).
//! - [`apply`] (stage 10b, update): a change swaps the table's policy set under the tenant's DDL
//!   lock (`ReplaceTreePolicies`); a change to `tenant` while records sit below the root is
//!   `409 TREE_SCOPE_IN_USE` (§5 Q3) with `meta.records`, counted under the table's SHARE lock
//!   (a create still open commits first, or waits), and guaranteed by `ck_<t>_root` itself.

use std::time::Duration;

use core_model::{Tree, TreeReads, TreeScope};
use core_storage::{engine, plan};
use serde_json::{Map, Value, json};

use crate::definitions::{storage_error, tenant_tx, text};
use crate::error::{FieldError, WriteError};
use crate::store::{Record, Tx};

/// `treeScope`.
pub const SCOPE: &str = "treeScope";
/// `treeReads`.
pub const READS: &str = "treeReads";
/// `409`: a change to `tenant` while records sit below the root.
pub const TREE_SCOPE_IN_USE: &str = "TREE_SCOPE_IN_USE";
/// `400` at `referenceCollectionId`: a `MASTER_DETAIL` across different tree settings, or to a
/// system collection (kn-dev spec p9/03 R29, C21).
pub const TREE_SCOPE_MISMATCH: &str = "treeScopeMismatch";

/// The tree settings a `collections` record holds.
pub fn tree_of(record: &Record) -> Tree {
    Tree::stored(text(record, SCOPE), text(record, READS))
}

/// Stage 6. `user` is whether the row is a user collection; `before` the stored row on update.
pub fn normalize(user: bool, before: Option<&Record>, body: &mut Record, errors: &mut Vec<FieldError>) {
    if !user {
        // A system collection's settings are its package's (R13).
        if let Some(before) = before {
            for field in [SCOPE, READS] {
                if let Some(sent) = body.get(field)
                    && sent != before.get(field).unwrap_or(&Value::Null)
                {
                    errors.push(FieldError::new(
                        field,
                        "immutable",
                        format!("A system collection's {field} comes from its package and cannot be changed"),
                    ));
                }
            }
        }
        return;
    }
    let sent_scope = body.get(SCOPE).filter(|v| !v.is_null()).cloned();
    let scope = match &sent_scope {
        Some(value) => match value.as_str().and_then(TreeScope::parse) {
            Some(TreeScope::Root | TreeScope::RootWrite) | None => {
                errors.push(FieldError::new(
                    SCOPE,
                    "enum",
                    "treeScope is node or tenant; root and root-write are for system collections",
                ));
                return;
            }
            Some(scope) => scope,
        },
        None => before.map(|b| tree_of(b).scope).unwrap_or_default(),
    };
    let previous = before.map(tree_of);
    let sent_reads = body.get(READS).filter(|v| !v.is_null()).cloned();
    let reads = match scope {
        TreeScope::Node => match &sent_reads {
            Some(value) => match value.as_str().and_then(TreeReads::parse) {
                Some(reads) => Some(reads),
                None => {
                    errors.push(FieldError::new(READS, "enum", "treeReads is down or down-and-up"));
                    return;
                }
            },
            // A change to `node` reads `down`; an unchanged `node` keeps its reads.
            None => Some(match previous {
                Some(previous) if previous.scope == TreeScope::Node => previous.reads,
                _ => TreeReads::Down,
            }),
        },
        TreeScope::Tenant | TreeScope::Root | TreeScope::RootWrite => {
            // R14: a change to `tenant` sets it null. The stored value sent back unchanged (a
            // config tree keeps it, spec p2/31 R12) is no new value.
            let kept = sent_reads.as_ref() == before.and_then(|b| b.get(READS)).filter(|v| !v.is_null());
            if sent_reads.is_some() && !kept {
                errors.push(FieldError::new(
                    READS,
                    "notApplicable",
                    "treeReads applies only to a collection whose treeScope is node",
                ));
                return;
            }
            None
        }
    };
    body.insert(SCOPE.into(), json!(scope.as_str()));
    body.insert(READS.into(), reads.map_or(Value::Null, |r| json!(r.as_str())));
}

/// The `409` of R17: `records` rows of `collection` sit below the root.
pub fn in_use(collection: &str, records: Option<i64>) -> WriteError {
    let mut meta = Map::new();
    if let Some(records) = records {
        meta.insert("records".into(), json!(records));
    }
    WriteError::Conflict {
        code: TREE_SCOPE_IN_USE,
        detail: format!(
            "Collection '{collection}' has records below the root; move them to the root before making it tenant-wide"
        ),
        meta,
    }
}

/// The `409` of R17 for a change that breaks existing references (reviewer B2): `meta.references`,
/// each field (`collection`, `field`) and how many of its records.
fn breaks(collection: &str, broken: &[engine::BrokenReference]) -> WriteError {
    let references: Vec<Value> = broken
        .iter()
        .map(|b| json!({"collection": b.collection, "field": b.field, "records": b.records}))
        .collect();
    let mut meta = Map::new();
    meta.insert("references".into(), Value::Array(references));
    WriteError::Conflict {
        code: TREE_SCOPE_IN_USE,
        detail: format!(
            "Changing the tree settings of '{collection}' would leave references that some of their readers cannot read"
        ),
        meta,
    }
}

/// Stage 10b on update: swaps the table's policy set when the settings changed (R11, R17).
pub async fn apply(
    tx: &mut Tx<'_, '_>,
    lock_timeout: Duration,
    table: &str,
    before: &Record,
    after: &Record,
) -> Result<(), WriteError> {
    let (old, new) = (tree_of(before), tree_of(after));
    if old == new {
        return Ok(());
    }
    if new.scope == TreeScope::Tenant {
        // R17: the table's SHARE lock first, so a create still open at A1 commits (and is
        // counted) or waits; `ck_<t>_root` below stays the guarantee.
        let lock = [kn_db::DdlOp::LockTableShare {
            table: table.to_owned(),
        }];
        engine::apply(tenant_tx(tx)?, lock_timeout, &lock)
            .await
            .map_err(|e| storage_error(e, table, None))?;
        let records = engine::count_off_root(tenant_tx(tx)?, table).await?;
        if records > 0 {
            return Err(in_use(table, Some(records)));
        }
    }
    // Reviewer B2: no existing reference may end up read by a node that cannot read its target.
    let broken = engine::broken_references(tenant_tx(tx)?, table, new)
        .await
        .map_err(|e| storage_error(e.into(), table, None))?;
    if !broken.is_empty() {
        return Err(breaks(table, &broken));
    }
    let ops = [kn_db::DdlOp::ReplaceTreePolicies {
        table: table.to_owned(),
        scope: plan::tree_policies(new),
    }];
    engine::apply(tenant_tx(tx)?, lock_timeout, &ops)
        .await
        .map_err(|e| storage_error(e, table, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(pairs: &[(&str, Value)]) -> Record {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect()
    }

    fn normalized(before: Option<&Record>, body: &[(&str, Value)]) -> Result<Record, Vec<FieldError>> {
        let mut body = record(body);
        let mut errors = Vec::new();
        normalize(true, before, &mut body, &mut errors);
        if errors.is_empty() { Ok(body) } else { Err(errors) }
    }

    /// R13, R14: the defaults, `root` refused, `treeReads` only on `node`.
    #[test]
    fn user_collection_refuses_root() {
        let created = normalized(None, &[]).unwrap();
        assert_eq!(created[SCOPE], json!("node"));
        assert_eq!(created[READS], json!("down"));
        let error = normalized(None, &[(SCOPE, json!("root"))]).unwrap_err();
        assert_eq!(error[0].code.as_deref(), Some("enum"));
        let tenant = normalized(None, &[(SCOPE, json!("tenant"))]).unwrap();
        assert_eq!(tenant[READS], Value::Null);
    }

    /// Kn-dev spec p9/05 R26: `root-write` is a system collection's only; a user collection's
    /// create or update naming it is `400 enum`, as `root` is, and the registry gives it only to
    /// the packaged collections that declare it (`list-views`; kn-dev spec p9/13 R3 adds
    /// `ui-hierarchies`).
    #[test]
    fn root_write_is_system_only() {
        let error = normalized(None, &[(SCOPE, json!("root-write"))]).unwrap_err();
        assert_eq!(error[0].code.as_deref(), Some("enum"));
        assert_eq!(error[0].field.as_deref(), Some(SCOPE));
        let before = record(&[(SCOPE, json!("node")), (READS, json!("down"))]);
        let error = normalized(Some(&before), &[(SCOPE, json!("root-write"))]).unwrap_err();
        assert_eq!(error[0].code.as_deref(), Some("enum"));
        let registry = crate::testing::test_registry();
        let written: Vec<&str> = registry
            .collections()
            .iter()
            .filter(|c| c.tree.scope == TreeScope::RootWrite)
            .map(|c| c.name())
            .collect();
        assert_eq!(
            written,
            [
                "list-views",
                "ui-hierarchies",
                "currencies",
                "fx-rates",
                "calendars",
                "calendar-rules",
                "calendar-days",
                "period-schedules",
                "cutoff-rules",
                // Spec p10/12 R36: model/prompt configuration is shared, and root-written.
                "llm-models",
                "llm-prompts",
                "notification-destinations",
                "notification-preferences",
                "notifications",
                // Spec p11/02 R7: the workspace's reports are written at the root, a person's own
                // at any node.
                "reports",
                "report-folders",
                "report-shares",
                "report-runs"
            ],
            "only the packaged rows that declare it are root-write"
        );
        // Kn-dev spec p9/07 R14: `org-assignments` is placed in the tree; kn-dev spec p9/06: so is
        // the async work's.
        let placed = [
            "approval-assignments",
            "approval-requests",
            "bulk-job-results",
            "bulk-jobs",
            // Spec p10/07: a snapshot is written at the node that took it.
            "data-snapshots",
            "flow-run-steps",
            "flow-runs",
            "flow-signals",
            "org-assignments",
            // Spec p10/10, p10/06, p10/11: the extra nodes, the runs and the definitions sit at a node.
            "org-assignment-nodes",
            "calculation-runs",
            "field-definition-sets",
            "defined-value-revalidation-results",
            "field-definitions",
            // Spec p10/01: a transition is written at the node of the record it moves.
            "record-transitions",
            // Spec p10/12: a model call is written at the node of its caller.
            "llm-calls",
            // Spec p10/17 R43: setup lists follow the node of the applied analytics declaration.
            "analytics-columns",
            "analytics-schema-changes",
            // Spec p8/25 R5: an entry is placed at the node of its record.
            "record-entries",
        ];
        for name in placed {
            assert_eq!(
                registry.get(name).map(|c| c.tree.scope),
                Some(TreeScope::Node),
                "{name}"
            );
        }
        let others: Vec<&str> = registry
            .collections()
            .iter()
            .filter(|c| c.tree.scope != TreeScope::RootWrite && !placed.contains(&c.name()))
            .filter(|c| c.tree.scope != TreeScope::Root)
            .map(|c| c.name())
            .collect();
        assert!(
            others.is_empty(),
            "every other packaged system collection stays root: {others:?}"
        );
        // Kn-dev spec p9/11 R1, R14, R29: the node quotas and what a node bought are root.
        for name in ["node-quotas", "node-entitlements"] {
            assert_eq!(
                registry.get(name).map(|c| c.tree.scope),
                Some(TreeScope::Root),
                "{name}"
            );
        }
    }

    /// R14: a change to `tenant` clears the stored `treeReads` sent back unchanged; a new value
    /// is still `notApplicable`.
    #[test]
    fn change_to_tenant_clears_kept_reads() {
        let before = record(&[(SCOPE, json!("node")), (READS, json!("down"))]);
        let changed = normalized(Some(&before), &[(SCOPE, json!("tenant")), (READS, json!("down"))]).unwrap();
        assert_eq!(changed[READS], Value::Null);
        let error = normalized(
            Some(&before),
            &[(SCOPE, json!("tenant")), (READS, json!("down-and-up"))],
        )
        .unwrap_err();
        assert_eq!(error[0].code.as_deref(), Some("notApplicable"));
    }

    #[test]
    fn tree_reads_needs_node_scope() {
        let error = normalized(None, &[(SCOPE, json!("tenant")), (READS, json!("down"))]).unwrap_err();
        assert_eq!(error[0].code.as_deref(), Some("notApplicable"));
        assert_eq!(error[0].field.as_deref(), Some(READS));
        let stored = record(&[(SCOPE, json!("node")), (READS, json!("down-and-up"))]);
        let tenant = normalized(Some(&stored), &[(SCOPE, json!("tenant"))]).unwrap();
        assert_eq!(tenant[READS], Value::Null, "a change to tenant clears treeReads");
        let kept = normalized(Some(&stored), &[]).unwrap();
        assert_eq!(kept[READS], json!("down-and-up"));
        let back = normalized(Some(&record(&[(SCOPE, json!("tenant"))])), &[(SCOPE, json!("node"))]).unwrap();
        assert_eq!(back[READS], json!("down"), "a change to node reads down");
    }

    #[test]
    fn system_scope_is_immutable() {
        let stored = record(&[(SCOPE, json!("root")), (READS, Value::Null)]);
        let mut body = record(&[(SCOPE, json!("node"))]);
        let mut errors = Vec::new();
        normalize(false, Some(&stored), &mut body, &mut errors);
        assert_eq!(errors[0].code.as_deref(), Some("immutable"));
        let mut same = record(&[(SCOPE, json!("root"))]);
        let mut errors = Vec::new();
        normalize(false, Some(&stored), &mut same, &mut errors);
        assert!(errors.is_empty());
    }
}
