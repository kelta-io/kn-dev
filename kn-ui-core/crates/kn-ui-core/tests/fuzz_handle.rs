//! R62's fuzzing of `UiCore::handle` (kn-dev spec p2/46): every render fixture replayed with its
//! inputs mutated, by a seeded generator so a failure names its seed and replays. A mutation drops
//! a member, swaps a value for one of another JSON type, empties a container, or truncates an
//! array, at a random depth of a random step's input (a render answer's definition, a source
//! page, a frame, an event). The core may answer anything but must not panic: a malformed input
//! is a node error or a dropped event.
//!
//! `cargo test -p kn-ui-core --test fuzz_handle` runs a short pass on every push; nightly runs
//! `-- --ignored` (`KN_FUZZ_ROUNDS`, default 2,000 per fixture). No cargo-fuzz: it needs a nightly
//! toolchain and libFuzzer, outside the workspace's pinned toolchain; the corpus is the fixtures.

#![allow(clippy::expect_used)] // a missing fixture is the test's own failure

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use kn_ui_core::UiCore;
use serde_json::{Map, Value};

fn fixtures() -> Vec<(String, Value)> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .expect("the fixtures")
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "json") {
                out.push(path);
            }
        }
    }
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../kn-protocol/ui/conformance/render");
    let mut paths = Vec::new();
    walk(&root, &mut paths);
    paths
        .into_iter()
        .map(|path| {
            let text = std::fs::read_to_string(&path).expect("a fixture");
            let name = path
                .strip_prefix(&root)
                .unwrap_or(&path)
                .display()
                .to_string();
            (name, serde_json::from_str(&text).expect("JSON"))
        })
        .collect()
}

/// SplitMix64: small, seeded, the same on every target.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
}

fn other_value(rng: &mut Rng) -> Value {
    match rng.below(7) {
        0 => Value::Null,
        1 => Value::Bool(rng.below(2) == 0),
        2 => Value::from(rng.next() as i64),
        3 => Value::from(-1.5e308),
        4 => Value::from("\u{0}<script>%zz"),
        5 => Value::Array(vec![Value::Null]),
        _ => Value::Object(Map::new()),
    }
}

/// One mutation somewhere in `value`.
fn mutate(value: &mut Value, rng: &mut Rng, depth: usize) {
    let descend = depth < 12 && rng.below(4) != 0;
    match value {
        Value::Object(map) if !map.is_empty() => {
            let key = map
                .keys()
                .nth(rng.below(map.len()))
                .cloned()
                .unwrap_or_default();
            if descend && let Some(child) = map.get_mut(&key) {
                mutate(child, rng, depth + 1);
                return;
            }
            match rng.below(3) {
                0 => {
                    map.remove(&key);
                }
                1 => {
                    map.insert(key, other_value(rng));
                }
                _ => map.clear(),
            }
        }
        Value::Array(items) if !items.is_empty() => {
            let index = rng.below(items.len());
            if descend {
                mutate(&mut items[index], rng, depth + 1);
                return;
            }
            match rng.below(3) {
                0 => items.truncate(index),
                1 => items[index] = other_value(rng),
                _ => items.push(items[index].clone()),
            }
        }
        other => *other = other_value(rng),
    }
}

fn replay(fixture: &Value, rng: &mut Rng) {
    let mut core = UiCore::new(
        &fixture["catalog"],
        fixture["manifest"].clone(),
        fixture["context"].clone(),
    );
    let steps = fixture["steps"].as_array().cloned().unwrap_or_default();
    let target = rng.below(steps.len());
    let mutations = 1 + rng.below(3);
    for (index, step) in steps.iter().enumerate() {
        let mut input = step["input"].clone();
        if index == target {
            for _ in 0..mutations {
                mutate(&mut input, rng, 0);
            }
        }
        let _ = core.handle(&input, None);
    }
}

fn run(rounds: u64) {
    let fixtures = fixtures();
    assert!(fixtures.len() > 50);
    let mut failures = Vec::new();
    for (name, fixture) in &fixtures {
        for round in 0..rounds {
            let seed = round.wrapping_mul(0x2545_f491_4f6c_dd1d) ^ name.len() as u64;
            let mut rng = Rng(seed);
            let outcome = catch_unwind(AssertUnwindSafe(|| replay(fixture, &mut rng)));
            if outcome.is_err() {
                failures.push(format!("{name} seed {seed}"));
                break;
            }
        }
    }
    assert!(failures.is_empty(), "the core panicked: {failures:#?}");
}

#[test]
fn mutated_inputs_never_panic() {
    run(40);
}

#[test]
#[ignore = "nightly: thousands of rounds per fixture"]
fn mutated_inputs_never_panic_long() {
    let rounds = std::env::var("KN_FUZZ_ROUNDS")
        .ok()
        .and_then(|rounds| rounds.parse().ok())
        .unwrap_or(2_000);
    run(rounds);
}
