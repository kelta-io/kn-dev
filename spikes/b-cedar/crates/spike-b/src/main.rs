//! Spike (b) harness. Subcommands:
//!
//! - `prepare` — expand `fixtures/rules.json` into one tenant per rule, run the Java oracle
//!   (the reference generator, verbatim) on every fixture.
//! - `cerbos-table <url>` — push the oracle's policies into a real Cerbos PDP and record its
//!   decision for every matrix row → `out/table.jsonl`.
//! - `compare` — compile every fixture to Cedar and diff Cedar's decision against the table.
//! - `owner-share <cerbos-url> <pg-url>` — owner scope + sharing: per-row Cedar vs the
//!   reference composition (real PDP + ported owner scope and share widening), and TPE
//!   residual → SQL checked against Postgres.
//! - `bench [<url>]` — Cedar throughput/latency on a realistic tenant (and the PDP's, if a URL).
//! - `table-diff <a.jsonl> <b.jsonl>` — compare the PDP decisions of two decision tables row by row.
//! - `prod-sizes` / `prod-coercions <dir>` / `prod-owner-share <cerbos-url> <pg-url> <dir>` — the
//!   prod-clone half (see `prod.rs`).
//!
//! Environment:
//! - `KN_SPIKE_OUT` — output directory (default `out`, relative to the spike root). The prod-clone
//!   half sets it to `prod/out`, so prod fixtures, policies, tables and reports never land in the
//!   tracked synthetic results under `out/`.
//! - `KN_SPIKE_MATRIX=prod` — build the decision table from real tenant fixtures (`prod.rs`)
//!   instead of the synthetic tenants.
//! - `KN_SPIKE_NO_PUSH=1` — `cerbos-table` checks against the policies already in the PDP's store
//!   (the production policy store, read from the clone) instead of pushing the oracle's.

mod cerbos;
mod compare;
mod matrix;
mod owner_share;
mod perf;
mod prod;

use std::path::{Path, PathBuf};
use std::process::Command;

use kn_authz_cedar::model::{CustomRule, Fixture};
use kn_authz_cedar::table::Row;
use serde_json::Value;

pub fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("root")
}

/// Where outputs go: `KN_SPIKE_OUT` (absolute, or relative to the spike root), default `out`.
pub fn out_dir() -> PathBuf {
    let dir = std::env::var("KN_SPIKE_OUT").unwrap_or_else(|_| "out".into());
    let p = PathBuf::from(&dir);
    if p.is_absolute() { p } else { root().join(p) }
}

pub fn load_fixtures() -> Vec<Fixture> {
    let dir = out_dir().join("fixtures");
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .expect("run `spike-b prepare` first")
        .map(|e| e.expect("entry").path())
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|p| serde_json::from_str(&std::fs::read_to_string(p).expect("read")).expect("fixture"))
        .collect()
}

pub fn read_table() -> Vec<Row> {
    let name = std::env::var("KN_SPIKE_TABLE").unwrap_or_else(|_| "table.jsonl".into());
    let text = std::fs::read_to_string(out_dir().join(name)).expect("table");
    text.lines().map(|l| serde_json::from_str(l).expect("row")).collect()
}

fn write_json(path: &Path, value: &impl serde::Serialize) {
    std::fs::write(path, serde_json::to_string_pretty(value).expect("json")).expect("write");
}

fn prepare() {
    let root = root();
    let out = out_dir().join("fixtures");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).expect("mkdir");
    for name in ["golden", "extended", "owner-share"] {
        std::fs::copy(root.join(format!("fixtures/{name}.json")), out.join(format!("{name}.json")))
            .expect("copy");
    }
    write_json(&out.join("tenant-perf.json"), &perf::fixture());
    let rules: Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("fixtures/rules.json")).expect("rules"))
            .expect("rules json");
    let template = &rules["template"];
    for rule in rules["rules"].as_array().expect("rules") {
        let id = rule["id"].as_str().expect("id");
        let fixture = Fixture {
            tenant_id: format!("tenant-{id}"),
            collections: serde_json::from_value(template["collections"].clone()).expect("colls"),
            profiles: serde_json::from_value(template["profiles"].clone()).expect("profiles"),
            custom_rules: vec![CustomRule {
                id: id.to_string(),
                profile_id: "p-rules".into(),
                collection_id: "c-things".into(),
                action: rule["action"].as_str().expect("action").into(),
                effect: rule["effect"].as_str().expect("effect").into(),
                condition: match &rule["condition"] {
                    Value::Null => None,
                    c => Some(c.clone()),
                },
                enabled: rule["enabled"].as_bool(),
            }],
        };
        write_json(&out.join(format!("tenant-{id}.json")), &fixture);
    }
    let mut fixture_files: Vec<_> =
        std::fs::read_dir(&out).expect("ls").map(|e| e.expect("e").path()).collect();
    fixture_files.sort();
    let golden_dir = std::env::var("KN_GOLDEN_DIR").ok();
    let mut cmd = Command::new(root.join("oracle/run.sh"));
    cmd.arg(out_dir().join("policies"));
    cmd.args(&fixture_files);
    if let Some(g) = golden_dir {
        cmd.arg("--golden").arg(g);
    }
    let status = cmd.status().expect("oracle");
    assert!(status.success(), "oracle failed");
}

fn cerbos_table(url: &str) {
    let out = out_dir();
    let fixtures = load_fixtures();
    let tenants: Vec<String> = fixtures.iter().map(|f| f.tenant_id.clone()).collect();
    let version = std::env::var("KN_CERBOS_VERSION").unwrap_or_default();
    if std::env::var("KN_SPIKE_NO_PUSH").is_ok_and(|v| v == "1") {
        println!("not pushing: deciding with the policies already in the PDP's store");
    } else {
        let pushes = cerbos::push_all(url, &out.join("policies"), &tenants);
        let failed: Vec<_> = pushes.iter().filter(|p| !p.ok).collect();
        println!("pushed {} policies, {} rejected", pushes.len(), failed.len());
        for f in &failed {
            println!("  REJECTED {} ({}): {}", f.file, f.status, f.body);
        }
        write_json(&out.join(format!("cerbos_push{version}.json")), &pushes);
    }

    let mut rows = if std::env::var("KN_SPIKE_MATRIX").is_ok_and(|v| v == "prod") {
        prod::matrix(&fixtures)
    } else {
        matrix::build(&fixtures)
    };
    let stats = cerbos::check_all(url, &mut rows);
    println!(
        "{} rows checked in {} calls ({:.1} ms total PDP time, {} results with validation errors)",
        rows.len(),
        stats.calls,
        stats.total.as_secs_f64() * 1000.0,
        stats.validation_errors
    );
    println!("{} check calls answered with an error", stats.errors);
    let mut err_scopes: Vec<_> = rows.iter().filter(|r| r.cerbos_error.is_some()).map(|r| (r.scope.clone(), r.kind)).collect();
    err_scopes.sort();
    err_scopes.dedup();
    println!("scopes/kinds with errors: {err_scopes:?}");
    let it_rows: Vec<_> = rows.iter().filter(|r| r.it_expected.is_some()).collect();
    let it_bad = it_rows.iter().filter(|r| r.it_expected != r.cerbos).count();
    println!("golden IT assertions: {} rows, {} disagree with this PDP", it_rows.len(), it_bad);
    let mut text = String::new();
    for r in &rows {
        text.push_str(&serde_json::to_string(r).expect("row"));
        text.push('\n');
    }
    std::fs::write(out.join(format!("table{version}.jsonl")), text).expect("write table");
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("prepare") => prepare(),
        Some("cerbos-table") => cerbos_table(&args[2]),
        Some("compare") => compare::run(),
        Some("owner-share") => owner_share::run(&args[2], &args[3]),
        Some("bench") => perf::run(args.get(2).map(String::as_str)),
        Some("table-diff") => prod::table_diff(&args[2], &args[3]),
        Some("store-export") => prod::store_export(&args[2]),
        Some("prod-sizes") => prod::sizes(),
        Some("prod-coercions") => prod::coercions(&args[2]),
        Some("prod-owner-share") => prod::owner_share(&args[2], &args[3], &args[4]),
        _ => eprintln!(
            "usage: spike-b prepare|cerbos-table <url>|compare|owner-share <cerbos-url> <pg-url>|bench [url]|\
table-diff <a> <b>|prod-sizes|prod-coercions <dir>|prod-owner-share <cerbos-url> <pg-url> <dir>"
        ),
    }
}
