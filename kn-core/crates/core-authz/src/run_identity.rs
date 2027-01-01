//! Source scans of kn-dev spec p3/06 C2: who builds a run identity, and who writes the run's
//! actor it is built from. Both carry the authority an assertion's `sub` carries, so a new caller
//! is a review prompt: add it to the spec first, then here.

use crate::field_access::scans::{set, users_of};

#[test]
fn only_the_record_tools_build_it() {
    assert_eq!(
        users_of(&[concat!("Identity::", "run(")]),
        set(&["core-authz/src/records.rs"])
    );
    assert_eq!(
        users_of(&[concat!(".run_", "identity(")]),
        // Kn-dev spec p6/09 C2: a bulk record job's batch acts as the job's owner. Kn-dev spec
        // p9/03 R39: `RecordGate::bound_run_identity` is `run_identity` bound to the node a
        // verified call named, so records.rs calls it. Kn-dev spec p9/12 R20: the org node flow
        // tools act as the run's identity, as the record tools do.
        set(&[
            "core-authz/src/records.rs",
            "kn-core/src/bulk_jobs/batch.rs",
            // Kn-dev spec p10/06: a calculation run acts as the run's requester.
            "kn-core/src/calculations/acting.rs",
            // Kn-dev spec p10/11 R39: a queued revalidation acts as its requester at each record's node.
            "kn-core/src/defined_fields/revalidate.rs",
            "kn-core/src/org_lifecycle/tools.rs",
            "kn-core/src/record_tools.rs",
            // Kn-dev spec p10/02 R25: `record.transaction` is a record tool and acts as the run's
            // identity, as the others do.
            "kn-core/src/record_tools/transaction.rs",
            // Kn-dev spec p11/05 R22: kn-notify's read of a report file names its person. This identity
            // only opens the transaction that reads the file's own row by that person; they act, and
            // every check is made, as `calculations/acting.rs` builds them at the row's place.
            "kn-core/src/reports/files.rs",
        ])
    );
}

/// The actor columns of `flow-runs` now carry the authority an assertion's `sub` carries (spec
/// p3/06 C2), so only the engine writes them: one insert, fed by the runs the engine starts (a
/// queued job's `runAs`, a child's parent), by an event's run (the flow's active `runAs`,
/// spec p3/09 C8), by a record event's run (the writer or the flow's `runAs`, spec p3/07 C5)
/// and by a webhook delivery's run (the flow's `runAs`, read under the flow row's lock, spec
/// p3/14 C4), and no update.
#[test]
fn actor_columns_are_written_only_by_the_engine() {
    assert_eq!(
        users_of(&[concat!("INTO ", "flow_run ")]),
        set(&["core-flow-runs/src/store.rs"])
    );
    assert_eq!(
        users_of(&[concat!("NewRun ", "{")]),
        set(&[
            "core-flow-runs/src/engine.rs",
            "core-flow-runs/src/events.rs",
            "core-flow-runs/src/job.rs",
            "core-flow-runs/src/records.rs",
            "core-flow-runs/src/webhook.rs",
        ])
    );
    assert_eq!(
        users_of(&[concat!("actor_id ", "= $"), concat!("actor_source ", "= $")]),
        // Kn-dev spec p8/19 R12: a read, never a write. The member launch counts the caller's
        // active runs in a `WHERE`.
        // Kn-dev spec p10/19: the audit redaction's `WHERE`, a read of the audit rows, not a run.
        // Kn-dev spec p10/19: the touch check's `WHERE` reads the actor's earlier audit rows.
        set(&[
            "core-authz/src/flow_launch.rs",
            "core-metadata/src/touch.rs",
            "kn-core/src/audit_chain/cli.rs",
        ])
    );
}
