//! Loads the corpus and the GraalVM oracle, runs the corpus on both back ends and writes the
//! comparison.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::time::Instant;

use anyhow::{Context, Result};
use kn_script_api::{ScriptBackend, ScriptRequest, ScriptResult, from_str_deep};
use kn_script_quickjs::{QuickJsConfig, QuickJsEngine};
use kn_script_wasm::WasmConfig;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::compare::{Verdict, compare, json_eq};
use crate::{spike_dir, wasm_engine};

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

pub fn load_corpus() -> Result<Vec<Case>> {
    let p = spike_dir().join("corpus/corpus.json");
    let doc: Value =
        serde_json::from_slice(&std::fs::read(&p).with_context(|| p.display().to_string())?)?;
    Ok(serde_json::from_value(doc["cases"].clone())?)
}

pub fn load_oracle() -> Result<HashMap<String, OracleRow>> {
    let mut out = HashMap::new();
    let mut files = vec![spike_dir().join("oracle/expected.json")];
    // limits/: one JVM per limit case (a heap blow-up poisons the JVM); extra/: later additions.
    for dir in ["oracle/limits", "oracle/extra"] {
        if let Ok(rd) = std::fs::read_dir(spike_dir().join(dir)) {
            let mut extra: Vec<_> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
            extra.sort();
            files.extend(extra);
        }
    }
    for f in files {
        let bytes = std::fs::read(&f).with_context(|| f.display().to_string())?;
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
    let corpus = load_corpus()?;
    let oracle = load_oracle()?;
    let wasm = wasm_engine(WasmConfig::default())?;
    let qjs = QuickJsEngine::new(QuickJsConfig::default());
    let backends: [(&str, &dyn ScriptBackend); 2] = [("wasm", &wasm), ("rquickjs", &qjs)];

    let mut assertion_failures = Vec::new();
    for c in &corpus {
        if let Some(o) = oracle.get(&c.id)
            && let Some(f) = check_assertion(c, o)
        {
            assertion_failures.push(format!("{}: {f}", c.id));
        }
    }

    let mut md = String::new();
    let _ = writeln!(
        md,
        "# Corpus divergences (generated by `kn-script-spike corpus`)\n"
    );
    let _ = writeln!(
        md,
        "Corpus: {} cases. Oracle: GraalVmScriptExecutor at ef88109 (GraalVM polyglot 25.0.5).\n",
        corpus.len()
    );
    if assertion_failures.is_empty() {
        let _ = writeln!(
            md,
            "Oracle satisfies every assertion stated by the Java tests.\n"
        );
    } else {
        let _ = writeln!(md, "Oracle assertion failures: {assertion_failures:?}\n");
    }

    for (label, backend) in backends {
        let mut rows = Vec::new();
        let mut by_tag: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
        let mut totals: BTreeMap<String, usize> = BTreeMap::new();
        let mut lines = Vec::new();
        let t0 = Instant::now();
        for c in &corpus {
            let Some(o) = oracle.get(&c.id) else {
                continue;
            };
            let ours = backend.execute(&to_request(c));
            let verdict = compare(o.success, &o.output(), o.error_message.as_deref(), &ours);
            let v = serde_json::to_value(&verdict)?
                .as_str()
                .unwrap_or("")
                .to_owned();
            *totals.entry(v.clone()).or_default() += 1;
            let tag = c
                .tags
                .first()
                .cloned()
                .unwrap_or_else(|| c.id.split('/').next().unwrap_or("").to_owned());
            *by_tag
                .entry(tag.clone())
                .or_default()
                .entry(v.clone())
                .or_default() += 1;
            if verdict != Verdict::Match {
                lines.push(format!(
                    "| `{}` | {} | `{}` | `{}` |",
                    c.id,
                    v,
                    cell(&render_oracle(o), 90),
                    cell(&render(&ours), 90)
                ));
            }
            rows.push(json!({
                "id": c.id, "tags": c.tags, "consumer": c.consumer, "origin": c.origin, "note": c.note,
                "verdict": verdict,
                "oracle": { "success": o.success, "output": o.output(), "errorMessage": o.error_message },
                "ours": ours,
            }));
        }
        let elapsed = t0.elapsed();
        let out = spike_dir().join(format!("results/corpus-{label}.json"));
        std::fs::write(
            &out,
            serde_json::to_string_pretty(&json!({
                "backend": backend.name(), "cases": rows.len(), "totals": totals, "byTag": by_tag,
                "results": rows,
            }))?,
        )?;
        println!("{label:9} {} cases in {elapsed:?}: {totals:?}", rows.len());
        for (t, m) in &by_tag {
            println!("    {t:12} {m:?}");
        }
        let _ = writeln!(md, "## {} ({})\n", backend.name(), label);
        let _ = writeln!(md, "Totals: {totals:?}\n");
        let _ = writeln!(
            md,
            "| case | verdict | GraalVM | {label} |\n|---|---|---|---|"
        );
        for l in lines {
            let _ = writeln!(md, "{l}");
        }
        let _ = writeln!(md);
    }
    let p = spike_dir().join("results/divergences.md");
    std::fs::write(&p, md)?;
    if !assertion_failures.is_empty() {
        println!("oracle assertion failures: {assertion_failures:#?}");
    }
    println!("-> {}", p.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::lone_surrogates_to_replacement as fix;

    #[test]
    fn only_lone_surrogate_escapes_are_replaced() {
        assert_eq!(fix(r#""a\uD800b""#), r#""a\uFFFDb""#);
        assert_eq!(fix(r#""\uD83D\uDE00""#), r#""\uD83D\uDE00""#);
        assert_eq!(fix(r#""\uDC00""#), r#""\uFFFD""#);
        assert_eq!(fix(r#""\\uD800""#), r#""\\uD800""#);
        assert_eq!(fix(r#""\u0041""#), r#""\u0041""#);
    }
}
