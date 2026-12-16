//! `kn config test decision-tables [name]` (kn-dev spec p10/05 R35): runs the embedded tests of the
//! decision tables in a config tree's working directory, locally, with the same evaluator the
//! server links (`core-decisions`). It needs no server, database or token, so a config repository's
//! CI runs it on every pull request, before the plan.
//!
//! Output: `table: test: expected <json> / actual <json>` for each failing test, and one line for a
//! table that does not compile. Exit codes: `0` every test passed, `1` a test failed or a table
//! does not compile (or the directory cannot be read), `2` usage.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Args, Subcommand};
use core_catalogs::money::CurrencyTable;
use core_decisions::{Limits, Table};
use serde_json::{Map, Value};

/// The item type of the tables in a config tree.
const KIND: &str = "decision-tables";
/// The most files read from one tree: a bound, not a tenant limit.
const MAX_FILES: usize = 100_000;

/// `kn config test …`.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum TestCommand {
    /// Run the embedded tests of the tree's decision tables.
    DecisionTables(DecisionTablesArgs),
}

/// `kn config test decision-tables`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct DecisionTablesArgs {
    /// The one table to test; every table of the tree when omitted.
    pub name: Option<String>,
    /// The config tree's directory.
    #[arg(long, default_value = ".")]
    pub dir: PathBuf,
}

impl TestCommand {
    /// Runs the command.
    pub fn run(self) -> ExitCode {
        match self {
            Self::DecisionTables(args) => {
                let mut out = std::io::stdout();
                let mut err = std::io::stderr();
                run_decision_tables(&args, &mut out, &mut err)
            }
        }
    }
}

/// What a run found.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Report {
    /// Tables whose tests ran.
    pub tables: usize,
    /// Tests that ran.
    pub tests: usize,
    /// Tests that failed, and tables that do not compile.
    pub failures: usize,
}

/// Runs the tests of `args` and writes the findings; the exit code is 0 when no test failed.
pub(super) fn run_decision_tables(
    args: &DecisionTablesArgs,
    out: &mut dyn std::io::Write,
    err: &mut dyn std::io::Write,
) -> ExitCode {
    match test_tree(&args.dir, args.name.as_deref(), out) {
        Ok(report) => {
            let _ = writeln!(
                out,
                "{} tables, {} tests, {} failed",
                report.tables, report.tests, report.failures
            );
            if report.failures == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(message) => {
            let _ = writeln!(err, "kn config test decision-tables: {message}");
            ExitCode::FAILURE
        }
    }
}

/// Finds the table items below `dir/decision-tables`, as `(key, path)`.
fn items(dir: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let root = dir.join(KIND);
    let mut found = Vec::new();
    let mut pending = vec![root.clone()];
    while let Some(directory) = pending.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            if directory == root {
                // A tree with no tables has nothing to test.
                return Ok(Vec::new());
            }
            return Err(format!("{} cannot be read", directory.display()));
        };
        for entry in entries {
            let entry = entry.map_err(|_| format!("{} cannot be read", directory.display()))?;
            let kind = entry
                .file_type()
                .map_err(|_| "a file's type cannot be read".to_owned())?;
            if kind.is_symlink() {
                return Err(format!("{} is a symlink", entry.path().display()));
            }
            if kind.is_dir() {
                pending.push(entry.path());
            } else if entry.path().extension().and_then(|e| e.to_str()) == Some("json") {
                let relative = entry
                    .path()
                    .strip_prefix(dir)
                    .map_err(|_| "a path left the tree".to_owned())?
                    .to_string_lossy()
                    .replace('\\', "/");
                // A sidecar or any other file under the type is not an item.
                if let Ok((item_kind, key)) = core_config_tree::path::parse_item(&relative)
                    && item_kind == KIND
                {
                    found.push((key, entry.path()));
                }
            }
            if found.len() > MAX_FILES {
                return Err("the tree holds too many items".to_owned());
            }
        }
    }
    found.sort();
    Ok(found)
}

fn attributes_of(text: &str, key: &str) -> Result<Map<String, Value>, String> {
    let mut value: Value = serde_json::from_str(text).map_err(|_| "is not JSON".to_owned())?;
    // An item file is the attributes; a JSON:API resource wraps them.
    if let Some(inner) = value.get_mut("attributes").map(Value::take) {
        value = inner;
    }
    let Value::Object(mut attributes) = value else {
        return Err("is not an object".to_owned());
    };
    attributes
        .entry("name")
        .or_insert_with(|| Value::String(key.to_owned()));
    Ok(attributes)
}

fn test_tree(dir: &Path, only: Option<&str>, out: &mut dyn std::io::Write) -> Result<Report, String> {
    let mut report = Report::default();
    let currencies = Arc::new(CurrencyTable::packaged());
    let found = items(dir)?;
    if let Some(name) = only
        && !found.iter().any(|(key, _)| key == name)
    {
        return Err(format!("no decision table '{name}' in the tree"));
    }
    for (key, path) in found {
        if only.is_some_and(|name| name != key) {
            continue;
        }
        let text = fs::read_to_string(&path).map_err(|_| format!("{} cannot be read", path.display()))?;
        let attributes = match attributes_of(&text, &key) {
            Ok(attributes) => attributes,
            Err(why) => {
                report.failures += 1;
                let _ = writeln!(out, "{key}: the item {why}");
                continue;
            }
        };
        let table = match Table::from_attributes(&attributes, &Limits::default(), Arc::clone(&currencies)) {
            Ok(table) => table,
            Err(problems) => {
                for problem in problems {
                    report.failures += 1;
                    let _ = writeln!(out, "{key}: {} {}: {}", problem.pointer, problem.code, problem.message);
                }
                continue;
            }
        };
        report.tables += 1;
        report.tests += table.definition().tests.len();
        for failure in core_decisions::run_tests(&table) {
            report.failures += 1;
            let _ = writeln!(
                out,
                "{key}: {}: expected {} / actual {}",
                failure.name, failure.expected, failure.actual
            );
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests;
