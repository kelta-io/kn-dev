//! Kn-dev spec p8/17 R9–R11: the save checks of `ui-views`, `fields` and `validation-rules` a
//! config plan runs, and the plan's end state they read.
//!
//! [`CLASSIFIED`] names every validator hook bound on these types as run by the plan or at apply
//! only, with a reason; a test fails on a bound hook it does not name. [`EndState`] is the stored
//! items with the plan's desired items laid over them and its deletes taken out (R10).
//! [`field_problems`] runs, for one `fields` item the plan writes, the judges each `fields` hook
//! shares with the plan (C3): the hook reads its inputs from its transaction, the plan from the
//! end state.

use std::collections::{BTreeMap, BTreeSet};

use core_catalogs::FieldTypeCatalog;
use core_formula::Limits;
use core_model::SystemCollectionRegistry;
use core_model::spec::audit_fields;
use core_storage::definition::{FieldAttributes, UserCollection, UserField};
use core_storage::naming::column_name;
use futures::future::BoxFuture;
use kn_db::TenantId;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::config::{Item, Snapshot};
use crate::definitions::text;
use crate::error::{FieldError, WriteError};
use crate::graph::NodeId;
use crate::store::Record;

/// A save check that needs only the row itself, which a config plan runs as the save does: the
/// scripts of a flow (kn-dev spec p8/42 R20).
pub trait RowCheck: Send + Sync {
    /// The save's own refusal of `row`, the row as the plan leaves it.
    fn check<'a>(&'a self, tenant: TenantId, row: &'a Record) -> BoxFuture<'a, Result<(), WriteError>>;
}

/// `fields`.
pub const FIELDS: &str = "fields";
/// `ui-views`.
pub const UI_VIEWS: &str = "ui-views";
pub use core_model::VALIDATION_RULES;
const COLLECTIONS: &str = "collections";
const GLOBAL_PICKLISTS: &str = "global-picklists";

/// Whether a plan runs a bound validator hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runs {
    /// The plan runs it, as this says.
    Plan(&'static str),
    /// Only the apply runs it, for this reason: it reads records or takes a lock, or it is decided
    /// before the hook.
    ApplyOnly(&'static str),
}

/// One validator hook bound on `collection` under `hook` (its binding name).
#[derive(Clone, Copy, Debug)]
pub struct Classified {
    /// The config type.
    pub collection: &'static str,
    /// The hook's binding name.
    pub hook: &'static str,
    /// Whether the plan runs it.
    pub runs: Runs,
}

const fn plan(collection: &'static str, hook: &'static str, how: &'static str) -> Classified {
    Classified {
        collection,
        hook,
        runs: Runs::Plan(how),
    }
}

const fn apply_only(collection: &'static str, hook: &'static str, why: &'static str) -> Classified {
    Classified {
        collection,
        hook,
        runs: Runs::ApplyOnly(why),
    }
}

/// Every validator hook bound on `ui-views`, `fields` and `validation-rules` (R11). The apply-only checks besides
/// these hooks (the DDL and its lock timeout, a required field on a collection with rows, the
/// unique and rollup backfills, `conditionViolations`, quotas) are effects or later stages, which
/// no plan runs.
pub const CLASSIFIED: &[Classified] = &[
    plan(
        FIELDS,
        "system-definition-guard",
        "by ownership: a system collection's definition rows are platform-owned, so no tree holds them \
         and a field item of one names no item",
    ),
    plan(
        FIELDS,
        "picklists",
        "picklists::field_problem over the end state's fields of the collection and global picklists",
    ),
    plan(
        FIELDS,
        "owner-rules",
        "owner_rules::field_problem with the end state's ownerField and ownerScope",
    ),
    plan(
        FIELDS,
        "user-definitions",
        "fields::row_problems (C16, C9, C7, the columns, spec p2/21) and hierarchical_error over the end \
         state; the inverse-name contract reads other collections' stored relationships and runs at \
         apply only",
    ),
    plan(FIELDS, "formulas", "formulas::judge over the end-state collection"),
    plan(
        FIELDS,
        "conditions",
        "conditions::save_problems over the end-state collection",
    ),
    plan(
        FIELDS,
        "rollups",
        "rollups::row_problem and collections_problem over the end-state parent and child; the guard on \
         deactivating a rollup's source reads the rollups that use it and runs at apply only",
    ),
    plan(FIELDS, "auto-number", "auto_number::problem on the planned row"),
    plan(
        FIELDS,
        "money",
        "money::attribute_problems on the planned row; the check that a named currency is a row of the tenant reads \
         `currencies` and runs at apply only",
    ),
    apply_only(
        FIELDS,
        "lifecycle-options",
        "kn-dev spec p10/01 R2: removing a picklist option that an active lifecycle on the field names as a \
         state reads the stored lifecycles of the tenant at apply; a plan holds no stored rows",
    ),
    apply_only(
        FIELDS,
        "derive",
        "kn-dev spec p8/16 R1–R6: it resolves the prospective definition, its lookups' target \
         collections, the field's provenance and the tenant's formula limits in the write's \
         transaction, and a deactivation reads the derivations that use the field; the end-state \
         judge is not built yet",
    ),
    plan(
        FIELDS,
        "value-display",
        "value_display::problems over the end-state collection (kn-dev spec p8/14 R16–R18, R21, R22)",
    ),
    plan(
        FIELDS,
        "icon-check",
        "config_plan::icon_problems (kn-dev spec p8/14 R4)",
    ),
    plan(FIELDS, "reference-guard", "the plan's own graph (spec p2/31: G1–G5)"),
    apply_only(
        FIELDS,
        "lookup-refs",
        "kn-dev spec p10/05 R12: a rename of a field a lookup names reads the tenant's stored definitions; \
         a plan judges the same by the by-key edges of a host call in its own graph \
         (`core_config::plan::tests::lookup_refs_are_graph_edges`)",
    ),
    apply_only(
        FIELDS,
        "related-fields",
        "kn-dev spec p8/40 R42, R51: the formulas of other collections that read the field through a \
         relationship, and the conditions of every type that read a formula field, are the tenant's stored \
         rows; a plan judges a deleted target by the edges of its own graph (`config::lookup_edges`)",
    ),
    apply_only(
        FIELDS,
        "analytics-field-guard",
        "it reads the published analytics declarations: deactivating or retyping a field a published column names is refused when the apply runs (kn-dev spec p10/17 R29)",
    ),
    apply_only(
        UI_VIEWS,
        "flow-launch-author",
        "an author limit (kn-dev spec p3/12 C13): it reads the writer's held permissions on the write; \
         the plan decides writability by grants (R13)",
    ),
    plan(
        UI_VIEWS,
        "view-name",
        "views::name_problem with the distribution module ids",
    ),
    plan(
        UI_VIEWS,
        "view-definition",
        "views::plan_problems: offer_problem, the size limit, core_views::validate with the portability \
         renderers and outlet_problem over a catalog of the end state",
    ),
    plan(
        UI_VIEWS,
        "assigned-view",
        "slots::assigned_problems over the end state's active slot assignments",
    ),
    apply_only(
        UI_VIEWS,
        "author-limits",
        "an author limit (spec p2/41): decided on the writer's placements before the hook; the plan \
         decides writability by grants (R13)",
    ),
    plan(UI_VIEWS, "reference-guard", "the plan's own graph (spec p2/31: G1–G5)"),
    plan(
        VALIDATION_RULES,
        "validation-rules",
        "rules::plan_problems over the end-state collection; the limit of rules per collection counts \
         stored rows and runs at apply only",
    ),
    plan(
        VALIDATION_RULES,
        "reference-guard",
        "the plan's own graph (spec p2/31: G1–G5)",
    ),
];

/// The plan's end state (R10): the stored items with the desired items laid over them, and the
/// items the plan deletes (its delete steps and their cascades) taken out. Built from the
/// snapshot and the desired items the plan already holds, never from a write.
#[derive(Clone, Copy, Debug)]
pub struct EndState<'a> {
    stored: &'a Snapshot,
    desired: &'a BTreeMap<NodeId, Map<String, Value>>,
    removed: &'a BTreeSet<NodeId>,
}

impl<'a> EndState<'a> {
    /// The end state of a plan of `desired` onto `stored` that removes `removed`.
    pub fn new(
        stored: &'a Snapshot,
        desired: &'a BTreeMap<NodeId, Map<String, Value>>,
        removed: &'a BTreeSet<NodeId>,
    ) -> Self {
        Self {
            stored,
            desired,
            removed,
        }
    }

    /// Whether the plan removes the item.
    pub fn removed(&self, kind: &str, key: &str) -> bool {
        self.removed.contains(&NodeId::new(kind, key))
    }

    /// Whether the plan writes the item.
    pub fn writes(&self, kind: &str, key: &str) -> bool {
        self.desired.contains_key(&NodeId::new(kind, key))
    }

    /// The names (`name`) the end state holds of `kind`, and those of its stored items the plan
    /// removes: what a check that reads names by a query of the stored rows lays over them.
    pub fn names(&self, kind: &'a str) -> (BTreeSet<String>, BTreeSet<String>) {
        let name = |content: &Map<String, Value>| content.get("name").and_then(Value::as_str).map(str::to_owned);
        let present: BTreeSet<String> = self.items(kind).values().filter_map(|content| name(content)).collect();
        let removed = self
            .removed
            .iter()
            .filter(|node| node.kind == kind)
            .filter_map(|node| self.stored.items.get(node))
            .filter_map(|item| name(&item.content))
            .filter(|gone| !present.contains(gone))
            .collect();
        (present, removed)
    }

    /// The stored item, unless the plan removes it.
    pub fn stored(&self, kind: &str, key: &str) -> Option<&'a Item> {
        let node = NodeId::new(kind, key);
        (!self.removed.contains(&node))
            .then(|| self.stored.items.get(&node))
            .flatten()
    }

    /// The item's content at the end of the plan.
    pub fn content(&self, kind: &str, key: &str) -> Option<&'a Map<String, Value>> {
        let node = NodeId::new(kind, key);
        if self.removed.contains(&node) {
            return None;
        }
        self.desired
            .get(&node)
            .or_else(|| self.stored.items.get(&node).map(|item| &item.content))
    }

    /// Every item of `kind` at the end of the plan, by key.
    pub fn items(&self, kind: &'a str) -> BTreeMap<&'a str, &'a Map<String, Value>> {
        let stored = self
            .stored
            .items
            .iter()
            .filter(|(node, _)| node.kind == kind)
            .map(|(node, item)| (node, &item.content));
        let desired = self.desired.iter().filter(|(node, _)| node.kind == kind);
        let mut items = BTreeMap::new();
        for (node, content) in stored.chain(desired) {
            if !self.removed.contains(node) {
                items.insert(node.key.as_str(), content);
            }
        }
        items
    }

    /// The collections a path of the plan's formulas reaches (kn-dev spec p8/40 R43, R51): the end
    /// state's, so one plan may change both sides of a relationship.
    pub fn related(
        &self,
        stored: &BTreeMap<String, UserCollection>,
        catalog: &FieldTypeCatalog,
        registry: &SystemCollectionRegistry,
    ) -> crate::related::Related {
        let types: Vec<_> = catalog.entries().cloned().collect();
        let users = self.items(COLLECTIONS).into_keys().filter_map(|name| {
            let mut user = self.collection(name, stored)?;
            user.field_types.clone_from(&types);
            Some(std::sync::Arc::new(user))
        });
        crate::related::Related::strict(std::sync::Arc::new(crate::related::Definitions::new(
            users.collect::<Vec<_>>(),
            std::sync::Arc::new(registry.clone()),
        )))
    }

    /// The id the item has, or will have: the stored row's, or a stable one for an item the plan
    /// creates (never stored).
    pub fn id_of(&self, kind: &str, key: &str) -> Uuid {
        match self.stored.items.get(&NodeId::new(kind, key)) {
            Some(item) => item.id,
            None => Uuid::new_v5(&Uuid::NAMESPACE_URL, format!("kn-plan:{kind}/{key}").as_bytes()),
        }
    }

    /// The key of `collectionId`'s collection for a stored id or a key.
    fn collection_key(&self, value: &Value) -> Option<String> {
        let value = value.as_str()?;
        Some(
            self.stored
                .key_of(COLLECTIONS, value)
                .map_or_else(|| value.to_owned(), str::to_owned),
        )
    }

    /// The `fields` item `key` as its row will be: the stored row with the content laid over it,
    /// its references as the row holds them (ids), and its id and column.
    pub fn field_row(&self, key: &str, content: &Map<String, Value>, stored: Option<&Item>) -> Record {
        let mut row = stored.map(|item| item.record.clone()).unwrap_or_default();
        for (name, value) in content {
            row.insert(name.clone(), value.clone());
        }
        let reference = |name: &str, row: &mut Record| {
            let target = content.get(name).and_then(Value::as_str)?;
            let kept = stored
                .and_then(|item| item.record.get(name))
                .filter(|stored| self.collection_key(stored).as_deref() == Some(target))
                .cloned();
            let id = kept.unwrap_or_else(|| json!(self.id_of(COLLECTIONS, target).to_string()));
            row.insert(name.to_owned(), id);
            Some(target.to_owned())
        };
        reference("collectionId", &mut row);
        if let Some(target) = reference("referenceCollectionId", &mut row) {
            row.insert("referenceTarget".into(), json!(target));
        }
        row.insert("id".into(), json!(self.id_of(FIELDS, key).to_string()));
        if text(&row, "columnName").is_none()
            && let Some(name) = text(&row, "name")
        {
            row.insert("columnName".into(), json!(column_name(name)));
        }
        row
    }

    /// The end state's `fields` items of collection `collection`, as rows.
    fn fields_of(&self, collection: &str) -> Vec<(String, Record)> {
        self.items(FIELDS)
            .into_iter()
            .filter(|(_, content)| content.get("collectionId").and_then(Value::as_str) == Some(collection))
            .map(|(key, content)| (key.to_owned(), self.field_row(key, content, self.stored(FIELDS, key))))
            .collect()
    }

    /// The user collection `name` at the end of the plan: the stored definition (`stored`), its
    /// attributes and fields as the plan leaves them. `None` for a collection the plan removes and
    /// for any other name that is no user collection item.
    pub fn collection(&self, name: &str, stored: &BTreeMap<String, UserCollection>) -> Option<UserCollection> {
        let content = self.content(COLLECTIONS, name)?;
        if content.get("systemCollection").and_then(Value::as_bool) == Some(true) {
            return None;
        }
        let mut user = match stored.get(name) {
            Some(user) => user.clone(),
            None => UserCollection {
                id: self.id_of(COLLECTIONS, name),
                name: name.to_owned(),
                active: true,
                version: 0,
                fields: audit_fields().iter().map(|spec| audit_field(name, spec)).collect(),
                display_name: None,
                display_field: None,
                unique_constraints: Vec::new(),
                range_keys: Vec::new(),
                ledger: None,
                erasure_delete_allowed: true,
                field_types: Vec::new(),
                currencies: None,
                owner_field: None,
                owner_scope: None,
                owner_scope_reads: None,
                rules: Vec::new(),
                seals: Vec::new(),
                lifecycles: Vec::new(),
                extensions: Vec::new(),
                track_history: false,
                flow_access: core_model::FlowAccess::Write,
                icon: None,
                id_prefix: None,
                tree: core_model::Tree::default(),
            },
        };
        let string = |key: &str| content.get(key).and_then(Value::as_str).map(str::to_owned);
        user.active = content.get("active").and_then(Value::as_bool) != Some(false);
        user.owner_field = string("ownerField");
        user.owner_scope = string("ownerScope");
        // The stored fields the plan removes, then each end-state field item over its stored one.
        let kept: BTreeSet<String> = self
            .fields_of(name)
            .iter()
            .filter_map(|(_, row)| text(row, "name").map(str::to_owned))
            .collect();
        user.fields
            .retain(|field| field.is_audit() || kept.contains(&field.name));
        for (_, row) in self.fields_of(name) {
            let formula = row
                .get("formula")
                .filter(|value| !value.is_null())
                .and_then(|value| serde_json::from_value(value.clone()).ok());
            let Ok(field) = crate::formulas::rules_prospective(&row, formula) else {
                continue;
            };
            user.fields.retain(|old| old.name != field.name);
            user.fields.push(field);
        }
        Some(user)
    }
}

/// An audit field of a collection the plan creates, as its effect writes it (spec p1/07 C16).
fn audit_field(collection: &str, spec: &core_model::FieldSpec) -> UserField {
    UserField {
        id: Uuid::new_v5(
            &Uuid::NAMESPACE_URL,
            format!("kn-plan:{FIELDS}/{collection}/{}", spec.name).as_bytes(),
        ),
        name: spec.name.clone(),
        column: column_name(&spec.name),
        type_key: spec.type_key.clone(),
        unique: false,
        active: true,
        required: false,
        order: None,
        reference_target: spec.reference.as_ref().map(|reference| reference.target().to_owned()),
        attributes: FieldAttributes {
            system_maintained: true,
            relationship_name: spec.reference.as_ref().and_then(|r| r.relationship_name.clone()),
            ..FieldAttributes::default()
        },
    }
}

/// The field row `after` with `relationshipType` as the apply derives it (spec p1/07 C17): from
/// its type's entry, since an item never needs to carry the derived value and a new field's row
/// has no stored one. A type the catalog does not know leaves the row as it is.
fn derived_relationship(catalog: &FieldTypeCatalog, after: &Record) -> Record {
    let mut row = after.clone();
    if let Some(entry) = text(after, "fieldType").and_then(|key| catalog.resolve(key)) {
        row.insert(
            "relationshipType".into(),
            json!(entry.relationship.map(core_catalogs::Relationship::as_str)),
        );
    }
    row
}

/// What [`field_problems`] and `rules::plan_problems` read besides the end state.
pub struct FieldInputs<'a> {
    /// The system collections.
    pub registry: &'a SystemCollectionRegistry,
    /// The tenant's field types as stored.
    pub catalog: &'a FieldTypeCatalog,
    /// The stored user collections, by name.
    pub stored: &'a BTreeMap<String, UserCollection>,
    /// The formula limits.
    pub limits: Limits,
    /// The writer is an API caller (a config apply's user is).
    pub api: bool,
    /// The reference data the tenant's formulas may read (kn-dev spec p10/05 R8): a plan judges a
    /// formula over a table as the save does.
    pub host: Option<&'a crate::lookups::HostData>,
}

/// The save checks a plan runs for the `fields` item `key` it writes (R9, R10): `content` its
/// desired item form, `before` the stored item on update (never on create or replace). The
/// problems are the apply's field errors, each at its attribute; an error the apply answers with
/// another status (C16's `403`) is returned as that error. A field of a type the plan itself
/// writes is judged at apply only: its entry is not checked at plan.
pub fn field_problems(
    end: &EndState<'_>,
    inputs: &FieldInputs<'_>,
    key: &str,
    content: &Map<String, Value>,
    before: Option<&Item>,
) -> Result<Vec<FieldError>, WriteError> {
    let after = end.field_row(key, content, before);
    let before = before.map(|item| &item.record);
    let collection = content.get("collectionId").and_then(Value::as_str).unwrap_or_default();
    let type_key = text(&after, "fieldType").unwrap_or_default();
    if end.writes("field-types", type_key) {
        return Ok(Vec::new());
    }
    // A field of no user collection item (a system collection's, or one the plan removes) is
    // the plan's own graph's to refuse.
    let Some(user) = end.collection(collection, inputs.stored) else {
        return Ok(Vec::new());
    };
    let parent = Map::from_iter([
        ("id".to_owned(), json!(user.id.to_string())),
        ("name".to_owned(), json!(user.name)),
    ]);
    // `user-definitions`: siblings are the end state's other fields (the audit fields included).
    let name = text(&after, "name").unwrap_or_default();
    let siblings: Vec<(String, Option<String>, String)> = user
        .fields
        .iter()
        .filter(|field| field.name != name)
        .map(|field| (field.name.clone(), Some(field.column.clone()), field.type_key.clone()))
        .collect();
    let mut errors = crate::fields::row_problems(&crate::fields::RowInputs {
        catalog: inputs.catalog,
        collection,
        api: inputs.api,
        siblings: if before.is_none() { &siblings } else { &[] },
        before,
        after: &after,
    })?;
    errors.extend(crate::fields::hierarchical_error(
        &parent,
        &derived_relationship(inputs.catalog, &after),
    ));
    // `picklists`.
    let rows: Vec<Record> = end.fields_of(collection).into_iter().map(|(_, row)| row).collect();
    let globals: BTreeMap<String, Record> = end
        .items(GLOBAL_PICKLISTS)
        .into_iter()
        .map(|(name, content)| (name.to_owned(), content.clone()))
        .collect();
    errors.extend(crate::picklists::field_problem(&rows, &globals, before, &after));
    // `owner-rules`.
    let owner_name = text(before.unwrap_or(&after), "name").unwrap_or_default();
    let owner = crate::owner_rules::names_owner(user.owner_field.as_deref(), user.owner_scope.as_deref(), owner_name);
    errors.extend(crate::owner_rules::field_problem(owner, before, &after));
    // `formulas`: the end-state collection, which the judge lays the field over. A field with no
    // formula of its own is judged against the stored fields only, as the apply writes it before
    // the plan's other fields: a planned sibling's own formula is that sibling's problem.
    let own_formula = after.get("formula").is_some_and(|f| !f.is_null()) || type_key == "FORMULA";
    let base = if own_formula {
        user.clone()
    } else {
        inputs.stored.get(collection).cloned().unwrap_or_else(|| {
            let mut fresh = user.clone();
            fresh.fields.retain(UserField::is_audit);
            fresh
        })
    };
    errors.extend(crate::formulas::formula_judge(&crate::formulas::FormulaJudged {
        user: base,
        rules: &user.rules,
        catalog: inputs.catalog,
        registry: inputs.registry,
        limits: inputs.limits,
        before,
        after: &after,
        host: inputs.host,
        // A planner reads every definition as configuration; the apply asks the author's reads.
        readable: &|_, _| true,
    }));
    // `conditions`.
    let package = end.stored(FIELDS, key).is_some_and(|item| item.provenance != "tenant");
    errors.extend(crate::conditions::save_problems(&crate::conditions::Judged {
        user: Some(&user),
        package,
        catalog: inputs.catalog,
        registry: inputs.registry,
        limits: inputs.limits,
        after: &after,
    })?);
    // `rollups`.
    match crate::rollups::row_problem(before, &after) {
        Err(error) => errors.push(*error),
        Ok(None) => {}
        Ok(Some(spec)) => {
            let child = end
                .collection(&spec.child_collection, inputs.stored)
                .filter(|child| child.active)
                .and_then(|mut child| {
                    child.field_types = inputs.catalog.entries().cloned().collect();
                    child.resolve(inputs.registry).ok()
                });
            errors.extend(crate::rollups::collections_problem(
                &after,
                &user,
                child.as_ref(),
                &spec,
            ));
        }
    }
    // `auto-number`.
    errors.extend(crate::auto_number::problem(before, &after));
    // `money`.
    errors.extend(crate::money::attribute_problems(before, &after));
    // `value-display`.
    errors.extend(crate::value_display::problems(&crate::value_display::Judged {
        user: Some(&user),
        catalog: inputs.catalog,
        registry: inputs.registry,
        limits: inputs.limits,
        before,
        after: &after,
    })?);
    // One refusal per attribute and code, as the apply's stage 8 answers them.
    let mut seen = BTreeSet::new();
    errors.retain(|error| seen.insert((error.field.clone(), error.code().to_owned())));
    Ok(errors)
}

#[cfg(test)]
mod tests;
