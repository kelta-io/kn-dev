//! The `search database settings` check (spec p2/32 §9.6, C20, C22): what the operator must set
//! on the database search runs on. It reports; it does not gate readiness.
//!
//! - `log_parameter_max_length` must be `0`: a logged statement's parameters would carry query
//!   text and index terms (C22).
//! - `ts_match_vq` and `ts_match_qv` must not be LEAKPROOF: that lets the planner read the shared
//!   index before RLS, and query time then reveals other tenants' terms (C20, Q4).

use kn_db::{Db, DbError};

/// The startup task's name.
pub const CHECK: &str = "search database settings";

const LOG_PARAMETERS: &str = "SELECT current_setting('log_parameter_max_length', true)";

const LEAKPROOF: &str = "SELECT p.oid::regprocedure::text FROM pg_proc p \
     JOIN pg_namespace n ON n.oid = p.pronamespace \
     WHERE n.nspname = 'pg_catalog' AND p.proname IN ('ts_match_vq', 'ts_match_qv') AND p.proleakproof ORDER BY 1";

/// Each setting that is wrong, as an operator-facing sentence; empty when all are right.
pub async fn problems(db: &Db) -> Result<Vec<String>, DbError> {
    let mut tx = db.begin_platform(CHECK).await?;
    let length: Option<String> = sqlx::query_scalar(LOG_PARAMETERS).fetch_one(tx.conn()).await?;
    let leakproof: Vec<String> = sqlx::query_scalar(LEAKPROOF).fetch_all(tx.conn()).await?;
    tx.rollback().await?;
    let mut problems = Vec::new();
    if length.as_deref() != Some("0") {
        problems.push(format!(
            "log_parameter_max_length is {}, not 0: a logged statement can carry search text (spec p2/32 C22)",
            length.as_deref().unwrap_or("unknown")
        ));
    }
    for function in leakproof {
        problems.push(format!(
            "{function} is LEAKPROOF: search timing can reveal other tenants' terms; run ALTER FUNCTION {function} NOT LEAKPROOF (spec p2/32 C20)"
        ));
    }
    Ok(problems)
}
