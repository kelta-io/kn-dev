//! Per-operation cost breakdown of the native VM (where the hot-path nanoseconds go).
use std::collections::HashMap;
use std::hint::black_box;
use std::time::Instant;

use kn_formula::{Env, FormulaEvaluator, NoHost, Value};

fn main() {
    let ev = FormulaEvaluator::default();
    let env = Env::epoch_utc();
    let mut typed: HashMap<String, Value> = HashMap::new();
    typed.insert("amount".into(), Value::Number("1234.5".parse().unwrap()));
    typed.insert("fee".into(), Value::number(10));
    typed.insert("discount".into(), Value::number(5));
    typed.insert("name".into(), Value::text("Acme"));
    let json: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(r#"{"amount":1234.5,"fee":10,"discount":5,"name":"Acme"}"#).unwrap();
    for e in [
        "1",
        "true",
        "amount",
        "fee",
        "name",
        "1 + 1",
        "fee + discount",
        "amount * 1.21",
        "amount * 1.21 + fee - discount",
        "1.5 * 1.21",
        "10 * 3",
    ] {
        let p = ev.compile(e).unwrap();
        let n = 2_000_000;
        let s = Instant::now();
        for _ in 0..n {
            black_box(ev.run(&p, black_box(&typed), &env, &NoHost).unwrap());
        }
        let t = s.elapsed().as_nanos() as f64 / n as f64;
        let s = Instant::now();
        for _ in 0..n {
            black_box(ev.run(&p, black_box(&json), &env, &NoHost).unwrap());
        }
        let j = s.elapsed().as_nanos() as f64 / n as f64;
        println!("{e:<32} typed {t:>6.0} ns   json {j:>6.0} ns");
    }
}
