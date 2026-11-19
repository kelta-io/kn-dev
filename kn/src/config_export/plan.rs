//! `kn config plan`, `apply` and `approve` (spec p2/31 R46, R47): API clients. They take no
//! database or NATS value, have a finite deadline and a response cap, and never put a token in
//! their arguments or output. They send the directory's base files and the selected overlay
//! only, and refuse a symlink or a path outside the directory.
//!
//! Exit codes: `0` success, `2` usage, `1` every failure; `plan --detailed-exitcode` exits `3` for
//! a non-empty plan. Output is counts, actions and keys; `--show-values` adds the changes.

mod sign_in;
mod source;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::{Args, ValueEnum};
use core_config_tree::TreeFile;
use serde_json::{Map, Value, json};

use super::{ConfigFailure, MAX_RESPONSE_BYTES, client};

const PLANS_PATH: &str = "/api/admin/config/plans";
const APPLIES_PATH: &str = "/api/admin/config/applies";
const APPROVALS_PATH: &str = "/api/admin/config/approvals";
/// A plan file holds attributes of one plan: nothing near the tree's own size is needed.
const MAX_PLAN_FILE_BYTES: u64 = 268_435_456;
/// `plan --detailed-exitcode` on a non-empty plan (R47).
const CHANGES_EXIT: u8 = 3;

/// A tree's mode (spec p2/31 R2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ModeArg {
    /// The tree is the tenant's whole configuration: what it omits is deleted.
    Full,
    /// The tree changes what it names and nothing else.
    Merge,
}

impl ModeArg {
    fn wire(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Merge => "merge",
        }
    }
}

/// `kn config plan`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PlanArgs {
    /// The tenant's base URL at the edge, `<origin>/<slug>`.
    #[arg(long)]
    pub base_url: String,
    /// The tree's directory.
    #[arg(long, required_unless_present = "bundle", conflicts_with = "bundle")]
    pub dir: Option<PathBuf>,
    /// A bundle file instead of a directory (spec p2/36 R22): always `merge`.
    #[arg(long, conflicts_with = "mode")]
    pub bundle: Option<PathBuf>,
    /// Leave the bundle's seed records out.
    #[arg(long)]
    pub no_seed: bool,
    /// The overlay's label.
    #[arg(long)]
    pub environment: String,
    /// The tree's mode; an authored tree must name one.
    #[arg(long, value_enum)]
    pub mode: Option<ModeArg>,
    /// Keep the plan in this private file, for `kn config apply`.
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Exit 3 when the plan is not empty.
    #[arg(long)]
    pub detailed_exitcode: bool,
    /// Print each step's changes too.
    #[arg(long)]
    pub show_values: bool,
    /// A private file holding the API token, instead of `KN_API_TOKEN`.
    #[arg(long)]
    pub token_file: Option<PathBuf>,
    /// The whole request's deadline.
    #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u64).range(1..=3600))]
    pub timeout_seconds: u64,
}

/// `kn config apply`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct ApplyArgs {
    /// The tenant's base URL at the edge, `<origin>/<slug>`.
    #[arg(long)]
    pub base_url: String,
    /// The tree's directory: the one the plan was made from.
    #[arg(long, required_unless_present = "bundle", conflicts_with = "bundle")]
    pub dir: Option<PathBuf>,
    /// The bundle file the plan was made from (spec p2/36 R22).
    #[arg(long)]
    pub bundle: Option<PathBuf>,
    /// Leave the bundle's seed records out, as the plan did.
    #[arg(long)]
    pub no_seed: bool,
    /// The plan file of `kn config plan --out`.
    #[arg(long)]
    pub plan: PathBuf,
    /// Refused unless it is the plan's own: the plan file already names the overlay.
    #[arg(long)]
    pub environment: Option<String>,
    /// Allow the plan's destructive steps.
    #[arg(long)]
    pub allow_destructive: bool,
    /// A private file holding the API token, instead of `KN_API_TOKEN`.
    #[arg(long)]
    pub token_file: Option<PathBuf>,
    /// The whole request's deadline; the server's own apply deadline ends it sooner.
    #[arg(long, default_value_t = 660, value_parser = clap::value_parser!(u64).range(1..=3660))]
    pub timeout_seconds: u64,
}

/// `kn config approve`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct ApproveArgs {
    /// The tenant's base URL at the edge, `<origin>/<slug>`.
    #[arg(long)]
    pub base_url: String,
    /// The tenant's issuer, where the person signs in.
    #[arg(long)]
    pub issuer: String,
    /// The tree's directory.
    #[arg(long)]
    pub dir: PathBuf,
    /// The overlay's label.
    #[arg(long)]
    pub environment: String,
    /// The tree's mode.
    #[arg(long, value_enum)]
    pub mode: ModeArg,
    /// The plan digest the person approves.
    #[arg(long)]
    pub digest: String,
    /// The OAuth client the person signs in with.
    #[arg(long, default_value = "kelta-cli")]
    pub client_id: String,
    /// The deadline of the sign-in and of each request.
    #[arg(long, default_value_t = 300, value_parser = clap::value_parser!(u64).range(1..=3600))]
    pub timeout_seconds: u64,
}

fn document(kind: &str, attributes: Map<String, Value>) -> Value {
    json!({"data": {"type": kind, "attributes": attributes}})
}

fn tree_attributes(files: &[TreeFile], environment: &str, mode: Option<&str>) -> Map<String, Value> {
    let mut attributes = Map::new();
    let listed: Vec<Value> = files
        .iter()
        .map(|file| json!({"path": file.path, "content": file.content}))
        .collect();
    attributes.insert("files".to_owned(), json!(listed));
    attributes.insert("environment".to_owned(), json!(environment));
    if let Some(mode) = mode {
        attributes.insert("mode".to_owned(), json!(mode));
    }
    attributes
}

/// What a plan or apply sends of its source: a directory's tree, or a bundle's tree and its
/// `bundle` member.
fn source_of(
    dir: Option<&Path>,
    bundle: Option<&Path>,
    environment: &str,
    no_seed: bool,
) -> Result<(Vec<TreeFile>, Option<Value>), ConfigFailure> {
    match (dir, bundle) {
        (_, Some(file)) => {
            let read = super::bundle::read(file, environment, no_seed)?;
            Ok((read.files, Some(read.bundle)))
        }
        (Some(_), None) if no_seed => Err(ConfigFailure::Local("--no-seed needs --bundle".to_owned())),
        (Some(dir), None) => Ok((source::read(dir, environment)?, None)),
        (None, None) => Err(ConfigFailure::Local("name a directory or a bundle".to_owned())),
    }
}

fn invalid(detail: &str) -> ConfigFailure {
    ConfigFailure::Invalid(detail.to_owned())
}

/// `kn config plan`: exit `3` is for a caller that asked to tell a change from a failure.
pub(super) fn run_plan(args: &PlanArgs) -> ExitCode {
    match plan(args) {
        Ok(empty) if !empty && args.detailed_exitcode => ExitCode::from(CHANGES_EXIT),
        Ok(_) => ExitCode::SUCCESS,
        Err(failure) => failed("plan", &failure),
    }
}

pub(super) fn run_apply(args: &ApplyArgs) -> ExitCode {
    apply(args).map_or_else(|failure| failed("apply", &failure), |()| ExitCode::SUCCESS)
}

pub(super) fn run_approve(args: &ApproveArgs) -> ExitCode {
    approve(args).map_or_else(|failure| failed("approve", &failure), |()| ExitCode::SUCCESS)
}

fn failed(command: &str, failure: &ConfigFailure) -> ExitCode {
    eprintln!("kn config {command}: {failure}");
    ExitCode::FAILURE
}

/// Runs the plan; `true` when it is empty.
fn plan(args: &PlanArgs) -> Result<bool, ConfigFailure> {
    let token = client::token(args.token_file.as_deref())?;
    let (files, bundle) = source_of(
        args.dir.as_deref(),
        args.bundle.as_deref(),
        &args.environment,
        args.no_seed,
    )?;
    let call = client::Call {
        base: &args.base_url,
        path: PLANS_PATH,
        accepted: &[200],
        deadline: Duration::from_secs(args.timeout_seconds),
        limit: MAX_RESPONSE_BYTES,
    };
    let mode = args.mode.map(ModeArg::wire);
    let mut attributes = tree_attributes(&files, &args.environment, mode);
    if let Some(bundle) = bundle {
        attributes.insert("bundle".to_owned(), bundle);
    }
    let body = document("config-plans", attributes);
    let answer = client::post(call, &token, &body)?;
    let document: Value = serde_json::from_slice(&answer).map_err(|_| invalid("not JSON"))?;
    let attributes = document["data"]["attributes"]
        .as_object()
        .filter(|a| a.get("digest").is_some_and(Value::is_string))
        .ok_or_else(|| invalid("not a plan"))?;
    if let Some(out) = &args.out {
        let bytes = serde_json::to_vec_pretty(attributes).map_err(|_| invalid("the plan does not serialize"))?;
        source::write_private(out, &bytes)?;
    }
    // A closed stdout changes nothing about the plan.
    let _ = std::io::stdout().write_all(summary(attributes, args.show_values).as_bytes());
    Ok(attributes.get("empty").and_then(Value::as_bool).unwrap_or(false))
}

/// What a plan prints: its digest, counts, and an action and key for each step.
fn summary(plan: &Map<String, Value>, show_values: bool) -> String {
    let empty_list = Vec::new();
    let list = |name: &str| plan.get(name).and_then(Value::as_array).unwrap_or(&empty_list);
    let text = |value: &Value| value.as_str().unwrap_or("?").to_owned();
    let digest = plan.get("digest").map_or_else(String::new, text);
    let mut lines = vec![format!("plan {digest}: {} steps", list("steps").len())];
    for step in list("steps") {
        let destructive = if step["destructive"] == true {
            " (destructive)"
        } else {
            ""
        };
        lines.push(format!(
            "  {} {} {}{destructive}",
            text(&step["action"]),
            text(&step["type"]),
            text(&step["key"])
        ));
        if show_values {
            for change in step["changes"].as_array().unwrap_or(&empty_list) {
                lines.push(format!("    {change}"));
            }
        }
    }
    if let Some(bundle) = plan.get("bundle").filter(|b| b.is_object()) {
        let seed = &bundle["seed"];
        lines.push(format!(
            "  bundle {} {} (installed: {}): seed create {}, keep {}, kept deleted {}, record {}",
            text(&bundle["name"]),
            text(&bundle["version"]),
            bundle["installedVersion"].as_str().unwrap_or("none"),
            seed["create"],
            seed["keep"],
            seed["keepDeleted"],
            seed["record"]
        ));
    }
    for (name, label) in [("blocked", "blocked"), ("unwritable", "not writable by this caller")] {
        for item in list(name) {
            // Kn-dev spec p5/15 C8: an unwritable entry names why.
            let reason = item["reason"]
                .as_str()
                .map(|reason| format!(" ({reason})"))
                .unwrap_or_default();
            lines.push(format!(
                "  {label}: {} {}{reason}",
                text(&item["type"]),
                text(&item["key"])
            ));
        }
    }
    if plan.get("selfLockout") == Some(&Value::Bool(true)) {
        lines.push("  this plan removes access the caller depends on".to_owned());
    }
    lines.push(String::new());
    lines.join("\n")
}

fn read_plan(file: &Path) -> Result<Map<String, Value>, ConfigFailure> {
    let unusable = || ConfigFailure::Local("the plan file cannot be read".to_owned());
    let size = std::fs::metadata(file).map_err(|_| unusable())?.len();
    if size > MAX_PLAN_FILE_BYTES {
        return Err(unusable());
    }
    let bytes = std::fs::read(file).map_err(|_| unusable())?;
    match serde_json::from_slice(&bytes) {
        Ok(Value::Object(plan)) => Ok(plan),
        _ => Err(ConfigFailure::Local("the plan file is not a plan".to_owned())),
    }
}

/// The apply's attributes: what the plan file binds, around the directory's tree.
fn apply_attributes(
    args: &ApplyArgs,
    plan: &Map<String, Value>,
    files: &[TreeFile],
    bundle: Option<Value>,
) -> Result<Map<String, Value>, ConfigFailure> {
    let named = |name: &str| {
        plan.get(name)
            .and_then(Value::as_str)
            .ok_or_else(|| ConfigFailure::Local(format!("the plan file has no {name}")))
    };
    let mut attributes = tree_attributes(files, named("environment")?, Some(named("mode")?));
    attributes.insert("planDigest".to_owned(), json!(named("digest")?));
    let touches = plan.get("touchesAdministrators").and_then(Value::as_bool);
    attributes.insert("touchesAdministrators".to_owned(), json!(touches.unwrap_or(false)));
    attributes.insert("allowDestructive".to_owned(), json!(args.allow_destructive));
    if let Some(bundle) = bundle {
        attributes.insert("bundle".to_owned(), bundle);
    }
    Ok(attributes)
}

fn apply(args: &ApplyArgs) -> Result<(), ConfigFailure> {
    let token = client::token(args.token_file.as_deref())?;
    let plan = read_plan(&args.plan)?;
    let environment = plan
        .get("environment")
        .and_then(Value::as_str)
        .ok_or_else(|| ConfigFailure::Local("the plan file has no environment".to_owned()))?;
    if args.environment.as_deref().is_some_and(|named| named != environment) {
        return Err(ConfigFailure::Local(
            "the plan was made for another environment".to_owned(),
        ));
    }
    let (files, bundle) = source_of(args.dir.as_deref(), args.bundle.as_deref(), environment, args.no_seed)?;
    let call = client::Call {
        base: &args.base_url,
        path: APPLIES_PATH,
        accepted: &[200, 201],
        deadline: Duration::from_secs(args.timeout_seconds),
        limit: MAX_RESPONSE_BYTES,
    };
    let body = document("config-applies", apply_attributes(args, &plan, &files, bundle)?);
    let answer = client::post(call, &token, &body)?;
    let document: Value = serde_json::from_slice(&answer).map_err(|_| invalid("not JSON"))?;
    let line = match document["data"]["id"].as_str() {
        // Spec p2/36 R18: the config applied, its seed records did not; a repeat resumes.
        Some(id) if document["meta"]["outcome"] == "seed-failed" => {
            let code = document["meta"]["error"]["code"].as_str().unwrap_or("?");
            return Err(ConfigFailure::Api(format!(
                "apply {id} applied the configuration, but its seed records failed ({code}); apply the bundle again"
            )));
        }
        Some(id) => format!("applied, apply {id}\n"),
        None if document["meta"]["outcome"] == "no-changes" => "no changes\n".to_owned(),
        None => return Err(invalid("not an apply")),
    };
    // The apply committed: a closed stdout changes nothing about it.
    let _ = std::io::stdout().write_all(line.as_bytes());
    Ok(())
}

fn approve(args: &ApproveArgs) -> Result<(), ConfigFailure> {
    let files = source::read(&args.dir, &args.environment)?;
    let deadline = Duration::from_secs(args.timeout_seconds);
    let slug = args
        .base_url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    let sign_in = sign_in::SignIn {
        issuer: &args.issuer,
        client_id: &args.client_id,
        slug,
        deadline,
    };
    let session = sign_in.run(&mut |url| eprintln!("Sign in to approve this plan: {url}"))?;
    let approved = approve_as(args, &files, &session.access_token, deadline);
    // Spec p5/19 C12: approve keeps no refresh token, so it ends the grant whatever the approval
    // answered. A failed revocation does not undo a stored approval: it is reported, not fatal.
    if let Err(error) = session.end() {
        eprintln!("the sign-in's grant was not revoked: {error}");
    }
    approved
}

/// The approval itself, as the signed-in person.
fn approve_as(args: &ApproveArgs, files: &[TreeFile], token: &str, deadline: Duration) -> Result<(), ConfigFailure> {
    let mut attributes = tree_attributes(files, &args.environment, Some(args.mode.wire()));
    attributes.insert("planDigest".to_owned(), json!(args.digest));
    let call = client::Call {
        base: &args.base_url,
        path: APPROVALS_PATH,
        accepted: &[201],
        deadline,
        limit: MAX_RESPONSE_BYTES,
    };
    let answer = client::post(call, token, &document("config-approvals", attributes))?;
    let document: Value = serde_json::from_slice(&answer).map_err(|_| invalid("not JSON"))?;
    let expires = document["data"]["attributes"]["expiresAt"]
        .as_str()
        .ok_or_else(|| invalid("not an approval"))?;
    // The approval is stored: a closed stdout changes nothing about it.
    let _ = writeln!(std::io::stdout(), "approved {} until {expires}", args.digest);
    Ok(())
}

#[cfg(test)]
mod tests;
