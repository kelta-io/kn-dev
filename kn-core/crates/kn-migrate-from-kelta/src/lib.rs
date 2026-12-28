//! Operator-only tenant migration converter: source inspection, fail-closed planning and, built
//! with the feature `configured-target` and on synthetic databases only, the data-only import into
//! a configured, suspended tenant (kn-dev spec p7/03). It activates no tenant.

mod artifact;
#[cfg(feature = "configured-target")]
mod configured;
mod connection;
mod identity_mapper;
#[cfg(any(test, feature = "configured-target"))]
#[cfg_attr(
    not(feature = "configured-target"),
    allow(dead_code, reason = "tested without its caller")
)]
mod mapping;
mod password_policy_mapper;
mod report;
mod source;
#[cfg(any(test, feature = "configured-target"))]
#[cfg_attr(
    not(feature = "configured-target"),
    allow(dead_code, reason = "tested without its caller")
)]
mod transform;

#[cfg(feature = "synthetic-target")]
pub mod synthetic_target;

use std::io;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, ValueEnum};
use report::{Blocker, Report};
use serde::Serialize;

#[derive(Clone, Copy, Debug, ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
enum Operation {
    Inspect,
    Plan,
    Export,
    Import,
    Verify,
    Activate,
    /// End an unverified data-only import: its tenant can then only be decommissioned.
    Abandon,
}

#[derive(Parser)]
#[command(
    about = "Inspect a tagged legacy source and plan a tenant migration; import data into a configured synthetic one"
)]
struct Args {
    #[arg(value_enum)]
    operation: Operation,
    /// Immutable, supported migration source tag.
    #[arg(long)]
    source_tag: String,
    /// Exact legacy tenant slug.
    #[arg(long)]
    tenant: String,
    /// Use only isolated synthetic fixture databases and their dedicated login.
    #[arg(long, conflicts_with_all = ["source_descriptor", "target_descriptor"])]
    synthetic: bool,
    /// Protected deployment descriptor for the approved restored legacy clone.
    #[arg(long)]
    source_descriptor: Option<PathBuf>,
    /// Protected deployment descriptor for a separate KN rehearsal destination.
    #[arg(long)]
    target_descriptor: Option<PathBuf>,
    /// Synthetic-only partial diagnostic artifact path. Export creates a new private file;
    /// verify independently authenticates the artifact without contacting a database.
    #[arg(long, requires_all = ["synthetic", "artifact_key_file"])]
    artifact: Option<PathBuf>,
    /// Protected one-purpose raw 32-byte artifact key file.
    #[arg(long, requires_all = ["synthetic", "artifact"])]
    artifact_key_file: Option<PathBuf>,
    /// The operator's private data mapping: the target is a tenant that is already configured.
    #[arg(long, requires_all = ["synthetic", "artifact"])]
    mapping: Option<PathBuf>,
    /// The configured, suspended tenant's slug.
    #[arg(long, requires = "synthetic")]
    target_tenant: Option<String>,
    /// The `approval` of the plan report that was approved.
    #[arg(long, requires = "mapping")]
    approval: Option<String>,
}

/// How long one data-only operation may take. Each statement and lock wait has its own limit.
#[cfg(feature = "configured-target")]
const DATA_IMPORT_LIMIT: Duration = Duration::from_secs(12 * 3600);

/// The data-only import (spec p7/03): every operation that names a mapping, and `abandon`.
#[cfg(feature = "configured-target")]
async fn data_import(args: Args) -> Report {
    let mut report = Report::new(args.operation);
    if let Err(blocker) = run_data_import(&args, &mut report).await {
        report.block(blocker);
    }
    report
}

#[cfg(feature = "configured-target")]
async fn run_data_import(args: &Args, report: &mut Report) -> Result<(), Blocker> {
    let missing = || Blocker::new("ARGUMENT_MISSING");
    let release = source::Release::supported(&args.source_tag)?;
    if matches!(args.operation, Operation::Abandon) {
        let slug = args.target_tenant.as_deref().ok_or_else(missing)?;
        return configured::abandon(&configured::connect().await?, slug).await;
    }
    let mapping = mapping::Mapping::load(args.mapping.as_deref().ok_or_else(missing)?)?;
    let artifact = args.artifact.as_deref().ok_or_else(missing)?;
    let key = args.artifact_key_file.as_deref().ok_or_else(missing)?;
    if matches!(args.operation, Operation::Export) {
        let mut src = connection::source(true, None, &args.source_tag).await?;
        source::inspect(&mut src.tx, &release, &args.tenant, false, report).await?;
        source::configured(&mut src.tx, &args.tenant, report, &mapping, artifact, key).await?;
        return src
            .tx
            .rollback()
            .await
            .map_err(|_| Blocker::new("SOURCE_SNAPSHOT_FAILED"));
    }
    let input = configured::Input {
        release: &release,
        source_tag: &args.source_tag,
        source_tenant: &args.tenant,
        target_tenant: args.target_tenant.as_deref().ok_or_else(missing)?,
        mapping: &mapping,
        artifact,
        key,
    };
    let importer = configured::connect().await?;
    let loaded = configured::load(&importer, &input).await?;
    match args.operation {
        Operation::Plan => configured::plan(&importer, &input, &loaded, report).await,
        Operation::Import => {
            let approval = args
                .approval
                .as_deref()
                .ok_or_else(|| Blocker::new("APPROVAL_MISSING"))?;
            configured::import(&importer, &input, &loaded, approval, report).await
        }
        Operation::Verify => configured::verify(&importer, &input, &loaded, report).await,
        _ => Err(Blocker::new("STAGE_NOT_IMPLEMENTED")),
    }
}

async fn preflight(args: Args) -> Report {
    let mut report = Report::new(args.operation);
    // Without the import's feature, or without `--synthetic`, a mapping changes nothing: every
    // write stays refused.
    if args.mapping.is_some() || args.target_tenant.is_some() || matches!(args.operation, Operation::Abandon) {
        report.block(Blocker::new("STAGE_NOT_IMPLEMENTED"));
        return report;
    }
    let diagnostic = args.synthetic && args.artifact.is_some() && args.artifact_key_file.is_some();
    if !matches!(args.operation, Operation::Inspect | Operation::Plan) && !diagnostic {
        report.block(Blocker::new("STAGE_NOT_IMPLEMENTED"));
        return report;
    }
    if diagnostic && !matches!(args.operation, Operation::Export | Operation::Verify) {
        report.block(Blocker::new("STAGE_NOT_IMPLEMENTED"));
        return report;
    }
    let manifest = match source::Release::supported(&args.source_tag) {
        Ok(manifest) => manifest,
        Err(blocker) => {
            report.block(blocker);
            return report;
        }
    };
    if matches!(args.operation, Operation::Verify) {
        if let (Some(path), Some(key)) = (args.artifact.as_deref(), args.artifact_key_file.as_deref()) {
            match artifact::verify(path, key, &manifest, &args.source_tag, &args.tenant) {
                Ok((evidence, identity)) => {
                    report.diagnostic_artifact = Some(evidence);
                    match identity {
                        Ok(evidence) => report.identity_projection = Some(evidence),
                        Err(blocker) => report.block(blocker),
                    }
                }
                Err(blocker) => report.block(blocker),
            }
        }
        report.block(Blocker::new("TARGET_VERIFICATION_NOT_IMPLEMENTED"));
        return report;
    }
    let mut src = match connection::source(args.synthetic, args.source_descriptor.as_deref(), &args.source_tag).await {
        Ok(src) => src,
        Err(blocker) => {
            report.block(blocker);
            return report;
        }
    };
    let planning = matches!(args.operation, Operation::Plan);
    let inspected = match source::inspect(&mut src.tx, &manifest, &args.tenant, planning, &mut report).await {
        Ok(()) => true,
        Err(blocker) => {
            report.block(blocker);
            false
        }
    };
    if matches!(args.operation, Operation::Export) && inspected {
        if let (Some(path), Some(key)) = (args.artifact.as_deref(), args.artifact_key_file.as_deref()) {
            match source::diagnostic(&mut src.tx, &args.tenant, &report, path, key).await {
                Ok(evidence) => report.diagnostic_artifact = Some(evidence),
                Err(blocker) => report.block(blocker),
            }
        }
        report.block(Blocker::new("PARTIAL_SYNTHETIC_EXPORT"));
        report.block(Blocker::new("MAPPERS_NOT_IMPLEMENTED"));
    }
    let source_identity = src.identity();
    // Explicitly close even successful snapshots by rollback.
    if src.tx.rollback().await.is_err() {
        report.block(Blocker::new("SOURCE_SNAPSHOT_FAILED"));
        return report;
    }
    if planning && inspected {
        if let Err(blocker) = connection::target_preflight(
            args.synthetic,
            args.target_descriptor.as_deref(),
            &args.tenant,
            source_identity.as_ref(),
        )
        .await
        {
            report.block(blocker);
        }
        report.block(Blocker::new("MAPPERS_NOT_IMPLEMENTED"));
        // Every selected source record lacking a reviewed mapper is visible in the report.
        if let Some(census) = &report.census {
            let mut blockers = census
                .tables
                .iter()
                .filter_map(|table| {
                    let code = if table.classification == "ownership-unresolved" {
                        "SOURCE_OWNERSHIP_UNRESOLVED"
                    } else if table.selected_rows > 0 && table.classification == "mapping-required" {
                        "SOURCE_MAPPING_REQUIRED"
                    } else {
                        return None;
                    };
                    Some(Blocker::table(code, table.table.clone()))
                })
                .collect::<Vec<_>>();
            if census.linked_sandbox_count > 0 {
                blockers.push(Blocker::new("SANDBOX_RECREATION_REQUIRED"));
            }
            for blocker in blockers {
                report.block(blocker);
            }
        }
    }
    report
}

/// Runs the fail-closed operator CLI.
pub async fn cli() -> ExitCode {
    let args = Args::parse();
    let operation = args.operation;
    #[cfg(feature = "configured-target")]
    let (limit, run) = if args.synthetic && (args.mapping.is_some() || matches!(operation, Operation::Abandon)) {
        (DATA_IMPORT_LIMIT, futures::future::Either::Left(data_import(args)))
    } else {
        (
            Duration::from_secs(300),
            futures::future::Either::Right(preflight(args)),
        )
    };
    #[cfg(not(feature = "configured-target"))]
    let (limit, run) = (Duration::from_secs(300), preflight(args));
    let report = match tokio::time::timeout(limit, run).await {
        Ok(report) => report,
        Err(_) => {
            let mut report = Report::new(operation);
            report.block(Blocker::new("PREFLIGHT_TIMEOUT"));
            report
        }
    };
    let mut stdout = io::stdout().lock();
    if serde_json::to_writer(&mut stdout, &report).is_err() {
        return ExitCode::FAILURE;
    }
    if report.blockers.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
