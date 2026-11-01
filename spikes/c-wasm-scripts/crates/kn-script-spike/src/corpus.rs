//! Loads the corpus and the GraalVM oracle, runs the corpus on both back ends and writes the
//! comparison.
//!
//! By default the corpus is the tracked synthetic one (`corpus/corpus.json`, `oracle/`,
//! `results/`). With `KN_SPIKE_DATA=<dir>` (relative to the spike dir, e.g. `prod`) the corpus is
//! every `<dir>/corpus/*.json`, each checked against `<dir>/oracle/<same name>`, and results go to
//! `<dir>/results/`. That keeps data that must not be committed (the prod-clone corpus) out of the
//! tracked files; `prod/` is gitignored.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context, Result};
use kn_script_api::{ScriptBackend, ScriptRequest, ScriptResult, from_str_deep};
use kn_script_quickjs::{QuickJsConfig, QuickJsEngine};
use kn_script_wasm::WasmConfig;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::compare::{Verdict, compare, json_eq};
use crate::{memory_overrides, quickjs_overrides, spike_dir, wasm_engine};

#[derive(Debug, Clone, Deserialize)]
pub struct Case {
    pub id: String,
    pub origin: String,
    pub consumer: String,
    pub source: Option<String>,
    pub bindings: Option<Value>,
    #[serde(rename = "timeoutSeconds", default)]
    pub timeout_seconds: u32,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(rename = "assert", default)]
    pub assertion: Option<Value>,
    #[serde(default)]
    pub note: Option<String>,
    /// JSON Pointers into the output (`*` matches every array element or object member) whose
    /// values are replaced before comparing: values that differ on every call, such as a
    /// timestamp built from `Date.now()`.
    #[serde(default)]
    pub mask: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OracleRow {
    pub id: String,
    pub success: bool,
    #[serde(rename = "outputJson")]
    pub output_json: String,
    #[serde(rename = "errorMessage")]
    pub error_message: Option<String>,
    #[serde(rename = "executionTimeMs")]
    pub execution_time_ms: u64,
}

impl OracleRow {
    pub fn output(&self) -> Value {
        from_str_deep(&self.output_json)
            .unwrap_or_else(|_| json!({ "$unparseable": self.output_json }))
    }
}

/// `KN_SPIKE_DATA`, resolved against the spike dir; `None` for the tracked synthetic corpus.
pub fn data_dir() -> Option<PathBuf> {
    std::env::var("KN_SPIKE_DATA")
        .ok()
        .filter(|s| !s.is_empty())
        .map(|s| spike_dir().join(s))
}

pub fn results_dir() -> PathBuf {
    data_dir().map_or_else(|| spike_dir().join("results"), |d| d.join("results"))
}

/// Corpus files, each with the oracle files that hold its expected results.
pub fn corpus_files() -> Result<Vec<(PathBuf, Vec<PathBuf>)>> {
    let Some(dir) = data_dir() else {
        let mut oracle = vec![spike_dir().join("oracle/expected.json")];
        // limits/: one JVM per limit case (a heap blow-up poisons the JVM); extra/: later additions.
        for d in ["oracle/limits", "oracle/extra"] {
            if let Ok(rd) = std::fs::read_dir(spike_dir().join(d)) {
                let mut extra: Vec<_> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
                extra.sort();
                oracle.extend(extra);
            }
        }
        return Ok(vec![(spike_dir().join("corpus/corpus.json"), oracle)]);
    };
    let corpus_dir = dir.join("corpus");
    let mut files: Vec<_> = std::fs::read_dir(&corpus_dir)
        .with_context(|| corpus_dir.display().to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    Ok(files
        .into_iter()
        .map(|f| {
            let oracle = dir.join("oracle").join(f.file_name().unwrap_or_default());
            (f, vec![oracle])
        })
        .collect())
}

pub fn load_cases(p: &std::path::Path) -> Result<Vec<Case>> {
    let doc: Value =
        serde_json::from_slice(&std::fs::read(p).with_context(|| p.display().to_string())?)?;
    Ok(serde_json::from_value(doc["cases"].clone())?)
}

pub fn load_corpus() -> Result<Vec<Case>> {
    let mut out = Vec::new();
    for (f, _) in corpus_files()? {
        out.extend(load_cases(&f)?);
    }
    Ok(out)
}

pub fn load_oracle() -> Result<HashMap<String, OracleRow>> {
    let mut files = Vec::new();
    for (_, o) in corpus_files()? {
        files.extend(o);
    }
    load_oracle_files(&files)
}

pub fn load_oracle_files(files: &[PathBuf]) -> Result<HashMap<String, OracleRow>> {
    let mut out = HashMap::new();
    for f in files {
        let bytes = std::fs::read(f).with_context(|| f.display().to_string())?;
        // Jackson escapes a lone surrogate as \uD800, which serde_json rejects; the platform
        // would have to send it as U+FFFD (UTF-8 cannot carry it), so compare on that.
        let text = lone_surrogates_to_replacement(&String::from_utf8_lossy(&bytes));
        let doc: Value = from_str_deep(&text).with_context(|| f.display().to_string())?;
        for r in doc["results"].as_array().cloned().unwrap_or_default() {
            let row: OracleRow = serde_json::from_value(r)?;
            out.insert(row.id.clone(), row);
        }
    }
    Ok(out)
}

fn hex4(b: &[u8]) -> Option<u16> {
    let s = std::str::from_utf8(b.get(..4)?).ok()?;
    u16::from_str_radix(s, 16).ok()
}

/// Rewrites `\uD800`-style escapes that are not part of a surrogate pair to `\uFFFD`.
fn lone_surrogates_to_replacement(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut last = 0;
    while i < b.len() {
        if b[i] != b'\\' {
            i += 1;
            continue;
        }
        if b.get(i + 1) != Some(&b'u') {
            i += 2;
            continue;
        }
        let Some(cu) = hex4(&b[i + 2..]) else {
            i += 2;
            continue;
        };
        let pair_low = |j: usize| {
            b.get(j) == Some(&b'\\')
                && b.get(j + 1) == Some(&b'u')
                && hex4(&b[(j + 2).min(b.len())..]).is_some_and(|c| (0xDC00..0xE000).contains(&c))
        };
        if (0xD800..0xDC00).contains(&cu) && pair_low(i + 6) {
            i += 12;
        } else if (0xD800..0xE000).contains(&cu) {
            out.push_str(&text[last..i]);
            out.push_str("\\uFFFD");
            i += 6;
            last = i;
        } else {
            i += 6;
        }
    }
    out.push_str(&text[last..]);
    out
}

/// What Kelta Next hands a script for a JDBC-typed value: its JSON:API wire form, with
/// DATETIME values (today a `java.time.Instant`, which GraalJS shows as a `Date`) listed as
/// pointers so the runner rebuilds them as `Date` objects.
fn to_wire(v: &Value, pointer: &str, dates: &mut Vec<String>) -> Value {
    match v {
        Value::Object(m) if m.contains_key("$java") => {
            let s = m.get("v").and_then(Value::as_str).unwrap_or("");
            match m.get("$java").and_then(Value::as_str).unwrap_or("") {
                "BigDecimal" | "Double" => s
                    .parse::<f64>()
                    .ok()
                    .and_then(serde_json::Number::from_f64)
                    .map(Value::Number)
                    .unwrap_or(Value::Null),
                "Long" => s.parse::<i64>().map(Value::from).unwrap_or(Value::Null),
                "Instant" => {
                    dates.push(pointer.to_owned());
                    Value::String(s.to_owned())
                }
                _ => Value::String(s.to_owned()), // SqlDate, LocalDate, UUID
            }
        }
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, v)| {
                    let p = format!("{pointer}/{}", k.replace('~', "~0").replace('/', "~1"));
                    (k.clone(), to_wire(v, &p, dates))
                })
                .collect(),
        ),
        Value::Array(a) => Value::Array(
            a.iter()
                .enumerate()
                .map(|(i, v)| to_wire(v, &format!("{pointer}/{i}"), dates))
                .collect(),
        ),
        other => other.clone(),
    }
}

pub fn to_request(c: &Case) -> ScriptRequest {
    let mut date_paths = Vec::new();
    let bindings = c
        .bindings
        .as_ref()
        .and_then(|b| to_wire(b, "", &mut date_paths).as_object().cloned());
    ScriptRequest {
        source: c.source.clone(),
        bindings,
        timeout_seconds: c.timeout_seconds,
        date_paths,
    }
}

/// Replaces the value at every pointer in `patterns` (`*` = each element/member) with a marker.
pub fn apply_mask(v: &mut Value, patterns: &[String]) {
    fn walk(v: &mut Value, parts: &[&str]) {
        let Some((head, rest)) = parts.split_first() else {
            *v = Value::String("<masked>".into());
            return;
        };
        match v {
            Value::Object(m) if *head == "*" => m.values_mut().for_each(|x| walk(x, rest)),
            Value::Array(a) if *head == "*" => a.iter_mut().for_each(|x| walk(x, rest)),
            Value::Object(m) => {
                if let Some(x) = m.get_mut(&head.replace("~1", "/").replace("~0", "~")) {
                    walk(x, rest);
                }
            }
            Value::Array(a) => {
                if let Some(x) = head.parse::<usize>().ok().and_then(|i| a.get_mut(i)) {
                    walk(x, rest);
                }
            }
            _ => {}
        }
    }
    for p in patterns {
        let parts: Vec<&str> = p.split('/').skip(1).collect();
        walk(v, &parts);
    }
}

fn check_assertion(c: &Case, o: &OracleRow) -> Option<String> {
    let a = c.assertion.as_ref()?;
    let want_success = a.get("success").and_then(Value::as_bool).unwrap_or(true);
    if o.success != want_success {
        return Some(format!("success={} expected {}", o.success, want_success));
    }
    if let Some(r) = a.get("result") {
        let got = o.output().get("result").cloned().unwrap_or(Value::Null);
        if !json_eq(&got, r) {
            return Some(format!("result {got} expected {r}"));
        }
    }
    if let Some(s) = a.get("errorContains").and_then(Value::as_str)
        && !o.error_message.as_deref().unwrap_or("").contains(s)
    {
        return Some(format!(
            "error {:?} does not contain {s:?}",
            o.error_message
        ));
    }
    None
}

fn render(r: &ScriptResult) -> String {
    if r.success {
        r.output
            .get("result")
            .map(Value::to_string)
            .unwrap_or_default()
    } else {
        format!("ERR {}", r.error_message.as_deref().unwrap_or(""))
    }
}

fn render_oracle(o: &OracleRow) -> String {
    if o.success {
        o.output()
            .get("result")
            .map(Value::to_string)
            .unwrap_or_default()
    } else {
        format!("ERR {}", o.error_message.as_deref().unwrap_or(""))
    }
}

fn cell(s: &str, max: usize) -> String {
    let t: String = s.chars().take(max).collect();
    let t = if s.chars().count() > max {
        format!("{t}…")
    } else {
        t
    };
    t.replace('|', "\\|").replace('\n', "\\n")
}

pub fn run_corpus(_args: &[String]) -> Result<()> {
    let files = corpus_files()?;
    let wasm = wasm_engine(memory_overrides(WasmConfig::default()))?;
    let qjs = QuickJsEngine::new(quickjs_overrides(QuickJsConfig::default()));
    let backends: [(&str, &dyn ScriptBackend); 2] = [("wasm", &wasm), ("rquickjs", &qjs)];
    // With KN_SPIKE_DATA the outputs can be megabytes: keep them in the rows only on a mismatch.
    let slim = data_dir().is_some();

    struct Acc {
        rows: Vec<Value>,
        by_tag: BTreeMap<String, BTreeMap<String, usize>>,
        totals: BTreeMap<String, usize>,
        lines: Vec<String>,
        elapsed: std::time::Duration,
    }
    let mut acc: Vec<Acc> = backends
        .iter()
        .map(|_| Acc {
            rows: Vec::new(),
            by_tag: BTreeMap::new(),
            totals: BTreeMap::new(),
            lines: Vec::new(),
            elapsed: std::time::Duration::ZERO,
        })
        .collect();
    let mut assertion_failures = Vec::new();
    let mut case_count = 0usize;
    let mut missing_oracle = Vec::new();

    for (corpus_file, oracle_files) in &files {
        let corpus = load_cases(corpus_file)?;
        let oracle = load_oracle_files(oracle_files)?;
        case_count += corpus.len();
        for c in &corpus {
            if let Some(o) = oracle.get(&c.id)
                && let Some(f) = check_assertion(c, o)
            {
                assertion_failures.push(format!("{}: {f}", c.id));
            }
        }
        for (bi, (label, backend)) in backends.iter().enumerate() {
            let a = &mut acc[bi];
            let t0 = Instant::now();
            for c in &corpus {
                let Some(o) = oracle.get(&c.id) else {
                    if bi == 0 {
                        missing_oracle.push(c.id.clone());
                    }
                    continue;
                };
                let req = to_request(c);
                let (ours, peak) = if *label == "wasm" {
                    let (r, st) = wasm.execute_with_stats(&req);
                    (r, Some(st.peak_memory_bytes))
                } else {
                    (backend.execute(&req), None)
                };
                let mut oracle_out = o.output();
                let mut ours_cmp = ours.clone();
                if !c.mask.is_empty() {
                    apply_mask(&mut oracle_out, &c.mask);
                    apply_mask(&mut ours_cmp.output, &c.mask);
                }
                let verdict = compare(
                    o.success,
                    &oracle_out,
                    o.error_message.as_deref(),
                    &ours_cmp,
                );
                let v = serde_json::to_value(&verdict)?
                    .as_str()
                    .unwrap_or("")
                    .to_owned();
                *a.totals.entry(v.clone()).or_default() += 1;
                let tag = c
                    .tags
                    .first()
                    .cloned()
                    .unwrap_or_else(|| c.id.split('/').next().unwrap_or("").to_owned());
                *a.by_tag
                    .entry(tag.clone())
                    .or_default()
                    .entry(v.clone())
                    .or_default() += 1;
                if verdict != Verdict::Match {
                    a.lines.push(format!(
                        "| `{}` | {} | `{}` | `{}` |",
                        c.id,
                        v,
                        cell(&render_oracle(o), 90),
                        cell(&render(&ours), 90)
                    ));
                }
                let keep_outputs = !slim || verdict != Verdict::Match;
                let output_bytes = ours.output.to_string().len();
                a.rows.push(json!({
                    "id": c.id, "tags": c.tags, "consumer": c.consumer, "origin": c.origin, "note": c.note,
                    "verdict": verdict,
                    "masked": !c.mask.is_empty(),
                    "oracleMs": o.execution_time_ms,
                    "oursMs": ours.execution_time_ms,
                    "peakLinearMemoryBytes": peak,
                    "outputBytes": output_bytes,
                    "oracle": if keep_outputs {
                        json!({ "success": o.success, "output": o.output(), "errorMessage": o.error_message })
                    } else {
                        json!({ "success": o.success, "errorMessage": o.error_message })
                    },
                    "ours": if keep_outputs { serde_json::to_value(&ours)? } else {
                        json!({ "success": ours.success, "error_message": ours.error_message,
                                "execution_time_ms": ours.execution_time_ms })
                    },
                }));
            }
            a.elapsed += t0.elapsed();
        }
    }

    let reference = if slim { "f10ce99 (prod)" } else { "ef88109" };
    let mut md = String::new();
    let _ = writeln!(
        md,
        "# Corpus divergences (generated by `kn-script-spike corpus`)\n"
    );
    let _ = writeln!(
        md,
        "Corpus: {case_count} cases. Oracle: GraalVmScriptExecutor at {reference} (GraalVM polyglot 25.0.5).\n",
    );
    if !missing_oracle.is_empty() {
        let _ = writeln!(
            md,
            "Cases without an oracle row (skipped): {missing_oracle:?}\n"
        );
    }
    if assertion_failures.is_empty() {
        let _ = writeln!(
            md,
            "Oracle satisfies every assertion stated by the Java tests.\n"
        );
    } else {
        let _ = writeln!(md, "Oracle assertion failures: {assertion_failures:?}\n");
    }
    let out_dir = results_dir();
    std::fs::create_dir_all(&out_dir)?;
    for ((label, backend), a) in backends.iter().zip(acc) {
        let out = out_dir.join(format!("corpus-{label}.json"));
        std::fs::write(
            &out,
            serde_json::to_string_pretty(&json!({
                "backend": backend.name(), "cases": a.rows.len(), "totals": a.totals, "byTag": a.by_tag,
                "results": a.rows,
            }))?,
        )?;
        println!(
            "{label:9} {} cases in {:?}: {:?}",
            a.rows.len(),
            a.elapsed,
            a.totals
        );
        for (t, m) in &a.by_tag {
            println!("    {t:12} {m:?}");
        }
        let _ = writeln!(md, "## {} ({})\n", backend.name(), label);
        let _ = writeln!(md, "Totals: {:?}\n", a.totals);
        let _ = writeln!(
            md,
            "| case | verdict | GraalVM | {label} |\n|---|---|---|---|"
        );
        for l in a.lines {
            let _ = writeln!(md, "{l}");
        }
        let _ = writeln!(md);
    }
    let p = out_dir.join("divergences.md");
    std::fs::write(&p, md)?;
    if !assertion_failures.is_empty() {
        println!("oracle assertion failures: {assertion_failures:#?}");
    }
    println!("-> {}", p.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::apply_mask;
    use super::lone_surrogates_to_replacement as fix;
    use serde_json::json;

    #[test]
    fn mask_replaces_pointers_with_wildcards() {
        let mut v = json!({"result": {"iso": "x", "items": [{"t": 1, "k": 2}, {"t": 3}]}});
        apply_mask(
            &mut v,
            &[
                "/result/iso".into(),
                "/result/items/*/t".into(),
                "/nope/x".into(),
            ],
        );
        assert_eq!(
            v,
            json!({"result": {"iso": "<masked>", "items": [{"t": "<masked>", "k": 2}, {"t": "<masked>"}]}})
        );
    }

    #[test]
    fn only_lone_surrogate_escapes_are_replaced() {
        assert_eq!(fix(r#""a\uD800b""#), r#""a\uFFFDb""#);
        assert_eq!(fix(r#""\uD83D\uDE00""#), r#""\uD83D\uDE00""#);
        assert_eq!(fix(r#""\uDC00""#), r#""\uFFFD""#);
        assert_eq!(fix(r#""\\uD800""#), r#""\\uD800""#);
        assert_eq!(fix(r#""\u0041""#), r#""\u0041""#);
    }
}
