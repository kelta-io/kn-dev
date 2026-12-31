//! User collection definitions as storage reads them: the `collection` rows of a tenant with
//! `system_collection` not true, and their `field` rows, active or not (storage contract). Reads
//! run in the tenant's own [`TenantTx`] and name the tenant explicitly on top of RLS.
//!
//! The definition version (storage contract, item 10) is kept here too: [`bump_version`] adds 1
//! to `current_version` once per transaction, and [`mark_created`] makes the creating
//! transaction count as that one. `collection.definition_xact` holds the id of the last
//! transaction that counted; it is no field of `collections`, so the API never shows it.

use core_catalogs::{FieldTypeCatalog, FieldTypeEntry, ValidationRules};
use core_model::{
    Classification, Collection, CollectionSpec, FieldSpec, FlowAccess, Kind, Lifecycle, LifecycleState, ModuleBinding,
    Need, OwnerScope, OwnerSpec, RangeItem, ReferenceSpec, RuleEvent, RuleSeverity, SealOperations, SealRule,
    SystemCollectionRegistry, Tenancy, Transition, Tree, UniqueItem, UniqueScope, ValidationRule,
};
use kn_db::{DbError, TenantTx};
use serde_json::{Map, Value};
use sqlx::Row as _;
use sqlx::postgres::PgRow;
use uuid::Uuid;

use crate::naming::is_system_column;

/// The `ownerScope` of a collection that is not owner-scoped (spec p2/25 R1).
pub const OWNER_SCOPE_NONE: &str = "NONE";

/// The attributes of a field row that only the validator and the write pipeline read (spec
/// p1/08: a user record write runs spec p1/03's pipeline on the definition).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FieldAttributes {
    /// `displayName`.
    pub display_name: Option<String>,
    /// `description`.
    pub description: Option<String>,
    /// `defaultValue`.
    pub default: Option<Value>,
    /// `constraints`: the validation rules and `enumValues`.
    pub constraints: Option<Map<String, Value>>,
    /// Closed formula source configuration (p2/16), never a stored output.
    pub formula: Option<core_model::FormulaSpec>,
    /// Closed rollup configuration (p2/27).
    pub rollup: Option<core_model::RollupSpec>,
    /// Closed auto-number configuration (p2/27).
    pub auto_number: Option<core_model::AutoNumberSpec>,
    /// Resolved picklist configuration (p2/15).
    pub picklist: Option<Value>,
    /// `fieldTypeConfig`.
    pub type_config: Option<Map<String, Value>>,
    /// `immutable`.
    pub immutable: bool,
    /// `systemMaintained`.
    pub system_maintained: bool,
    /// `encrypted` (spec p2/21).
    pub encrypted: bool,
    /// `classification` (spec p2/21).
    pub classification: Option<Classification>,
    /// `searchable` (spec p2/32 §9.1).
    pub searchable: bool,
    /// `hierarchical` (kn-dev spec p2/42 C4): a self lookup that is a tree.
    pub hierarchical: bool,
    /// `relationshipName`.
    pub relationship_name: Option<String>,
    /// `inverseName` (spec p2/03): the to-many relationship the field gives its target.
    pub inverse_name: Option<String>,
    /// `applicableWhen` (kn-dev spec p8/13): the BOOLEAN formula while which the field applies.
    pub applicable_when: Option<String>,
    /// `derive` (kn-dev spec p8/16): the formula and lookups write stage 6c stores the value from.
    pub derive: Option<core_model::DeriveSpec>,
    /// `money` (kn-dev spec p10/03 R2): a MONEY field's currency rule and bounds.
    pub money: Option<core_model::MoneySpec>,
    /// `erasureAction` (kn-dev spec p10/08 R1): `clear`, `replace` or `keep`; none is the default.
    pub erasure_action: Option<core_model::ErasureAction>,
    /// `erasureReplacement` (R2): the text `replace` writes.
    pub erasure_replacement: Option<String>,
}

/// One field of a user collection.
#[derive(Clone, Debug, PartialEq)]
pub struct UserField {
    /// The `field` row.
    pub id: Uuid,
    /// The field name.
    pub name: String,
    /// `column_name`: set once on create (C6). An audit field's is its system column.
    pub column: String,
    /// The canonical field-type key.
    pub type_key: String,
    /// `uniqueConstraint`.
    pub unique: bool,
    /// Whether it is served (R22). An inactive field keeps its column.
    pub active: bool,
    /// `required`.
    pub required: bool,
    /// `fieldOrder`.
    pub order: Option<i32>,
    /// `referenceTarget`: the target collection's name.
    pub reference_target: Option<String>,
    /// The rest of the definition.
    pub attributes: FieldAttributes,
}

impl UserField {
    /// One of the four audit fields: its column is a system column of the template.
    pub fn is_audit(&self) -> bool {
        is_system_column(&self.column)
    }

    /// The field as a package-format definition (`constraints` split into `validation` and
    /// `enum`). An error names a stored attribute the format cannot hold.
    pub fn spec(&self) -> Result<FieldSpec, String> {
        let a = &self.attributes;
        let mut constraints = a.constraints.clone().unwrap_or_default();
        let enum_values = match constraints.remove("enumValues") {
            None | Some(Value::Null) => None,
            Some(values) => Some(
                serde_json::from_value::<Vec<String>>(values)
                    .map_err(|e| format!("field {}: enumValues: {e}", self.name))?,
            ),
        };
        let validation = if constraints.is_empty() {
            None
        } else {
            Some(
                serde_json::from_value::<ValidationRules>(Value::Object(constraints))
                    .map_err(|e| format!("field {}: constraints: {e}", self.name))?,
            )
        };
        Ok(FieldSpec {
            column: a.formula.is_none().then(|| self.column.clone()),
            display_name: a.display_name.clone(),
            description: a.description.clone(),
            required: Some(self.required),
            unique: self.unique,
            // Spec p2/27: `COUNT` and `SUM` of no children are `0`, also on a new parent.
            default: match &a.rollup {
                // A money rollup has no zero without an exponent: no children is null (kn-dev spec
                // p10/03 R26).
                Some(rollup) => (rollup.starts_at_zero() && !is_money(&self.type_key)).then(|| Value::from(0)),
                None => a.default.clone().filter(|v| !v.is_null()),
            },
            enum_values,
            picklist: a.picklist.clone(),
            formula: a.formula.clone(),
            rollup: a.rollup.clone(),
            auto_number: a.auto_number.clone(),
            money: a.money.clone(),
            validation,
            reference: self.reference_target.as_ref().map(|target| ReferenceSpec {
                relationship_name: a.relationship_name.clone(),
                inverse_name: a.inverse_name.clone(),
                ..ReferenceSpec::to_collection(target)
            }),
            immutable: a.immutable,
            hierarchical: a.hierarchical,
            // Spec p2/21 R10: `serverOnly` follows the class on a tenant field, nothing else.
            server_only: a.classification == Some(Classification::Secret),
            encrypted: a.encrypted,
            classification: a.classification,
            erasure_action: a.erasure_action,
            erasure_replacement: a.erasure_replacement.clone(),
            // Spec p2/27: only the platform writes a rollup or a number.
            system_maintained: a.system_maintained || a.rollup.is_some() || a.auto_number.is_some(),
            type_config: a.type_config.clone(),
            ..FieldSpec::new(&self.name, &self.type_key)
        })
    }
}

/// One user collection and its fields, in field order.
#[derive(Clone, Debug, PartialEq)]
pub struct UserCollection {
    /// The `collection` row.
    pub id: Uuid,
    /// The collection name: its table and its API segment.
    pub name: String,
    /// Whether it is served (R22). An inactive collection keeps its table.
    pub active: bool,
    /// `current_version` (storage contract, item 10).
    pub version: i32,
    /// The fields, audit fields first, then by `fieldOrder` and name.
    pub fields: Vec<UserField>,
    /// `displayName`.
    pub display_name: Option<String>,
    /// The name of the field `displayFieldId` names (spec p1/07 C22), when it is a field of
    /// this collection.
    pub display_field: Option<String>,
    /// `uniqueConstraints`: each item's field names, in index column order, and its scope (spec
    /// p2/05 → Unique constraints contract; kn-dev spec p9/03 R31).
    pub unique_constraints: Vec<UniqueItem>,
    /// `rangeKeys`: each item's key fields, `from` and `to` fields and scope (kn-dev spec p2/48).
    pub range_keys: Vec<RangeItem>,
    /// `ledger` (kn-dev spec p10/04 R1): the account, amount, effective date and dimension fields
    /// of an append-only ledger collection.
    pub ledger: Option<core_model::Ledger>,
    /// `erasureDeleteAllowed` (kn-dev spec p10/08 R13).
    pub erasure_delete_allowed: bool,
    /// The tenant's own field types its fields use (spec p2/05 → Tenant field types contract),
    /// read with the definition.
    pub field_types: Vec<FieldTypeEntry>,
    /// The tenant's currencies, read with the definition when a field is `MONEY` (kn-dev spec
    /// p10/03 R12): the exponents its values are checked and served against.
    pub currencies: Option<std::sync::Arc<core_catalogs::money::CurrencyTable>>,
    /// `ownerField`.
    pub owner_field: Option<String>,
    /// `ownerScope`, as stored.
    pub owner_scope: Option<String>,
    /// `ownerScopeReads`; absent is true.
    pub owner_scope_reads: Option<bool>,
    /// Its active validation rules, in name order (spec p2/26), read with the definition, so a
    /// rule write's version bump makes a stale pod retry (spec p1/08 C21).
    pub rules: Vec<ValidationRule>,
    /// Its active seal rules, in name order (kn-dev spec p2/47), read with the definition like the
    /// rules, so a seal rule write's version bump makes a stale pod retry.
    pub seals: Vec<SealRule>,
    /// Its active lifecycles (kn-dev spec p10/01), in name order, read with the definition like
    /// the seals, so a lifecycle write's version bump makes a stale pod retry.
    pub lifecycles: Vec<Lifecycle>,
    /// Its module bindings, in run order (kn-dev spec p4/11), read with the definition like the
    /// rules: the rows of `module_wasm_binding` that name it or `*`.
    pub extensions: Vec<ModuleBinding>,
    /// `trackHistory`: record versions are written (spec p2/30).
    pub track_history: bool,
    /// `flowAccess` (spec p3/06 C12); absent is `write`.
    pub flow_access: FlowAccess,
    /// `icon` (kn-dev spec p8/14 R10): a name of the icon set, or none.
    pub icon: Option<String>,
    /// `idPrefix` (kn-dev spec p10/09 R7): the collection's wire id prefix.
    pub id_prefix: Option<String>,
    /// `treeScope` and `treeReads` (kn-dev spec p9/03 R13, R14).
    pub tree: Tree,
}

impl UserCollection {
    /// Whether the row declares an owner scope (spec p2/25 R1): a scope other than `NONE` and a
    /// field. A collection that declares one and resolves with none is closed (C17).
    pub fn owner_declared(&self) -> bool {
        self.owner_field.as_deref().is_some_and(|field| !field.is_empty())
            && self
                .owner_scope
                .as_deref()
                .is_some_and(|scope| scope != OWNER_SCOPE_NONE)
    }

    /// The stored owner scope, when the row declares one in a known spelling.
    fn owner(&self) -> Option<OwnerSpec> {
        let scope = match self.owner_scope.as_deref() {
            Some("PORTAL") => OwnerScope::Portal,
            Some("ALL") => OwnerScope::All,
            _ => return None,
        };
        Some(OwnerSpec {
            field: self.owner_field.clone().filter(|field| !field.is_empty())?,
            scope,
            scope_reads: self.owner_scope_reads.unwrap_or(true),
            null_owner_readable: false,
        })
    }

    /// The catalog its fields resolve against: `base` with the tenant's own entries it uses.
    pub fn catalog(&self, base: &FieldTypeCatalog) -> FieldTypeCatalog {
        let catalog = base.with_tenant_entries(self.field_types.iter().cloned());
        match &self.currencies {
            Some(table) => catalog.with_currencies(table.clone()),
            None => catalog,
        }
    }

    /// The collection resolved against `registry` and its tenant's field types, with its unique
    /// constraints (spec p1/08; spec p2/05).
    pub fn resolve(&self, registry: &SystemCollectionRegistry) -> Result<Collection, Vec<String>> {
        let mut spec = self.spec().map_err(|e| vec![e])?;
        let catalog = self.catalog(registry.catalog());
        // A stored owner the fields cannot hold must not refuse the whole tenant: the collection
        // resolves without one and the loader closes it (spec p2/25 C17).
        let mut collection = match registry.resolve_user_in(&spec, &catalog) {
            Err(_) if spec.owner.is_some() => {
                spec.owner = None;
                registry.resolve_user_in(&spec, &catalog)?
            }
            resolved => resolved?,
        };
        collection.unique_keys = self
            .unique_constraints
            .iter()
            .map(|item| core_model::UniqueKey {
                columns: item
                    .fields
                    .iter()
                    .map(|n| collection.own_field(n).map_or_else(|| n.clone(), |f| f.column.clone()))
                    .collect(),
                fields: item.fields.clone(),
                scope: item.scope,
            })
            .collect();
        collection.range_keys = self
            .range_keys
            .iter()
            .filter_map(|item| {
                let column = |name: &str| collection.own_field(name).map(|f| f.column.clone());
                let kind = match collection.own_field(&item.from)?.entry.storage_type? {
                    core_catalogs::StorageType::Datetime => core_model::RangeKind::DateTime,
                    _ => core_model::RangeKind::Date,
                };
                Some(core_model::RangeKey {
                    key: item.key.clone(),
                    key_columns: item.key.iter().map(|n| column(n)).collect::<Option<_>>()?,
                    from: item.from.clone(),
                    from_column: column(&item.from)?,
                    to: item.to.clone(),
                    to_column: column(&item.to)?,
                    kind,
                    scope: item.scope,
                })
            })
            .collect();
        collection.tree = self.tree;
        collection.ledger = self.ledger.clone();
        collection.erasure_delete_allowed = self.erasure_delete_allowed && self.ledger.is_none();
        collection.rules = self.rules.clone();
        collection.seals = self.seals.clone();
        collection.lifecycles = self.lifecycles.clone();
        collection.extensions = self.extensions.clone();
        collection.definition_stamp = Some((self.id, self.version));
        // Spec p2/21 Annex A: the identities a sealed value binds.
        collection.id = Some(self.id);
        for field in &mut collection.fields {
            let own = field.companion_of.as_deref().unwrap_or(field.spec.name.as_str());
            field.id = self.field(own).map(|f| f.id);
            // Kn-dev spec p8/13: the condition is the field's own; a companion has none.
            if field.companion_of.is_none() {
                field.applicable_when = self
                    .field(own)
                    .and_then(|f| f.attributes.applicable_when.clone())
                    .filter(|expression| !expression.trim().is_empty());
                // Kn-dev spec p8/16: the derivation is the field's own too.
                field.derive = self.field(own).and_then(|f| f.attributes.derive.clone());
            }
        }
        collection.identity = Some(core_model::CollectionIdentity {
            id: self.id,
            track_history: self.track_history,
            fields: self
                .fields
                .iter()
                .filter(|f| f.active)
                .map(|f| (f.name.clone(), f.id))
                .collect(),
        });
        Ok(collection)
    }

    /// The field named `name`.
    pub fn field(&self, name: &str) -> Option<&UserField> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// The collection as a package-format definition: its active fields but the four audit
    /// fields, which every collection has implicitly (spec p1/03 R2), as `data` (spec p1/07: no
    /// history, no `ConfigChanged`). Its table is its name, in the tenant's data schema.
    pub fn spec(&self) -> Result<CollectionSpec, String> {
        let fields = self
            .fields
            .iter()
            .filter(|f| f.active && !f.is_audit())
            .map(UserField::spec)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(CollectionSpec {
            tree_scope: None,
            range_keys: Vec::new(),
            tree_reads: None,
            name: self.name.clone(),
            display_name: self.display_name.clone().unwrap_or_else(|| self.name.clone()),
            description: None,
            table: self.name.clone(),
            read_only: false,
            module_write: None,
            package_rows: None,
            writable_by: None,
            native_write: None,
            analytics_exposable: false,
            apply_after: Vec::new(),
            field_grants: true,
            tenancy: Tenancy::Tenant,
            kind: Kind::Data,
            display_field: self
                .display_field
                .clone()
                .filter(|name| fields.iter().any(|f| f.name == *name)),
            natural_key: None,
            natural_key_separator: None,
            immutable_fields: Vec::new(),
            list_omit: Vec::new(),
            owner: self.owner(),
            read_permission: None,
            write_permission: None,
            personal_field: None,
            personal_read: None,
            node_field: None,
            sharing: None,
            grants: false,
            read_through: None,
            flow_access: self.flow_access,
            agent: None,
            icon: self.icon.clone(),
            deprecated: false,
            id_prefix: self.id_prefix.clone(),
            fields,
        })
    }
}

type CollectionRow = (
    Uuid,
    String,
    bool,
    i32,
    Option<String>,
    Option<Uuid>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<bool>,
    bool,
    String,
    Option<String>,
    String,
    Option<String>,
);

macro_rules! collection_select {
    ($where:literal) => {
        concat!(
            "SELECT id, name, coalesce(active, true), current_version, display_name, display_field_id, \
             unique_constraints::text, jsonb_build_object('rangeKeys', range_keys, 'ledger', ledger, 'erasureDeleteAllowed', erasure_delete_allowed, 'idPrefix', id_prefix)::text, owner_field, owner_scope, owner_scope_reads, coalesce(track_history, false), \
             coalesce(flow_access, 'write'), icon, tree_scope, tree_reads FROM collection WHERE tenant_id = $1 AND system_collection IS NOT TRUE ",
            $where
        )
    };
}

const COLLECTIONS: &str = collection_select!("ORDER BY name");
const SELECTED_COLLECTIONS: &str = collection_select!("AND id = ANY($2) ORDER BY name");

const COLLECTION: &str = "SELECT id, name, coalesce(active, true), current_version, display_name, display_field_id, \
     unique_constraints::text, jsonb_build_object('rangeKeys', range_keys, 'ledger', ledger, 'erasureDeleteAllowed', erasure_delete_allowed, 'idPrefix', id_prefix)::text, owner_field, owner_scope, owner_scope_reads, coalesce(track_history, false), coalesce(flow_access, 'write'), icon, tree_scope, tree_reads FROM collection WHERE tenant_id = $1 AND id = $2 AND system_collection IS NOT TRUE";

/// [`COLLECTION`] by name, `FOR SHARE`: a write that rebuilds a stale definition holds it, so no
/// definition change can commit under the write (spec p1/08 C21).
const COLLECTION_BY_NAME_FOR_SHARE: &str = "SELECT id, name, coalesce(active, true), current_version, display_name, \
     display_field_id, unique_constraints::text, jsonb_build_object('rangeKeys', range_keys, 'ledger', ledger, 'erasureDeleteAllowed', erasure_delete_allowed, 'idPrefix', id_prefix)::text, owner_field, owner_scope, owner_scope_reads, coalesce(track_history, false), coalesce(flow_access, 'write'), icon, tree_scope, tree_reads FROM collection WHERE tenant_id = $1 AND name = $2 AND system_collection IS NOT TRUE FOR SHARE";

/// [`COLLECTION`] by name, read in the caller's transaction (its snapshot, for a read).
const COLLECTION_BY_NAME: &str = "SELECT id, name, coalesce(active, true), current_version, display_name, \
     display_field_id, unique_constraints::text, jsonb_build_object('rangeKeys', range_keys, 'ledger', ledger, 'erasureDeleteAllowed', erasure_delete_allowed, 'idPrefix', id_prefix)::text, owner_field, owner_scope, owner_scope_reads, coalesce(track_history, false), coalesce(flow_access, 'write'), icon, tree_scope, tree_reads FROM collection WHERE tenant_id = $1 AND name = $2 AND system_collection IS NOT TRUE";

/// The active rollups of the tenant reading collection `$2`, in parent and field order (p2/27).
const ROLLUPS_READING: &str = "SELECT c.name, f.name, f.rollup::text FROM field f \
     JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
     WHERE f.tenant_id = $1 AND f.rollup ->> 'childCollection' = $2 AND f.active AND c.active \
     ORDER BY c.name, f.name";

const CASCADE_ROLLUPS: &str = "SELECT c.name, f.name, f.rollup::text FROM field f \
     JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
     WHERE f.tenant_id = $1 AND f.rollup ->> 'childCollection' = ANY($2) \
       AND coalesce(f.active, true) AND coalesce(c.active, true) AND c.system_collection IS NOT TRUE \
     ORDER BY c.name, f.field_order NULLS LAST, f.name";

/// The definition version of user collection `$2` (spec p1/07 Storage contract, item 10).
const VERSION: &str = "SELECT current_version FROM collection WHERE tenant_id = $1 AND id = $2";

/// The columns of a field row, in [`field`]'s order. Audit fields first (their order is 0–3),
/// then field order, then name.
macro_rules! field_select {
    ($from:literal) => {
        field_select!("", $from)
    };
    ($with:literal, $from:literal) => {
        field_select!("", $with, $from)
    };
    ($prefix:literal, $with:literal, $from:literal) => {
        concat!(
            $prefix,
            $with,
            "SELECT f.id, f.collection_id, f.name, coalesce(f.column_name, ''), f.type, \
                coalesce(f.unique_constraint, false), coalesce(f.active, true), coalesce(f.required, false), \
                f.field_order, f.reference_target, f.display_name, f.description, f.default_value::text, \
                f.constraints::text, f.field_type_config::text, coalesce(f.immutable, false), \
                coalesce(f.system_maintained, false), f.relationship_name, f.inverse_name, \
                CASE WHEN f.picklist ? 'global' THEN (f.picklist - 'global') || \
                  (SELECT jsonb_build_object('values', g.\"values\", 'restricted', coalesce(g.restricted,true)) \
                   FROM global_picklist g WHERE g.tenant_id=f.tenant_id AND g.name=f.picklist->>'global') \
                ELSE f.picklist END::text, f.formula::text, coalesce(f.encrypted, false), f.classification, \
                f.rollup::text, f.auto_number::text, coalesce(f.searchable, false), \
                coalesce(f.hierarchical, false), f.applicable_when, f.derive::text, f.money::text, \
                f.erasure_action, f.erasure_replacement ",
            $from
        )
    };
}

const FIELDS: &str = field_select!(
    "FROM field f JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
     WHERE f.tenant_id = $1 AND c.system_collection IS NOT TRUE \
     ORDER BY f.collection_id, f.field_order NULLS LAST, f.name"
);

/// [`FIELDS`] of the collections `$2`.
const SELECTED_FIELDS: &str = field_select!(
    "FROM field f JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
     WHERE f.tenant_id = $1 AND c.system_collection IS NOT TRUE AND f.collection_id = ANY($2) \
     ORDER BY f.collection_id, f.field_order NULLS LAST, f.name"
);

// [`CASCADE_FIELDS`] after `$prefix`.
macro_rules! cascade_fields {
    ($prefix:literal) => {
        field_select!(
            $prefix,
            "WITH RECURSIVE targets(name) AS ( \
           SELECT $2::text UNION \
           SELECT c.name FROM targets t \
           JOIN field f ON f.tenant_id = $1 AND f.reference_target = t.name \
           JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
           WHERE c.system_collection IS NOT TRUE AND coalesce(c.active, true) \
             AND coalesce(f.active, true) AND f.type = ANY($3) \
         ), referrers(id) AS MATERIALIZED ( \
           SELECT DISTINCT c.id FROM field f \
           JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
           JOIN targets t ON t.name = f.reference_target \
           WHERE c.tenant_id = $1 AND c.system_collection IS NOT TRUE \
             AND coalesce(c.active, true) AND coalesce(f.active, true) \
         ) ",
            "FROM field f JOIN referrers r ON r.id = f.collection_id WHERE f.tenant_id = $1 \
         ORDER BY f.collection_id, f.field_order NULLS LAST, f.name"
        )
    };
}

/// The statement of [`cascade_referrers`] (`$1` tenant, `$2` root, `$3` master-detail types).
/// Follow only master-detail edges to discover other delete targets. Lookup edges lead to
/// surviving rows to update, so they are included in the final selection but not followed.
///
/// `referrers` is `MATERIALIZED`: computed once per statement. Inlined, a planner that estimates
/// the tenant's fields at one row (statistics older than the tenant's definitions) ran it inside
/// a nested loop once per field: about 785 000 index scans of `collection` for a fresh tenant's
/// ~900 fields, seven seconds on a loaded host, which a delete's wasm write budget never survives.
pub const CASCADE_FIELDS: &str = cascade_fields!("");

/// [`CASCADE_FIELDS`] under `EXPLAIN (ANALYZE, FORMAT JSON)`: what its plan test reads.
pub const EXPLAIN_CASCADE_FIELDS: &str = cascade_fields!("EXPLAIN (ANALYZE, FORMAT JSON) ");

const COLLECTION_FIELDS: &str = field_select!(
    "FROM field f WHERE f.tenant_id = $1 AND f.collection_id = $2 ORDER BY f.field_order NULLS LAST, f.name"
);

/// The columns of a `validation_rule` row, in [`rule`]'s order.
macro_rules! rule_select {
    ($from:literal) => {
        concat!(
            "SELECT collection_id, name, error_condition_formula, error_message, error_field, evaluate_on, severity, \
                enforce_on_client ",
            $from
        )
    };
}

const RULES: &str = rule_select!("FROM validation_rule WHERE tenant_id = $1 AND active ORDER BY collection_id, name");
const SELECTED_RULES: &str = rule_select!(
    "FROM validation_rule WHERE tenant_id = $1 AND collection_id = ANY($2) AND active ORDER BY collection_id, name"
);

const COLLECTION_RULES: &str =
    rule_select!("FROM validation_rule WHERE tenant_id = $1 AND collection_id = $2 AND active ORDER BY name");

/// Every rule of collection `$2`, active or not: what a field change must keep valid.
const STORED_RULES: &str =
    rule_select!("FROM validation_rule WHERE tenant_id = $1 AND collection_id = $2 ORDER BY name");

fn rule(row: &PgRow) -> Result<(Uuid, ValidationRule), DbError> {
    let evaluate_on: String = row.try_get(5)?;
    let severity: String = row.try_get(6)?;
    let rule = ValidationRule {
        name: row.try_get(1)?,
        expression: row.try_get(2)?,
        message: row.try_get(3)?,
        field: row.try_get(4)?,
        evaluate_on: RuleEvent::parse(&evaluate_on),
        severity: RuleSeverity::parse(&severity),
        enforce_on_client: row.try_get(7)?,
    };
    Ok((row.try_get(0)?, rule))
}

/// Every validation rule of collection `id`, active or not, in name order.
pub async fn stored_rules(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Vec<ValidationRule>, DbError> {
    let rows = sqlx::query(STORED_RULES)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_all(tx.conn())
        .await?;
    rows.iter().map(|r| rule(r).map(|(_, rule)| rule)).collect()
}

/// The columns of a `seal_rule` row, in [`seal`]'s order.
macro_rules! seal_select {
    ($from:literal) => {
        concat!(
            "SELECT collection_id, name, condition, operations, allowed_fields, override_by, error_message, allow_erasure ",
            $from
        )
    };
}

const SEALS: &str = seal_select!("FROM seal_rule WHERE tenant_id = $1 AND active ORDER BY collection_id, name");
const SELECTED_SEALS: &str = seal_select!(
    "FROM seal_rule WHERE tenant_id = $1 AND collection_id = ANY($2) AND active ORDER BY collection_id, name"
);
const COLLECTION_SEALS: &str =
    seal_select!("FROM seal_rule WHERE tenant_id = $1 AND collection_id = $2 AND active ORDER BY name");
/// Every seal rule of collection `$2`, active or not.
const STORED_SEALS: &str = seal_select!("FROM seal_rule WHERE tenant_id = $1 AND collection_id = $2 ORDER BY name");

fn strings_of(value: Value) -> Vec<String> {
    match value {
        Value::Array(items) => items
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

fn seal(row: &PgRow) -> Result<(Uuid, SealRule), DbError> {
    let operations: Value = row.try_get(3)?;
    let allowed: Value = row.try_get(4)?;
    let rule = SealRule {
        name: row.try_get(1)?,
        condition: row.try_get(2)?,
        operations: SealOperations::parse(&strings_of(operations)),
        allowed_fields: strings_of(allowed),
        override_by: row.try_get::<Option<String>, _>(5)?.filter(|p| !p.is_empty()),
        message: row.try_get(6)?,
        allow_erasure: row.try_get(7)?,
    };
    Ok((row.try_get(0)?, rule))
}

/// Every seal rule of collection `id`, active or not, in name order.
pub async fn stored_seals(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Vec<SealRule>, DbError> {
    let rows = sqlx::query(STORED_SEALS)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_all(tx.conn())
        .await?;
    rows.iter().map(|r| seal(r).map(|(_, rule)| rule)).collect()
}

/// The columns of a `lifecycle` row, in [`lifecycle`]'s order.
macro_rules! lifecycle_select {
    ($from:literal) => {
        concat!(
            "SELECT name, field_name, initial_state, create_states, states, transitions, collection_name ",
            $from
        )
    };
}

const LIFECYCLES: &str =
    lifecycle_select!("FROM lifecycle WHERE tenant_id = $1 AND active ORDER BY collection_name, name");
const COLLECTION_LIFECYCLES: &str =
    lifecycle_select!("FROM lifecycle WHERE tenant_id = $1 AND collection_name = $2 AND active ORDER BY name");

fn need(value: Option<&Value>) -> Need {
    value.and_then(Value::as_str).map(Need::parse).unwrap_or_default()
}

fn transition(value: &Value) -> Option<Transition> {
    let text = |name: &str| value.get(name).and_then(Value::as_str).map(str::to_owned);
    Some(Transition {
        name: text("name")?,
        display_name: text("displayName").unwrap_or_else(|| text("name").unwrap_or_default()),
        from: strings_of(value.get("from").cloned().unwrap_or(Value::Null)),
        to: text("to")?,
        guard: text("guard").filter(|g| !g.trim().is_empty()),
        guard_message: text("guardMessage"),
        permission: text("permission").filter(|p| !p.is_empty()),
        reason: need(value.get("reason")),
        effective_date: need(value.get("effectiveDate")),
        inputs: strings_of(value.get("inputs").cloned().unwrap_or(Value::Null)),
        set: value
            .get("set")
            .and_then(Value::as_array)
            .map(|set| {
                set.iter()
                    .filter_map(|entry| {
                        Some((
                            entry.get("field")?.as_str()?.to_owned(),
                            entry.get("value").cloned().unwrap_or(Value::Null),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        approval_only: value.get("approvalOnly").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// A stored lifecycle row, with the collection it governs.
pub fn lifecycle(row: &PgRow) -> Result<(String, Lifecycle), DbError> {
    let create: Option<Value> = row.try_get(3)?;
    let states: Value = row.try_get(4)?;
    let transitions: Value = row.try_get(5)?;
    let initial_state: String = row.try_get(2)?;
    let mut create_states = strings_of(create.unwrap_or(Value::Null));
    if create_states.is_empty() {
        create_states = vec![initial_state.clone()];
    }
    let lifecycle = Lifecycle {
        name: row.try_get(0)?,
        field: row.try_get(1)?,
        initial_state,
        create_states,
        states: states
            .as_array()
            .map(|states| {
                states
                    .iter()
                    .filter_map(|state| {
                        Some(LifecycleState {
                            name: state.get("name")?.as_str()?.to_owned(),
                            is_final: state.get("final").and_then(Value::as_bool).unwrap_or(false),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        transitions: transitions
            .as_array()
            .map(|all| all.iter().filter_map(transition).collect())
            .unwrap_or_default(),
    };
    Ok((row.try_get(6)?, lifecycle))
}

/// Every active lifecycle of collection `name`, in name order.
pub async fn stored_lifecycles(tx: &mut TenantTx<'_>, name: &str) -> Result<Vec<Lifecycle>, DbError> {
    let rows = sqlx::query(COLLECTION_LIFECYCLES)
        .bind(tx.tenant().as_uuid())
        .bind(name)
        .fetch_all(tx.conn())
        .await?;
    rows.iter().map(|r| lifecycle(r).map(|(_, l)| l)).collect()
}

/// The columns of a `module_wasm_binding` row, in [`binding`]'s order.
macro_rules! binding_select {
    ($from:literal) => {
        concat!(
            "SELECT collection, tenant_module_id, principal_id, module_id, version, version_id, kind, key, component, \
                path, sha256, code_type, run_order, spec::text ",
            $from
        )
    };
}

const BINDINGS: &str = binding_select!("FROM module_wasm_binding WHERE tenant_id = $1");

const COLLECTION_BINDINGS: &str =
    binding_select!("FROM module_wasm_binding WHERE tenant_id = $1 AND collection IN ($2, '*')");

fn binding(row: &PgRow) -> Result<(String, ModuleBinding), DbError> {
    let decode = |what: String| DbError::Database(sqlx::Error::Decode(what.into()));
    let collection: String = row.try_get(0)?;
    let kind: String = row.try_get(6)?;
    let code_type: String = row.try_get(11)?;
    let order: i32 = row.try_get(12)?;
    let spec: String = row.try_get(13)?;
    let binding = ModuleBinding {
        install: row.try_get(1)?,
        principal: row.try_get(2)?,
        module: row.try_get(3)?,
        version: row.try_get(4)?,
        version_id: row.try_get(5)?,
        kind: core_model::BindingKind::parse(&kind)
            .ok_or_else(|| decode(format!("module_wasm_binding.kind: {kind}")))?,
        key: row.try_get(7)?,
        every: collection == core_model::module_bindings::EVERY_COLLECTION,
        component: row.try_get(8)?,
        path: row.try_get(9)?,
        sha256: row.try_get(10)?,
        javascript: code_type == "javascript",
        order: u32::try_from(order).unwrap_or_default(),
        spec: serde_json::from_str(&spec).map_err(|e| decode(format!("module_wasm_binding.spec: {e}")))?,
    };
    Ok((collection, binding))
}

/// The bindings of the collection named `name` among `rows` (its own and the `*` ones), in run
/// order.
fn bindings_of(rows: &[(String, ModuleBinding)], name: &str) -> Vec<ModuleBinding> {
    core_model::module_bindings::in_run_order(
        rows.iter()
            .filter(|(collection, binding)| binding.every || collection == name)
            .map(|(_, binding)| binding.clone())
            .collect(),
    )
}

/// The ids of the user collections a binding to `collection` (a name, or `*`) binds: what the wasm
/// contributor bumps (kn-dev spec p4/11 → Compilation: bindings ride the definition version).
pub async fn bound_collections(tx: &mut TenantTx<'_>, collection: &str) -> Result<Vec<Uuid>, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM collection WHERE tenant_id = $1 AND system_collection IS NOT TRUE \
         AND ($2 = '*' OR name = $2) ORDER BY id",
    )
    .bind(tx.tenant().as_uuid())
    .bind(collection)
    .fetch_all(tx.conn())
    .await?)
}

/// A JSON column read as text: `NULL`, or the object it holds.
fn object(text: Option<String>, name: &str) -> Result<Option<Map<String, Value>>, DbError> {
    match json(text, name)? {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(map)) => Ok(Some(map)),
        Some(other) => Err(DbError::Database(sqlx::Error::Decode(
            format!("field.{name} holds {other}, not an object").into(),
        ))),
    }
}

fn json(text: Option<String>, name: &str) -> Result<Option<Value>, DbError> {
    text.map(|t| serde_json::from_str(&t))
        .transpose()
        .map_err(|e| DbError::Database(sqlx::Error::Decode(format!("field.{name}: {e}").into())))
}

fn field(row: &PgRow) -> Result<(Uuid, UserField), DbError> {
    let field = UserField {
        id: row.try_get(0)?,
        name: row.try_get(2)?,
        column: row.try_get(3)?,
        type_key: row.try_get(4)?,
        unique: row.try_get(5)?,
        active: row.try_get(6)?,
        required: row.try_get(7)?,
        order: row.try_get(8)?,
        reference_target: row.try_get(9)?,
        attributes: FieldAttributes {
            display_name: row.try_get(10)?,
            description: row.try_get(11)?,
            default: json(row.try_get(12)?, "default_value")?,
            constraints: object(row.try_get(13)?, "constraints")?,
            type_config: object(row.try_get(14)?, "field_type_config")?,
            immutable: row.try_get(15)?,
            system_maintained: row.try_get(16)?,
            relationship_name: row.try_get(17)?,
            inverse_name: row.try_get(18)?,
            picklist: json(row.try_get(19)?, "picklist")?,
            formula: json(row.try_get(20)?, "formula")?
                .map(serde_json::from_value)
                .transpose()
                .map_err(|error| DbError::Database(sqlx::Error::Decode(format!("field formula: {error}").into())))?,
            encrypted: row.try_get(21)?,
            classification: row
                .try_get::<Option<String>, _>(22)?
                .map(|text| {
                    Classification::parse(&text).ok_or_else(|| {
                        DbError::Database(sqlx::Error::Decode(format!("field.classification: {text}").into()))
                    })
                })
                .transpose()?,
            rollup: json(row.try_get(23)?, "rollup")?
                .map(serde_json::from_value)
                .transpose()
                .map_err(|error| DbError::Database(sqlx::Error::Decode(format!("field rollup: {error}").into())))?,
            auto_number: json(row.try_get(24)?, "auto_number")?
                .map(serde_json::from_value)
                .transpose()
                .map_err(|error| {
                    DbError::Database(sqlx::Error::Decode(format!("field auto_number: {error}").into()))
                })?,
            searchable: row.try_get(25)?,
            hierarchical: row.try_get(26)?,
            applicable_when: row.try_get(27)?,
            derive: json(row.try_get(28)?, "derive")?
                .map(serde_json::from_value)
                .transpose()
                .map_err(|error| DbError::Database(sqlx::Error::Decode(format!("field derive: {error}").into())))?,
            money: json(row.try_get(29)?, "money")?
                .map(serde_json::from_value)
                .transpose()
                .map_err(|error| DbError::Database(sqlx::Error::Decode(format!("field money: {error}").into())))?,
            erasure_action: row
                .try_get::<Option<String>, _>(30)?
                .map(|text| {
                    core_model::ErasureAction::parse(&text).ok_or_else(|| {
                        DbError::Database(sqlx::Error::Decode(format!("field.erasure_action: {text}").into()))
                    })
                })
                .transpose()?,
            erasure_replacement: row.try_get(31)?,
        },
    };
    Ok((row.try_get(1)?, field))
}

/// `uniqueConstraints` as stored: `[{"fields": [...], "scope": "node" | "tenant"}, …]`, `NULL` as
/// none; an absent scope is `node` (kn-dev spec p9/03 R31). Items the write checked; anything else
/// reads as no item.
fn unique_constraints(text: Option<String>) -> Result<Vec<UniqueItem>, DbError> {
    #[derive(serde::Deserialize)]
    struct Item {
        fields: Vec<String>,
        #[serde(default)]
        scope: Option<String>,
    }
    match json(text, "unique_constraints")? {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(value) => serde_json::from_value::<Vec<Item>>(value)
            .map(|items| {
                items
                    .into_iter()
                    .map(|i| UniqueItem {
                        fields: i.fields,
                        scope: i.scope.as_deref().and_then(UniqueScope::parse).unwrap_or_default(),
                    })
                    .collect()
            })
            .map_err(|e| {
                DbError::Database(sqlx::Error::Decode(
                    format!("collection.unique_constraints: {e}").into(),
                ))
            }),
    }
}

/// `erasureDeleteAllowed` of the combined column; an absent member is `true`.
fn stored_erasure_delete_allowed(text: Option<&str>) -> bool {
    text.and_then(|t| serde_json::from_str::<Value>(t).ok())
        .and_then(|v| v.get("erasureDeleteAllowed").and_then(Value::as_bool))
        .unwrap_or(true)
}

/// The `idPrefix` of the combined column (kn-dev spec p10/09 R7).
fn stored_id_prefix(text: Option<&str>) -> Option<String> {
    let value: Value = serde_json::from_str(text?).ok()?;
    value.get("idPrefix")?.as_str().map(str::to_owned)
}

/// The `ledger` of the combined column (`{"rangeKeys": …, "ledger": …}`).
fn stored_ledger(text: Option<&str>) -> Option<core_model::Ledger> {
    let value: Value = serde_json::from_str(text?).ok()?;
    core_model::Ledger::from_value(value.get("ledger")?)
}

/// `rangeKeys` as stored: `[{"key": [...], "from": f, "to": t, "scope": "node" | "tenant"}, …]`,
/// `NULL` as none; an absent scope is `node` (kn-dev spec p2/48 R1).
fn stored_range_keys(text: Option<String>) -> Result<Vec<RangeItem>, DbError> {
    // The column is the combined `{"rangeKeys": …, "ledger": …}` the selects build.
    let text = text
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .map(|v| v.get("rangeKeys").map_or_else(|| "null".to_owned(), Value::to_string));
    #[derive(serde::Deserialize)]
    struct Item {
        #[serde(default)]
        key: Vec<String>,
        from: String,
        to: String,
        #[serde(default)]
        scope: Option<String>,
    }
    match json(text, "range_keys")? {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(value) => serde_json::from_value::<Vec<Item>>(value)
            .map(|items| {
                items
                    .into_iter()
                    .map(|i| RangeItem {
                        key: i.key,
                        from: i.from,
                        to: i.to,
                        scope: i.scope.as_deref().and_then(UniqueScope::parse).unwrap_or_default(),
                    })
                    .collect()
            })
            .map_err(|e| DbError::Database(sqlx::Error::Decode(format!("collection.range_keys: {e}").into()))),
    }
}

#[allow(clippy::too_many_arguments)]
fn collection(
    row: CollectionRow,
    fields: Vec<UserField>,
    types: &[FieldTypeEntry],
    currencies: Option<std::sync::Arc<core_catalogs::money::CurrencyTable>>,
    rules: Vec<ValidationRule>,
    seals: Vec<SealRule>,
    lifecycles: Vec<Lifecycle>,
    bindings: &[(String, ModuleBinding)],
) -> Result<UserCollection, DbError> {
    let (
        id,
        name,
        active,
        version,
        display_name,
        display_field_id,
        constraints,
        range_keys,
        owner_field,
        owner_scope,
        reads,
        track_history,
        flow_access,
        icon,
        tree_scope,
        tree_reads,
    ) = row;
    let display_field = display_field_id.and_then(|d| fields.iter().find(|f| f.id == d).map(|f| f.name.clone()));
    let field_types = types
        .iter()
        .filter(|t| fields.iter().any(|f| f.type_key == t.key))
        .cloned()
        .collect();
    let extensions = bindings_of(bindings, &name);
    let currencies = currencies.filter(|_| fields.iter().any(|f| is_money(&f.type_key)));
    Ok(UserCollection {
        id,
        name,
        active,
        version,
        fields,
        display_name,
        display_field,
        unique_constraints: unique_constraints(constraints)?,
        id_prefix: stored_id_prefix(range_keys.as_deref()),
        ledger: stored_ledger(range_keys.as_deref()),
        erasure_delete_allowed: stored_erasure_delete_allowed(range_keys.as_deref()),
        range_keys: stored_range_keys(range_keys)?,
        field_types,
        currencies,
        owner_field,
        owner_scope,
        owner_scope_reads: reads,
        rules,
        seals,
        lifecycles,
        extensions,
        track_history,
        flow_access: FlowAccess::parse(&flow_access),
        icon,
        tree: Tree::stored(Some(&tree_scope), tree_reads.as_deref()),
    })
}

/// The key of the `MONEY` field type.
const MONEY_TYPE: &str = "MONEY";

/// Whether `key` is a field type whose values are money: `MONEY` and the money rollup (kn-dev spec
/// p10/03 R26).
fn is_money(key: &str) -> bool {
    key == MONEY_TYPE || key == "ROLLUP_SUMMARY_MONEY"
}

const TENANT_CURRENCIES: &str = "SELECT code, exponent, name, symbol, active FROM currency WHERE tenant_id = $1";

/// The transaction's tenant's currencies (kn-dev spec p10/03 R12): the packaged ISO rows it was
/// seeded with and the rows it added, as the table its `MONEY` fields read.
pub async fn tenant_currencies(
    tx: &mut TenantTx<'_>,
) -> Result<std::sync::Arc<core_catalogs::money::CurrencyTable>, DbError> {
    let rows: Vec<(String, i32, String, Option<String>, bool)> = sqlx::query_as(TENANT_CURRENCIES)
        .bind(tx.tenant().as_uuid())
        .fetch_all(tx.conn())
        .await?;
    let records: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|(code, exponent, name, symbol, active)| {
            serde_json::json!({"code": code, "exponent": exponent, "name": name, "symbol": symbol, "active": active})
        })
        .collect();
    let own = core_catalogs::money::CurrencyTable::from_records(records.iter());
    Ok(std::sync::Arc::new(
        core_catalogs::money::CurrencyTable::packaged().overlaid_with(&own),
    ))
}

/// The prefix of a tenant field type's key (spec p2/05 D7).
pub const TENANT_TYPE_PREFIX: &str = "CUSTOM_";

/// A `field_type` row as its entry JSON.
const TENANT_TYPES: &str = "SELECT jsonb_strip_nulls(jsonb_build_object('key', key, 'displayName', display_name, \
     'description', description, 'computed', computed, 'platformDerived', platform_derived, \
     'storageType', storage_type, 'storageConfig', storage_config, \
     'validation', validation, 'companions', companions, 'unique', \"unique\", 'schema', schema, 'codec', codec, \
     'renderer', renderer, 'formatter', formatter, 'search', search, 'active', active))::text \
     FROM field_type WHERE tenant_id = $1 AND starts_with(key, 'CUSTOM_') ORDER BY key";

/// The tenant's own field types (keys `CUSTOM_…`), as catalog entries.
pub async fn tenant_field_types(tx: &mut TenantTx<'_>) -> Result<Vec<FieldTypeEntry>, DbError> {
    let rows: Vec<String> = sqlx::query_scalar(TENANT_TYPES)
        .bind(tx.tenant().as_uuid())
        .fetch_all(tx.conn())
        .await?;
    rows.iter()
        .map(|row| {
            serde_json::from_str::<FieldTypeEntry>(row)
                .map_err(|e| DbError::Database(sqlx::Error::Decode(format!("field_type: {e}").into())))
        })
        .collect()
}

/// Every user collection of the transaction's tenant, by name.
pub async fn load_all(tx: &mut TenantTx<'_>) -> Result<Vec<UserCollection>, DbError> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query_as(COLLECTIONS).bind(tenant).fetch_all(tx.conn()).await?;
    let fields = sqlx::query(FIELDS).bind(tenant).fetch_all(tx.conn()).await?;
    load_definitions(tx, rows, &fields, None).await
}

/// The user collections `ids` of the transaction's tenant, by name: [`load_all`] of a page of
/// them (the definitions list builds only the page it serves). An id of a system collection or of
/// none is left out.
pub async fn load_selected(tx: &mut TenantTx<'_>, ids: &[Uuid]) -> Result<Vec<UserCollection>, DbError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query_as(SELECTED_COLLECTIONS)
        .bind(tenant)
        .bind(ids)
        .fetch_all(tx.conn())
        .await?;
    let fields = sqlx::query(SELECTED_FIELDS)
        .bind(tenant)
        .bind(ids)
        .fetch_all(tx.conn())
        .await?;
    load_definitions(tx, rows, &fields, Some(ids)).await
}

/// Live user definitions that can refer to the root or to a recursively deleted child.
pub async fn cascade_referrers(
    tx: &mut TenantTx<'_>,
    root: &str,
    master_detail_types: &[&str],
) -> Result<Vec<UserCollection>, DbError> {
    let tenant = tx.tenant().as_uuid();
    // The reachable graph and its field definitions come from the same statement snapshot.
    let fields = sqlx::query(CASCADE_FIELDS)
        .bind(tenant)
        .bind(root)
        .bind(master_detail_types)
        .fetch_all(tx.conn())
        .await?;
    if fields.is_empty() {
        return Ok(Vec::new());
    }
    let ids: std::collections::BTreeSet<Uuid> = fields.iter().map(|row| row.try_get(1)).collect::<Result<_, _>>()?;
    let ids: Vec<Uuid> = ids.into_iter().collect();
    let rows = sqlx::query_as(SELECTED_COLLECTIONS)
        .bind(tenant)
        .bind(&ids)
        .fetch_all(tx.conn())
        .await?;
    load_definitions(tx, rows, &fields, Some(&ids)).await
}

async fn load_definitions(
    tx: &mut TenantTx<'_>,
    rows: Vec<CollectionRow>,
    fields: &[PgRow],
    selected: Option<&[Uuid]>,
) -> Result<Vec<UserCollection>, DbError> {
    let tenant = tx.tenant().as_uuid();
    let mut by_collection: std::collections::BTreeMap<Uuid, Vec<UserField>> = Default::default();
    for row in fields {
        let (collection_id, field) = field(row)?;
        by_collection.entry(collection_id).or_default().push(field);
    }
    let types = if selected.is_none()
        || by_collection
            .values()
            .flatten()
            .any(|f| f.type_key.starts_with(TENANT_TYPE_PREFIX))
    {
        tenant_field_types(tx).await?
    } else {
        Vec::new()
    };
    let currencies = if by_collection.values().flatten().any(|f| is_money(&f.type_key)) {
        Some(tenant_currencies(tx).await?)
    } else {
        None
    };
    let rules = match selected {
        Some(ids) => {
            sqlx::query(SELECTED_RULES)
                .bind(tenant)
                .bind(ids)
                .fetch_all(tx.conn())
                .await?
        }
        None => sqlx::query(RULES).bind(tenant).fetch_all(tx.conn()).await?,
    };
    let mut rules_of: std::collections::BTreeMap<Uuid, Vec<ValidationRule>> = Default::default();
    for row in &rules {
        let (collection_id, rule) = rule(row)?;
        rules_of.entry(collection_id).or_default().push(rule);
    }
    let seals = match selected {
        Some(ids) => {
            sqlx::query(SELECTED_SEALS)
                .bind(tenant)
                .bind(ids)
                .fetch_all(tx.conn())
                .await?
        }
        None => sqlx::query(SEALS).bind(tenant).fetch_all(tx.conn()).await?,
    };
    let mut seals_of: std::collections::BTreeMap<Uuid, Vec<SealRule>> = Default::default();
    for row in &seals {
        let (collection_id, rule) = seal(row)?;
        seals_of.entry(collection_id).or_default().push(rule);
    }
    let lifecycle_rows = sqlx::query(LIFECYCLES).bind(tenant).fetch_all(tx.conn()).await?;
    let mut lifecycles_of: std::collections::BTreeMap<String, Vec<Lifecycle>> = Default::default();
    for row in &lifecycle_rows {
        let (collection, lifecycle) = lifecycle(row)?;
        lifecycles_of.entry(collection).or_default().push(lifecycle);
    }
    let bindings = sqlx::query(BINDINGS)
        .bind(tenant)
        .fetch_all(tx.conn())
        .await?
        .iter()
        .map(binding)
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(|row| {
            let fields = by_collection.remove(&row.0).unwrap_or_default();
            let rules = rules_of.remove(&row.0).unwrap_or_default();
            let seals = seals_of.remove(&row.0).unwrap_or_default();
            let lifecycles = lifecycles_of.remove(&row.1).unwrap_or_default();
            collection(
                row,
                fields,
                &types,
                currencies.clone(),
                rules,
                seals,
                lifecycles,
                &bindings,
            )
        })
        .collect()
}

/// The user collection `id` of the transaction's tenant; `None` when there is none (or it is a
/// system collection).
pub async fn load_one(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<UserCollection>, DbError> {
    let tenant = tx.tenant().as_uuid();
    let row: Option<CollectionRow> = sqlx::query_as(COLLECTION)
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    let Some(row) = row else { return Ok(None) };
    with_fields(tx, row).await.map(Some)
}

async fn with_fields(tx: &mut TenantTx<'_>, row: CollectionRow) -> Result<UserCollection, DbError> {
    let rows = sqlx::query(COLLECTION_FIELDS)
        .bind(tx.tenant().as_uuid())
        .bind(row.0)
        .fetch_all(tx.conn())
        .await?;
    let fields = rows
        .iter()
        .map(|r| field(r).map(|f| f.1))
        .collect::<Result<Vec<_>, _>>()?;
    let types = if fields.iter().any(|f| f.type_key.starts_with(TENANT_TYPE_PREFIX)) {
        tenant_field_types(tx).await?
    } else {
        Vec::new()
    };
    let currencies = if fields.iter().any(|f| is_money(&f.type_key)) {
        Some(tenant_currencies(tx).await?)
    } else {
        None
    };
    let rules = sqlx::query(COLLECTION_RULES)
        .bind(tx.tenant().as_uuid())
        .bind(row.0)
        .fetch_all(tx.conn())
        .await?
        .iter()
        .map(|r| rule(r).map(|(_, rule)| rule))
        .collect::<Result<Vec<_>, _>>()?;
    let seals = sqlx::query(COLLECTION_SEALS)
        .bind(tx.tenant().as_uuid())
        .bind(row.0)
        .fetch_all(tx.conn())
        .await?
        .iter()
        .map(|r| seal(r).map(|(_, rule)| rule))
        .collect::<Result<Vec<_>, _>>()?;
    let lifecycles = stored_lifecycles(tx, &row.1).await?;
    let bindings = sqlx::query(COLLECTION_BINDINGS)
        .bind(tx.tenant().as_uuid())
        .bind(&row.1)
        .fetch_all(tx.conn())
        .await?
        .iter()
        .map(binding)
        .collect::<Result<Vec<_>, _>>()?;
    collection(row, fields, &types, currencies, rules, seals, lifecycles, &bindings)
}

/// The user collection named `name`, read in `tx` (spec p1/08 C21: a registry miss and a stale
/// definition read the database). `lock` reads the `collection` row `FOR SHARE`: a write that
/// holds it sees no definition change commit under it.
pub async fn load_by_name(tx: &mut TenantTx<'_>, name: &str, lock: bool) -> Result<Option<UserCollection>, DbError> {
    let sql = if lock {
        COLLECTION_BY_NAME_FOR_SHARE
    } else {
        COLLECTION_BY_NAME
    };
    let row: Option<CollectionRow> = sqlx::query_as(sql)
        .bind(tx.tenant().as_uuid())
        .bind(name)
        .fetch_optional(tx.conn())
        .await?;
    match row {
        Some(row) => with_fields(tx, row).await.map(Some),
        None => Ok(None),
    }
}

/// The definition version of user collection `id` in `tx`; `None` when it no longer exists
/// (spec p1/08 C21).
pub async fn version(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<i32>, DbError> {
    Ok(sqlx::query_scalar(VERSION)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await?)
}

/// Adds 1 to collection `id`'s `current_version`, unless this transaction already did (or
/// created the collection). Writes no metadata version and no event, and never touches
/// `updated_at` (storage contract, item 10).
pub async fn rollups_reading(tx: &mut TenantTx<'_>, child: &str) -> Result<Vec<core_model::ChildRollup>, DbError> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(ROLLUPS_READING)
        .bind(tx.tenant().as_uuid())
        .bind(child)
        .fetch_all(tx.conn())
        .await?;
    decode_rollups(rows)
}

/// Active user rollups reading any candidate collection, including parents outside the cascade.
pub async fn cascade_rollups(
    tx: &mut TenantTx<'_>,
    children: &[&str],
) -> Result<Vec<core_model::ChildRollup>, DbError> {
    let rows = sqlx::query_as(CASCADE_ROLLUPS)
        .bind(tx.tenant().as_uuid())
        .bind(children)
        .fetch_all(tx.conn())
        .await?;
    decode_rollups(rows)
}

fn decode_rollups(rows: Vec<(String, String, String)>) -> Result<Vec<core_model::ChildRollup>, DbError> {
    rows.into_iter()
        .map(|(parent, field, spec)| {
            let spec = serde_json::from_str(&spec)
                .map_err(|error| DbError::Database(sqlx::Error::Decode(format!("field rollup: {error}").into())))?;
            Ok(core_model::ChildRollup { parent, field, spec })
        })
        .collect()
}

/// Bumps `id`'s definition version once in this transaction, so a stale pod retries (spec p1/08 C21).
pub async fn bump_version(tx: &mut TenantTx<'_>, id: Uuid) -> Result<(), DbError> {
    sqlx::query(
        "UPDATE collection SET current_version = current_version + 1, definition_xact = pg_current_xact_id() \
         WHERE tenant_id = $1 AND id = $2 AND definition_xact IS DISTINCT FROM pg_current_xact_id()",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Marks collection `id` as created by this transaction: the writes of its fields in the same
/// transaction leave `current_version` at 1.
pub async fn mark_created(tx: &mut TenantTx<'_>, id: Uuid) -> Result<(), DbError> {
    sqlx::query("UPDATE collection SET definition_xact = pg_current_xact_id() WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(())
}
