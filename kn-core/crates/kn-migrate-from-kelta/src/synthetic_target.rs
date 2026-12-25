//! Test-only adapter from the authenticated partial synthetic artifact to KN's typed target
//! journal. The CLI still refuses every import and activation operation. Unsupported source
//! resources are deliberately omitted from this narrow fixture projection and remain blockers.

use std::collections::BTreeMap;
use std::path::Path;

use core_tenancy::migration::{
    CollectionPlan, FieldKind, FieldPlan, MappedId, RecordPlan, SyntheticPlan, TargetIdentity,
};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::artifact::{self, Record};
use crate::report::Blocker;
use crate::source::Release;

const PROJECTION: &str = "SYNTHETIC_PROJECTION_UNSUPPORTED";

/// Expected independent commitments from the isolated test harness.
pub struct Approval {
    /// Exact authenticated source manifest digest, computed independently by the harness.
    pub manifest_digest: [u8; 32],
    /// Exact installed target migration history digest.
    pub target_schema_digest: [u8; 32],
    /// Exact approved synthetic target database and cluster identity.
    pub target: TargetIdentity,
}

/// A sanitized rejection of the synthetic fixture. No source row values enter this error.
#[derive(Debug, thiserror::Error)]
#[error("synthetic artifact target plan rejected")]
pub struct PlanError;

/// Opens and verifies the entire encrypted artifact before returning any import plan. The
/// caller supplies an independent manifest commitment and a dedicated synthetic target.
/// Only the single-collection fixture and its STRING/INTEGER/BOOLEAN values are supported.
pub fn load_plan(
    path: &Path,
    key_path: &Path,
    source_tag: &str,
    tenant_slug: &str,
    approval: Approval,
) -> Result<SyntheticPlan, PlanError> {
    let release = Release::supported(source_tag).map_err(|_| PlanError)?;
    // Never put user or credential rows into the typed target projection.
    let mut projection = Projection::default();
    let verified = artifact::verify_with(path, key_path, &release, source_tag, tenant_slug, |record| {
        projection.accept(record)
    })
    .map_err(|_| PlanError)?;
    if verified.commitment != approval.manifest_digest {
        return Err(PlanError);
    }
    let (tenant, name, collection) = projection.finish(tenant_slug).map_err(|_| PlanError)?;
    Ok(SyntheticPlan {
        run: verified.evidence.run_id,
        tenant,
        slug: tenant_slug.to_owned(),
        name,
        source_commit: verified.source_commit,
        source_manifest_digest: verified.commitment,
        target_schema_digest: approval.target_schema_digest,
        target: approval.target,
        collection,
    })
}

#[derive(Default)]
struct Projection {
    tenant: Option<(MappedId, Value)>,
    collection: Option<(MappedId, Value, String)>,
    fields: Vec<(MappedId, Value)>,
    records: Vec<(MappedId, Value)>,
}

fn unsupported() -> Blocker {
    Blocker::new(PROJECTION)
}

fn mapped(record: &Record) -> MappedId {
    let mut digest = Sha256::new();
    for part in [record.dataset.as_bytes(), record.legacy_id.as_bytes()] {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part);
    }
    MappedId {
        source_digest: digest.finalize().into(),
        target: record.target_id,
    }
}

fn string<'a>(row: &'a Value, field: &str) -> Result<&'a str, Blocker> {
    row.get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(unsupported)
}

impl Projection {
    fn accept(&mut self, record: &Record) -> Result<(), Blocker> {
        match record.dataset.as_str() {
            "public.tenant" | "public.collection" | "public.field" | "physical.collection-1" => {}
            dataset if dataset.starts_with("physical.") => return Err(unsupported()),
            _ => return Ok(()),
        }
        let row = serde_json::from_str(&record.row_json).map_err(|_| unsupported())?;
        let identity = mapped(record);
        match record.dataset.as_str() {
            "public.tenant" if self.tenant.is_none() => self.tenant = Some((identity, row)),
            "public.collection" if self.collection.is_none() => {
                self.collection = Some((identity, row, record.legacy_id.clone()));
            }
            "public.field" if self.fields.len() < 32 => self.fields.push((identity, row)),
            "physical.collection-1" if self.records.len() < 1000 => self.records.push((identity, row)),
            _ => return Err(unsupported()),
        }
        Ok(())
    }

    fn finish(self, tenant_slug: &str) -> Result<(MappedId, String, CollectionPlan), Blocker> {
        let (tenant, tenant_row) = self.tenant.ok_or_else(unsupported)?;
        if string(&tenant_row, "slug")? != tenant_slug {
            return Err(unsupported());
        }
        let name = string(&tenant_row, "name")?.to_owned();
        let (collection, collection_row, legacy_collection) = self.collection.ok_or_else(unsupported)?;
        let collection_name = string(&collection_row, "name")?.to_owned();
        let mut columns = BTreeMap::new();
        let mut fields = Vec::new();
        for (identity, field) in self.fields {
            if string(&field, "collection_id")? != legacy_collection {
                return Err(unsupported());
            }
            let name = string(&field, "name")?.to_owned();
            let column = string(&field, "column_name")?.to_owned();
            let kind = match string(&field, "type")? {
                "STRING" => FieldKind::String,
                "INTEGER" => FieldKind::Integer,
                "BOOLEAN" => FieldKind::Boolean,
                _ => return Err(unsupported()),
            };
            if columns.insert(column, name.clone()).is_some() {
                return Err(unsupported());
            }
            fields.push(FieldPlan { identity, name, kind });
        }
        if fields.is_empty() || self.records.is_empty() {
            return Err(unsupported());
        }
        let mut records = Vec::new();
        for (identity, row) in self.records {
            let row = row.as_object().ok_or_else(unsupported)?;
            if row.keys().any(|key| {
                !columns.contains_key(key)
                    && !matches!(
                        key.as_str(),
                        "id" | "created_by" | "updated_by" | "created_at" | "updated_at" | "record_type_id"
                    )
            }) || row.get("record_type_id").is_some_and(|value| !value.is_null())
            {
                return Err(unsupported());
            }
            let values = columns
                .iter()
                .map(|(column, name)| {
                    row.get(column)
                        .map(|value| (name.clone(), value.clone()))
                        .ok_or_else(unsupported)
                })
                .collect::<Result<_, _>>()?;
            records.push(RecordPlan { identity, values });
        }
        // The fixture has one collection, no imported wire-ID mapping. A fixed, fixture-only
        // prefix is reserved by the target's normal collection pipeline.
        Ok((
            tenant,
            name,
            CollectionPlan {
                identity: collection,
                name: collection_name,
                prefix: "mgr".into(),
                fields,
                records,
            },
        ))
    }
}
