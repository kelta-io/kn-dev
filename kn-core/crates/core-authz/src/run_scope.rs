//! The record scope of flow runs (kn-dev spec p3/12 C6; a security path, rule 10): what a reader
//! of one record, refused the run list (spec p3/03 C15), reads of that record's runs. The access
//! stage builds the scope in [`crate::read_scope::run_record_scope`]; this module holds its parts.
//!
//! - **Rows**: the record's runs that are not `test` and have no `parentRun` (a child run's facts
//!   are its parent's), less each run whose pinned flow version has a `record` trigger with
//!   `fields` or a `condition` naming a field the reader does not read: such a run's existence
//!   says a field changed or met the condition. A pinned version whose snapshot is gone, whose
//!   trigger no longer parses or whose condition no longer compiles is left out too (fail
//!   closed). A record the reader cannot read reads no row.
//! - **Fields**: `status`, `flowName`, `flowDisplayName`, `trigger` (its `type` only), `queuedAt`,
//!   `startedAt`, `finishedAt`, and the relationships `actor` and `record`. Every other name is
//!   hidden (spec p2/24), and `trigger` cannot be named in a filter, a sort or an aggregate: its
//!   stored value holds more than its `type`.

use std::collections::BTreeSet;

use core_api::record_scope::RecordPair;
use core_metadata::record_triggers::{self, RecordTrigger};
use core_model::Collection;
use core_query::grammar::{Condition, QueryField, Typed, query_field};
use core_query::{Operator, ReadScope};
use kn_db::TenantTx;
use serde_json::Value;
use uuid::Uuid;

/// The run collection.
pub const FLOW_RUNS: &str = "flow-runs";

/// The fields that name a run's record.
pub const PAIR: RecordPair = RecordPair {
    collection: "collection",
    record: "record",
    whole: false,
};

/// The fields a reader of the record reads of its runs.
pub const FIELDS: [&str; 9] = [
    "status",
    "flowName",
    "flowDisplayName",
    "trigger",
    "queuedAt",
    "startedAt",
    "finishedAt",
    "actor",
    "record",
];

/// The field served reduced, and the members it serves.
pub const TRIGGER: (&str, [&str; 1]) = ("trigger", ["type"]);

/// The flow versions the record's listed runs pinned, each with the `trigger` of every snapshot
/// that may be that version: the flow's own (by id), or for a run whose flow was deleted, every
/// snapshot of a flow of its name at that version.
const PINNED: &str = "SELECT r.flow_id, r.flow_name, r.flow_version, \
            COALESCE((SELECT jsonb_agg(v.snapshot->'trigger') FROM record_version v \
                      JOIN collection c ON c.tenant_id = v.tenant_id AND c.id = v.collection_id \
                      WHERE v.tenant_id = $1 AND c.name = 'flows' AND v.version_number = r.flow_version \
                        AND (v.record_id = r.flow_id \
                             OR (r.flow_id IS NULL AND v.snapshot->>'name' = r.flow_name))), \
                     '[]'::jsonb) AS triggers \
     FROM (SELECT DISTINCT flow_id, flow_name, flow_version FROM flow_run \
           WHERE tenant_id = $1 AND record_collection = $2 AND record_id = $3 AND NOT test \
             AND parent_run_id IS NULL) r";

/// A flow version the record's runs pinned.
#[derive(Clone, Debug, PartialEq, sqlx::FromRow)]
pub(crate) struct Pinned {
    pub(crate) flow_id: Option<Uuid>,
    pub(crate) flow_name: String,
    pub(crate) flow_version: i32,
    /// The `trigger` of each snapshot that may be the version: a JSON array.
    pub(crate) triggers: Value,
}

/// The flow versions the runs of the record `id` of `collection` pinned, in `tx`.
pub(crate) async fn pinned(tx: &mut TenantTx<'_>, collection: &str, id: Uuid) -> Result<Vec<Pinned>, sqlx::Error> {
    sqlx::query_as(PINNED)
        .bind(tx.tenant().as_uuid())
        .bind(collection)
        .bind(id)
        .fetch_all(tx.conn())
        .await
}

/// Whether a run of `pinned` tells a reader of `target` through `scope` about a field they do not
/// read: some snapshot that may be the version has a `record` trigger whose `fields` or
/// `condition` names one, or no snapshot is left to tell.
pub(crate) fn reveals(pinned: &Pinned, target: &Collection, scope: &ReadScope) -> bool {
    match pinned.triggers.as_array() {
        Some(triggers) if !triggers.is_empty() => triggers.iter().any(|trigger| hides(trigger, target, scope)),
        _ => true,
    }
}

/// Whether `trigger` is a `record` trigger that names a field of `target` the reader does not read.
fn hides(trigger: &Value, target: &Collection, scope: &ReadScope) -> bool {
    if trigger.get("type").and_then(Value::as_str) != Some(record_triggers::TRIGGER_TYPE) {
        return false;
    }
    let Some(config) = RecordTrigger::of(trigger) else {
        return true;
    };
    if config.fields.is_empty() && config.condition.is_none() {
        return false;
    }
    if config.collection != target.name() {
        return true;
    }
    let Some(names) = record_triggers::reads(target, &config) else {
        return true;
    };
    names
        .iter()
        .any(|name| !scope.admits_field(name) || target.field(name).is_none_or(|field| field.spec.server_only))
}

/// The row predicate of `user`'s own launches (kn-dev spec p8/19 R19): `actor` the user,
/// `actorSource` `CALLER`, not `test`, no `parentRun`. `None` when the run collection does not
/// serve a field it needs, which refuses.
pub(crate) fn own_rows(runs: &Collection, user: Uuid) -> Option<Vec<Condition>> {
    let field = |name: &str| query_field(runs, name);
    let compare = |field: QueryField, op: Operator, value: Typed| Condition::Compare { field, op, value };
    Some(vec![
        compare(field("actor")?, Operator::Eq, Typed::Uuid(user)),
        compare(field("actorSource")?, Operator::Eq, Typed::Text("CALLER".to_owned())),
        compare(field("test")?, Operator::Eq, Typed::Boolean(false)),
        Condition::IsNull {
            field: field("parentRun")?,
            null: true,
        },
    ])
}

/// The row predicate of the record `id` of `collection`'s runs, less the runs of `excluded`.
/// `None` when the run collection does not serve a field it needs, which denies.
pub(crate) fn rows(runs: &Collection, collection: &str, id: Uuid, excluded: &[Pinned]) -> Option<Vec<Condition>> {
    let field = |name: &str| query_field(runs, name);
    let compare = |field: QueryField, op: Operator, value: Typed| Condition::Compare { field, op, value };
    let (flow, name, version) = (field("flow")?, field("flowName")?, field("flowVersion")?);
    let mut rows = vec![
        compare(
            field(PAIR.collection)?,
            Operator::Eq,
            Typed::Text(collection.to_owned()),
        ),
        compare(field(PAIR.record)?, Operator::Eq, Typed::Uuid(id)),
        compare(field("test")?, Operator::Eq, Typed::Boolean(false)),
        Condition::IsNull {
            field: field("parentRun")?,
            null: true,
        },
    ];
    for pinned in excluded {
        let other_version = compare(
            version.clone(),
            Operator::Neq,
            Typed::Integer(i64::from(pinned.flow_version)),
        );
        rows.push(Condition::Any(match pinned.flow_id {
            Some(flow_id) => vec![
                Condition::IsNull {
                    field: flow.clone(),
                    null: true,
                },
                compare(flow.clone(), Operator::Neq, Typed::Uuid(flow_id)),
                other_version,
            ],
            None => vec![
                Condition::IsNull {
                    field: flow.clone(),
                    null: false,
                },
                compare(name.clone(), Operator::Neq, Typed::Text(pinned.flow_name.clone())),
                other_version,
            ],
        }));
    }
    Some(rows)
}

/// The field set of the scope.
pub(crate) fn fields() -> BTreeSet<String> {
    FIELDS.iter().map(|name| (*name).to_owned()).collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    const INVOICES: &str = r#"{"name":"invoices","displayName":"Invoices","table":"invoices","naturalKey":["title"],"fields":[
        {"name":"title","type":"STRING"},
        {"name":"amount","type":"INTEGER"},
        {"name":"secret","type":"STRING","serverOnly":true}
    ]}"#;

    fn invoices() -> Collection {
        use core_model::package::{CORE_FILES, CORE_VERSION};
        let mut files: Vec<(&str, &str)> = CORE_FILES
            .iter()
            .filter(|(path, _)| !path.starts_with("platform/"))
            .copied()
            .collect();
        files.push(("collections/invoices.json", INVOICES));
        let package = core_model::Package::parse(&files, &core_model::kernel::collections(), CORE_VERSION).unwrap();
        let registry = core_model::SystemCollectionRegistry::build(
            package,
            Vec::new(),
            &[],
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap();
        registry.get("invoices").unwrap().clone()
    }

    fn pinned(triggers: Value) -> Pinned {
        Pinned {
            flow_id: Some(Uuid::nil()),
            flow_name: "f".to_owned(),
            flow_version: 1,
            triggers,
        }
    }

    fn record(config: Value) -> Value {
        json!({"type": "record", "config": config})
    }

    /// Kn-dev spec p3/12 C6: a record trigger's `fields` and `condition` decide; a run of any other
    /// trigger, or of a record trigger that names neither, never reveals a field.
    #[test]
    fn a_run_reveals_the_fields_its_trigger_names() {
        let invoices = invoices();
        let hiding = ReadScope::testing_all().testing_fields(&["title"]);
        let all = ReadScope::testing_all();
        let on =
            |fields: Value| record(json!({"collection": "invoices", "changeTypes": ["UPDATED"], "fields": fields}));
        let when = |condition: &str| {
            record(json!({"collection": "invoices", "changeTypes": ["UPDATED"], "condition": condition}))
        };
        let manual = json!({"type": "manual", "config": {"collection": "invoices"}});
        let every = record(json!({"collection": "invoices", "changeTypes": ["CREATED"]}));
        for (trigger, hidden) in [
            (manual, false),
            (every, false),
            (on(json!(["title"])), false),
            (on(json!(["amount"])), true),
            (when("title = \"x\""), false),
            (when("amount > 10"), true),
            (when("not a formula ("), true),
            (on(json!(["secret"])), true),
            (
                record(json!({"collection": "other", "changeTypes": ["UPDATED"], "fields": ["title"]})),
                true,
            ),
            (json!({"type": "record", "config": {"collection": 3}}), true),
        ] {
            assert_eq!(
                reveals(&pinned(json!([trigger])), &invoices, &hiding),
                hidden,
                "{trigger}"
            );
        }
        assert!(!reveals(&pinned(json!([when("amount > 10")])), &invoices, &all));
    }

    /// C6, fail closed: no snapshot left to tell, and any of several snapshots that reveals.
    #[test]
    fn a_version_without_its_snapshot_is_left_out() {
        let invoices = invoices();
        let all = ReadScope::testing_all();
        assert!(reveals(&pinned(json!([])), &invoices, &all));
        assert!(reveals(&pinned(Value::Null), &invoices, &all));
        let hiding = ReadScope::testing_all().testing_fields(&["title"]);
        let safe = json!({"type": "manual"});
        let unsafe_ = record(json!({"collection": "invoices", "changeTypes": ["UPDATED"], "fields": ["amount"]}));
        assert!(reveals(&pinned(json!([safe, unsafe_])), &invoices, &hiding));
    }
}
