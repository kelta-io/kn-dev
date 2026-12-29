//! What a change to a field does to the formulas that read it through a relationship (kn-dev spec
//! p8/40 R42, R51), as a `fields` validator and delete guard:
//!
//! - a reference or target field a path reads is neither deleted, deactivated nor renamed:
//!   `409 IN_USE` with the readers;
//! - a change to its type or target leaves every such formula, rule and derivation valid;
//! - a formula field that starts to read a path is refused while something that reads no related
//!   record reads it (a condition, a seal, a lifecycle guard, an approval, a flow, …), naming it.

use std::collections::BTreeSet;
use std::sync::Arc;

use core_formula::Diagnostic;
use core_model::Collection;
use core_storage::definition::{self, UserCollection};
use futures::{FutureExt as _, future::BoxFuture};
use serde_json::{Map, Value, json};

use super::{Definitions, Reader, Related, in_use, load, readers};
use crate::definitions::{flag, tenant_tx, text, uuid};
use crate::error::{FieldError, WriteError};
use crate::formulas::CollectionFormulas;
use crate::hooks::{DeleteGuard, HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::lookups::HostData;
use crate::rules::{invalid, stored_limits};
use crate::store::{self, Record, Tx};

/// The hook name in the binding snapshot.
const NAME: &str = "related-fields";

struct Guard;

/// Binds the `fields` validator and delete guard.
pub fn bind(builder: HooksBuilder) -> HooksBuilder {
    let guard = Arc::new(Guard);
    builder
        .validator("fields", NAME, guard.clone())
        .delete_guard("fields", NAME, guard)
}

/// What of a field a formula that reads it through a relationship depends on.
const SHAPE: &[&str] = &[
    "fieldType",
    "fieldTypeConfig",
    "referenceCollectionId",
    "referenceTarget",
    "encrypted",
    "classification",
];

fn changed(before: &Record, after: &Record, name: &str) -> bool {
    let value = |record: &Record| record.get(name).filter(|v| !v.is_null()).cloned();
    value(before) != value(after)
}

/// The tenant's host data over `source`, a path that does not resolve refused.
fn strict(host: Option<&HostData>, source: Arc<Definitions>) -> HostData {
    let mut host = host.cloned().unwrap_or_default();
    host.related = Some(Related::strict(source));
    host
}

/// Whether `user`'s formulas, rules and derivations stand against `host`; the first diagnostic's
/// code when they do not.
fn broken(user: &UserCollection, context: &HookContext<'_>, host: &HostData) -> Option<String> {
    let limits = stored_limits();
    let formulas = match CollectionFormulas::compile_user_with(user, context.registry, limits, Some(host)) {
        Ok(formulas) => formulas,
        Err(problems) => return problems.into_iter().next().map(|p| p.diagnostic.code),
    };
    if let Some(found) = crate::rules::broken(&formulas, &user.rules, limits).into_iter().next() {
        return Some(found.code);
    }
    user.fields
        .iter()
        .filter(|field| field.active)
        .filter_map(|field| field.attributes.derive.as_ref())
        // A derivation's named lookups are no fields here: only its paths are asked.
        .flat_map(|spec| super::paths_of(std::iter::once(spec.expression.as_str())))
        .find_map(|path| {
            formulas
                .related()
                .walk(&path, &|_, _| true)
                .err()
                .map(|refusal| refusal.code.to_owned())
        })
}

/// An expression that reads no related record, and the item that holds it.
type Condition = (String, String, String);

/// The text at each member of `value` named in `keys`, at any depth.
fn texts(value: &Value, keys: &[&str], found: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                match value.as_str() {
                    Some(text) if keys.contains(&key.as_str()) => found.push(text.to_owned()),
                    _ => texts(value, keys, found),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| texts(item, keys, found)),
        _ => {}
    }
}

/// The formulas a view `definition` holds that read no related record, for `collection`: the
/// `visibleWhen` of a record form and what stands in it, and the display rules of a block that
/// shows the collection's records.
fn view_conditions(definition: &Value, collection: &str) -> Vec<String> {
    fn walk(value: &Value, sources: &Value, collection: &str, on: bool, form: bool, found: &mut Vec<String>) {
        let (mut on, mut form) = (on, form);
        if let (Some(kind), Some(props)) = (value.get("type").and_then(Value::as_str), value.get("props")) {
            let source = props
                .get("source")
                .and_then(|source| {
                    source
                        .as_str()
                        .or_else(|| source.get("$source").and_then(Value::as_str))
                })
                .and_then(|id| sources.get(id))
                .and_then(|source| source.get("collection"));
            if let Some(named) = props.get("collection").or(source).and_then(Value::as_str) {
                on = named == collection;
                form = false;
            }
            form |= kind == "kn.record-form";
        }
        if on
            && form
            && let Some(when) = value.get("visibleWhen").and_then(Value::as_str)
        {
            found.push(when.to_owned());
        }
        match value {
            Value::Object(map) => {
                if on && let Some(when) = map.get("when").and_then(Value::as_str) {
                    found.push(when.to_owned());
                }
                map.values()
                    .for_each(|value| walk(value, sources, collection, on, form, found));
            }
            Value::Array(items) => items
                .iter()
                .for_each(|value| walk(value, sources, collection, on, form, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    let sources = definition.get("sources").cloned().unwrap_or(Value::Null);
    if let Some(nodes) = definition.get("nodes") {
        walk(nodes, &sources, collection, false, false, &mut found);
    }
    found
}

/// Every expression over the records of `user` that reads no related record (R41).
async fn conditions(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    user: &UserCollection,
) -> Result<Vec<Condition>, WriteError> {
    let mut found: Vec<Condition> = Vec::new();
    let mut push = |kind: &str, key: String, texts: Vec<String>| {
        found.extend(texts.into_iter().map(|text| (kind.to_owned(), key.clone(), text)));
    };
    for field in user.fields.iter().filter(|field| field.active) {
        let key = format!("{}.{}", user.name, field.name);
        let assign = field
            .attributes
            .auto_number
            .as_ref()
            .and_then(|a| a.assign_when.clone());
        push(
            "fields",
            key,
            field.attributes.applicable_when.iter().cloned().chain(assign).collect(),
        );
    }
    for seal in &user.seals {
        push(
            core_model::SEAL_RULES,
            format!("{}.{}", user.name, seal.name),
            vec![seal.condition.clone()],
        );
    }
    for lifecycle in &user.lifecycles {
        let guards = lifecycle.transitions.iter().filter_map(|t| t.guard.clone()).collect();
        push("lifecycles", lifecycle.name.clone(), guards);
    }
    // (type, the attribute that names the collection by name or id, the members that hold formulas).
    let by_name = json!(user.name);
    let by_id = json!(user.id.to_string());
    let typed: [(&str, &str, &Value, &[&str]); 8] = [
        ("fields", "collectionId", &by_id, &["when"]),
        ("collections", "id", &by_id, &["visibleWhen"]),
        ("list-views", "collection", &by_name, &["when"]),
        ("approval-processes", "collection", &by_name, &["condition"]),
        ("ui-record-actions", "collection", &by_name, &["visibleWhen"]),
        ("legal-holds", "collection", &by_name, &["condition"]),
        ("retention-policies", "collectionId", &by_id, &["condition"]),
        ("erasure-rules", "collection", &by_name, &["condition"]),
    ];
    for (kind, attribute, value, keys) in typed {
        let Some(collection) = context.registry.get(kind).filter(|c| c.field(attribute).is_some()) else {
            continue;
        };
        for row in store::find_by(tx, collection, attribute, value).await? {
            let mut held = Vec::new();
            texts(&Value::Object(row.clone()), keys, &mut held);
            push(kind, key_of(user, &row), held);
        }
    }
    if let Some(flows) = context.registry.get("flows") {
        for row in store::find_by(tx, flows, "active", &json!(true)).await? {
            let config = row.get("trigger").and_then(|trigger| trigger.get("config"));
            if config.and_then(|c| c.get("collection")) == Some(&by_name) {
                let mut held = Vec::new();
                texts(config.unwrap_or(&Value::Null), &["condition"], &mut held);
                push("flows", key_of(user, &row), held);
            }
        }
    }
    if let Some(views) = context.registry.get("ui-views") {
        for row in store::find_by(tx, views, "active", &json!(true)).await? {
            if let Some(definition) = row.get("definition") {
                push("ui-views", key_of(user, &row), view_conditions(definition, &user.name));
            }
        }
    }
    Ok(found)
}

fn key_of(user: &UserCollection, row: &Record) -> String {
    text(row, "name").unwrap_or(&user.name).to_owned()
}

/// The derived fields of other fields' lookups that read formula field `names` of `owner` as their
/// target (R49): a lookup's target may not read a path.
fn looked_up(all: &[Arc<UserCollection>], owner: &str, names: &BTreeSet<String>) -> Vec<(String, String)> {
    all.iter()
        .filter(|user| user.active)
        .flat_map(|user| {
            user.fields
                .iter()
                .filter(|field| field.active)
                .filter_map(move |field| {
                    let spec = field.attributes.derive.as_ref()?;
                    spec.lookups
                        .values()
                        .any(|lookup| {
                            names.contains(&lookup.field)
                                && user
                                    .fields
                                    .iter()
                                    .find(|f| f.name == lookup.reference)
                                    .and_then(|f| f.reference_target.as_deref())
                                    == Some(owner)
                        })
                        .then(|| ("fields".to_owned(), format!("{}.{}", user.name, field.name)))
                })
        })
        .collect()
}

/// The formula fields of `user` whose stored formulas read a path, directly or through others.
fn reading(user: &UserCollection, context: &HookContext<'_>, host: &HostData) -> BTreeSet<String> {
    CollectionFormulas::compile_user_with(user, context.registry, stored_limits(), Some(host))
        .map(|formulas| formulas.path_readers())
        .unwrap_or_default()
}

impl Guard {
    async fn check(
        context: HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        before: Option<&Record>,
        after: &Record,
    ) -> Result<Vec<FieldError>, WriteError> {
        // A field that does not exist yet has no reader.
        let (Some(before), Some(parent)) = (before, uuid(after, "collectionId")) else {
            return Ok(Vec::new());
        };
        if !matches!(tx, Tx::Tenant(_)) {
            return Ok(Vec::new());
        }
        let name = text(before, "name").unwrap_or_default();
        let gone = changed(before, after, "name") || (flag(before, "active") && !flag(after, "active"));
        let shape = SHAPE.iter().any(|attribute| changed(before, after, attribute));
        let expression = after
            .pointer_text("formula", "expression")
            .filter(|_| changed(before, after, "formula"));
        // Only a formula that is changed to read a path, or another formula field, can start to.
        if !gone && !shape && expression.is_none() {
            return Ok(Vec::new());
        }
        let Some(owner) = definition::load_one(tenant_tx(tx)?, parent).await? else {
            return Ok(Vec::new());
        };
        let all = load(tx, context.registry).await?;
        if gone {
            let found = readers(&all, context.registry, &owner.name, name);
            if !found.is_empty() {
                return Err(in_use(&format!("field '{}.{name}'", owner.name), &found));
            }
        }
        let mut errors = Vec::new();
        let host = match tx.tenant() {
            Some(tenant) => context.pipeline.host_data(tenant).await,
            None => None,
        };
        let stored = all.iter().find(|user| user.id == owner.id).cloned();
        let Some(stored) = stored else { return Ok(errors) };
        let formula = after
            .get("formula")
            .filter(|value| !value.is_null())
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        let mut prospective = (*stored).clone();
        let field = crate::formulas::rules_prospective(after, formula)?;
        prospective.fields.retain(|old| old.id != field.id);
        prospective.fields.push(field);
        let prospective = Arc::new(prospective);
        let registry = Arc::new(context.registry.clone());
        let now = |user: &Arc<UserCollection>| {
            if user.id == owner.id {
                prospective.clone()
            } else {
                user.clone()
            }
        };
        let next = strict(
            host.as_ref(),
            Arc::new(Definitions::new(all.iter().map(now), registry.clone())),
        );
        if shape {
            let reading: BTreeSet<String> = readers(&all, context.registry, &owner.name, name)
                .iter()
                .filter_map(|reader| reader.key.split_once('.').map(|(collection, _)| collection.to_owned()))
                .filter(|collection| *collection != owner.name)
                .collect();
            let found: Vec<Diagnostic> = all
                .iter()
                .filter(|user| reading.contains(&user.name))
                .filter_map(|user| broken(user, &context, &next))
                .map(|code| Diagnostic {
                    code,
                    message: "A formula of another collection reads this field through a relationship".to_owned(),
                    position: None,
                })
                .collect();
            if !found.is_empty() {
                errors.push(invalid(
                    "fieldType",
                    "The change breaks a formula that reads this field through a relationship",
                    &found,
                ));
            }
        }
        if expression.is_some() {
            let last = strict(host.as_ref(), Arc::new(Definitions::new(all.iter().cloned(), registry)));
            let had = reading(&stored, &context, &last);
            let newly: BTreeSet<String> = reading(&prospective, &context, &next)
                .difference(&had)
                .cloned()
                .collect();
            if !newly.is_empty() {
                let mut found: Vec<(String, String)> = conditions(&context, tx, &prospective)
                    .await?
                    .into_iter()
                    .filter(|(_, _, expression)| {
                        crate::rules::field_refs(expression).is_some_and(|reads| !reads.is_disjoint(&newly))
                    })
                    .map(|(kind, key, _)| (kind, key))
                    .collect();
                found.extend(looked_up(&all, &owner.name, &newly));
                found.sort();
                found.dedup();
                if !found.is_empty() {
                    errors.push(used_elsewhere(&context, &found));
                }
            }
        }
        Ok(errors)
    }
}

/// R42's refusal at the formula, naming its readers: one the writer may not read by its type only.
fn used_elsewhere(context: &HookContext<'_>, found: &[(String, String)]) -> FieldError {
    let named: Vec<String> = found
        .iter()
        .take(5)
        .map(|(kind, key)| {
            let shown = context
                .admissions
                .is_none_or(|admissions| admissions.can_read_fields(kind, &["name"]));
            if shown { format!("{kind} '{key}'") } else { kind.clone() }
        })
        .collect();
    invalid(
        "formula",
        "The formula is read where no related record can be",
        &[Diagnostic {
            code: core_formula::RELATED_UNAVAILABLE.to_owned(),
            message: format!(
                "This formula cannot read a related record while {} reads it",
                named.join(", ")
            ),
            position: None,
        }],
    )
}

/// Text inside an object attribute.
trait PointerText {
    fn pointer_text(&self, attribute: &str, member: &str) -> Option<&str>;
}

impl PointerText for Map<String, Value> {
    fn pointer_text(&self, attribute: &str, member: &str) -> Option<&str> {
        self.get(attribute)?.get(member)?.as_str()
    }
}

/// The definitions the guard reads: formulas and references of the tenant's collections.
fn definition_reads(trigger: &Trigger) -> Vec<StoredRead> {
    let mut reads = StoredRead::each(
        trigger,
        "fields",
        &[
            "collectionId",
            "name",
            "fieldType",
            "active",
            "formula",
            "referenceTarget",
            "derive",
        ],
    );
    reads.push(StoredRead::new(trigger.clone(), "collections", "name"));
    reads
}

impl ValidatorHook for Guard {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        Self::check(context, tx, before, after).boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // A refusal names the field, rule or derivation that reads this one through a
        // relationship. A condition of another type is named only to a writer who may read it.
        definition_reads(&Trigger::AnyUpdate)
    }
}

impl DeleteGuard for Guard {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let Some(owner) = uuid(record, "collectionId").filter(|_| matches!(tx, Tx::Tenant(_))) else {
                return Ok(());
            };
            // A collection's own delete takes its fields with it.
            let Some(owner) = definition::load_one(tenant_tx(tx)?, owner).await?.filter(|c| c.active) else {
                return Ok(());
            };
            let name = text(record, "name").unwrap_or_default();
            let all = load(tx, context.registry).await?;
            let found: Vec<Reader> = readers(&all, context.registry, &owner.name, name);
            if found.is_empty() {
                Ok(())
            } else {
                Err(in_use(&format!("field '{}.{name}'", owner.name), &found))
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        definition_reads(&Trigger::Delete)
    }
}
