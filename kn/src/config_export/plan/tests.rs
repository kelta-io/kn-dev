#![allow(clippy::unwrap_used)]

use std::fs;

use clap::Parser as _;

use super::*;
use crate::cli::{Cli, Command};
use crate::config_export::ConfigCommand;

fn command(args: &[&str]) -> Result<ConfigCommand, clap::Error> {
    let mut all = vec!["kn", "config"];
    all.extend_from_slice(args);
    match Cli::try_parse_from(all)?.command() {
        Command::Config { command } => Ok(command),
        other => panic!("{other:?}"),
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kn-plan-{name}-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(dir.join("profiles")).unwrap();
    fs::write(dir.join("profiles/k~a.json"), "{}\n").unwrap();
    dir
}

#[test]
fn the_three_commands_parse() {
    let common = ["--base-url", "http://h/t", "--dir", "d"];
    let plan = [
        &["plan"],
        &common[..],
        &["--environment", "e", "--mode", "merge", "--detailed-exitcode"],
    ]
    .concat();
    let ConfigCommand::Plan(plan) = command(&plan).unwrap() else {
        panic!()
    };
    assert_eq!(plan.mode, Some(ModeArg::Merge));
    assert!(plan.detailed_exitcode);

    let apply = [&["apply"], &common[..], &["--plan", "p", "--allow-destructive"]].concat();
    let ConfigCommand::Apply(apply) = command(&apply).unwrap() else {
        panic!()
    };
    assert!(apply.allow_destructive);

    let approve = [
        "--issuer",
        "http://h/auth/t",
        "--environment",
        "e",
        "--mode",
        "full",
        "--digest",
        "x",
    ];
    let approve = [&["approve"], &common[..], &approve[..]].concat();
    let ConfigCommand::Approve(approve) = command(&approve).unwrap() else {
        panic!()
    };
    assert_eq!(approve.client_id, "kelta-cli");

    assert!(command(&["plan", "--no-such-flag"]).is_err());
}

#[test]
fn only_the_selected_overlay_is_sent() {
    let dir = scratch("overlay");
    fs::create_dir(dir.join("environments")).unwrap();
    fs::write(dir.join("environments/e~prod.json"), "{}\n").unwrap();
    fs::write(dir.join("environments/e~dev.json"), "{}\n").unwrap();
    let files = source::read(&dir, "prod").unwrap();
    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["environments/e~prod.json", "profiles/k~a.json"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_checkouts_own_metadata_is_not_sent() {
    let dir = scratch("git");
    fs::create_dir(dir.join(".git")).unwrap();
    fs::write(dir.join(".git/HEAD"), "ref\n").unwrap();
    let files = source::read(&dir, "prod").unwrap();
    assert_eq!(files.len(), 1);
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn a_symlink_refuses_the_tree() {
    let dir = scratch("link");
    std::os::unix::fs::symlink("/etc/hostname", dir.join("profiles/link.json")).unwrap();
    let error = source::read(&dir, "prod").unwrap_err().to_string();
    assert!(error.contains("symlink"), "{error}");

    let root = dir.with_extension("root");
    std::os::unix::fs::symlink(&dir, &root).unwrap();
    assert!(source::read(&root, "prod").is_err(), "the directory itself");
    fs::remove_file(root).unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn the_plan_file_is_private() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = scratch("out");
    let out = dir.join("plan.json");
    source::write_private(&out, b"{}").unwrap();
    source::write_private(&out, b"{\"a\":1}").unwrap();
    assert_eq!(fs::metadata(&out).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(fs::read(&out).unwrap(), b"{\"a\":1}");
    let names = fs::read_dir(&dir).unwrap().count();
    assert_eq!(names, 2, "no stage is left: the tree's directory and the plan");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn output_is_keys_and_values_only_when_asked() {
    let plan = json!({
        "digest": "abc",
        "steps": [{
            "action": "update", "type": "profiles", "key": "A", "destructive": true,
            "changes": [{"pointer": "/description", "after": "the value"}],
        }],
        "unwritable": [{"type": "setting-values", "key": "tenant:x", "reason": "setting"}],
        "selfLockout": true,
    });
    let plan = plan.as_object().unwrap();
    let quiet = summary(plan, false);
    assert!(quiet.contains("update profiles A (destructive)"), "{quiet}");
    assert!(quiet.contains("setting-values tenant:x (setting)"), "{quiet}");
    assert!(!quiet.contains("the value"), "{quiet}");
    assert!(summary(plan, true).contains("the value"));
}

#[test]
fn the_plan_file_binds_the_apply() {
    let args = ApplyArgs {
        base_url: "http://h/t".to_owned(),
        dir: Some(PathBuf::from("d")),
        bundle: None,
        no_seed: false,
        plan: PathBuf::from("p"),
        environment: None,
        allow_destructive: true,
        token_file: None,
        timeout_seconds: 1,
    };
    let plan = json!({"digest": "d", "environment": "e", "mode": "merge", "touchesAdministrators": true});
    let attributes = apply_attributes(&args, plan.as_object().unwrap(), &[], None).unwrap();
    assert_eq!(attributes["planDigest"], "d");
    assert_eq!(attributes["mode"], "merge");
    assert_eq!(attributes["touchesAdministrators"], true);
    assert_eq!(attributes["allowDestructive"], true);
    assert!(apply_attributes(&args, json!({"digest": "d"}).as_object().unwrap(), &[], None).is_err());
}

#[test]
fn a_bundle_replaces_the_directory() {
    let parse = |args: &[&str]| crate::cli::Cli::try_parse_from(args);
    let plan = [
        "kn",
        "config",
        "plan",
        "--base-url",
        "http://h/t",
        "--environment",
        "default",
    ];
    assert!(parse(&[&plan[..], &["--bundle", "b.kn-bundle.tgz"]].concat()).is_ok());
    assert!(parse(&[&plan[..], &["--bundle", "b", "--no-seed"]].concat()).is_ok());
    assert!(parse(&[&plan[..], &["--bundle", "b", "--dir", "d"]].concat()).is_err());
    assert!(parse(&[&plan[..], &["--bundle", "b", "--mode", "full"]].concat()).is_err());
    assert!(source_of(Some(Path::new("d")), None, "default", true).is_err());
    assert!(parse(&plan).is_err());
    let plan = json!({"digest": "d", "environment": "e", "mode": "merge"});
    let args = ApplyArgs {
        base_url: "http://h/t".to_owned(),
        dir: None,
        bundle: Some(PathBuf::from("b")),
        no_seed: false,
        plan: PathBuf::from("p"),
        environment: None,
        allow_destructive: false,
        token_file: None,
        timeout_seconds: 1,
    };
    let bundle = json!({"manifest": {}, "seed": []});
    let attributes = apply_attributes(&args, plan.as_object().unwrap(), &[], Some(bundle.clone())).unwrap();
    assert_eq!(attributes["bundle"], bundle);
}
