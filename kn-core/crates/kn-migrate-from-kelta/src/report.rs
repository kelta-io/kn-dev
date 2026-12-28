use serde::Serialize;

use crate::Operation;

#[derive(Serialize)]
#[cfg_attr(test, derive(Debug))]
pub(crate) struct Blocker {
    code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    table: Option<String>,
    #[serde(flatten)]
    place: Option<Box<Place>>,
}

/// Where in a data import a rule refused, with no name and no value of the tenant's (kn-dev spec
/// p7/03 R23).
#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Place {
    /// The target field's id, or a system collection's field name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) field: Option<String>,
    /// A source column's place in the table's alphabetical column list, from 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) column: Option<usize>,
    /// The code of the target's own check.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) constraint: Option<String>,
    /// How many rows it refused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) rows: Option<u64>,
    /// The first of them: its place in the table's export order, from 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) first_row: Option<u64>,
}

impl Blocker {
    pub(crate) fn new(code: &'static str) -> Self {
        Self {
            code,
            table: None,
            place: None,
        }
    }

    #[cfg(feature = "configured-target")]
    pub(crate) fn at(code: &'static str, table: String, place: Place) -> Self {
        Self {
            place: Some(Box::new(place)),
            ..Self::table(code, table)
        }
    }

    #[cfg(test)]
    pub(crate) fn code(&self) -> &'static str {
        self.code
    }

    pub(crate) fn table(code: &'static str, table: String) -> Self {
        Self {
            code,
            table: Some(table),
            place: None,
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
    #[cfg(feature = "configured-target")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) data_import: Option<crate::configured::Evidence>,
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
            #[cfg(feature = "configured-target")]
            data_import: None,
        }
    }

    pub(crate) fn block(&mut self, blocker: Blocker) {
        self.status = "blocked";
        self.blockers.push(blocker);
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ArtifactEvidence {
    pub(crate) run_id: uuid::Uuid,
    pub(crate) row_count: u64,
    pub(crate) dataset_count: usize,
    pub(crate) integrity_verified: bool,
}
