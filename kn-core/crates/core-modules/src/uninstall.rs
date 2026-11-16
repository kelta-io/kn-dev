//! The removals of an uninstall, and of the rows an upgrade drops (kn-dev spec p4/03 C24, C27,
//! C28): `provenance::removal` in the desired graph, iterated until nothing changes.
//!
//! The engine (spec p2/31) removes each row `provenance::removal` lets go and orphans the rest.
//! Two reasons it cannot see are the plan's: `has-data` (a collection with records or record
//! history, or a field with a value in any record, while `removeData` is false) and `in-use` (a
//! surviving row references the row with a restricting edge, which the engine reports as
//! `PlanError::InUse`). Each round keeps the rows it finds, as orphans, and plans again; a kept
//! row can make another row in use, so the loop runs until a round keeps nothing new. Every round
//! keeps at least one more of the package's rows, so it ends within their number.

use std::collections::{BTreeMap, BTreeSet};

use core_config::plan::{Action, Plan};
use core_metadata::graph::NodeId;
use kn_db::{DbError, TenantTx};
use uuid::Uuid;

/// Kept for its data (C27).
pub const HAS_DATA: &str = "has-data";
/// Kept because a surviving row references it (C27).
pub const IN_USE: &str = "in-use";

/// A removal whose data the plan checks: a collection's table or a field's column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probe {
    /// The removed row.
    pub node: NodeId,
    /// The data table.
    pub table: String,
    /// The column, for a field.
    pub column: Option<String>,
}

/// The data checks of `plan`'s delete steps.
pub fn probes(plan: &Plan) -> Vec<Probe> {
    let mut out = Vec::new();
    for step in plan.steps.iter().filter(|s| s.action == Action::Delete) {
        for line in &step.ddl {
            let Some(table) = &line.table else { continue };
            let column = match (line.op.as_str(), &line.column) {
                ("DropTable", _) => None,
                ("DropColumn", Some(column)) => Some(column.clone()),
                _ => continue,
            };
            out.push(Probe {
                node: step.node.clone(),
                table: table.clone(),
                column,
            });
        }
    }
    out
}

/// C27's data rule: records, or for a collection its record history (spec p2/30).
pub fn holds(records: i64, history: bool, probe: &Probe) -> bool {
    records > 0 || (probe.column.is_none() && history)
}

/// Whether `probe`'s table or column holds data: `collection_id` is the collection row's id,
/// whose record history counts too.
///
/// # Errors
/// The queries'.
pub async fn holds_data(tx: &mut TenantTx<'_>, probe: &Probe, collection_id: Option<Uuid>) -> Result<bool, DbError> {
    let columns: Vec<String> = probe.column.iter().cloned().collect();
    let records = core_storage::engine::count(tx, &probe.table, &columns).await?;
    let history = match (probe.column.is_none(), collection_id) {
        (true, Some(id)) if records == 0 => {
            let tenant = tx.tenant().as_uuid();
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM data_record_version WHERE tenant_id = $1 AND collection_id = $2)",
            )
            .bind(tenant)
            .bind(id)
            .fetch_one(tx.conn())
            .await?
        }
        _ => false,
    };
    Ok(holds(records, history, probe))
}

/// What one round of the plan found.
#[derive(Clone, Copy, Debug)]
pub enum Round<'a> {
    /// The engine refused: this row is referenced by a row that survives.
    InUse(&'a NodeId),
    /// The plan ran: these delete steps' rows hold data.
    Planned(&'a BTreeSet<NodeId>),
}

/// What to do after a round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Plan again with the new rows kept.
    Again,
    /// Nothing new is kept: the last plan stands.
    Done,
    /// The refusal names no row of the package: report it.
    Stuck,
}

/// The rows kept so far, with their reason.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Removals {
    /// By row.
    pub reasons: BTreeMap<NodeId, &'static str>,
}

impl Removals {
    /// The rows the next round keeps.
    pub fn keep(&self) -> BTreeSet<NodeId> {
        self.reasons.keys().cloned().collect()
    }

    /// Takes one round's findings. `removable` holds the package's rows; `cascade` is the
    /// current graph's cascade set of a row.
    pub fn advance(
        &mut self,
        round: Round<'_>,
        removable: &BTreeSet<NodeId>,
        cascade: &dyn Fn(&NodeId) -> BTreeSet<NodeId>,
    ) -> Next {
        match round {
            Round::InUse(node) => {
                let root = if removable.contains(node) && !self.reasons.contains_key(node) {
                    Some(node.clone())
                } else {
                    removable
                        .iter()
                        .filter(|root| !self.reasons.contains_key(*root))
                        .find(|root| cascade(root).contains(node))
                        .cloned()
                };
                match root {
                    Some(root) => {
                        self.reasons.insert(root, IN_USE);
                        Next::Again
                    }
                    None => Next::Stuck,
                }
            }
            Round::Planned(holding) => {
                let mut kept = false;
                for node in holding {
                    if removable.contains(node) && !self.reasons.contains_key(node) {
                        self.reasons.insert(node.clone(), HAS_DATA);
                        kept = true;
                    }
                }
                if kept { Next::Again } else { Next::Done }
            }
        }
    }
}

/// `package.dataStays` of an uninstall (C27): the collections kept for their data.
pub fn data_stays(removals: &Removals) -> serde_json::Value {
    let collections: Vec<&str> = removals
        .reasons
        .iter()
        .filter(|(node, reason)| node.kind == crate::installs::COLLECTIONS && **reason == HAS_DATA)
        .map(|(node, _)| node.key.as_str())
        .collect();
    serde_json::json!({"collections": collections, "note": crate::plan::DATA_STAYS_NOTE})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(kind: &str, key: &str) -> NodeId {
        NodeId::new(kind, key)
    }

    /// A collection `invoices` with the field `invoices.title`, and a permission.
    fn cascade(of: &NodeId) -> BTreeSet<NodeId> {
        let mut set = BTreeSet::from([of.clone()]);
        if *of == node("collections", "invoices") {
            set.insert(node("fields", "invoices.title"));
        }
        set
    }

    fn removable() -> BTreeSet<NodeId> {
        BTreeSet::from([
            node("collections", "invoices"),
            node("fields", "invoices.title"),
            node("permissions", "ACC_EXAMPLE__SYNC"),
        ])
    }

    #[test]
    fn removal_reasons() {
        // A tenant view places the collection's field: the engine reports the field in use, and
        // the collection whose cascade holds it is kept.
        let mut removals = Removals::default();
        let title = node("fields", "invoices.title");
        let invoices = node("collections", "invoices");
        let next = removals.advance(Round::InUse(&title), &removable(), &cascade);
        assert_eq!(next, Next::Again);
        assert_eq!(
            removals.reasons.get(&title),
            Some(&IN_USE),
            "the field itself is a removal root"
        );

        // The next round plans the collection's deletion alone; it holds records.
        let holding = BTreeSet::from([invoices.clone()]);
        assert_eq!(
            removals.advance(Round::Planned(&holding), &removable(), &cascade),
            Next::Again
        );
        assert_eq!(removals.reasons.get(&invoices), Some(&HAS_DATA));

        // The last round finds nothing new: the fixed point.
        let none = BTreeSet::new();
        assert_eq!(
            removals.advance(Round::Planned(&none), &removable(), &cascade),
            Next::Done
        );
        assert_eq!(removals.keep(), BTreeSet::from([invoices.clone(), title.clone()]));
        assert_eq!(
            data_stays(&removals),
            serde_json::json!({"collections": ["invoices"], "note": crate::plan::DATA_STAYS_NOTE})
        );
    }

    #[test]
    fn a_cascade_member_in_use_keeps_its_root() {
        let mut removals = Removals::default();
        let title = node("fields", "invoices.title");
        let removable = BTreeSet::from([node("collections", "invoices")]);
        assert_eq!(
            removals.advance(Round::InUse(&title), &removable, &cascade),
            Next::Again
        );
        assert_eq!(removals.reasons.get(&node("collections", "invoices")), Some(&IN_USE));
        // The same refusal again names no row left to keep.
        assert_eq!(
            removals.advance(Round::InUse(&title), &removable, &cascade),
            Next::Stuck
        );
    }

    #[test]
    fn a_refusal_outside_the_package_is_stuck() {
        let mut removals = Removals::default();
        let other = node("views", "tenant-view");
        assert_eq!(
            removals.advance(Round::InUse(&other), &removable(), &cascade),
            Next::Stuck
        );
        assert!(removals.reasons.is_empty());
    }

    #[test]
    fn rows_outside_the_package_are_never_kept_for_data() {
        let mut removals = Removals::default();
        let holding = BTreeSet::from([node("collections", "tenant-own")]);
        assert_eq!(
            removals.advance(Round::Planned(&holding), &removable(), &cascade),
            Next::Done
        );
    }

    #[test]
    fn history_counts_as_data() {
        let table = Probe {
            node: node("collections", "invoices"),
            table: "invoices".to_owned(),
            column: None,
        };
        let column = Probe {
            column: Some("title".to_owned()),
            ..table.clone()
        };
        assert!(holds(0, true, &table), "a collection with history only holds data");
        assert!(holds(3, false, &table));
        assert!(!holds(0, false, &table));
        assert!(holds(1, false, &column));
        assert!(!holds(0, true, &column), "a field's data is its values");
    }
}
