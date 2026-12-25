use serde::Serialize;

use crate::Operation;

#[derive(Serialize)]
#[cfg_attr(test, derive(Debug))]
pub(crate) struct Blocker {
    code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    table: Option<String>,
}

impl Blocker {
    pub(crate) fn new(code: &'static str) -> Self {
        Self { code, table: None }
    }

    pub(crate) fn table(code: &'static str, table: String) -> Self {
        Self {
            code,
            table: Some(table),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SourceEvidence {
    pub(crate) tag: String,
    pub(crate) commit: String,
    pub(crate) history_kind: &'static str,
    pub(crate) version: String,
    pub(crate) migration_count: usize,
    pub(crate) history_digest: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TableCensus {
    pub(crate) table: String,
    pub(crate) selected_rows: i64,
    pub(crate) classification: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Census {
    pub(crate) selected_tenant_count: u8,
    pub(crate) linked_sandbox_count: i64,
    pub(crate) tables: Vec<TableCensus>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Report {
    operation: Operation,
    status: &'static str,
    migration_ready: bool,
    pub(crate) blockers: Vec<Blocker>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source: Option<SourceEvidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) census: Option<Census>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) diagnostic_artifact: Option<ArtifactEvidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) identity_projection: Option<crate::identity_mapper::Evidence>,
}

impl Report {
    pub(crate) fn new(operation: Operation) -> Self {
        Self {
            operation,
            status: "ready",
            migration_ready: false,
            blockers: Vec::new(),
            source: None,
            census: None,
            diagnostic_artifact: None,
            identity_projection: None,
        }
    }

    pub(crate) fn block(&mut self, blocker: Blocker) {
        self.status = "blocked";
        self.blockers.push(blocker);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ArtifactEvidence {
    pub(crate) run_id: uuid::Uuid,
    pub(crate) row_count: u64,
    pub(crate) dataset_count: usize,
    pub(crate) integrity_verified: bool,
}
