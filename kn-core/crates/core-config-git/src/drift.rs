//! One drift run (spec p3/15 C9, C10): the tenant's export against the base branch's head, as a
//! push on that head would compare them, stored as counts. It writes nothing to GitHub, and a
//! public repository is not refused: drift sends nothing.
//!
//! The export runs as the platform (the run's `PlatformWriter`), which spec p2/20 admits for this
//! one writer: kn-core's platform export entry point takes a [`DriftExport`], which only this
//! module constructs. Its file texts never leave the run.
//!
//! ```compile_fail
//! // A `DriftExport` cannot be built outside `core_config_git::drift`.
//! let token = core_config_git::drift::DriftExport { _seal: () };
//! ```
//!
//! ```
//! // The type itself is public: kn-core's export takes it by value.
//! fn platform_export(_token: core_config_git::drift::DriftExport) {}
//! ```

use std::collections::BTreeMap;

use futures::future::BoxFuture;
use serde::Serialize;

use crate::client::Client;
use crate::compare::{self, Counts};
use crate::{Code, Connection};

/// The proof that the drift handler asked for the platform export (C10). Only this module
/// constructs one; it is neither `Clone` nor `Default`.
#[derive(Debug)]
pub struct DriftExport {
    _seal: (),
}

/// The host side of a drift run.
pub trait DriftHost: Send + Sync {
    /// The tenant's whole export for `environment` (spec p2/20's label, not the overlay's path),
    /// as the platform, by path.
    fn export<'a>(
        &'a self,
        token: DriftExport,
        environment: &'a str,
    ) -> BoxFuture<'a, Result<BTreeMap<String, String>, Code>>;
}

/// A connected run's inputs.
#[derive(Clone, Copy, Debug)]
pub struct Connected<'a> {
    /// The client of the credential `config.git.credential` names, opened through `config.git`.
    pub client: &'a Client,
    /// The current connection.
    pub connection: &'a Connection,
    /// `config.git.max-tree-entries`.
    pub max_tree_entries: usize,
}

/// A connected run's result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriftDetails {
    /// `written + removed = 0`.
    pub in_sync: bool,
    /// `config.git.environment`.
    pub environment: String,
    /// `owner/name`.
    pub repository: String,
    /// The base branch.
    pub base_branch: String,
    /// Its head.
    pub commit: String,
    /// What a save on that head would change.
    #[serde(flatten)]
    pub counts: Counts,
}

/// The run's output (kn-protocol `config-git-drift-output.v1`): counts and names only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DriftOutput {
    /// `config.git.credential` names a credential.
    pub configured: bool,
    /// The comparison, when configured.
    #[serde(flatten)]
    pub details: Option<DriftDetails>,
}

impl DriftOutput {
    /// `{"configured": false}`.
    pub fn unconfigured() -> Self {
        Self {
            configured: false,
            details: None,
        }
    }
}

/// Runs drift. Without a connection (`None`) it exports nothing and calls nothing.
pub async fn run(connected: Option<Connected<'_>>, host: &dyn DriftHost) -> Result<DriftOutput, Code> {
    let Some(Connected {
        client,
        connection,
        max_tree_entries,
    }) = connected
    else {
        return Ok(DriftOutput::unconfigured());
    };
    let overlay = connection.overlay()?;
    let export = host.export(DriftExport { _seal: () }, &connection.environment).await?;
    let files = compare::files_for(export, &overlay);
    let repository = client.repository().await?;
    let base_branch = connection.base_branch(&repository)?;
    let commit = client.branch_head(&base_branch).await?.ok_or(Code::GitBranchNotFound)?;
    let root_tree = client.commit_tree(&commit).await?;
    let head = compare::listing(client, &root_tree, &connection.path, max_tree_entries).await?;
    let counts = compare::compare(&files, &head, &overlay).counts();
    Ok(DriftOutput {
        configured: true,
        details: Some(DriftDetails {
            in_sync: counts.written + counts.removed == 0,
            environment: connection.environment.clone(),
            repository: client.destination().repository(),
            base_branch,
            commit,
            counts,
        }),
    })
}

#[cfg(test)]
mod tests;
