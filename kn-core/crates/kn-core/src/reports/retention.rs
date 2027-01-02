//! `core.reports.retention` (kn-dev spec p11/02 R7, R28, R32): deletes runs older than
//! `reports.runs.retention-days`, and each kept result, draft, summary and file (p11/05 R15) once its
//! time is over; the runs of schedules with them (p11/06 R12), and what is left of a deleted
//! schedule. A waiting or running run stays. It runs on the shared engine
//! ([`core_jobs::retention`]).

use core_jobs::aged_table;
use core_jobs::retention::{Keys, Log, Table};

/// The job type.
pub(crate) const RETENTION_TYPE: &str = "core.reports.retention";

/// Results first: a run's delete takes its result with it, and an expired one goes either way.
const TABLES: &[Table] = &[
    aged_table!("report_run_result", expired "expires_at"),
    aged_table!("report_draft", expired "expires_at"),
    // The summaries that did not go with their run.
    aged_table!("report_summary", expired "expires_at"),
    // Files, and the empty rows of deleted ones.
    aged_table!("report_file", expired "expires_at"),
    // What a message held (p11/06 R9).
    aged_table!("report_delivery_part", expired "expires_at"),
    aged_table!("report_run", older "created_at", " AND t.status NOT IN ('queued', 'running')"),
    // A schedule's runs, with their deliveries.
    aged_table!("report_schedule_run", older "created_at", " AND NOT t.going"),
    // A deleted schedule's row lets a mail of it still be stopped; the mails are gone by now. One
    // that was stopped stays: its stop holds for a later schedule of the same report (p11/06 R19).
    aged_table!(
        "report_schedule_gone",
        older "created_at",
        " AND NOT EXISTS (SELECT 1 FROM report_delivery_stop x WHERE x.tenant_id = t.tenant_id AND x.schedule_id = t.id)"
    ),
];

/// Old runs, and everything a report kept for a time.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Reports;

impl Log for Reports {
    fn key(&self) -> &'static str {
        RETENTION_TYPE
    }

    fn keys(&self) -> Keys {
        Keys {
            max_age: "reports.runs.retention-days",
            max_age_default: 90,
            max_age_min: 1,
            dry_run: None,
        }
    }

    fn tables(&self) -> &[Table] {
        TABLES
    }
}
