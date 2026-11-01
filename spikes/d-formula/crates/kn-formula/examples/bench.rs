//! Native throughput + large-expression parse time over bench/workloads.json.
//! `cargo run --release -p kn-formula --example bench` → stdout table + out/bench-native.json.
use std::collections::HashMap;
use std::hint::black_box;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use kn_formula::{Env, FormulaEvaluator, NoHost, Value};
use serde_json::{Map, Value as Json, json};

/// Runs `f` repeatedly for ~`budget` after a warm-up and returns ns per call.
fn ns_per_op(budget: Duration, mut f: impl FnMut()) -> f64 {
    let warm = Instant::now();
    while warm.elapsed() < budget / 4 {
        f();
    }
    let mut n: u64 = 0;
    let start = Instant::now();
    loop {
        for _ in 0..64 {
            f();
        }
        n += 64;
        let el = start.elapsed();
        if el >= budget {
            return el.as_nanos() as f64 / n as f64;
        }
    }
}

/// Median wall time of `reps` runs, in milliseconds.
fn median_ms(reps: usize, mut f: impl FnMut()) -> f64 {
    let mut t: Vec<f64> = (0..reps)
        .map(|_| {
            let s = Instant::now();
            f();
            s.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    t.sort_by(f64::total_cmp);
    t[reps / 2]
}

fn expr_of(c: &Json) -> String {
    if let Some(parts) = c.get("exprParts").and_then(Json::as_array) {
        return parts
            .iter()
            .map(|p| {
                p[0].as_str()
                    .unwrap()
                    .repeat(p[1].as_u64().unwrap() as usize)
            })
            .collect();
    }
    c["expr"].as_str().unwrap().to_string()
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let doc: Json =
        serde_json::from_str(&std::fs::read_to_string(root.join("bench/workloads.json")).unwrap())
            .unwrap();
    let env = Env::from_millis(1_768_478_400_000, "UTC").unwrap();
    let ev = FormulaEvaluator::default();
    let budget = Duration::from_millis(1500);
    let mut out = Map::new();

    println!(
        "{:<14} {:>14} {:>14} {:>14} {:>16}  result",
        "eval", "evaluate ns", "run(json) ns", "run(typed) ns", "cold compile ns"
    );
    for w in doc["eval"].as_array().unwrap() {
        let id = w["id"].as_str().unwrap();
        let expr = w["expr"].as_str().unwrap().to_string();
        let ctx: Map<String, Json> = w["ctx"].as_object().unwrap().clone();
        let typed: HashMap<String, Value> = ctx
            .iter()
            .map(|(k, v)| (k.clone(), Value::from_json(v).unwrap()))
            .collect();
        let result = ev.evaluate(&expr, &ctx, &env, &NoHost).unwrap().to_json();
        // 1. evaluate(): cache lookup by expression text + JSON field conversion + run.
        let eval_ns = ns_per_op(budget, || {
            black_box(ev.evaluate(black_box(&expr), &ctx, &env, &NoHost).unwrap());
        });
        // 2. run() on a precompiled program, fields still JSON (server reading a JSON record).
        let prog = ev.compile(&expr).unwrap();
        let run_json_ns = ns_per_op(budget, || {
            black_box(ev.run(&prog, black_box(&ctx), &env, &NoHost).unwrap());
        });
        // 3. run() on a precompiled program with already-typed values (best case).
        let run_typed_ns = ns_per_op(budget, || {
            black_box(ev.run(&prog, black_box(&typed), &env, &NoHost).unwrap());
        });
        // 4. parse + compile with no cache (what a cache miss costs).
        let cold = FormulaEvaluator::new(1);
        let cold_ns = ns_per_op(budget, || {
            cold.clear_cache();
            black_box(cold.compile(black_box(&expr)).unwrap());
        });
        println!(
            "{id:<14} {eval_ns:>14.0} {run_json_ns:>14.0} {run_typed_ns:>14.0} {cold_ns:>16.0}  {result}"
        );
        out.insert(
            id.into(),
            json!({"evaluateNs": eval_ns, "runJsonNs": run_json_ns, "runTypedNs": run_typed_ns, "coldCompileNs": cold_ns, "result": result}),
        );
    }

    println!(
        "\n{:<16} {:>10} {:>12} {:>14}",
        "parse", "chars", "parse ms", "parse+compile ms"
    );
    for w in doc["parse"].as_array().unwrap() {
        let id = w["id"].as_str().unwrap();
        let expr = expr_of(w);
        let parse_ms = median_ms(21, || {
            black_box(ev.parse(black_box(&expr)).unwrap());
        });
        let compile_ms = median_ms(21, || {
            black_box(
                ev.compile_ast(&ev.parse(black_box(&expr)).unwrap())
                    .unwrap(),
            );
        });
        println!(
            "{id:<16} {:>10} {parse_ms:>12.3} {compile_ms:>14.3}",
            expr.len()
        );
        out.insert(
            id.into(),
            json!({"chars": expr.len(), "parseMs": parse_ms, "parseCompileMs": compile_ms}),
        );
    }
    std::fs::create_dir_all(root.join("out")).unwrap();
    std::fs::write(
        root.join("out/bench-native.json"),
        serde_json::to_string_pretty(&out).unwrap(),
    )
    .unwrap();
}
