#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::process::ExitCode;

use serde_json::json;

use super::*;

fn table(tests: serde_json::Value) -> String {
    json!({
        "name": "levels",
        "inputs": [{"name": "amount", "type": "NUMBER"}],
        "outputs": [{"name": "level", "type": "NUMBER"}],
        "rows": [
            {"when": "amount > 100", "then": {"level": 2}},
            {"when": "true", "then": {"level": 1}}
        ],
        "tests": tests
    })
    .to_string()
}

/// A scratch directory under the system temp dir, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("kn-config-test-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tree(files: &[(&str, String)]) -> Scratch {
    let dir = Scratch::new();
    for (name, content) in files {
        let path = dir.path().join(core_config_tree::path::item(KIND, name).unwrap());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    dir
}

fn run(dir: &Path, name: Option<&str>) -> (ExitCode, String) {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = run_decision_tables(
        &DecisionTablesArgs {
            name: name.map(str::to_owned),
            dir: dir.to_owned(),
        },
        &mut out,
        &mut err,
    );
    (code, String::from_utf8(out).unwrap() + &String::from_utf8(err).unwrap())
}

/// R35: exit 0 when every test passes, non-zero with `name: expected / actual` for a failure.
#[test]
fn test_decision_tables_command_exit_code() {
    let good = table(
        json!([{"name": "big", "inputs": {"amount": 500}, "expect": {"matched": true, "outputs": {"level": 2}}}]),
    );
    let bad = table(
        json!([{"name": "big", "inputs": {"amount": 500}, "expect": {"matched": true, "outputs": {"level": 9}}}]),
    );
    let dir = tree(&[("levels", good.clone())]);
    let (code, text) = run(dir.path(), None);
    assert_eq!(code, ExitCode::SUCCESS, "{text}");
    assert!(text.contains("1 tables, 1 tests, 0 failed"));

    let dir = tree(&[("levels", bad), ("fine", good)]);
    let (code, text) = run(dir.path(), None);
    assert_eq!(code, ExitCode::FAILURE);
    assert!(text.contains("levels: big: expected"), "{text}");
    assert!(text.contains("actual"), "{text}");
    // One table by name: the passing one alone is green.
    assert_eq!(run(dir.path(), Some("fine")).0, ExitCode::SUCCESS);
    assert_eq!(run(dir.path(), Some("missing")).0, ExitCode::FAILURE);
}

/// A table that does not compile fails the run at its pointer; an empty tree has nothing to test.
#[test]
fn a_broken_table_and_an_empty_tree() {
    let broken = json!({
        "name": "broken", "inputs": [{"name": "amount", "type": "NUMBER"}],
        "outputs": [{"name": "level", "type": "NUMBER"}],
        "rows": [{"when": "TODAY() > amount", "then": {"level": 1}}]
    })
    .to_string();
    let dir = tree(&[("broken", broken)]);
    let (code, text) = run(dir.path(), None);
    assert_eq!(code, ExitCode::FAILURE);
    assert!(text.contains("/data/attributes/rows/0/when"), "{text}");
    let empty = Scratch::new();
    assert_eq!(run(empty.path(), None).0, ExitCode::SUCCESS);
}
