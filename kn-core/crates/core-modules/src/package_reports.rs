//! The reports of a package (kn-dev spec p11/07 R19). A package holds them as its other rows; what
//! only the report engine can say of them it asks here, since kn-core has the engine.

use std::collections::BTreeSet;

use core_api::error::ApiError;
use core_config::plan::{Action, Plan};
use core_metadata::config::Snapshot;
use core_settings::api::RequestHead;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::installs::{CONSENT_EXCEEDS_CALLER, Finding};
use crate::package::TreeFile;

/// The config type of a report.
pub const REPORTS: &str = "reports";
/// The config type of a report's folder.
pub const FOLDERS: &str = "report-folders";
/// A report of the package that does not fit this workspace.
pub const MODULE_REPORT_INVALID: &str = "MODULE_REPORT_INVALID";
/// A removal takes the schedules of a report with it.
pub const REPORT_SCHEDULES_REMOVED: &str = "REPORT_SCHEDULES_REMOVED";

/// The report engine, as an install's plan asks it.
pub trait ReportChecks: Send + Sync {
    /// What is wrong with the reports of the package `files`, each checked as the caller of
    /// `head`. It opens a transaction of its own, so it runs before the plan's.
    fn misfits<'a>(
        &'a self,
        head: &'a RequestHead,
        files: &'a [TreeFile],
    ) -> BoxFuture<'a, Result<Vec<Finding>, ApiError>>;

    /// How many schedules the reports `ids` have, read in the plan's transaction.
    fn schedules<'a>(&'a self, tx: &'a mut TenantTx<'_>, ids: &'a [Uuid]) -> BoxFuture<'a, Result<u64, ApiError>>;
}

fn file_of(kind: &str) -> String {
    format!("records/{kind}.json")
}

/// The package's rows of `kind`; none of a file that does not read, which the plan refuses itself.
pub fn rows(files: &[TreeFile], kind: &str) -> Vec<Map<String, Value>> {
    let path = file_of(kind);
    let file = files.iter().find(|file| file.path == path);
    let document = file.and_then(|file| serde_json::from_str::<Value>(&file.content).ok());
    let rows = document.as_ref().and_then(|document| document["records"].as_array());
    rows.into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .cloned()
        .collect()
}

/// `PUBLISH_REPORTS` is asked of whoever installs or removes what it guards: the writes ask it too,
/// and this says it before anybody confirms the plan.
pub(crate) fn unpublished(plan: &Plan, guarded: &[String], holds: impl Fn(&str) -> bool) -> Option<Finding> {
    let writes = plan.steps.iter().any(|step| {
        [REPORTS, FOLDERS].contains(&step.node.kind.as_str())
            && matches!(
                step.action,
                Action::Create | Action::Update | Action::Reset | Action::Replace | Action::Delete
            )
    });
    if !writes || guarded.iter().any(|name| holds(name)) {
        return None;
    }
    let name = guarded.first()?;
    Some(
        Finding::new(
            CONSENT_EXCEEDS_CALLER,
            format!("The module's reports belong to the workspace, and you do not hold {name}"),
        )
        .with_meta(json!({"grant": {"system": name}})),
    )
}

/// The reports `plan` deletes.
pub(crate) fn deleted(plan: &Plan, snapshot: &Snapshot) -> Vec<Uuid> {
    let gone: BTreeSet<Uuid> = plan
        .steps
        .iter()
        .filter(|step| step.action == Action::Delete)
        .flat_map(|step| std::iter::once(&step.node).chain(&step.cascade))
        .filter(|node| node.kind == REPORTS)
        .filter_map(|node| snapshot.items.get(node).map(|item| item.id))
        .collect();
    gone.into_iter().collect()
}

/// The warning that `count` schedules go with the reports.
pub(crate) fn schedules_removed(count: u64) -> Option<Finding> {
    let detail = match count {
        0 => return None,
        1 => "1 schedule of a report this removes is deleted with it".to_owned(),
        count => format!("{count} schedules of the reports this removes are deleted with them"),
    };
    Some(Finding::new(REPORT_SCHEDULES_REMOVED, detail).with_meta(json!({"schedules": count})))
}

/// The finding of a report that does not fit: the first problem in words, each problem in `meta`.
pub fn misfit(name: &str, detail: &str, problems: Vec<Value>) -> Finding {
    Finding::new(
        MODULE_REPORT_INVALID,
        format!("The report {name} does not fit: {detail}"),
    )
    .with_meta(json!({"type": REPORTS, "key": name, "file": file_of(REPORTS), "problems": problems}))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// R19: a report that does not fit is the caller's own finding, so it stays out of the digest
    /// another person's plan would have.
    #[test]
    fn a_misfit_is_bound_to_the_caller() {
        let finding = misfit("acc.sales", "deals has no field stage", vec![json!({"detail": "x"})]);
        assert!(finding.caller_bound());
        let meta = finding.meta.unwrap();
        assert_eq!(
            (&meta["key"], &meta["file"]),
            (&json!("acc.sales"), &json!("records/reports.json"))
        );
    }

    #[test]
    fn a_removal_tells_how_many_schedules_go() {
        assert_eq!(schedules_removed(0), None);
        let one = schedules_removed(1).unwrap();
        assert!(one.detail.starts_with("1 schedule "), "{}", one.detail);
        assert_eq!(schedules_removed(3).unwrap().meta.unwrap()["schedules"], 3);
        assert!(!one.caller_bound());
    }

    #[test]
    fn rows_of_a_file_that_does_not_read_are_none() {
        let file = |content: &str| TreeFile {
            path: "records/reports.json".to_owned(),
            content: content.to_owned(),
        };
        assert_eq!(rows(&[file(r#"{"records": [{"name": "a"}, 1]}"#)], REPORTS).len(), 1);
        assert!(rows(&[file("{")], REPORTS).is_empty());
        assert!(rows(&[], REPORTS).is_empty());
    }
}
