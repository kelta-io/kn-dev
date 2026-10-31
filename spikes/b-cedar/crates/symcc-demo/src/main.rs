//! Feasibility demo for access-change analysis ("what does this profile change grant?").
//!
//! Compiles the owner-share fixture before and after an edit with the spike compiler, then, for
//! every request environment of the schema (principal type, action, resource type), asks SymCC
//! whether the new policy set implies the old one. If it does not, the counterexample is a
//! concrete request + entity store the edit newly allows. The reverse check finds revocations.
//!
//! Needs the cvc5 1.3.1 binary: `CVC5=<path> cargo run -p symcc-demo --release [-- perf]`.
//! `perf` runs two edits on the 22-collection / 17-profile tenant-perf fixture instead.

use std::time::Instant;

use cedar_policy_symcc::{CedarSymCompiler, CompiledPolicySet, solver::LocalSolver};
use kn_authz_cedar::compile::{Compiled, Options, compile};
use kn_authz_cedar::model::Fixture;
use serde_json::{Value, json};

fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn build(v: &Value) -> Compiled {
    let f: Fixture = serde_json::from_value(v.clone()).expect("fixture");
    let c = compile(&f, &Options::default()).expect("compile");
    assert!(c.validation_errors.is_empty(), "validation: {:?}", c.validation_errors);
    c
}

fn edits(base: &Value, perf: bool) -> Vec<(&'static str, &'static str, Value)> {
    let mut out = Vec::new();
    if perf {
        let mut v = base.clone();
        v["profiles"][5]["objectPermissions"]["c-02"]["canEdit"] = json!(true);
        out.push(("grant-edit", "p-05 gains Edit on c-02", v));
        let mut v = base.clone();
        v["profiles"][5]["objectPermissions"]["c-02"]["canDelete"] = json!(true);
        out.push(("no-op", "p-05 Delete on c-02 set to true (already true)", v));
        let mut v = base.clone();
        let rules = v["customRules"].as_array_mut().expect("rules");
        rules.retain(|r| r["id"] != "perf-region");
        out.push(("drop-deny-rule", "remove custom deny rule perf-region (p-05, c-02, read)", v));
        return out;
    }

    let mut v = base.clone();
    v["profiles"][2]["objectPermissions"]["c-orders"]["canEdit"] = json!(true);
    out.push(("grant-edit", "p-member gains Edit on orders", v));

    let mut v = base.clone();
    let rules = v["customRules"].as_array_mut().expect("rules");
    rules.retain(|r| r["id"] != "os-prio");
    out.push(("drop-deny-rule", "remove custom deny rule os-prio (p-member, tickets, read)", v));

    let mut v = base.clone();
    v["profiles"][0]["fieldPermissions"] = json!({"tickets": {"priority": "HIDDEN"}});
    out.push(("hide-field", "p-staff: tickets.priority becomes HIDDEN", v));

    let mut v = base.clone();
    v["profiles"][2]["systemPermissions"]["VIEW_ALL_DATA"] = json!(true);
    out.push(("view-all", "p-member gains VIEW_ALL_DATA", v));

    out
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let perf = std::env::args().nth(1).as_deref() == Some("perf");
    let fixture = if perf { "out/fixtures/tenant-perf.json" } else { "fixtures/owner-share.json" };
    let base_json: Value = serde_json::from_str(
        &std::fs::read_to_string(root().join(fixture)).expect("read fixture (perf: run spike-b prepare first)"),
    )
    .expect("fixture json");
    let base = build(&base_json);
    let solver = LocalSolver::cvc5().expect("cvc5 not found: set CVC5=<path to cvc5 1.3.1>");
    let mut symcc = CedarSymCompiler::new(solver).expect("symcc");
    let envs: Vec<_> = base.schema.request_envs().collect();
    println!("tenant {}: {} policies, {} request environments", base.tenant, base.policies.policies().count(), envs.len());

    let mut report = Vec::new();
    for (id, label, edited) in edits(&base_json, perf) {
        let new = build(&edited);
        assert_eq!(base.schema_src, new.schema_src, "edit must not change the schema");
        let started = Instant::now();
        let mut grants = Vec::new();
        let mut revokes = Vec::new();
        let mut per_env_ms = Vec::new();
        for env in &envs {
            let t = Instant::now();
            let old_c = CompiledPolicySet::compile(&base.policies, env, &base.schema).expect("compile old");
            let new_c = CompiledPolicySet::compile(&new.policies, env, &base.schema).expect("compile new");
            let key = format!("{} / {} / {}", env.principal(), env.action(), env.resource());
            if let Some(cex) =
                symcc.check_implies_with_counterexample_opt(&new_c, &old_c).await.expect("implies new=>old")
            {
                grants.push(json!({"env": key, "counterexample": cex.to_string()}));
            }
            if let Some(cex) =
                symcc.check_implies_with_counterexample_opt(&old_c, &new_c).await.expect("implies old=>new")
            {
                revokes.push(json!({"env": key, "counterexample": cex.to_string()}));
            }
            per_env_ms.push(t.elapsed().as_secs_f64() * 1e3);
        }
        let total = started.elapsed().as_secs_f64() * 1e3;
        per_env_ms.sort_by(f64::total_cmp);
        let p50 = per_env_ms[per_env_ms.len() / 2];
        let max = per_env_ms.last().copied().unwrap_or(0.0);
        println!(
            "{id}: {label}\n  grants in {} envs, revokes in {} envs; {:.0} ms total, per env p50 {:.1} ms / max {:.1} ms",
            grants.len(),
            revokes.len(),
            total,
            p50,
            max
        );
        for g in &grants {
            println!("  + {}", g["env"].as_str().unwrap_or(""));
        }
        for r in &revokes {
            println!("  - {}", r["env"].as_str().unwrap_or(""));
        }
        report.push(json!({
            "id": id, "edit": label, "grants": grants, "revokes": revokes,
            "totalMs": total, "perEnvP50Ms": p50, "perEnvMaxMs": max, "envs": envs.len(),
        }));
    }
    let path = root().join(if perf { "out/symcc-perf.json" } else { "out/symcc.json" });
    std::fs::write(&path, serde_json::to_string_pretty(&json!({"edits": report})).expect("json")).expect("write");
    println!("wrote {}", path.display());
}
