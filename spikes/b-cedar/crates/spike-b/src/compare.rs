//! `spike-b compare`: compile every fixture to Cedar, decide every decision-table row with
//! Cedar, and diff against the real Cerbos PDP's answer. Two modes:
//! - `translate`: custom-rule CEL translated to Cedar where possible, the rest through the `cel`
//!   crate fallback (the design proposed for Kelta Next);
//! - `cel`: every custom-rule condition through the `cel` crate (rates the crate as a drop-in
//!   CEL evaluator).

use std::collections::BTreeMap;

use cedar_policy::Authorizer;
use kn_authz_cedar::compile::{self, Compiled, Options};
use kn_authz_cedar::request::{Check, Clock};
use kn_authz_cedar::table::Row;
use serde::Serialize;
use serde_json::{Value, json};

use crate::{load_fixtures, read_table, root, write_json};

#[derive(Serialize)]
struct Mismatch<'a> {
    row: &'a Row,
    cedar: kn_authz_cedar::table::Effect,
    cause: String,
    reasons: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    host_deny: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    coercions: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    cel_errors: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    errors: Vec<String>,
}

fn cause_of(c: &Compiled, row: &Row, o: &kn_authz_cedar::request::Outcome) -> String {
    let mut causes = Vec::new();
    if row.cerbos_error.is_some() {
        let bad: Vec<&str> = c.rules.iter().filter(|r| r.outcome == "invalid").map(|r| r.id.as_str()).collect();
        return format!("reference: invalid CEL in rule {} makes the PDP fail every record check of the tenant", bad.join(","));
    }
    if let Some(h) = &o.host_deny {
        if h.starts_with("undeclared action") {
            causes.push(format!("{h}: a `*` rule matches any action in Cerbos; Cedar's action set is the platform vocabulary"));
        } else {
            causes.push(format!("host: {h}"));
        }
    }
    if !o.coercions.is_empty() {
        causes.push(format!("typed attribute: {}", o.coercions.join("; ")));
    }
    for r in &c.rules {
        if let Some(d) = &r.deviation {
            let hit = o.reasons.iter().any(|p| p == &format!("custom:{}", r.id) || p.starts_with(&format!("custom:{}:", r.id)));
            // a guard escape shows up on a record of another collection than the rule's
            let other_collection = r.deviation.as_deref().is_some_and(|d| d.contains("escapes"))
                && row.kind == kn_authz_cedar::table::Kind::Record
                && row.resource.attr.get("collectionId").and_then(Value::as_str) != Some(r.collection_ref.as_str());
            if hit || other_collection {
                causes.push(format!("deviation {}: {d}", r.id));
            }
        }
    }
    if !o.cel_errors.is_empty() {
        causes.push(format!("cel crate: {}", o.cel_errors.join("; ")));
    }
    if causes.is_empty() { "UNEXPLAINED".into() } else { causes.join(" | ") }
}

fn short_cause(cause: &str) -> String {
    // collapse per-row values so the summary groups by kind of cause
    let mut s = String::new();
    for part in cause.split(" | ") {
        let p = if part.starts_with("typed attribute") {
            let kinds: Vec<&str> = part
                .split("; ")
                .map(|x| {
                    if x.contains("rounded") {
                        "beyond 4 dp (rounded)"
                    } else if x.contains("decimal range") {
                        "outside decimal range"
                    } else if x.contains("not an integer") {
                        "non-integer in INTEGER field"
                    } else {
                        "value type differs from field type"
                    }
                })
                .collect();
            format!("typed attribute: {}", kinds.join(", "))
        } else if part.starts_with("cel crate:") {
            let msg = part.splitn(3, ": ").nth(2).unwrap_or(part);
            format!("cel crate error: {}", msg.chars().take(90).collect::<String>())
        } else {
            part.to_string()
        };
        if !s.is_empty() {
            s.push_str(" | ");
        }
        s.push_str(&p);
    }
    s
}

pub fn run() {
    let root = root();
    let fixtures = load_fixtures();
    let rows = read_table();
    let clock = Clock::now();
    let authorizer = Authorizer::new();
    let mut summary = serde_json::Map::new();

    for mode in ["translate", "cel"] {
        let opts = Options { force_cel_fallback: mode == "cel" };
        let mut compiled: BTreeMap<String, Compiled> = BTreeMap::new();
        let mut rule_reports = Vec::new();
        let mut derived_diffs = Vec::new();
        let mut validation = Vec::new();
        for f in &fixtures {
            let c = match compile::compile(f, &opts) {
                Ok(c) => c,
                Err(e) => panic!("compile {}: {e}", f.tenant_id),
            };
            if !c.validation_errors.is_empty() {
                validation.push(json!({"tenant": c.tenant, "errors": c.validation_errors}));
            }
            if mode == "translate" {
                let dir = root.join("out/cedar").join(&c.tenant);
                std::fs::create_dir_all(&dir).expect("mkdir");
                std::fs::write(dir.join("schema.cedarschema"), &c.schema_src).expect("write");
                std::fs::write(dir.join("policies.cedar"), &c.policy_src).expect("write");
                write_json(&dir.join("rules.json"), &c.rules);
                // the Rust port must derive the same CEL as the Java oracle
                let oracle: Value = std::fs::read_to_string(root.join("out/policies").join(&c.tenant).join("derived_cel.json"))
                    .ok()
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or(Value::Null);
                for r in &c.rules {
                    let want = oracle.get(&r.id).cloned().unwrap_or(Value::Null);
                    let got = r.cel.clone().map(Value::String).unwrap_or(Value::Null);
                    if want != got {
                        derived_diffs.push(json!({"tenant": c.tenant, "rule": r.id, "oracle": want, "port": got}));
                    }
                }
            }
            for r in &c.rules {
                rule_reports.push(json!({"tenant": c.tenant, "rule": r}));
            }
            compiled.insert(c.tenant.clone(), c);
        }
        println!("[{mode}] compiled {} tenants; {} with strict-validation errors", compiled.len(), validation.len());
        for v in &validation {
            println!("  {v}");
        }
        if mode == "translate" {
            println!("[{mode}] derived-CEL port vs Java oracle: {} differences", derived_diffs.len());
            for d in &derived_diffs {
                println!("  {d}");
            }
        }

        let mut mismatches = Vec::new();
        let mut by_cause: BTreeMap<String, (usize, BTreeMap<String, usize>)> = BTreeMap::new();
        let mut agree = 0usize;
        let mut it_agree = 0usize;
        let mut it_total = 0usize;
        let started = std::time::Instant::now();
        for row in &rows {
            let c = compiled.get(&row.scope).expect("scope compiled");
            let check = Check { kind: row.kind, action: &row.action, principal: &row.principal, resource: &row.resource, shares: None };
            let o = c.decide(&authorizer, &check, &clock);
            if row.it_expected.is_some() {
                it_total += 1;
                if row.it_expected == Some(o.effect) {
                    it_agree += 1;
                }
            }
            if Some(o.effect) == row.cerbos {
                agree += 1;
                continue;
            }
            let cause = cause_of(c, row, &o);
            let sc = short_cause(&cause);
            let e = by_cause.entry(sc).or_default();
            e.0 += 1;
            *e.1.entry(format!("{} {:?}->{:?}", row.scope, row.cerbos.unwrap_or(o.effect), o.effect)).or_default() += 1;
            mismatches.push(Mismatch {
                row,
                cedar: o.effect,
                cause,
                reasons: o.reasons,
                host_deny: o.host_deny,
                coercions: o.coercions,
                cel_errors: o.cel_errors,
                errors: o.errors,
            });
        }
        let elapsed = started.elapsed();
        println!(
            "[{mode}] {} rows: {} agree, {} mismatch ({:.1}s, {:.1} µs/row incl. entity build); golden IT rows {}/{} agree",
            rows.len(),
            agree,
            mismatches.len(),
            elapsed.as_secs_f64(),
            elapsed.as_secs_f64() * 1e6 / rows.len() as f64,
            it_agree,
            it_total
        );
        for (cause, (n, scopes)) in &by_cause {
            println!("  {n:>6}  {cause}");
            for (s, k) in scopes.iter().take(8) {
                println!("          {k:>5} {s}");
            }
            if scopes.len() > 8 {
                println!("          ... {} more scopes", scopes.len() - 8);
            }
        }
        write_json(&root.join(format!("out/mismatches-{mode}.json")), &mismatches);
        write_json(&root.join(format!("out/rules-{mode}.json")), &rule_reports);
        summary.insert(
            mode.into(),
            json!({
                "rows": rows.len(),
                "agree": agree,
                "mismatch": mismatches.len(),
                "goldenItAgree": format!("{it_agree}/{it_total}"),
                "byCause": by_cause.iter().map(|(k, (n, s))| json!({"cause": k, "rows": n, "scopes": s})).collect::<Vec<_>>(),
                "validationErrors": validation,
                "derivedCelDiffs": derived_diffs,
            }),
        );
    }
    write_json(&root.join("out/summary.json"), &summary);
}
