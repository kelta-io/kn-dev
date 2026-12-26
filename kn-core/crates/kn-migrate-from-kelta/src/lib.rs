//! Operator-only tenant migration converter. This initial slice performs source inspection and
//! fail-closed planning. It has no target write or activation capability.

mod artifact;
mod connection;
mod identity_mapper;
mod password_policy_mapper;
mod report;
mod source;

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
}

#[derive(Parser)]
#[command(about = "Inspect a tagged legacy source and plan a tenant migration (read-only)")]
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
}

async fn preflight(args: Args) -> Report {
    let mut report = Report::new(args.operation);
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
    let report = match tokio::time::timeout(Duration::from_secs(300), preflight(args)).await {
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
