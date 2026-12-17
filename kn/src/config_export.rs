//! `kn config export` (spec p2/20 → Proposed API and CLI): the tenant's configuration tree into a
//! new directory, through the public API alone. It needs no database, NATS or service value.
//!
//! The answer is checked whole before a byte is written: the file hashes, the digest, every path
//! and annotation (`core_config_tree::verify`). Publication is in [`publish`]. Output is the
//! destination, the digest and a count; a token or a value of the configuration never is.
//!
//! Exit codes: `0` published, `2` usage, `1` every API, network, validation or write failure.

mod bundle;
mod client;
mod config_test;
mod plan;
mod publish;
mod pull;

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Args, Subcommand, ValueEnum};
use core_config_tree::{ItemRef, TreeFile, Verified};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

pub use bundle::{BundleCommand, PackArgs};
pub use config_test::TestCommand;
pub use plan::{ApplyArgs, ApproveArgs, ModeArg, PlanArgs};
pub use pull::PullArgs;

/// The largest answer the server can be configured to send (`export.max-response-bytes`).
const MAX_RESPONSE_BYTES: usize = 268_435_456;
const EXPORTS_PATH: &str = "/api/admin/config/exports";

/// `kn config …`.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum ConfigCommand {
    /// Write the tenant's configuration tree to a new directory.
    Export(ExportArgs),
    /// Compare a directory's tree with the tenant, without writing.
    Plan(PlanArgs),
    /// Apply a plan made with `kn config plan`.
    Apply(ApplyArgs),
    /// Sign a person in and approve one plan digest, for an apply on a PAT.
    Approve(ApproveArgs),
    /// Make a git checkout's tree equal the tenant's export (spec p2/37).
    Pull(PullArgs),
    /// Run the embedded tests of the tree's decision tables, locally (kn-dev spec p10/05 R35).
    Test {
        /// The subcommand.
        #[command(subcommand)]
        command: TestCommand,
    },
    /// Bundles (spec p2/36).
    Bundle {
        /// The subcommand.
        #[command(subcommand)]
        command: BundleCommand,
    },
}

/// How an explicit selection grows from its roots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ClosureArg {
    /// The roots only.
    Exact,
    /// The roots and what they depend on.
    Dependencies,
    /// The roots and what depends on them.
    Dependants,
    /// The dependants, then their dependencies.
    DependantsWithDependencies,
}

impl ClosureArg {
    fn wire(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Dependencies => "dependencies",
            Self::Dependants => "dependants",
            Self::DependantsWithDependencies => "dependants-with-dependencies",
        }
    }
}

/// `kn config export`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct ExportArgs {
    /// The tenant's base URL at the edge, `<origin>/<slug>`.
    #[arg(long)]
    pub base_url: String,
    /// The directory to create; it must not exist.
    #[arg(long)]
    pub output: PathBuf,
    /// The overlay's label.
    #[arg(long)]
    pub environment: Option<String>,
    /// An item, `TYPE:KEY`, split at the first colon: a composite key keeps its own.
    #[arg(long = "root", value_parser = parse_root)]
    pub roots: Vec<Root>,
    /// Select nothing: the manifest alone.
    #[arg(long, conflicts_with = "roots")]
    pub empty: bool,
    /// How the roots grow.
    #[arg(long, value_enum, requires = "roots")]
    pub closure: Option<ClosureArg>,
    /// A config type to leave out.
    #[arg(long = "exclude-type")]
    pub exclude_types: Vec<String>,
    /// A private file holding the API token, instead of `KN_API_TOKEN`.
    #[arg(long)]
    pub token_file: Option<PathBuf>,
    /// The whole request's deadline.
    #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u64).range(1..=3600))]
    pub timeout_seconds: u64,
}

/// One `--root`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    kind: String,
    key: String,
}

fn parse_root(value: &str) -> Result<Root, String> {
    match value.split_once(':') {
        Some((kind, key)) if !kind.is_empty() && !key.is_empty() => Ok(Root {
            kind: kind.to_owned(),
            key: key.to_owned(),
        }),
        _ => Err("expected TYPE:KEY".to_owned()),
    }
}

/// Why a `kn config` command failed; never a token or a configuration value.
#[derive(Debug, thiserror::Error)]
pub enum ConfigFailure {
    /// No usable token.
    #[error("{0}")]
    Token(&'static str),
    /// The API refused or could not be reached.
    #[error("{0}")]
    Api(String),
    /// The answer does not verify.
    #[error("the answer does not verify: {0}")]
    Invalid(String),
    /// The destination could not be written.
    #[error(transparent)]
    Publish(#[from] publish::PublishError),
    /// The directory's tree or a plan file cannot be used.
    #[error("{0}")]
    Local(String),
}

impl ConfigCommand {
    /// Runs the command.
    pub fn run(self) -> ExitCode {
        match self {
            Self::Export(args) => run_export(&args),
            Self::Plan(args) => plan::run_plan(&args),
            Self::Apply(args) => plan::run_apply(&args),
            Self::Approve(args) => plan::run_approve(&args),
            Self::Pull(args) => pull::run(&args),
            Self::Test { command } => command.run(),
            Self::Bundle { command } => command.run(),
        }
    }
}

fn run_export(args: &ExportArgs) -> ExitCode {
    match export(args) {
        Ok(done) => {
            // The tree is published: a closed stdout changes nothing about it.
            let _ = writeln!(
                std::io::stdout(),
                "exported {} files, {} items to {}, digest {}",
                done.files,
                done.items,
                args.output.display(),
                done.digest
            );
            ExitCode::SUCCESS
        }
        Err(failure) => {
            eprintln!("kn config export: {failure}");
            ExitCode::FAILURE
        }
    }
}

struct Done {
    files: usize,
    items: usize,
    digest: String,
}

fn export(args: &ExportArgs) -> Result<Done, ConfigFailure> {
    let destination = publish::Destination::open(&args.output)?;
    let token = client::token(args.token_file.as_deref())?;
    let call = client::Call {
        base: &args.base_url,
        path: EXPORTS_PATH,
        accepted: &[200],
        deadline: Duration::from_secs(args.timeout_seconds),
        limit: MAX_RESPONSE_BYTES,
    };
    let answer = client::post(call, &token, &request(args))?;
    let (files, digest, verified) = checked(&answer)?;
    destination.publish(&files)?;
    Ok(Done {
        files: files.len(),
        items: verified.items.len(),
        digest,
    })
}

/// The request document.
fn request(args: &ExportArgs) -> Value {
    let mut attributes = Map::new();
    if let Some(environment) = &args.environment {
        attributes.insert("environment".to_owned(), json!(environment));
    }
    if args.empty {
        attributes.insert("roots".to_owned(), json!([]));
    } else if !args.roots.is_empty() {
        let roots: Vec<ItemRef> = args
            .roots
            .iter()
            .map(|root| ItemRef {
                kind: root.kind.clone(),
                key: root.key.clone(),
            })
            .collect();
        attributes.insert("roots".to_owned(), json!(roots));
    }
    if let Some(closure) = args.closure {
        attributes.insert("closure".to_owned(), json!(closure.wire()));
    }
    if !args.exclude_types.is_empty() {
        attributes.insert("excludeTypes".to_owned(), json!(args.exclude_types));
    }
    json!({"data": {"type": "config-exports", "attributes": attributes}})
}

/// The answer's file set, once every byte of it is accounted for.
fn checked(answer: &[u8]) -> Result<(Vec<TreeFile>, String, Verified), ConfigFailure> {
    let invalid = |detail: &str| ConfigFailure::Invalid(detail.to_owned());
    let document: Value = serde_json::from_slice(answer).map_err(|_| invalid("not JSON"))?;
    let data = &document["data"];
    let attributes = &data["attributes"];
    let digest = attributes["digest"].as_str().ok_or_else(|| invalid("no digest"))?;
    if data["type"] != "config-exports" || data["id"].as_str() != Some(digest) || attributes["formatVersion"] != 1 {
        return Err(invalid("not a version 1 export"));
    }
    let listed = attributes["files"].as_array().ok_or_else(|| invalid("no files"))?;
    let mut files = Vec::with_capacity(listed.len());
    for file in listed {
        let (Some(path), Some(content), Some(bytes), Some(sha256)) = (
            file["path"].as_str(),
            file["content"].as_str(),
            file["bytes"].as_u64(),
            file["sha256"].as_str(),
        ) else {
            return Err(invalid("a file record is incomplete"));
        };
        let hash: String = Sha256::digest(content.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if usize::try_from(bytes).ok() != Some(content.len()) || sha256 != hash {
            return Err(invalid("a file does not match its record"));
        }
        files.push(TreeFile {
            path: path.to_owned(),
            content: content.to_owned(),
        });
    }
    let verified = core_config_tree::verify(&files, digest).map_err(|e| ConfigFailure::Invalid(e.to_string()))?;
    Ok((files, digest.to_owned(), verified))
}

#[cfg(test)]
mod tests;
