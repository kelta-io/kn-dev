//! `kn.interval-tree`'s `move` (kn-dev spec p8/31 R13, R14): the prop rules a props schema cannot
//! say. The shape of `move` (its members, `snapMinutes`' bounds) is the descriptor's schema.
//!
//! The source and prop rules need no collection, so the UI core's admission and the client's
//! `view-runtime/check.ts` hold them too. The field rules run where the catalog has the source's
//! collection, which is on the server only.

use serde_json::{Map, Value};

use crate::catalog::CollectionField;
use crate::child;
use crate::definition::{SourceFacts, Walk};

/// The block's catalog key.
pub(crate) const INTERVAL_TREE: &str = "kn.interval-tree";

const INVALID: &str = "VIEW_PROP_INVALID";
const UNKNOWN: &str = "VIEW_FIELD_UNKNOWN";
/// The props that say where a row sits on the axis, which the core derives from the fields.
const DERIVED: [&str; 5] = ["start", "end", "duration", "group", "parent"];
/// The props that fix the axis.
const AXIS: [&str; 2] = ["from", "to"];
const DATE_TYPES: [&str; 2] = ["DATE", "DATETIME"];
const REFERENCE_TYPES: [&str; 2] = ["LOOKUP", "MASTER_DETAIL"];
const PICKLIST: &str = "PICKLIST";
/// A query source's `include` holds at most this many (kn-dev spec p8/15 R28).
const INCLUDE_MAX: usize = 5;

/// The rules of the node whose props are `props`, at `at`.
pub(crate) fn check(props: &Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    let Some(moving) = props.get("move").and_then(Value::as_object) else {
        return;
    };
    for name in DERIVED.into_iter().filter(|name| props.contains_key(*name)) {
        walk.report.error(
            INVALID,
            child(at, name),
            "With `move`, the bars come from its fields: this prop is not set",
        );
    }
    for name in AXIS.into_iter().filter(|name| !props.contains_key(*name)) {
        walk.report.error(
            INVALID,
            child(at, name),
            "With `move`, `from` and `to` fix the time axis",
        );
    }
    // An undeclared source is the `source` prop's own finding.
    let source = props
        .get("source")
        .and_then(Value::as_str)
        .and_then(|name| walk.sources.get(name).copied());
    if source.is_some_and(|source| source.kind != "query") {
        walk.report.error(
            INVALID,
            child(at, "source"),
            "With `move`, the source is a query source",
        );
    }
    let source = source.filter(|source| source.kind == "query");
    let move_at = child(at, "move");
    let lanes_at = child(&move_at, "lanes");
    let lanes = moving.get("lanes").and_then(Value::as_object);
    let lane_field = moving.get("laneField").and_then(Value::as_str);
    if lanes.is_some() && lane_field.is_none() {
        walk.report
            .error(INVALID, &lanes_at, "`lanes` names the records of `laneField`'s target");
    }
    let lane_source = lanes.and_then(|lanes| {
        let name = lanes.get("source").and_then(Value::as_str)?;
        let found = walk.sources.get(name).copied().filter(|source| source.kind == "query");
        if found.is_none() {
            walk.report.error(
                INVALID,
                child(&lanes_at, "source"),
                "The lanes come from a declared query source",
            );
        }
        found
    });
    if let Some(source) = source {
        fields(moving, &move_at, source, lane_source, walk);
    }
}

/// The rules that need the fields of `source`'s collection.
fn fields(
    moving: &Map<String, Value>,
    at: &str,
    source: SourceFacts<'_>,
    lane_source: Option<SourceFacts<'_>>,
    walk: &mut Walk<'_>,
) {
    let catalog = walk.input.catalog;
    let Some(known) = catalog.collection_fields(source.collection) else {
        return;
    };
    let named = |member: &str, walk: &mut Walk<'_>| -> Option<(&str, &CollectionField)> {
        let name = moving.get(member).and_then(Value::as_str)?;
        let found = known.iter().find(|field| field.name == name);
        if found.is_none() {
            walk.reference(UNKNOWN, &child(at, member), "This field is not part of the collection");
        }
        Some((name, found?))
    };
    let dated = |field: &CollectionField| field.stored && DATE_TYPES.contains(&field.type_key.as_str());
    let start = named("startField", walk);
    if start.is_some_and(|(_, field)| !dated(field)) {
        walk.report.error(
            INVALID,
            child(at, "startField"),
            "The start field is a stored, writable DATE or DATETIME field",
        );
    }
    if let Some((name, field)) = named("endField", walk) {
        let start_type = start
            .filter(|(_, start)| dated(start))
            .map(|(_, start)| start.type_key.as_str());
        let same = moving.get("startField").and_then(Value::as_str) != Some(name);
        if !same || !dated(field) || start_type.is_some_and(|start| start != field.type_key) {
            walk.report.error(
                INVALID,
                child(at, "endField"),
                "The end field is a stored, writable field of the start field's type, and not the start field",
            );
        }
    }
    let lanes_at = child(at, "lanes");
    let Some((name, lane)) = named("laneField", walk) else {
        return;
    };
    let reference = REFERENCE_TYPES.contains(&lane.type_key.as_str());
    let picklist = lane.type_key == PICKLIST;
    if !lane.stored || !(reference || picklist) {
        walk.report.error(
            INVALID,
            child(at, "laneField"),
            "The lane field is a stored, writable LOOKUP, MASTER_DETAIL or PICKLIST field",
        );
        return;
    }
    if picklist {
        if moving.contains_key("lanes") {
            walk.report
                .error(INVALID, lanes_at, "A picklist's lanes are its options");
        }
        return;
    }
    // The core adds a reference lane field to the source's `include` to label each row's lane.
    if source.include.len() >= INCLUDE_MAX && !source.include.iter().any(|item| item.as_str() == Some(name)) {
        walk.report.error(
            INVALID,
            child(at, "laneField"),
            "The source's include is full: it has no room for the lane field",
        );
    }
    let Some(lane_source) = lane_source else {
        return;
    };
    if lane.references.as_deref() != Some(lane_source.collection) {
        walk.report.error(
            INVALID,
            child(&lanes_at, "source"),
            "The lanes source reads the lane field's target collection",
        );
        return;
    }
    let label = moving
        .get("lanes")
        .and_then(|lanes| lanes.get("label"))
        .and_then(Value::as_str);
    if let (Some(label), Some(target)) = (label, catalog.collection_fields(lane_source.collection))
        && !target.iter().any(|field| field.name == label)
    {
        walk.reference(
            UNKNOWN,
            &child(&lanes_at, "label"),
            "This field is not part of the collection",
        );
    }
}
