//! The snapshot's shape (kn-dev spec p6/12 C11–C14, C19): the record a generation read, as the
//! renderer's typed values (kn-protocol `documents/render-values.v1`).
//!
//! The input is the JSON:API document of one record read with the template's include paths and
//! sparse fieldsets ([`crate::templates::plan`]). Every value is typed, never formatted (C12):
//! decimals and integers as text, a currency with its code, a picklist with its labels and
//! codes, a date-time converted to the document's zone with its offset (C14, the bundled
//! `jiff-tzdb`, never the host's), rich text (a `rich-text.v1` document) mapped onto the renderer's blocks, and every C0 and
//! C1 control character but tab and line feed replaced by U+FFFD (C19, R3).
//!
//! A to-one hop whose linkage is set but whose target the snapshot lacks is
//! [`ShapeError::RecordHidden`] (C11); to-many rows the reader could not read are simply absent.

pub mod rich;

use std::collections::{BTreeMap, BTreeSet};

use core_catalogs::StorageType;
use core_model::{Collection, Field};
use jiff::tz::TimeZone;
use serde_json::{Map, Value, json};

use crate::templates::Model;
use crate::templates::plan::ReadPlan;

/// `documents.max-table-rows`.
pub const MAX_TABLE_ROWS: &str = "documents.max-table-rows";
/// `documents.max-records-used`.
pub const MAX_RECORDS_USED: &str = "documents.max-records-used";

/// The snapshot's limits (Generate step 7).
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// `documents.max-table-rows`: rows of one to-many hop, counted before a table's `where`.
    pub max_table_rows: u64,
    /// `documents.max-records-used`.
    pub max_records: u64,
    /// `documents.max-data-bytes`: the shaped values' JSON bytes, and the rich text parse.
    pub max_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_table_rows: 1000,
            max_records: 5000,
            max_bytes: 4_194_304,
        }
    }
}

/// Why a snapshot cannot be shaped.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ShapeError {
    /// `422 DOCUMENT_RECORD_HIDDEN`: a to-one hop's target is not readable; the node's pointer.
    #[error("a record the template shows is not readable")]
    RecordHidden {
        /// The template node.
        node: String,
    },
    /// `422 DOCUMENT_DATA_TOO_LARGE`: `rows`, `records` or `bytes`, with its limit.
    #[error("the record's data is past its {reason} limit")]
    TooLarge {
        /// `rows`, `records` or `bytes`.
        reason: &'static str,
        /// The limit.
        limit: u64,
    },
}

/// One record a document shows: its collection and id (C24's records used).
pub type RecordUsed = (String, String);

/// What [`values`] made.
#[derive(Clone, Debug, PartialEq)]
pub struct Shaped {
    /// The `values` of the render request: `{root: record}`.
    pub values: Value,
    /// Every record the snapshot holds: the root and every included resource.
    pub records: BTreeSet<RecordUsed>,
}

/// Replaces every C0 and C1 control character but tab and line feed with U+FFFD (C19, R3).
pub fn clean_text(text: &str) -> String {
    text.chars()
        .map(|c| {
            let code = u32::from(c);
            let control = code < 0x20 || (0x7f..=0x9f).contains(&code);
            if control && c != '\t' && c != '\n' {
                '\u{FFFD}'
            } else {
                c
            }
        })
        .collect()
}

/// The time zone `name` from the bundled database, never the host's (C14); `None` when the
/// database does not know it.
pub fn time_zone(name: &str) -> Option<TimeZone> {
    if name == "UTC" {
        return Some(TimeZone::UTC);
    }
    let (canonical, bytes) = jiff_tzdb::get(name)?;
    TimeZone::tzif(canonical, bytes).ok()
}

/// The bundled database's IANA release (`2025b`), stored with the renderer's version (C14, C17).
pub fn tzdb_release() -> &'static str {
    jiff_tzdb::VERSION.unwrap_or("unknown")
}

/// `timestamp` (RFC 3339) as a local date-time in `zone` with its offset:
/// `2026-11-24T10:15:00+01:00`, fractional seconds only when present.
pub fn local_datetime(timestamp: &str, zone: &TimeZone) -> Option<String> {
    let instant: jiff::Timestamp = timestamp.parse().ok()?;
    let zoned = instant.to_zoned(zone.clone());
    Some(zoned.strftime("%Y-%m-%dT%H:%M:%S%.f%:z").to_string())
}

/// A JSON number or numeric string as plain decimal text (never a float's exponent).
pub(crate) fn decimal_text(value: &Value) -> Option<String> {
    let text = match value {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => return None,
    };
    let parsed = if text.contains(['e', 'E']) {
        rust_decimal::Decimal::from_scientific(&text).ok()?
    } else {
        text.parse::<rust_decimal::Decimal>().ok()?
    };
    Some(parsed.normalize().to_string())
}

fn integer_text(value: &Value) -> Option<String> {
    match value {
        Value::Number(n) if n.is_i64() || n.is_u64() => Some(n.to_string()),
        Value::Number(_) | Value::String(_) => {
            let decimal = decimal_text(value)?;
            decimal.parse::<i64>().ok().map(|n| n.to_string())
        }
        _ => None,
    }
}

/// A picklist's labels by code, from the field's own options; a code with no option is its own
/// label.
fn labels(field: &Field) -> BTreeMap<String, String> {
    field
        .spec
        .picklist
        .as_ref()
        .and_then(|p| p.get("values"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|option| {
            let code = option.get("value")?.as_str()?;
            let label = option.get("label").and_then(Value::as_str).unwrap_or(code);
            Some((code.to_owned(), label.to_owned()))
        })
        .collect()
}

/// The typed value of `field`'s `raw` attribute (C12); `null` for an absent value.
pub(crate) fn typed(
    _collection: &Collection,
    field: &Field,
    raw: &Value,
    _attributes: &Map<String, Value>,
    zone: &TimeZone,
    max_bytes: u64,
) -> Value {
    if raw.is_null() {
        return Value::Null;
    }
    match field.spec.type_key.as_str() {
        // Kn-dev spec p10/03 R36: the value is the money object, in its own currency.
        "MONEY" => {
            return match (
                raw.get("amount").and_then(Value::as_str),
                raw.get("currency").and_then(Value::as_str),
            ) {
                (Some(value), code) => json!({"type": "currency", "value": value, "currency": code}),
                _ => Value::Null,
            };
        }
        "PICKLIST" | "MULTI_PICKLIST" => {
            let labels = labels(field);
            let codes: Vec<String> = match raw {
                Value::Array(items) => items.iter().filter_map(Value::as_str).map(clean_text).collect(),
                Value::String(code) => vec![clean_text(code)],
                _ => Vec::new(),
            };
            let shown: Vec<String> = codes
                .iter()
                .map(|code| clean_text(labels.get(code).map_or(code, String::as_str)))
                .collect();
            return json!({"type": "picklist", "value": shown, "codes": codes});
        }
        "RICH_TEXT" => return json!({"type": "richText", "value": rich::shape(raw, max_bytes)}),
        _ => {}
    }
    match field.storage() {
        StorageType::Integer => integer_text(raw).map_or(Value::Null, |v| json!({"type": "integer", "value": v})),
        StorageType::Float | StorageType::Decimal => {
            decimal_text(raw).map_or(Value::Null, |v| json!({"type": "decimal", "value": v}))
        }
        StorageType::Boolean => raw
            .as_bool()
            .map_or(Value::Null, |v| json!({"type": "boolean", "value": v})),
        StorageType::Date => raw
            .as_str()
            .and_then(|s| s.get(..10))
            .map_or(Value::Null, |v| json!({"type": "date", "value": v})),
        StorageType::Datetime => raw
            .as_str()
            .and_then(|s| local_datetime(s, zone))
            .map_or(Value::Null, |v| json!({"type": "datetime", "value": v})),
        _ => match raw {
            Value::String(s) => json!({"type": "text", "value": clean_text(s)}),
            Value::Number(n) => json!({"type": "text", "value": n.to_string()}),
            Value::Bool(b) => json!({"type": "text", "value": b.to_string()}),
            _ => Value::Null,
        },
    }
}

/// The snapshot document's resources by `(type, id)`.
pub(crate) struct Index<'d> {
    resources: BTreeMap<(String, String), &'d Value>,
}

impl<'d> Index<'d> {
    pub(crate) fn of(document: &'d Value) -> Self {
        let mut resources = BTreeMap::new();
        let mut add = |resource: &'d Value| {
            if let (Some(t), Some(id)) = (
                resource.get("type").and_then(Value::as_str),
                resource.get("id").and_then(Value::as_str),
            ) {
                resources.insert((t.to_owned(), id.to_owned()), resource);
            }
        };
        if let Some(data) = document.get("data") {
            add(data);
        }
        for resource in document.get("included").and_then(Value::as_array).into_iter().flatten() {
            add(resource);
        }
        Self { resources }
    }

    pub(crate) fn get(&self, linkage: &Value) -> Option<&'d Value> {
        let t = linkage.get("type")?.as_str()?;
        let id = linkage.get("id")?.as_str()?;
        self.resources.get(&(t.to_owned(), id.to_owned())).copied()
    }
}

struct Shaper<'a> {
    model: &'a Model,
    index: Index<'a>,
    zone: &'a TimeZone,
    limits: Limits,
}

impl Shaper<'_> {
    /// Adds `segments` of `resource` (a record of `collection`) to `fields`.
    fn add(
        &self,
        fields: &mut Map<String, Value>,
        collection: &Collection,
        resource: &Value,
        segments: &[String],
        node: &str,
    ) -> Result<(), ShapeError> {
        let Some((segment, rest)) = segments.split_first() else {
            return Ok(());
        };
        let empty = Map::new();
        let attributes = resource.get("attributes").and_then(Value::as_object).unwrap_or(&empty);
        let relationship = resource.pointer(&format!("/relationships/{segment}/data"));
        if let Some(field) = collection.own_field(segment)
            && field.relationship().is_none()
        {
            let raw = attributes.get(segment.as_str()).unwrap_or(&Value::Null);
            fields.insert(
                segment.clone(),
                typed(collection, field, raw, attributes, self.zone, self.limits.max_bytes),
            );
            for companion in collection.companions_of(field.name()) {
                let raw = attributes.get(companion.name()).unwrap_or(&Value::Null);
                fields
                    .entry(companion.name().to_owned())
                    .or_insert_with(|| typed(collection, companion, raw, attributes, self.zone, self.limits.max_bytes));
            }
            return Ok(());
        }
        match relationship {
            // A to-many hop: the rows the reader could read, as read.
            Some(Value::Array(linkage)) => {
                if linkage.len() as u64 > self.limits.max_table_rows {
                    return Err(ShapeError::TooLarge {
                        reason: "rows",
                        limit: self.limits.max_table_rows,
                    });
                }
                let existing = fields.remove(segment.as_str());
                let mut items: Vec<Value> = match existing {
                    Some(Value::Object(list)) => {
                        list.get("items").and_then(Value::as_array).cloned().unwrap_or_default()
                    }
                    _ => Vec::new(),
                };
                let mut position = 0;
                for link in linkage {
                    let Some(row) = self.index.get(link) else { continue };
                    let Some(child) = row.get("type").and_then(Value::as_str).and_then(|t| self.model.get(t)) else {
                        continue;
                    };
                    if items.len() <= position {
                        items.push(json!({"type": "record", "fields": {}}));
                    }
                    if let Some(record) = items[position].get_mut("fields").and_then(Value::as_object_mut) {
                        self.add(record, child, row, rest, node)?;
                    }
                    position += 1;
                }
                fields.insert(segment.clone(), json!({"type": "list", "items": items}));
                Ok(())
            }
            // A to-one hop.
            Some(link @ Value::Object(_)) => {
                let Some(target) = self.index.get(link) else {
                    return Err(ShapeError::RecordHidden { node: node.to_owned() });
                };
                let Some(next) = target
                    .get("type")
                    .and_then(Value::as_str)
                    .and_then(|t| self.model.get(t))
                else {
                    return Err(ShapeError::RecordHidden { node: node.to_owned() });
                };
                if rest.is_empty() {
                    // A path that ends at the relationship (a condition) sees a record.
                    fields
                        .entry(segment.clone())
                        .or_insert_with(|| json!({"type": "record", "fields": {}}));
                    return Ok(());
                }
                let entry = fields
                    .entry(segment.clone())
                    .or_insert_with(|| json!({"type": "record", "fields": {}}));
                if entry.is_null() {
                    return Ok(());
                }
                match entry.get_mut("fields").and_then(Value::as_object_mut) {
                    Some(record) => self.add(record, next, target, rest, node),
                    None => Ok(()),
                }
            }
            // A null linkage: the hop shows nothing.
            Some(Value::Null) => {
                fields.entry(segment.clone()).or_insert(Value::Null);
                Ok(())
            }
            _ => {
                fields.entry(segment.clone()).or_insert(Value::Null);
                Ok(())
            }
        }
    }
}

/// The render values of `document` (the root record read with `plan`'s include paths), in
/// `zone`.
///
/// # Errors
/// [`ShapeError`]: a hidden to-one target, or a limit of Generate step 7.
pub fn values(
    model: &Model,
    plan: &ReadPlan,
    document: &Value,
    zone: &TimeZone,
    limits: Limits,
) -> Result<Shaped, ShapeError> {
    let index = Index::of(document);
    let records: BTreeSet<RecordUsed> = index.resources.keys().cloned().collect();
    if records.len() as u64 > limits.max_records {
        return Err(ShapeError::TooLarge {
            reason: "records",
            limit: limits.max_records,
        });
    }
    let root = document.get("data").cloned().unwrap_or(Value::Null);
    let collection = model.get(&plan.root).ok_or(ShapeError::TooLarge {
        reason: "records",
        limit: limits.max_records,
    })?;
    let shaper = Shaper {
        model,
        index,
        zone,
        limits,
    };
    let mut fields = Map::new();
    for path in &plan.paths {
        shaper.add(&mut fields, collection, &root, &path.segments, &path.node)?;
    }
    let values = json!({"root": {"type": "record", "fields": fields}});
    let bytes = serde_json::to_vec(&values).map_or(u64::MAX, |b| b.len() as u64);
    if bytes > limits.max_bytes {
        return Err(ShapeError::TooLarge {
            reason: "bytes",
            limit: limits.max_bytes,
        });
    }
    Ok(Shaped { values, records })
}

#[cfg(test)]
mod tests;
