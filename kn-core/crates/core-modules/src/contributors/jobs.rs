//! The `jobs` contributor (kn-dev spec p4/04 C15, C16): a manifest `jobs[]` entry and the
//! package's `job-types` row `<moduleId>.<key>` are one job, which core's scheduler and queue run
//! by calling the module (C17). A package may ship `scheduled-jobs` rows of its own job types.
//! The apply writes nothing: the rows are the package's.

use std::collections::{BTreeMap, BTreeSet};

use core_metadata::graph::NodeId;
use serde_json::{Map, Value, json};

use super::Planned;
use super::actions::{DEFAULT_TIMEOUT_MS, tool_key};
use crate::installs::Finding;
use crate::plan::Items;

/// The config type of a job's row.
pub const JOB_TYPES: &str = "job-types";

/// The config type of a packaged schedule.
pub const SCHEDULED_JOBS: &str = "scheduled-jobs";

/// One manifest job, as the host reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    /// The manifest key.
    pub key: String,
    /// `http` or `native`.
    pub runtime: String,
    /// The call's deadline.
    pub timeout_ms: u64,
}

impl Job {
    /// Its `job-types` key: `<moduleId>.<key>`.
    pub fn type_key(&self, module_id: &str) -> String {
        tool_key(module_id, &self.key)
    }
}

/// The manifest's jobs; an entry the schema would refuse is skipped.
pub fn declared(manifest: &Value) -> Vec<Job> {
    manifest
        .get("jobs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some(Job {
                key: entry.get("key")?.as_str()?.to_owned(),
                runtime: entry
                    .get("runtime")
                    .and_then(Value::as_str)
                    .unwrap_or("http")
                    .to_owned(),
                timeout_ms: entry
                    .get("timeoutMs")
                    .and_then(Value::as_u64)
                    .unwrap_or(DEFAULT_TIMEOUT_MS),
            })
        })
        .collect()
}

/// The manifest's job `key`.
pub fn find(manifest: &Value, key: &str) -> Option<Job> {
    declared(manifest).into_iter().find(|job| job.key == key)
}

fn row_finding(code: &'static str, detail: String, items: &Items, node: &NodeId, member: Option<&str>) -> Finding {
    let mut meta = Map::new();
    meta.insert("type".to_owned(), json!(node.kind));
    meta.insert("key".to_owned(), json!(node.key));
    meta.insert(
        "file".to_owned(),
        json!(items.files.get(node).cloned().unwrap_or_default()),
    );
    if let Some(member) = member {
        meta.insert("member".to_owned(), json!(member));
    }
    Finding::new(code, detail).with_meta(Value::Object(meta))
}

/// C15's rules of a job's row: it runs as the system, in a tenant, within the job's deadline.
fn row_problems(job: &Job, row: &Map<String, Value>, items: &Items, node: &NodeId) -> Vec<Finding> {
    let mut found = Vec::new();
    let mut invalid = |member: &str, detail: String| {
        found.push(row_finding(
            "MODULE_JOB_TYPE_INVALID",
            detail,
            items,
            node,
            Some(member),
        ));
    };
    if row.get("runsAs").and_then(Value::as_str) != Some("system") {
        invalid("runsAs", format!("Job type {} runs as system", node.key));
    }
    if row.get("scopes") != Some(&json!(["tenant"])) {
        invalid("scopes", format!("Job type {} has the scope tenant only", node.key));
    }
    let bound = job.timeout_ms.div_ceil(1000);
    if let Some(timeout) = row.get("timeoutSeconds").and_then(Value::as_u64).filter(|t| *t > bound) {
        invalid(
            "timeoutSeconds",
            format!(
                "Job type {} allows {timeout} s, more than its job's {bound} s",
                node.key
            ),
        );
    }
    found
}

/// The plan of a version's jobs (C15, C16): each job has its `job-types` row, each `job-types`
/// row of the package is a declared job's and owned by the module, and each packaged schedule is
/// of the package's own job types and names no `runAs`. The consent lists each job. A `native`
/// job (a distribution module's, C9) is neither checked nor listed here.
pub fn plan(module_id: &str, manifest: &Value, items: &Items) -> Planned {
    let mut out = Planned::default();
    let owner = format!("module:{module_id}");
    let all = declared(manifest);
    let by_type: BTreeMap<String, &Job> = all.iter().map(|job| (job.type_key(module_id), job)).collect();
    for (n, job) in all.iter().enumerate().filter(|(_, j)| j.runtime != "native") {
        let node = NodeId::new(JOB_TYPES, &job.type_key(module_id));
        match items.items.get(&node) {
            None => out.blockers.push(Finding::at(
                "MODULE_JOB_TYPE_MISSING",
                format!("Job {} has no job-types row {}", job.key, node.key),
                &format!("/jobs/{n}"),
            )),
            Some(row) => out.blockers.extend(row_problems(job, row, items, &node)),
        }
        out.capabilities.push(json!({
            "kind": "job",
            "key": job.key,
            "runtime": job.runtime,
            "timeoutMs": job.timeout_ms,
        }));
    }
    let mut own_types = BTreeSet::new();
    for (node, row) in items.items.iter().filter(|(node, _)| node.kind == JOB_TYPES) {
        let declared = by_type.contains_key(&node.key);
        let owned = row.get("owner").and_then(Value::as_str) == Some(owner.as_str());
        if declared && owned {
            own_types.insert(node.key.as_str());
            continue;
        }
        let why = if declared {
            format!("Job type {} is not owned by {owner}", node.key)
        } else {
            format!("Job type {} names no job of {module_id}", node.key)
        };
        out.blockers
            .push(row_finding("MODULE_JOB_TYPE_UNDECLARED", why, items, node, None));
    }
    for (node, row) in items.items.iter().filter(|(node, _)| node.kind == SCHEDULED_JOBS) {
        let job_type = row.get("jobType").and_then(Value::as_str).unwrap_or_default();
        let run_as = row.get("runAs").is_some_and(|value| !value.is_null());
        if !own_types.contains(job_type) || run_as {
            let why = if run_as {
                format!(
                    "Schedule {} names a runAs; a module's job type runs as the module",
                    node.key
                )
            } else {
                format!("Schedule {} is of {job_type}, not a job type of this package", node.key)
            };
            out.blockers
                .push(row_finding("MODULE_SCHEDULE_NOT_OWN", why, items, node, None));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn items(rows: &[(&str, Value)]) -> Items {
        let mut items = Items::default();
        for (kind, row) in rows {
            let key = row["key"].as_str().or_else(|| row["name"].as_str()).unwrap();
            let node = NodeId::new(kind, key);
            items.files.insert(node.clone(), format!("records/{kind}.json"));
            items.items.insert(node, row.as_object().cloned().unwrap());
        }
        items
    }

    fn job_type(key: &str) -> (&'static str, Value) {
        (
            JOB_TYPES,
            json!({"key": key, "owner": "module:acc-example", "runsAs": "system", "scopes": ["tenant"],
                "timeoutSeconds": 30}),
        )
    }

    fn schedule(name: &str, job_type: &str) -> (&'static str, Value) {
        (
            SCHEDULED_JOBS,
            json!({"name": name, "jobType": job_type, "cron": "0 3 * * *"}),
        )
    }

    fn found(planned: &Planned) -> Vec<(&'static str, String)> {
        planned
            .blockers
            .iter()
            .map(|f| {
                let meta = f.meta.clone().unwrap_or(Value::Null);
                let at = f
                    .pointer
                    .clone()
                    .or_else(|| meta.get("member").and_then(Value::as_str).map(str::to_owned))
                    .or_else(|| meta.get("key").and_then(Value::as_str).map(str::to_owned));
                (f.code, at.unwrap_or_default())
            })
            .collect()
    }

    #[test]
    fn a_job_and_its_type_are_one_capability() {
        let manifest = json!({"jobs": [{"key": "nightly-sync"}]});
        let rows = [
            job_type("acc-example.nightly-sync"),
            schedule("acc-nightly", "acc-example.nightly-sync"),
        ];
        let planned = plan("acc-example", &manifest, &items(&rows));
        assert_eq!(planned.blockers, []);
        assert_eq!(
            planned.capabilities,
            [json!({"kind": "job", "key": "nightly-sync", "runtime": "http", "timeoutMs": 30000})]
        );
    }

    #[test]
    fn a_job_without_its_type_and_a_type_without_its_job_block() {
        let manifest = json!({"jobs": [{"key": "nightly-sync"}]});
        let mut foreign = job_type("acc-example.other");
        foreign.1["owner"] = json!("module:acc-example");
        let planned = plan("acc-example", &manifest, &items(&[foreign]));
        assert_eq!(
            found(&planned),
            [
                ("MODULE_JOB_TYPE_MISSING", "/jobs/0".to_owned()),
                ("MODULE_JOB_TYPE_UNDECLARED", "acc-example.other".to_owned()),
            ]
        );
        let mut stolen = job_type("acc-example.nightly-sync");
        stolen.1["owner"] = json!("core");
        let planned = plan("acc-example", &manifest, &items(&[stolen]));
        assert_eq!(
            found(&planned),
            [("MODULE_JOB_TYPE_UNDECLARED", "acc-example.nightly-sync".to_owned())]
        );
    }

    #[test]
    fn a_job_type_runs_as_system_in_a_tenant_within_its_deadline() {
        let manifest = json!({"jobs": [{"key": "nightly-sync", "timeoutMs": 20000}]});
        let mut bad = job_type("acc-example.nightly-sync");
        bad.1["runsAs"] = json!("author");
        bad.1["scopes"] = json!(["tenant", "platform"]);
        bad.1["timeoutSeconds"] = json!(21);
        let planned = plan("acc-example", &manifest, &items(&[bad]));
        assert_eq!(
            found(&planned),
            [
                ("MODULE_JOB_TYPE_INVALID", "runsAs".to_owned()),
                ("MODULE_JOB_TYPE_INVALID", "scopes".to_owned()),
                ("MODULE_JOB_TYPE_INVALID", "timeoutSeconds".to_owned()),
            ]
        );
    }

    /// Spec p4/04 C16.
    #[test]
    fn a_packaged_schedule_is_of_the_packages_own_type_and_has_no_run_as() {
        let manifest = json!({"jobs": [{"key": "nightly-sync"}]});
        let mut as_user = schedule("acc-as-user", "acc-example.nightly-sync");
        as_user.1["runAs"] = json!("admin@example.com");
        let rows = [
            job_type("acc-example.nightly-sync"),
            schedule("acc-core", "core.job-runs.retention"),
            as_user,
        ];
        let planned = plan("acc-example", &manifest, &items(&rows));
        assert_eq!(
            found(&planned),
            [
                ("MODULE_SCHEDULE_NOT_OWN", "acc-as-user".to_owned()),
                ("MODULE_SCHEDULE_NOT_OWN", "acc-core".to_owned()),
            ]
        );
        assert_eq!(
            planned.blockers[1].meta.as_ref().unwrap()["file"],
            json!("records/scheduled-jobs.json")
        );
    }

    #[test]
    fn a_native_job_is_stored_and_ignored() {
        let manifest = json!({"jobs": [{"key": "retention", "runtime": "native"}]});
        assert_eq!(plan("kn-notify", &manifest, &Items::default()), Planned::default());
    }
}
