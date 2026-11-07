use clap::Parser as _;
use core_config_tree::{Closure, Limits, Selection};

use super::*;
use crate::cli::{Cli, Command};

fn parse(args: &[&str]) -> Result<ExportArgs, clap::Error> {
    let mut all = vec!["kn", "config", "export", "--base-url", "http://h/t", "--output", "o"];
    all.extend_from_slice(args);
    match Cli::try_parse_from(all)?.command() {
        Command::Config { command } => {
            let ConfigCommand::Export(args) = command else {
                panic!("{command:?}")
            };
            Ok(args)
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_root_splits_at_its_first_colon() {
    let args = parse(&["--root", "fields:a:b"]).unwrap();
    assert_eq!(
        args.roots,
        [Root {
            kind: "fields".to_owned(),
            key: "a:b".to_owned()
        }]
    );
    assert!(parse(&["--root", "fields"]).is_err());
}

#[test]
fn absent_roots_and_empty_differ() {
    let whole = request(&parse(&[]).unwrap());
    assert!(whole["data"]["attributes"].get("roots").is_none());
    let empty = request(&parse(&["--empty"]).unwrap());
    assert_eq!(empty["data"]["attributes"]["roots"], json!([]));
}

#[test]
fn contradictory_selections_are_usage_errors() {
    let conflict = parse(&["--empty", "--root", "a:b"]).unwrap_err();
    assert_eq!(conflict.exit_code(), 2);
    assert_eq!(parse(&["--closure", "exact"]).unwrap_err().exit_code(), 2);
}

/// A token has no argument of its own: it cannot reach a process list.
#[test]
fn there_is_no_token_argument() {
    assert_eq!(parse(&["--token", "x"]).unwrap_err().exit_code(), 2);
}

fn answer(tamper: impl Fn(&mut Value)) -> Vec<u8> {
    let selection = Selection {
        closure: Closure::Exact,
        environment: "default".to_owned(),
        exclude_types: Vec::new(),
        roots: Some(Vec::new()),
    };
    let limits = Limits {
        files: 10,
        content_bytes: 100_000,
    };
    let tree = core_config_tree::build(selection, Default::default(), Vec::new(), Default::default(), limits).unwrap();
    let files: Vec<Value> = tree
        .files
        .iter()
        .map(|f| {
            let sha: String = Sha256::digest(f.content.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            json!({"path": f.path, "content": f.content, "bytes": f.content.len(), "sha256": sha})
        })
        .collect();
    let mut document = json!({"data": {"type": "config-exports", "id": tree.digest, "attributes": {
        "formatVersion": 1, "digest": tree.digest, "files": files}}});
    tamper(&mut document);
    document.to_string().into_bytes()
}

#[test]
fn an_answer_verifies_whole_or_not_at_all() {
    assert!(checked(&answer(|_| {})).is_ok());
    for tamper in [
        (|d: &mut Value| d["data"]["id"] = json!("0")) as fn(&mut Value),
        |d| d["data"]["attributes"]["formatVersion"] = json!(2),
        |d| d["data"]["attributes"]["files"][0]["content"] = json!("changed"),
        |d| d["data"]["attributes"]["files"][0]["bytes"] = json!(1),
        |d| d["data"]["attributes"]["files"] = json!([]),
    ] {
        assert!(matches!(checked(&answer(tamper)), Err(ConfigFailure::Invalid(_))));
    }
    assert!(checked(b"not json").is_err());
}
