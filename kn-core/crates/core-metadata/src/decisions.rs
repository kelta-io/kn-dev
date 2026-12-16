//! The `decision-tables` config type (kn-dev spec p10/05 R17-R25, R33): a table is checked whole at
//! save (R18, R19, R23) and its embedded tests run in the same write, so a table cannot be stored
//! with a failing test. The evaluator is `core-decisions`: pure, no database.
//!
//! `check` is the one check; the save hook, the config plan and the git apply all call it.

use std::sync::Arc;

use core_catalogs::money::CurrencyTable;
use core_decisions::{Limits, Problem, Table};
use futures::{FutureExt as _, future::BoxFuture};
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use sqlx::Row as _;

use crate::error::{FieldError, WriteError};
use crate::hooks::{HookContext, HooksBuilder, StoredRead, ValidatorHook};
use crate::store::{Record, Tx};

/// The collection of the config type.
pub const DECISION_TABLES: &str = "decision-tables";
/// The hook's name.
pub const NAME: &str = "decision-tables";
/// `decisions.max-inputs`.
pub const MAX_INPUTS: &str = "decisions.max-inputs";
/// `decisions.max-outputs`.
pub const MAX_OUTPUTS: &str = "decisions.max-outputs";
/// `decisions.max-rows`.
pub const MAX_ROWS: &str = "decisions.max-rows";
/// `decisions.max-tests`.
pub const MAX_TESTS: &str = "decisions.max-tests";
/// `decisions.max-eval-steps`.
pub const MAX_EVAL_STEPS: &str = "decisions.max-eval-steps";

/// The code of a save with a failing test (R33).
pub const TEST_FAILED: &str = "DECISION_TEST_FAILED";

/// The limits from a settings view, the seeded defaults where unset.
pub fn limits_of(view: &kn_settings::View) -> Limits {
    let defaults = Limits::default();
    let usize_of = |key: &str, default: usize| usize::try_from(view.u64_or(key, default as u64)).unwrap_or(default);
    Limits {
        max_inputs: usize_of(MAX_INPUTS, defaults.max_inputs),
        max_outputs: usize_of(MAX_OUTPUTS, defaults.max_outputs),
        max_rows: usize_of(MAX_ROWS, defaults.max_rows),
        max_tests: usize_of(MAX_TESTS, defaults.max_tests),
        max_eval_steps: u32::try_from(view.u64_or(MAX_EVAL_STEPS, u64::from(defaults.max_eval_steps)))
            .unwrap_or(defaults.max_eval_steps),
    }
}

fn field_error(problem: &Problem) -> FieldError {
    let pointer = problem
        .pointer
        .strip_prefix("/data/attributes/")
        .unwrap_or(&problem.pointer);
    let error = FieldError::new(pointer, problem.code, problem.message.clone());
    if problem.diagnostics.is_empty() {
        error
    } else {
        error.with_meta(Map::from_iter([("diagnostics".to_owned(), json!(problem.diagnostics))]))
    }
}

/// What a table's save is refused with (R23, R33).
#[derive(Debug)]
pub enum Refusal {
    /// `400`: a structural or formula fault, each at its pointer.
    Invalid(Vec<FieldError>),
    /// `422 DECISION_TEST_FAILED`: each failing test at its pointer.
    TestFailed(Vec<FieldError>),
}

impl From<Refusal> for WriteError {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Invalid(errors) => WriteError::Validation(errors),
            Refusal::TestFailed(errors) => WriteError::View { status: 422, errors },
        }
    }
}

/// Checks the attributes of a table whole and runs its tests (R18, R19, R23, R33): the compiled
/// table, or the refusal.
///
/// # Errors
/// [`Refusal::Invalid`] for a structural or formula fault, [`Refusal::TestFailed`] for a failing test.
pub fn check(
    attributes: &Map<String, Value>,
    limits: &Limits,
    currencies: Arc<CurrencyTable>,
) -> Result<Table, Refusal> {
    let table = Table::from_attributes(attributes, limits, currencies)
        .map_err(|problems| Refusal::Invalid(problems.iter().map(field_error).collect()))?;
    let failures = core_decisions::run_tests(&table);
    if failures.is_empty() {
        return Ok(table);
    }
    Err(Refusal::TestFailed(
        failures
            .into_iter()
            .map(|failure| {
                FieldError::new(
                    &format!("tests/{}", failure.index),
                    TEST_FAILED,
                    format!("Test '{}' failed", failure.name),
                )
                .with_meta(Map::from_iter([
                    ("test".to_owned(), Value::String(failure.name)),
                    ("expected".to_owned(), failure.expected),
                    ("actual".to_owned(), failure.actual),
                ]))
            })
            .collect(),
    ))
}

/// A stored table, compiled, with the version of its definition (R22).
#[derive(Debug, Clone)]
pub struct Loaded {
    /// The compiled table.
    pub table: Table,
    /// The definition's version: the newest `record_version` of the row.
    pub version: i64,
}

/// Why a table could not be loaded.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// The read failed.
    #[error("the decision table could not be read: {0}")]
    Db(#[from] kn_db::DbError),
    /// A stored table does not compile (a definition changed under it): the table's name and why.
    #[error("the stored decision table '{0}' does not compile")]
    Stored(String),
}

/// The active table `name` of the transaction's tenant, compiled (R22, R28, R31), or `None`.
///
/// # Errors
/// [`LoadError`] on a failed read or a stored table that no longer compiles.
pub async fn load(
    tx: &mut kn_db::TenantTx<'_>,
    name: &str,
    limits: &Limits,
    currencies: Arc<CurrencyTable>,
) -> Result<Option<Loaded>, LoadError> {
    let tenant = tx.tenant().as_uuid();
    let Some(row) = sqlx::query(
        "SELECT id, name, inputs, outputs, hit_policy, no_match, rows, tests \
         FROM decision_table WHERE tenant_id = $1 AND name = $2 AND active",
    )
    .bind(tenant)
    .bind(name)
    .fetch_optional(tx.conn())
    .await
    .map_err(kn_db::DbError::from)?
    else {
        return Ok(None);
    };
    let id: uuid::Uuid = row.try_get(0).map_err(kn_db::DbError::from)?;
    let mut attributes = Map::new();
    attributes.insert(
        "name".to_owned(),
        Value::String(row.try_get(1).map_err(kn_db::DbError::from)?),
    );
    for (index, key) in [(2usize, "inputs"), (3, "outputs")] {
        attributes.insert(key.to_owned(), row.try_get(index).map_err(kn_db::DbError::from)?);
    }
    for (index, key) in [(4usize, "hitPolicy"), (5, "noMatch")] {
        attributes.insert(
            key.to_owned(),
            Value::String(row.try_get(index).map_err(kn_db::DbError::from)?),
        );
    }
    for (index, key) in [(6usize, "rows"), (7, "tests")] {
        attributes.insert(key.to_owned(), row.try_get(index).map_err(kn_db::DbError::from)?);
    }
    let table =
        Table::from_attributes(&attributes, limits, currencies).map_err(|_| LoadError::Stored(name.to_owned()))?;
    let version: Option<i32> =
        sqlx::query_scalar("SELECT MAX(version_number) FROM record_version WHERE tenant_id = $1 AND record_id = $2")
            .bind(tenant)
            .bind(id)
            .fetch_one(tx.conn())
            .await
            .map_err(kn_db::DbError::from)?;
    Ok(Some(Loaded {
        table,
        version: i64::from(version.unwrap_or(1)),
    }))
}

/// Binds the save check to `decision-tables`.
pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
    builder.validator(
        DECISION_TABLES,
        NAME,
        Arc::new(Rules {
            settings: settings.clone(),
        }),
    )
}

struct Rules {
    settings: Settings,
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(tenant) = tx.tenant() else {
                return Ok(Vec::new());
            };
            let view = self
                .settings
                .tenant(tenant)
                .await
                .map_err(|_| WriteError::Internal("decision settings unavailable".to_owned()))?;
            check(after, &limits_of(&view), CurrencyTable::current())
                .map(|_| Vec::new())
                .map_err(WriteError::from)
        }
        .boxed()
    }

    fn reads(&self, _collection: &core_model::Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}
