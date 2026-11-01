//! Spike (c) driver.
//!
//!   kn-script-spike corpus     run corpus/corpus.json on both back ends, compare with the GraalVM
//!                              oracle (oracle/expected.json + oracle/limits/*.json), write
//!                              results/corpus-<backend>.json and results/divergences.md
//!   kn-script-spike limits     the limit cases with timings, on both back ends
//!   kn-script-spike bench      cold start per invocation (p50/p99), throughput, memory
//!   kn-script-spike calibrate  fuel burned per second of QuickJS work on this machine
//!   kn-script-spike probe <js> run one script on both back ends
//!   kn-script-spike coldstart-corpus [n]
//!                              every corpus case n times per back-end configuration: cold start
//!                              (instantiate + script) per invocation on the corpus's own scripts
//!
//! `KN_SPIKE_DATA=<dir>` points `corpus`, `bench` and `coldstart-corpus` at a separate corpus
//! (see `corpus.rs`); `KN_MEMORY_LIMIT_MIB` / `KN_OUTPUT_CAP_MIB` raise the per-instance memory cap
//! and the response cap of both back ends.

mod compare;
mod corpus;
mod dynamic;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use kn_script_api::{ScriptBackend, ScriptRequest};
use kn_script_quickjs::{QuickJsConfig, QuickJsEngine};
use kn_script_wasm::{TimeLimit, WasmConfig, WasmScriptEngine};
use serde_json::{Value, json};

fn spike_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn load_engine_wasm() -> Result<Vec<u8>> {
    let p = std::env::var("KN_ENGINE_WASM")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| spike_dir().join("build/kn-engine.wasm"));
    std::fs::read(&p).with_context(|| format!("{} (run scripts/build-engine.sh)", p.display()))
}

fn wasm_engine(mut config: WasmConfig) -> Result<WasmScriptEngine> {
    if let Some(n) = std::env::var("KN_MAX_WASM_STACK")
        .ok()
        .and_then(|s| s.parse().ok())
    {
        config.max_wasm_stack = n;
    }
    if let Some(n) = std::env::var("KN_KEEP_RESIDENT")
        .ok()
        .and_then(|s| s.parse().ok())
    {
        config.keep_resident_bytes = n;
    }
    if std::env::var("KN_PAGEMAP_SCAN").is_ok_and(|v| v == "1") {
        config.pagemap_scan = true;
    }
    WasmScriptEngine::new(&load_engine_wasm()?, config).map_err(|e| anyhow::anyhow!("{e:#}"))
}

fn env_mib(name: &str) -> Option<usize> {
    std::env::var(name)
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .map(|m| m * 1024 * 1024)
}

/// Applies `KN_MEMORY_LIMIT_MIB` / `KN_OUTPUT_CAP_MIB` to a Wasm configuration.
pub fn memory_overrides(mut config: WasmConfig) -> WasmConfig {
    if let Some(b) = env_mib("KN_MEMORY_LIMIT_MIB") {
        config.memory_limit_bytes = b;
    }
    if let Some(b) = env_mib("KN_OUTPUT_CAP_MIB") {
        config.output_cap_bytes = b;
    }
    config
}

/// Applies `KN_MEMORY_LIMIT_MIB` to the rquickjs configuration.
pub fn quickjs_overrides(mut config: QuickJsConfig) -> QuickJsConfig {
    if let Some(b) = env_mib("KN_MEMORY_LIMIT_MIB") {
        config.memory_limit_bytes = b;
    }
    config
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("corpus") => corpus::run_corpus(&args[1..]),
        Some("limits") => limits(),
        Some("bench") => bench(&args[1..]),
        Some("calibrate") => calibrate(),
        Some("coldstart") => coldstart(&args[1..]),
        Some("coldstart-corpus") => coldstart_corpus(&args[1..]),
        Some("dynamic") => dynamic::run(&args[1..]),
        Some("memory") => memory(),
        Some("random") => random_check(),
        Some("probe") => probe(&args[1..]),
        _ => {
            eprintln!("usage: kn-script-spike corpus|limits|bench|calibrate|probe <js>");
            Ok(())
        }
    }
}

fn probe(args: &[String]) -> Result<()> {
    let source = args.first().cloned().unwrap_or_default();
    let bindings = match args.get(1) {
        Some(b) => serde_json::from_str::<Value>(b)?.as_object().cloned(),
        None => Some(serde_json::Map::new()),
    };
    let req = ScriptRequest {
        source: Some(source),
        bindings,
        ..ScriptRequest::default()
    };
    let w = wasm_engine(WasmConfig::default())?;
    let q = QuickJsEngine::new(QuickJsConfig::default());
    for b in [&w as &dyn ScriptBackend, &q as &dyn ScriptBackend] {
        let r = b.execute(&req);
        println!("{:14} {}", b.name(), serde_json::to_string(&r)?);
    }
    Ok(())
}

fn limits() -> Result<()> {
    let corpus = corpus::load_corpus()?;
    let oracle = corpus::load_oracle()?;
    let w = wasm_engine(WasmConfig::default())?;
    let q = QuickJsEngine::new(QuickJsConfig::default());
    for c in corpus
        .iter()
        .filter(|c| c.tags.iter().any(|t| t == "limit"))
    {
        let req = corpus::to_request(c);
        let o = oracle.get(&c.id);
        println!("{}", c.id);
        if let Some(o) = o {
            println!(
                "  {:14} {:>6} ms  {}",
                "graalvm",
                o.execution_time_ms,
                o.error_message
                    .clone()
                    .unwrap_or_else(|| o.output_json.clone())
            );
        }
        for b in [&w as &dyn ScriptBackend, &q as &dyn ScriptBackend] {
            let t0 = Instant::now();
            let r = b.execute(&req);
            println!(
                "  {:14} {:>6} ms  {}",
                b.name(),
                t0.elapsed().as_millis(),
                r.error_message
                    .clone()
                    .unwrap_or_else(|| r.output.to_string())
            );
        }
    }
    Ok(())
}

/// Runs a pure-compute loop under a fixed fuel budget and times it.
fn calibrate() -> Result<()> {
    let fuel_per_second = 1_000_000_000u64;
    let w = wasm_engine(WasmConfig {
        time: TimeLimit::Fuel { fuel_per_second },
        ..WasmConfig::default()
    })?;
    let req = ScriptRequest {
        source: Some("while (true) {}".into()),
        bindings: Some(serde_json::Map::new()),
        timeout_seconds: 2,
        ..ScriptRequest::default()
    };
    let mixed = ScriptRequest {
        source: Some(
            "var o = []; for (;;) { o.push({ k: 'v' + o.length }); if (o.length > 1000) o = []; }"
                .into(),
        ),
        bindings: Some(serde_json::Map::new()),
        timeout_seconds: 2,
        ..ScriptRequest::default()
    };
    for (name, r) in [("empty loop", &req), ("allocating loop", &mixed)] {
        let mut best = Duration::MAX;
        for _ in 0..3 {
            let t0 = Instant::now();
            let (res, stats) = w.execute_with_stats(r);
            let el = t0.elapsed();
            best = best.min(el);
            assert!(!res.success);
            let _ = stats;
        }
        let fps = (2 * fuel_per_second) as f64 / best.as_secs_f64();
        println!("{name:16} 2e9 fuel in {best:?} -> {:.2e} fuel/s", fps);
    }
    // Which bound fires first in the default fuel+epoch mode for a 1-second timeout.
    let default = wasm_engine(WasmConfig::default())?;
    for (name, r) in [("empty loop", &req), ("allocating loop", &mixed)] {
        let one = ScriptRequest {
            timeout_seconds: 1,
            ..(*r).clone()
        };
        let t0 = Instant::now();
        let (res, stats) = default.execute_with_stats(&one);
        println!(
            "default fuel+epoch, {name}, timeout 1 s: {:?} after {:?}, fuel used {:.2e} of {:.2e} -> {}",
            res.error_message.unwrap_or_default(),
            t0.elapsed(),
            stats.fuel_consumed as f64,
            kn_script_wasm::DEFAULT_FUEL_PER_SECOND as f64,
            if stats.fuel_consumed >= kn_script_wasm::DEFAULT_FUEL_PER_SECOND {
                "fuel"
            } else {
                "epoch"
            }
        );
    }
    Ok(())
}

/// Three representative invocations, many times each, per pool configuration: the number
/// the < 5 ms cold-start criterion is about.
fn coldstart(args: &[String]) -> Result<()> {
    let n: usize = args.first().and_then(|s| s.parse().ok()).unwrap_or(2000);
    let lines: Vec<Value> = (0..10)
        .map(|i| json!({ "sku": format!("SKU-{i}"), "qty": i + 1, "price": 9.99 + f64::from(i) }))
        .collect();
    let typical = ScriptRequest {
        source: Some(
            "var errors = [];\n\
             if (!record.name || record.name.length < 3) errors.push('name too short');\n\
             if (record.amount > 10000) errors.push('amount over limit');\n\
             var total = record.lines.reduce(function (s, l) { return s + l.qty * l.price; }, 0);\n\
             ({ valid: errors.length === 0, errors: errors, total: Math.round(total * 100) / 100,\n\
                label: record.name.toUpperCase() + ' #' + record.id, at: new Date().toISOString() })"
                .into(),
        ),
        bindings: json!({ "record": { "id": "r-1", "name": "Widget order", "amount": 1234.5,
                                      "lines": lines } })
        .as_object()
        .cloned(),
        ..ScriptRequest::default()
    };
    let corpus = corpus::load_corpus()?;
    let threshold = corpus
        .iter()
        .find(|c| c.id == "repo/marketing-doc/threshold")
        .map(corpus::to_request)
        .context("repo/marketing-doc/threshold")?;
    let trivial = ScriptRequest {
        source: Some("2 + 3".into()),
        bindings: Some(serde_json::Map::new()),
        ..ScriptRequest::default()
    };
    let scripts = [
        ("trivial", &trivial),
        ("repo-threshold", &threshold),
        ("typical-hook", &typical),
    ];
    let variants: [(&str, WasmConfig); 5] = [
        ("pool (madvise reset)", WasmConfig::default()),
        (
            "pool + keep 4 MiB resident",
            WasmConfig {
                keep_resident_bytes: 4 << 20,
                ..WasmConfig::default()
            },
        ),
        (
            "pool + keep resident + pagemap_scan",
            WasmConfig {
                keep_resident_bytes: 4 << 20,
                pagemap_scan: true,
                ..WasmConfig::default()
            },
        ),
        (
            "pool, epoch only, keep resident",
            WasmConfig {
                keep_resident_bytes: 4 << 20,
                time: TimeLimit::Epoch {
                    tick: Duration::from_millis(10),
                },
                ..WasmConfig::default()
            },
        ),
        (
            "on-demand (no pool)",
            WasmConfig {
                pool_slots: None,
                ..WasmConfig::default()
            },
        ),
    ];
    let mut report = serde_json::Map::new();
    for (label, cfg) in variants {
        let engine = wasm_engine(cfg)?;
        let mut row = serde_json::Map::new();
        for (name, req) in scripts {
            for _ in 0..50 {
                let _ = engine.execute_with_stats(req);
            }
            let mut total = Vec::with_capacity(n);
            let mut run = Vec::with_capacity(n);
            for _ in 0..n {
                let t0 = Instant::now();
                let (r, st) = engine.execute_with_stats(req);
                total.push(t0.elapsed().as_secs_f64() * 1e6);
                run.push(st.run.as_secs_f64() * 1e6);
                assert!(r.success, "{name}: {:?}", r.error_message);
            }
            row.insert(
                name.into(),
                json!({ "totalMicros": summary(total), "runMicros": summary(run) }),
            );
        }
        println!("{label}: {}", Value::Object(row.clone()));
        report.insert(label.into(), Value::Object(row));
    }
    // The rquickjs fallback on the same three scripts (fresh runtime + context each time).
    let q = QuickJsEngine::new(QuickJsConfig::default());
    let mut row = serde_json::Map::new();
    for (name, req) in scripts {
        let mut total = Vec::with_capacity(n);
        for _ in 0..n {
            let t0 = Instant::now();
            let r = q.execute(req);
            total.push(t0.elapsed().as_secs_f64() * 1e6);
            assert!(r.success);
        }
        row.insert(name.into(), json!({ "totalMicros": summary(total) }));
    }
    println!("rquickjs: {}", Value::Object(row.clone()));
    report.insert(
        "rquickjs (fresh runtime per call)".into(),
        Value::Object(row),
    );
    let out = spike_dir().join("results/coldstart.json");
    std::fs::write(&out, serde_json::to_string_pretty(&Value::Object(report))?)?;
    println!("-> {}", out.display());
    Ok(())
}

/// Cold start on the corpus's own scripts: every case `n` times (cases whose request is over
/// 1 MiB: `n / 100`, at least 3) after 3 warm-ups, per Wasm configuration, plus rquickjs.
/// Reports per-invocation totals and instantiation (which includes serializing the request),
/// per request-size bucket and per first tag, and the time to serialize each request.
fn coldstart_corpus(args: &[String]) -> Result<()> {
    let n: usize = args.first().and_then(|s| s.parse().ok()).unwrap_or(200);
    const BUCKETS: [(&str, usize); 3] = [
        ("request <= 64 KiB", 64 << 10),
        ("request 64 KiB - 1 MiB", 1 << 20),
        ("request > 1 MiB", usize::MAX),
    ];
    let bucket = |bytes: usize| BUCKETS.iter().position(|b| bytes <= b.1).unwrap_or(2);
    let mut cases = Vec::new();
    let mut serialize: Vec<Vec<f64>> = vec![Vec::new(); 3];
    for (f, _) in corpus::corpus_files()? {
        for c in corpus::load_cases(&f)? {
            if c.tags.iter().any(|t| t == "limit" || t == "slow") {
                continue;
            }
            let req = corpus::to_request(&c);
            let t0 = Instant::now();
            let bytes = kn_script_api::runner_request_json(&req).len();
            serialize[bucket(bytes)].push(t0.elapsed().as_secs_f64() * 1e6);
            let tag = c.tags.first().cloned().unwrap_or_default();
            cases.push((c.id, tag, bytes, req));
        }
    }
    let mut report = serde_json::Map::new();
    report.insert("cases".into(), json!(cases.len()));
    let mut sizes = serde_json::Map::new();
    for (i, (name, _)) in BUCKETS.iter().enumerate() {
        let b: Vec<f64> = cases
            .iter()
            .filter(|c| bucket(c.2) == i)
            .map(|c| c.2 as f64)
            .collect();
        sizes.insert(
            (*name).into(),
            json!({ "requestBytes": summary(b), "serializeMicros": summary(serialize[i].clone()) }),
        );
    }
    report.insert("buckets".into(), Value::Object(sizes));
    let iters = |bytes: usize| {
        if bytes > (1 << 20) {
            (n / 100).max(3)
        } else {
            n
        }
    };
    let variants: [(&str, WasmConfig); 2] = [
        ("pool (madvise reset), fuel+epoch", WasmConfig::default()),
        (
            "pool + keep 4 MiB resident, epoch only",
            WasmConfig {
                keep_resident_bytes: 4 << 20,
                time: TimeLimit::Epoch {
                    tick: Duration::from_millis(10),
                },
                ..WasmConfig::default()
            },
        ),
    ];
    for (label, cfg) in variants {
        let engine = wasm_engine(memory_overrides(cfg))?;
        let mut total: Vec<Vec<f64>> = vec![Vec::new(); 3];
        let mut inst: Vec<Vec<f64>> = vec![Vec::new(); 3];
        let mut by_tag: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        let mut worst_case_p99 = vec![(0.0f64, String::new()); 3];
        let mut failures = BTreeMap::<String, usize>::new();
        for (id, tag, bytes, req) in &cases {
            for _ in 0..3 {
                let _ = engine.execute_with_stats(req);
            }
            let b = bucket(*bytes);
            let mut mine = Vec::new();
            for _ in 0..iters(*bytes) {
                let t0 = Instant::now();
                let (r, st) = engine.execute_with_stats(req);
                let us = t0.elapsed().as_secs_f64() * 1e6;
                if !r.success {
                    *failures.entry(id.clone()).or_default() += 1;
                }
                total[b].push(us);
                inst[b].push(st.instantiate.as_secs_f64() * 1e6);
                by_tag.entry(tag.clone()).or_default().push(us);
                mine.push(us);
            }
            mine.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let p99 = percentile(&mine, 0.99);
            if p99 > worst_case_p99[b].0 {
                worst_case_p99[b] = (p99, id.clone());
            }
        }
        let mut row = serde_json::Map::new();
        for (i, (name, _)) in BUCKETS.iter().enumerate() {
            row.insert(
                (*name).into(),
                json!({ "invocationMicros": summary(total[i].clone()),
                        "instantiateMicros": summary(inst[i].clone()),
                        "worstCaseP99Micros": worst_case_p99[i].0, "worstCase": worst_case_p99[i].1 }),
            );
        }
        row.insert(
            "byTagInvocationMicros".into(),
            Value::Object(by_tag.into_iter().map(|(k, v)| (k, summary(v))).collect()),
        );
        row.insert("failedInvocationsByCase".into(), json!(failures));
        println!("{label}: {}", Value::Object(row.clone()));
        report.insert(label.into(), Value::Object(row));
    }
    let q = QuickJsEngine::new(quickjs_overrides(QuickJsConfig::default()));
    let mut total: Vec<Vec<f64>> = vec![Vec::new(); 3];
    for (_, _, bytes, req) in &cases {
        for _ in 0..iters(*bytes) {
            let t0 = Instant::now();
            let _ = q.execute(req);
            total[bucket(*bytes)].push(t0.elapsed().as_secs_f64() * 1e6);
        }
    }
    let row: serde_json::Map<String, Value> = BUCKETS
        .iter()
        .enumerate()
        .map(|(i, (name, _))| ((*name).to_owned(), summary(total[i].clone())))
        .collect();
    println!("rquickjs: {}", Value::Object(row.clone()));
    report.insert(
        "rquickjs (fresh runtime per call)".into(),
        Value::Object(row),
    );
    let out = corpus::results_dir().join("coldstart-corpus.json");
    std::fs::create_dir_all(corpus::results_dir())?;
    std::fs::write(&out, serde_json::to_string_pretty(&Value::Object(report))?)?;
    println!("-> {}", out.display());
    Ok(())
}

/// Math.random must differ between instances that share one pre-initialized snapshot.
fn random_check() -> Result<()> {
    let engine = Arc::new(wasm_engine(WasmConfig::default())?);
    let req = ScriptRequest {
        source: Some("Math.random() + ',' + Math.random()".into()),
        bindings: Some(serde_json::Map::new()),
        ..ScriptRequest::default()
    };
    let hs: Vec<_> = (0..8)
        .map(|_| {
            let (e, r) = (Arc::clone(&engine), req.clone());
            std::thread::spawn(move || {
                (0..1000)
                    .map(|_| e.execute(&r).output.to_string())
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let mut all = Vec::new();
    for h in hs {
        all.extend(h.join().unwrap_or_default());
    }
    let n = all.len();
    all.sort();
    all.dedup();
    println!(
        "Math.random pairs: {n} invocations on 8 threads, {} distinct",
        all.len()
    );
    Ok(())
}

fn rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse().ok()))
        })
        .unwrap_or(0)
}

/// Resident memory with N instances live at once: N threads run the same script in a loop
/// for a second while the main thread samples VmRSS. Per instance = slope between N values.
fn memory() -> Result<()> {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let corpus = corpus::load_corpus()?;
    let req = corpus
        .iter()
        .find(|c| c.id == "repo/marketing-doc/threshold")
        .map(corpus::to_request)
        .context("case")?;
    let mut report = serde_json::Map::new();
    for keep in [0usize, 4 << 20] {
        let engine = Arc::new(wasm_engine(WasmConfig {
            keep_resident_bytes: keep,
            pool_slots: Some(64),
            ..WasmConfig::default()
        })?);
        let _ = engine.execute(&req);
        let base = rss_kib();
        let mut rows = Vec::new();
        for threads in [1usize, 8, 32, 60] {
            let stop = Arc::new(AtomicBool::new(false));
            let done = Arc::new(AtomicUsize::new(0));
            let hs: Vec<_> = (0..threads)
                .map(|_| {
                    let (e, r, st, d) = (
                        Arc::clone(&engine),
                        req.clone(),
                        Arc::clone(&stop),
                        Arc::clone(&done),
                    );
                    std::thread::spawn(move || {
                        while !st.load(Ordering::Relaxed) {
                            let _ = e.execute(&r);
                            d.fetch_add(1, Ordering::Relaxed);
                        }
                    })
                })
                .collect();
            let mut peak = 0;
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_millis(1500) {
                peak = peak.max(rss_kib());
                std::thread::sleep(Duration::from_millis(3));
            }
            stop.store(true, Ordering::Relaxed);
            for h in hs {
                let _ = h.join();
            }
            let after = rss_kib();
            println!(
                "keep_resident={keep} threads={threads}: peak RSS {peak} KiB (base {base}, after {after}), {} inv",
                done.load(Ordering::Relaxed)
            );
            rows.push(
                json!({ "threads": threads, "peakRssKiB": peak, "baseRssKiB": base,
                              "afterRssKiB": after, "invocations": done.load(Ordering::Relaxed) }),
            );
        }
        report.insert(format!("keepResident={keep}"), Value::Array(rows));
    }
    let out = spike_dir().join("results/memory.json");
    std::fs::write(&out, serde_json::to_string_pretty(&Value::Object(report))?)?;
    println!("-> {}", out.display());
    Ok(())
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn summary(mut v: Vec<f64>) -> Value {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    json!({
        "n": v.len(),
        "p50": percentile(&v, 0.50),
        "p90": percentile(&v, 0.90),
        "p99": percentile(&v, 0.99),
        "max": v.last().copied().unwrap_or(f64::NAN),
    })
}

fn bench(args: &[String]) -> Result<()> {
    let iterations: usize = args.first().and_then(|s| s.parse().ok()).unwrap_or(30);
    let threads: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(6);
    let corpus = corpus::load_corpus()?;
    let cases: Vec<_> = corpus
        .iter()
        .filter(|c| !c.tags.iter().any(|t| t == "limit" || t == "slow"))
        .map(corpus::to_request)
        .collect();
    let mut report = serde_json::Map::new();
    report.insert("cases".into(), json!(cases.len()));
    report.insert("iterationsPerCase".into(), json!(iterations));

    // --- Wasm, per time-limit mode -------------------------------------------------------------
    let modes: [(&str, TimeLimit); 4] = [
        ("fuel+epoch", WasmConfig::default().time),
        (
            "fuel",
            TimeLimit::Fuel {
                fuel_per_second: kn_script_wasm::DEFAULT_FUEL_PER_SECOND,
            },
        ),
        (
            "epoch",
            TimeLimit::Epoch {
                tick: Duration::from_millis(10),
            },
        ),
        ("on-demand alloc, fuel+epoch", WasmConfig::default().time),
    ];
    for (i, (label, time)) in modes.iter().enumerate() {
        let cfg = WasmConfig {
            time: *time,
            pool_slots: if i == 3 { None } else { Some(64) },
            ..WasmConfig::default()
        };
        let engine = wasm_engine(cfg)?;
        if i == 0 {
            report.insert(
                "wasmCompileMs".into(),
                json!(engine.compile_time.as_secs_f64() * 1e3),
            );
            report.insert(
                "wasmInitialMemoryBytes".into(),
                json!(engine.initial_memory_bytes),
            );
        }
        for r in &cases {
            let _ = engine.execute_with_stats(r);
        }
        let mut total = Vec::new();
        let mut inst = Vec::new();
        let mut peak = Vec::new();
        let mut fuel = Vec::new();
        let mut trivial = Vec::new();
        let t_all = Instant::now();
        for _ in 0..iterations {
            for r in &cases {
                let t0 = Instant::now();
                let (_res, st) = engine.execute_with_stats(r);
                let us = t0.elapsed().as_secs_f64() * 1e6;
                total.push(us);
                inst.push(st.instantiate.as_secs_f64() * 1e6);
                peak.push(st.peak_memory_bytes as f64);
                fuel.push(st.fuel_consumed as f64);
                if r.source.as_deref() == Some("2 + 3") {
                    trivial.push(us);
                }
            }
        }
        let wall = t_all.elapsed().as_secs_f64();
        report.insert(
            format!("wasm[{label}]"),
            json!({
                "invocationMicros": summary(total.clone()),
                "instantiateMicros": summary(inst),
                "trivialScriptMicros": summary(trivial),
                "peakLinearMemoryBytes": summary(peak),
                "fuelPerInvocation": summary(fuel),
                "singleThreadInvocationsPerSec": total.len() as f64 / wall,
            }),
        );
        if i == 0 {
            let engine = Arc::new(engine);
            let t0 = Instant::now();
            let per_thread = iterations.max(3);
            let mut handles = Vec::new();
            for _ in 0..threads {
                let e = Arc::clone(&engine);
                let cs = cases.clone();
                handles.push(std::thread::spawn(move || {
                    let mut n = 0usize;
                    for _ in 0..per_thread {
                        for r in &cs {
                            let _ = e.execute(r);
                            n += 1;
                        }
                    }
                    n
                }));
            }
            let mut n = 0usize;
            for h in handles {
                n += h.join().unwrap_or(0);
            }
            let secs = t0.elapsed().as_secs_f64();
            report.insert(
                "wasmThroughput".into(),
                json!({ "threads": threads, "invocations": n, "seconds": secs,
                        "invocationsPerSec": n as f64 / secs }),
            );
        }
    }

    // --- rquickjs fallback ------------------------------------------------------------------
    let q = QuickJsEngine::new(QuickJsConfig::default());
    let mut cold = Vec::new();
    let mut prep = Vec::new();
    let mut warm = Vec::new();
    let mut trivial = Vec::new();
    for r in &cases {
        let _ = q.execute(r);
    }
    let t_all = Instant::now();
    for _ in 0..iterations {
        for r in &cases {
            let t0 = Instant::now();
            let p = q.prepare().map_err(anyhow::Error::msg)?;
            let tp = t0.elapsed();
            let t1 = Instant::now();
            let _ = q.run_prepared(p, r, t1);
            let tr = t1.elapsed();
            cold.push((tp + tr).as_secs_f64() * 1e6);
            prep.push(tp.as_secs_f64() * 1e6);
            warm.push(tr.as_secs_f64() * 1e6);
            if r.source.as_deref() == Some("2 + 3") {
                trivial.push((tp + tr).as_secs_f64() * 1e6);
            }
        }
    }
    let wall = t_all.elapsed().as_secs_f64();
    report.insert(
        "rquickjs".into(),
        json!({
            "coldInvocationMicros": summary(cold.clone()),
            "prepareMicros": summary(prep),
            "runOnPreparedMicros": summary(warm),
            "trivialScriptColdMicros": summary(trivial),
            "singleThreadInvocationsPerSec": cold.len() as f64 / wall,
        }),
    );

    let out = corpus::results_dir().join("bench.json");
    std::fs::write(
        &out,
        serde_json::to_string_pretty(&Value::Object(report.clone()))?,
    )?;
    println!("{}", serde_json::to_string_pretty(&Value::Object(report))?);
    println!("-> {}", out.display());
    Ok(())
}
