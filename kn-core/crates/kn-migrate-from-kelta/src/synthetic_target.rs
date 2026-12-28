//! Test-only adapter from the authenticated partial synthetic artifact to KN's typed target
//! journal. The CLI still refuses every import and activation operation. Unsupported source
//! resources are deliberately omitted from this narrow fixture projection and remain blockers.

use std::collections::BTreeMap;
use std::path::Path;

use core_tenancy::migration::{
    CollectionPlan, FieldKind, FieldPlan, MappedId, RecordPlan, RecordProvenance, SyntheticPlan, TargetIdentity,
};
use serde_json::{Value, value::RawValue};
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
/// Supports bounded synthetic collections, explicitly typed fields and optional typed lookups.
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
    let (tenant, name, collections) = projection
        .finish(tenant_slug, &verified.physical_collections)
        .map_err(|_| PlanError)?;
    let plan = SyntheticPlan {
        run: verified.evidence.run_id,
        tenant,
        slug: tenant_slug.to_owned(),
        name,
        source_commit: verified.source_commit,
        source_manifest_digest: verified.commitment,
        target_schema_digest: approval.target_schema_digest,
        target: approval.target,
        collections,
    };
    plan.validate().map_err(|_| PlanError)?;
    Ok(plan)
}

#[derive(Default)]
struct Projection {
    tenant: Option<(MappedId, Value)>,
    collections: BTreeMap<String, (MappedId, Value)>,
    fields: Vec<(MappedId, Value)>,
    records: BTreeMap<String, Vec<PhysicalRecord>>,
}

struct PhysicalRecord {
    identity: MappedId,
    row: Value,
    legacy_id: String,
    raw: BTreeMap<String, Box<RawValue>>,
}

fn unsupported() -> Blocker {
    Blocker::new(PROJECTION)
}

pub(crate) fn identity_digest(dataset: &str, legacy_id: &str) -> [u8; 32] {
    let mut digest = Sha256::new();
    for part in [dataset.as_bytes(), legacy_id.as_bytes()] {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part);
    }
    digest.finalize().into()
}

fn mapped(record: &Record) -> MappedId {
    MappedId {
        source_digest: identity_digest(&record.dataset, &record.legacy_id),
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
            "public.tenant" | "public.collection" | "public.field" => {}
            dataset if dataset.starts_with("physical.collection-") => {}
            _ => return Ok(()),
        }
        let row = serde_json::from_str(&record.row_json).map_err(|_| unsupported())?;
        let identity = mapped(record);
        match record.dataset.as_str() {
            "public.tenant" if self.tenant.is_none() => self.tenant = Some((identity, row)),
            "public.collection" if self.collections.len() < 16 => {
                if self
                    .collections
                    .insert(record.legacy_id.clone(), (identity, row))
                    .is_some()
                {
                    return Err(unsupported());
                }
            }
            "public.field" if self.fields.len() < 16 * 32 => self.fields.push((identity, row)),
            dataset
                if dataset.starts_with("physical.collection-")
                    && self.records.values().map(Vec::len).sum::<usize>() < 1000 =>
            {
                let raw = serde_json::from_str(&record.row_json).map_err(|_| unsupported())?;
                self.records
                    .entry(dataset.to_owned())
                    .or_default()
                    .push(PhysicalRecord {
                        identity,
                        row,
                        legacy_id: record.legacy_id.clone(),
                        raw,
                    })
            }
            _ => return Err(unsupported()),
        }
        Ok(())
    }

    fn finish(
        self,
        tenant_slug: &str,
        physical_collections: &BTreeMap<String, String>,
    ) -> Result<(MappedId, String, Vec<CollectionPlan>), Blocker> {
        let (tenant, tenant_row) = self.tenant.ok_or_else(unsupported)?;
        if string(&tenant_row, "slug")? != tenant_slug {
            return Err(unsupported());
        }
        let name = string(&tenant_row, "name")?.to_owned();
        if physical_collections.len() != self.collections.len() || self.collections.is_empty() {
            return Err(unsupported());
        }
        let catalog: BTreeMap<String, (String, uuid::Uuid)> = self
            .collections
            .iter()
            .map(|(id, (mapped, row))| Ok((id.clone(), (string(row, "name")?.to_owned(), mapped.target))))
            .collect::<Result<_, Blocker>>()?;
        let names: BTreeMap<_, _> = catalog.values().map(|(name, id)| (name.clone(), *id)).collect();
        if names.len() != catalog.len() {
            return Err(unsupported());
        }
        let mut fields_by_collection: BTreeMap<String, Vec<(MappedId, Value)>> = BTreeMap::new();
        for (id, row) in self.fields {
            fields_by_collection
                .entry(string(&row, "collection_id")?.to_owned())
                .or_default()
                .push((id, row));
        }
        let mut source_records = self.records;
        let mut records_by_collection = BTreeMap::new();
        let mut record_targets = BTreeMap::new();
        for (dataset, legacy_id) in physical_collections {
            let (_, target_id) = catalog.get(legacy_id).ok_or_else(unsupported)?;
            let records = source_records.remove(dataset).unwrap_or_default();
            let identities: BTreeMap<_, _> = records
                .iter()
                .map(|r| (r.legacy_id.clone(), r.identity.target))
                .collect();
            if identities.len() != records.len()
                || record_targets.insert(*target_id, identities).is_some()
                || records_by_collection.insert(legacy_id.clone(), records).is_some()
            {
                return Err(unsupported());
            }
        }
        if !source_records.is_empty() {
            return Err(unsupported());
        }
        let lookup_catalog = LookupCatalog {
            definitions: catalog,
            names,
            records: record_targets,
        };
        let mut collections = Vec::new();
        for (index, (legacy_id, (identity, collection_row))) in self.collections.into_iter().enumerate() {
            let source_fields = fields_by_collection.remove(&legacy_id).ok_or_else(unsupported)?;
            let source_records = records_by_collection.remove(&legacy_id).ok_or_else(unsupported)?;
            let prefix = format!(
                "mg{}",
                char::from(b'a' + u8::try_from(index).map_err(|_| unsupported())?)
            );
            collections.push(build_collection(
                identity,
                collection_row,
                source_fields,
                source_records,
                prefix,
                &lookup_catalog,
            )?);
        }
        if !fields_by_collection.is_empty() || !records_by_collection.is_empty() {
            return Err(unsupported());
        }
        Ok((tenant, name, collections))
    }
}

struct LookupCatalog {
    definitions: BTreeMap<String, (String, uuid::Uuid)>,
    names: BTreeMap<String, uuid::Uuid>,
    records: BTreeMap<uuid::Uuid, BTreeMap<String, uuid::Uuid>>,
}

fn build_collection(
    collection: MappedId,
    collection_row: Value,
    source_fields: Vec<(MappedId, Value)>,
    source_records: Vec<PhysicalRecord>,
    prefix: String,
    catalog: &LookupCatalog,
) -> Result<CollectionPlan, Blocker> {
    let collection_name = string(&collection_row, "name")?.to_owned();
    if collection_row.get("active") != Some(&Value::Bool(true))
        || string(&collection_row, "owner_scope")? != "NONE"
        || ["system_collection", "capture_geo", "track_history"]
            .iter()
            .any(|key| collection_row.get(key) == Some(&Value::Bool(true)))
        || [
            "adapter_config",
            "display_field_id",
            "owner_field",
            "description",
            "path",
            "display_name",
        ]
        .iter()
        .any(|key| collection_row.get(key).is_some_and(|value| !value.is_null()))
    {
        return Err(unsupported());
    }
    let mut columns = BTreeMap::new();
    let mut fields = Vec::new();
    for (identity, field) in source_fields {
        if field.get("active") != Some(&Value::Bool(true))
            || [
                "system_maintained",
                "unique_constraint",
                "indexed",
                "track_history",
                "immutable",
                "cascade_delete",
                "searchable",
            ]
            .iter()
            .any(|key| field.get(key) == Some(&Value::Bool(true)))
            || [
                "default_value",
                "auto_number_sequence_name",
                "relationship_name",
                "description",
                "display_name",
            ]
            .iter()
            .any(|key| field.get(key).is_some_and(|value| !value.is_null()))
            || ["constraints", "field_type_config"].iter().any(|key| {
                field
                    .get(key)
                    .is_some_and(|value| !value.is_null() && value.as_object().is_none_or(|map| !map.is_empty()))
            })
            || field
                .get("field_order")
                .and_then(Value::as_i64)
                .is_some_and(|order| order != 0)
        {
            return Err(unsupported());
        }
        let required = field.get("required").and_then(Value::as_bool).ok_or_else(unsupported)?;
        let name = string(&field, "name")?.to_owned();
        let column = string(&field, "column_name")?.to_owned();
        let kind = match string(&field, "type")? {
            "STRING" => FieldKind::String,
            "INTEGER" => FieldKind::Integer,
            "LONG" => FieldKind::Long,
            "DOUBLE" => FieldKind::Double,
            "PERCENT" => FieldKind::Percent,
            "DATE" => FieldKind::Date,
            "DATETIME" => FieldKind::Datetime,
            "LOOKUP" | "REFERENCE" => FieldKind::Lookup,
            "BOOLEAN" => FieldKind::Boolean,
            _ => return Err(unsupported()),
        };
        let reference_id = field.get("reference_collection_id").and_then(Value::as_str);
        let reference_name = field.get("reference_target").and_then(Value::as_str);
        let relationship = field.get("relationship_type").and_then(Value::as_str);
        let reference_collection = if kind == FieldKind::Lookup {
            if required || relationship.is_some_and(|kind| kind != "LOOKUP") {
                return Err(unsupported());
            }
            let by_id = reference_id
                .map(|id| {
                    catalog
                        .definitions
                        .get(id)
                        .map(|(_, target)| *target)
                        .ok_or_else(unsupported)
                })
                .transpose()?;
            let by_name = reference_name
                .map(|name| catalog.names.get(name).copied().ok_or_else(unsupported))
                .transpose()?;
            if by_id.zip(by_name).is_some_and(|(a, b)| a != b) {
                return Err(unsupported());
            }
            Some(by_id.or(by_name).ok_or_else(unsupported)?)
        } else {
            if reference_id.is_some() || reference_name.is_some() || relationship.is_some() {
                return Err(unsupported());
            }
            None
        };
        if columns
            .insert(column, (name.clone(), kind, reference_collection))
            .is_some()
        {
            return Err(unsupported());
        }
        fields.push(FieldPlan {
            identity,
            name,
            kind,
            required,
            reference_collection,
        });
    }
    if fields.is_empty() {
        return Err(unsupported());
    }
    let mut records = Vec::new();
    let no_targets = BTreeMap::new();
    for physical in source_records {
        let row = physical.row.as_object().ok_or_else(unsupported)?;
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
            .map(|(column, (name, kind, reference_collection))| {
                let value = row.get(column).ok_or_else(unsupported)?;
                Ok((
                    name.clone(),
                    normalize(
                        *kind,
                        value,
                        physical.raw.get(column).ok_or_else(unsupported)?.get(),
                        reference_collection
                            .map(|id| catalog.records.get(&id).ok_or_else(unsupported))
                            .transpose()?
                            .unwrap_or(&no_targets),
                    )?,
                ))
            })
            .collect::<Result<_, _>>()?;
        let actor = |key: &str| -> Result<Option<[u8; 32]>, Blocker> {
            match row.get(key).ok_or_else(unsupported)? {
                Value::Null => Ok(None),
                Value::String(actor) if !actor.is_empty() => Ok(Some(identity_digest("public.platform_user", actor))),
                _ => Err(unsupported()),
            }
        };
        let provenance = RecordProvenance {
            created_at: utc(row.get("created_at").ok_or_else(unsupported)?)?,
            updated_at: utc(row.get("updated_at").ok_or_else(unsupported)?)?,
            created_by: actor("created_by")?,
            updated_by: actor("updated_by")?,
        };
        records.push(RecordPlan {
            identity: physical.identity,
            values,
            provenance,
        });
    }
    Ok(CollectionPlan {
        identity: collection,
        name: collection_name,
        prefix,
        fields,
        records,
    })
}

/// The synthetic fixture uses the pinned runtime's UTC interpretation of local datetime
/// strings (PhysicalTableStorageAdapter.convertValueForStorage). An actual deployment's
/// historical timezone convention still needs independent approval. Reject offset-bearing or
/// sub-microsecond physical values.
fn utc(value: &Value) -> Result<String, Blocker> {
    let source = value.as_str().ok_or_else(unsupported)?;
    // The verified PostgreSQL source column is timestamp without time zone. A forged
    // offset-bearing value must never be silently interpreted as UTC.
    let clock = source.get(10..).ok_or_else(unsupported)?;
    if !clock.starts_with('T') || clock.contains(['+', '-', 'Z', 'z', '[', ']']) {
        return Err(unsupported());
    }
    let civil = source.parse::<jiff::civil::DateTime>().map_err(|_| unsupported())?;
    if civil.subsec_nanosecond() % 1000 != 0 {
        return Err(unsupported());
    }
    let timestamp = format!("{civil}Z")
        .parse::<jiff::Timestamp>()
        .map_err(|_| unsupported())?;
    Ok(timestamp.to_string())
}

fn normalize(
    kind: FieldKind,
    value: &Value,
    raw: &str,
    targets: &BTreeMap<String, uuid::Uuid>,
) -> Result<Value, Blocker> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    match kind {
        FieldKind::Lookup => {
            let id = value
                .as_str()
                .and_then(|source| targets.get(source))
                .ok_or_else(unsupported)?;
            Ok(Value::String(id.to_string()))
        }
        FieldKind::Datetime => Ok(Value::String(utc(value)?)),
        FieldKind::Date => {
            let source = value.as_str().ok_or_else(unsupported)?;
            let date = source.parse::<jiff::civil::Date>().map_err(|_| unsupported())?;
            if source != date.to_string() {
                return Err(unsupported());
            }
            Ok(Value::String(date.to_string()))
        }
        FieldKind::Percent => {
            // V227 physical numeric(8,4) has only eight digits. Refuse any illegal precision
            // before conversion; canonical target decimal text retains four decimal places.
            value.as_number().ok_or_else(unsupported)?;
            let mut decimal = rust_decimal::Decimal::from_str_exact(raw).map_err(|_| unsupported())?;
            if decimal.scale() > 4 || decimal.abs() >= rust_decimal::Decimal::from(10_000) {
                return Err(unsupported());
            }
            decimal.rescale(4);
            Ok(Value::String(decimal.to_string()))
        }
        FieldKind::String if value.is_string() => Ok(value.clone()),
        FieldKind::Integer if value.as_i64().is_some_and(|n| i32::try_from(n).is_ok()) => Ok(value.clone()),
        FieldKind::Long if value.as_i64().is_some() => Ok(value.clone()),
        FieldKind::Double
            if value
                .as_f64()
                .is_some_and(|n| n.is_finite() && !(n == 0.0 && raw.starts_with('-'))) =>
        {
            Ok(value.clone())
        }
        FieldKind::Boolean if value.is_boolean() => Ok(value.clone()),
        _ => Err(unsupported()),
    }
}

/// Load the identity plan independently from the authenticated artifact. The base target plan
/// already binds the exact run, core schema, slug, tenant and target database; the identity
/// stage adds its separately approved identity module schema commitment.
pub fn load_identity_plan(
    path: &Path,
    key_path: &Path,
    source_tag: &str,
    base: &SyntheticPlan,
    identity_schema_digest: [u8; 32],
) -> Result<core_tenancy::migration::identity::Plan, PlanError> {
    let release = Release::supported(source_tag).map_err(|_| PlanError)?;
    let mut projection = crate::identity_mapper::Projection::default();
    let verified = artifact::verify_with(path, key_path, &release, source_tag, &base.slug, |record| {
        projection.accept(record)
    })
    .map_err(|_| PlanError)?;
    if verified.commitment != base.source_manifest_digest
        || verified.evidence.run_id != base.run
        || verified.source_commit != base.source_commit
    {
        return Err(PlanError);
    }
    let plan = projection
        .finish(&verified.snapshot_time)
        .map_err(|_| PlanError)?
        .target_plan(verified.evidence.run_id, verified.commitment, identity_schema_digest)
        .map_err(|_| PlanError)?;
    if plan.tenant != base.tenant.target {
        return Err(PlanError);
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use serde_json::json;

    #[test]
    fn physical_values_reconcile_exact_precision_and_nulls() {
        let targets = BTreeMap::new();
        let wide = json!(9_007_199_254_740_993_i64);
        assert_eq!(
            normalize(FieldKind::Long, &wide, "9007199254740993", &targets).ok(),
            Some(wide.clone())
        );
        assert!(normalize(FieldKind::Integer, &wide, "9007199254740993", &targets).is_err());
        assert_eq!(
            normalize(FieldKind::Percent, &json!(-9999.9999), "-9999.9999", &targets).ok(),
            Some(json!("-9999.9999"))
        );
        assert_eq!(
            normalize(FieldKind::Percent, &json!(12.34), "12.3400", &targets).ok(),
            Some(json!("12.3400"))
        );
        assert!(normalize(FieldKind::Percent, &json!(12.34567), "12.34567", &targets).is_err());
        assert!(normalize(FieldKind::Double, &json!(-0.0), "-0.0", &targets).is_err());
        assert_eq!(
            normalize(FieldKind::Long, &Value::Null, "null", &targets).ok(),
            Some(Value::Null)
        );
    }

    #[test]
    fn physical_datetime_and_lookup_refuse_ambiguous_source_values() {
        let mapped = uuid::Uuid::now_v7();
        let targets = BTreeMap::from([("legacy-id".into(), mapped)]);
        assert_eq!(
            normalize(FieldKind::Datetime, &json!("2026-01-02T03:04:05.123456"), "", &targets).ok(),
            Some(json!("2026-01-02T03:04:05.123456Z"))
        );
        assert!(normalize(FieldKind::Datetime, &json!("2026-01-02T03:04:05+02:00"), "", &targets).is_err());
        assert!(normalize(FieldKind::Datetime, &json!("2026-01-02T03:04:05.1234567"), "", &targets).is_err());
        assert_eq!(
            normalize(FieldKind::Lookup, &json!("legacy-id"), "", &targets).ok(),
            Some(json!(mapped))
        );
        assert!(normalize(FieldKind::Lookup, &json!("missing-id"), "", &targets).is_err());
        assert_eq!(
            normalize(FieldKind::Lookup, &Value::Null, "null", &targets).ok(),
            Some(Value::Null)
        );
    }
}
