//! C12 on save: the literal names of a record tool's task. A literal `collection` must give the
//! tool its flow access, and each literal name under `attributes`, `references`, `filter` (field
//! and operator), `sort`, `fields`, `groupBy` and the measures must be the collection's; otherwise
//! the flow's save answers `422 FLOW_PARAMETERS_INVALID` at the name's pointer. A literal that
//! names no collection is the reference walker's `400 reference` (spec p3/02 D14), and every
//! dynamic name (`collection.$`, `attributes.$`, `sort.$`, …) is checked when the step runs.
//! Each collection is read once, and a definition with more tasks than
//! `flows.definition.max-states` is left to the definition rules, which refuse its size.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_catalogs::StorageType;
use core_catalogs::filter::Operator;
use core_metadata::flows::FLOWS;
use core_metadata::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::kernel::{COLLECTIONS, FIELD_TYPES, FIELDS};
use core_model::spec::AUDIT_FIELDS;
use core_model::{Collection, FlowAccess};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_settings::Settings;
use serde_json::{Map, Value, json};

use super::{AGGREGATE, KEYS, QUERY};
use crate::reports::report_tools;

/// The validator's name on `flows`.
pub const NAME: &str = "record-tool-literals";

/// The code of every problem it finds (spec p3/02 C3).
const PARAMETERS_INVALID: &str = core_flows::FLOW_PARAMETERS_INVALID;

/// Members whose keys are field names, with a value each.
const KEYED: [&str; 2] = ["attributes", "references"];
/// Members that list field names.
const LISTED: [&str; 6] = ["fields", "groupBy", "sumOf", "avgOf", "minOf", "maxOf"];

/// The save-time check of the record tools' literal names on `flows`, with the settings that
/// give the tenant's `flows.definition.max-states`.
#[derive(Debug)]
pub struct Literals(Settings);

impl Literals {
    /// Binds the check on `flows`, after its definition rules.
    pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
        builder.validator(FLOWS, NAME, Arc::new(Self(settings.clone())))
    }

    /// The tenant's `flows.definition.max-states`: the most tasks a saved definition holds.
    async fn max_states(&self, tx: &Tx<'_, '_>) -> Result<u64, WriteError> {
        let tenant = tx
            .tenant()
            .ok_or_else(|| WriteError::Internal("a flow write needs a tenant".into()))?;
        let view = self
            .0
            .tenant(tenant)
            .await
            .map_err(|e| WriteError::Internal(e.to_string()))?;
        Ok(view.u64_or(core_flows::MAX_STATES, core_flows::Limits::default().max_states))
    }
}

/// One literal collection's flow access and names.
struct Target {
    access: FlowAccess,
    names: BTreeSet<String>,
}

fn registry<'r>(context: &HookContext<'r>, name: &str) -> Result<&'r Collection, WriteError> {
    context
        .registry
        .get(name)
        .ok_or_else(|| WriteError::Internal(format!("the registry has no {name}")))
}

fn active(row: &Record) -> bool {
    row.get("active").and_then(Value::as_bool) != Some(false)
}

/// The active collection `name`, its flow access and its field names, or `None` when there is
/// none. The names are the record API's: `id` and the fields of the collection as it resolves
/// (spec p2/05: a companion, such as a MONEY field's `<name>_currency`, is a field of
/// the resolved collection, which reads, filters, sorts and groups by it).
async fn target(context: &HookContext<'_>, tx: &mut Tx<'_, '_>, name: &str) -> Result<Option<Target>, WriteError> {
    let collections = registry(context, COLLECTIONS)?;
    let Some(row) = store::find_by(tx, collections, "name", &json!(name))
        .await?
        .into_iter()
        .find(active)
    else {
        return Ok(None);
    };
    let access = FlowAccess::parse(row.get("flowAccess").and_then(Value::as_str).unwrap_or_default());
    let Some(names) = field_names(context, tx, name).await? else {
        return Ok(None);
    };
    Ok(Some(Target { access, names }))
}

/// `id`, the audit fields and every field of collection `name` as the record API resolves it: a
/// system collection from the registry, a user collection from its stored definition with the
/// tenant's field types. `None` when the tenant has no such collection.
async fn field_names(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    name: &str,
) -> Result<Option<BTreeSet<String>>, WriteError> {
    let names = |collection: &Collection| -> BTreeSet<String> {
        ["id"]
            .into_iter()
            .chain(AUDIT_FIELDS)
            .chain(collection.fields.iter().map(|field| field.name()))
            .map(str::to_owned)
            // Spec p10/03 R27: a MONEY field's two members are names too.
            .chain(
                collection
                    .fields
                    .iter()
                    .filter(|field| field.storage() == StorageType::Money)
                    .flat_map(|field| [format!("{}.amount", field.name()), format!("{}.currency", field.name())]),
            )
            .collect()
    };
    if let Some(system) = context.registry.get(name) {
        return Ok(Some(names(system)));
    }
    let catalog = core_metadata::fields::tenant_catalog(context.registry, tx).await?;
    let Tx::Tenant(tenant) = tx else {
        return Ok(None);
    };
    let Some(mut user) = core_storage::definition::load_by_name(tenant, name, false).await? else {
        return Ok(None);
    };
    user.field_types = catalog.entries().cloned().collect();
    let collection = user
        .resolve(context.registry)
        .map_err(|problems| WriteError::Internal(format!("{name}: {}", problems.join("; "))))?;
    Ok(Some(names(&collection)))
}

/// `name` as one JSON pointer token.
fn escape(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// A key's name: `amount.$` writes `amount` with a dynamic value, so `amount` is still literal.
fn literal(key: &str) -> &str {
    key.strip_suffix(".$").unwrap_or(key)
}

pub(crate) fn problem(pointer: String, message: String) -> FieldError {
    FieldError {
        field: Some(pointer),
        code: Some(PARAMETERS_INVALID.to_owned()),
        message,
        meta: Map::new(),
    }
}

/// The problems of one task of `tool` at `at` (a pointer below `definition`) whose literal
/// collection is `target`.
fn problems(
    at: &str,
    tool: &str,
    collection: &str,
    parameters: &Map<String, Value>,
    target: &Target,
) -> Vec<FieldError> {
    let base = format!("definition{at}/parameters");
    let reads = tool == QUERY || tool == AGGREGATE;
    let allowed = if reads {
        target.access.reads()
    } else {
        target.access.writes()
    };
    if !allowed {
        let verb = if reads { "read" } else { "write" };
        return vec![problem(
            format!("{base}/collection"),
            format!("Flows may not {verb} {collection}"),
        )];
    }
    let mut found = Vec::new();
    let mut name = |pointer: String, name: &str| {
        if !target.names.contains(name) {
            found.push(problem(pointer, format!("{collection} has no field {name}")));
        }
    };
    for member in KEYED {
        for key in parameters
            .get(member)
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(k, _)| k)
        {
            name(format!("{base}/{member}/{}", escape(key)), literal(key));
        }
    }
    for (index, item) in parameters
        .get("sort")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        if let Some(sorted) = item.as_str() {
            name(
                format!("{base}/sort/{index}"),
                sorted.strip_prefix('-').unwrap_or(sorted),
            );
        }
    }
    for member in LISTED {
        for (index, item) in parameters
            .get(member)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            if let Some(listed) = item.as_str() {
                name(format!("{base}/{member}/{index}"), listed);
            }
        }
    }
    let mut operators = Vec::new();
    for (key, condition) in parameters
        .get("filter")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let at = format!("{base}/filter/{}", escape(key));
        name(at.clone(), literal(key));
        for op in condition.as_object().into_iter().flatten().map(|(op, _)| op) {
            if Operator::parse(literal(op)).is_none() {
                operators.push(problem(
                    format!("{at}/{}", escape(op)),
                    format!("{op} is not a filter operator"),
                ));
            }
        }
    }
    found.extend(operators);
    found
}

impl ValidatorHook for Literals {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(definition) = after.get("definition") else {
                return Ok(Vec::new());
            };
            let mut tasks = Vec::new();
            let mut documents = Vec::new();
            let mut reports = Vec::new();
            let mut walked = 0_u64;
            core_flows::each_task(definition, &mut |at, tool, state| {
                walked += 1;
                // Kn-dev spec p6/12 C29: a literal template's collections need flow access.
                if (tool == super::documents::KEY || tool == super::forms::KEY)
                    && let Some(template) = state
                        .get("parameters")
                        .and_then(|p| p.get("template"))
                        .and_then(Value::as_str)
                {
                    documents.push((at.to_owned(), tool.to_owned(), template.to_owned()));
                }
                // Kn-dev spec p11/07 R16: and so do those a literal report reads.
                if (tool == report_tools::RUN || tool == report_tools::SEND)
                    && let Some(report) = state.pointer("/parameters/report").and_then(Value::as_str)
                {
                    reports.push((at.to_owned(), report.to_owned()));
                }
                if KEYS.contains(&tool)
                    && let Some(parameters) = state.get("parameters").and_then(Value::as_object)
                    && let Some(collection) = parameters.get("collection").and_then(Value::as_str)
                {
                    tasks.push((
                        at.to_owned(),
                        tool.to_owned(),
                        collection.to_owned(),
                        parameters.clone(),
                    ));
                }
            });
            if (tasks.is_empty() && documents.is_empty() && reports.is_empty()) || walked > self.max_states(tx).await? {
                return Ok(Vec::new());
            }
            let mut targets: BTreeMap<String, Option<Target>> = BTreeMap::new();
            let mut found = Vec::new();
            for (at, tool, template) in documents {
                // Kn-dev spec p6/17 R29: a started form reads its template's collections too.
                found.extend(if tool == super::forms::KEY {
                    super::forms::literal_template(&context, tx, &at, &template).await?
                } else {
                    super::documents::literal_template(&context, tx, &at, &template).await?
                });
            }
            for (at, report) in reports {
                found.extend(report_tools::literal_report(&context, tx, &at, &report).await?);
            }
            for (at, tool, collection, parameters) in tasks {
                if !targets.contains_key(&collection) {
                    let read = target(&context, tx, &collection).await?;
                    targets.insert(collection.clone(), read);
                }
                if let Some(Some(target)) = targets.get(&collection) {
                    found.extend(problems(&at, &tool, &collection, &parameters, target));
                }
            }
            if found.is_empty() {
                Ok(Vec::new())
            } else {
                Err(WriteError::View {
                    status: 422,
                    errors: found,
                })
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // A save reads the definition, and each literal collection's flow access and fields.
        [Trigger::AnyCreate, Trigger::AnyUpdate]
            .iter()
            .flat_map(|trigger| {
                let mut reads = StoredRead::each(trigger, FLOWS, &["definition"]);
                reads.extend(StoredRead::each(
                    trigger,
                    COLLECTIONS,
                    &["name", "active", "flowAccess"],
                ));
                reads.extend(StoredRead::each(
                    trigger,
                    FIELDS,
                    &["collectionId", "name", "active", "fieldType"],
                ));
                // A field's type gives its companions (spec p2/05), which are names too.
                reads.extend(StoredRead::each(trigger, FIELD_TYPES, &["key", "companions"]));
                // Kn-dev spec p6/12 C29: reviewed, no read of `document-templates`. The save reads
                // a literal template as config to find its collections; its refusal names only
                // the task's pointer and a collection's name, which the reads above already need.
                // Kn-dev spec p11/07 R16: the same for `reports` and `metrics`.
                reads
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn target(access: FlowAccess) -> Target {
        Target {
            access,
            names: ["id", "title", "amount", "owner"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
        }
    }

    fn pointers(tool: &str, parameters: Value, access: FlowAccess) -> Vec<String> {
        let parameters = parameters.as_object().unwrap().clone();
        problems("/states/T", tool, "widgets", &parameters, &target(access))
            .into_iter()
            .inspect(|problem| assert_eq!(problem.code.as_deref(), Some(PARAMETERS_INVALID)))
            .map(|problem| problem.field.unwrap())
            .collect()
    }

    /// C12: a literal collection without the tool's flow access; writes need `write`, reads `read`.
    #[test]
    fn flow_access_is_checked_on_save() {
        let create = json!({"collection": "widgets", "attributes": {"title": "x"}});
        assert!(pointers(super::super::CREATE, create.clone(), FlowAccess::Write).is_empty());
        assert_eq!(
            pointers(super::super::CREATE, create, FlowAccess::Read),
            ["definition/states/T/parameters/collection"]
        );
        let query = json!({"collection": "widgets"});
        assert!(pointers(QUERY, query.clone(), FlowAccess::Read).is_empty());
        assert_eq!(
            pointers(AGGREGATE, query, FlowAccess::None),
            ["definition/states/T/parameters/collection"]
        );
    }

    /// C12: each literal name the collection lacks, at its pointer; a dynamic value keeps its name
    /// literal; a dynamic member is left to the step.
    #[test]
    fn literal_names_are_checked_on_save() {
        let create = json!({"collection": "widgets",
            "attributes": {"title": "x", "amount.$": "$.input.n", "colour": "red"},
            "references": {"owner": null, "approver": null}});
        assert_eq!(
            pointers(super::super::CREATE, create, FlowAccess::Write),
            [
                "definition/states/T/parameters/attributes/colour",
                "definition/states/T/parameters/references/approver",
            ]
        );
        let dynamic = json!({"collection": "widgets", "attributes.$": "$.input"});
        assert!(pointers(super::super::CREATE, dynamic, FlowAccess::Write).is_empty());

        let query = json!({"collection": "widgets",
            "filter": {"amount": {"gte": 1, "between": [1, 2]}, "size": {"eq": 1}, "title.$": "$.input.f"},
            "sort": ["-amount", "rank", "id"],
            "fields": ["title", "colour"]});
        assert_eq!(
            pointers(QUERY, query, FlowAccess::Read),
            [
                "definition/states/T/parameters/sort/1",
                "definition/states/T/parameters/fields/1",
                "definition/states/T/parameters/filter/size",
                "definition/states/T/parameters/filter/amount/between",
            ]
        );

        let aggregate = json!({"collection": "widgets", "groupBy": ["owner", "region"], "sumOf": ["amount"],
            "avgOf": ["cost"], "minOf": ["amount"], "maxOf": ["title"]});
        assert_eq!(
            pointers(AGGREGATE, aggregate, FlowAccess::Read),
            [
                "definition/states/T/parameters/groupBy/1",
                "definition/states/T/parameters/avgOf/0",
            ]
        );
    }
}
