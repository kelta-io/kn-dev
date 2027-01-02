//! The system-collection registry (spec p1/03 → Loader contract): the kernel and the embedded
//! package, resolved against the `field-types` catalog and checked. `serve` and `migrate` build
//! it at startup from the binary alone; it reads no definition from the database (C1).
//!
//! Building it runs package checks 2 to 6, 9 and the pattern half of 7 (check 1 is
//! [`Package::parse`]; the default half of check 7 needs the validator and runs in
//! `core-metadata`; check 8 needs the database and runs at `migrate`). Every problem is
//! listed before it fails (C10).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, PoisonError, RwLock};

use core_catalogs::{FieldTypeCatalog, FieldTypeEntry, Relationship, StorageConfig, StorageType, ValidationRules};
use kn_config::Live;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::Prefixes;
use crate::kernel::{self, FIELD_TYPES};
use crate::package::{Package, RecordFile};
use crate::platform::PlatformResource;
use crate::spec::{AUDIT_FIELDS, CollectionSpec, FieldSpec, Kind, Tenancy, USERS, audit_fields};

/// The backtrack limit of build-time checks (`package check`, tests): the seeded default of
/// `metadata.validation.regex-backtrack-limit` (Q16). `serve` and `migrate` pass the live setting
/// (slice p1/04); `core_settings::seed` tests that the two agree.
pub const DEFAULT_REGEX_BACKTRACK_LIMIT: usize = 1_000_000;

/// Field names a package collection may not declare (package check 3): the JSON:API members
/// (`links` too: spec p2/40 D7) and the implicit fields.
pub const RESERVED_FIELD_NAMES: [&str; 10] = [
    "id",
    "tenantId",
    "type",
    "attributes",
    "relationships",
    "links",
    "createdAt",
    "createdBy",
    "updatedAt",
    "updatedBy",
];

/// The one audit field that can hold an owner (spec p2/25 R11).
pub const OWNER_AUDIT_FIELD: &str = "createdBy";

/// A compiled field pattern. It must match the whole value, as Java's `matches()` does. The
/// backtrack limit is live: a check under a changed limit recompiles once, then reuses it.
#[derive(Clone, Debug)]
pub struct Pattern {
    source: String,
    limit: Live<usize>,
    compiled: Arc<RwLock<(usize, fancy_regex::Regex)>>,
}

fn build_regex(source: &str, backtrack_limit: usize) -> Result<fancy_regex::Regex, String> {
    fancy_regex::RegexBuilder::new(&format!(r"\A(?:{source})\z"))
        .backtrack_limit(backtrack_limit)
        .build()
        .map_err(|e| e.to_string())
}

impl Pattern {
    /// Compiles `source` (fancy-regex syntax, Q16) with a backtrack cap, read again at every
    /// check.
    pub fn compile(source: &str, backtrack_limit: impl Into<Live<usize>>) -> Result<Self, String> {
        let limit = backtrack_limit.into();
        let now = limit.get();
        let regex = build_regex(source, now)?;
        Ok(Self {
            source: source.to_owned(),
            limit,
            compiled: Arc::new(RwLock::new((now, regex))),
        })
    }

    /// The backtrack limit it checks under now.
    pub fn backtrack_limit(&self) -> usize {
        self.limit.get()
    }

    /// The pattern as written.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Whether the whole of `value` matches. A check that hits the backtrack cap does not
    /// match: the value fails with the field's `pattern` error and never hangs (Q16).
    pub fn matches(&self, value: &str) -> bool {
        let limit = self.limit.get();
        {
            let compiled = self.compiled.read().unwrap_or_else(PoisonError::into_inner);
            if compiled.0 == limit {
                return compiled.1.is_match(value).unwrap_or(false);
            }
        }
        // The source compiled once already; only the limit changed.
        let Ok(regex) = build_regex(&self.source, limit) else {
            return false;
        };
        let matched = regex.is_match(value).unwrap_or(false);
        *self.compiled.write().unwrap_or_else(PoisonError::into_inner) = (limit, regex);
        matched
    }
}

/// Where a resolved collection comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Declared in Rust ([`crate::kernel`]).
    Kernel,
    /// A `collections/` file of the package.
    Package,
    /// A declared platform resource: a platform table, no audit columns but `updated_at`.
    Platform,
    /// A tenant's user collection (spec p1/07): built per tenant from its definition rows, its
    /// table (named as the collection) in the tenant's data schema (`TenantTx::user_table`).
    User,
}

/// A field resolved against the catalog.
#[derive(Clone, Debug)]
pub struct Field {
    /// The `field` row of a user collection's field (a companion's is its field's): the identity
    /// a sealed value binds (spec p2/21 R18). `None` on a system collection.
    pub id: Option<Uuid>,
    /// The definition.
    pub spec: FieldSpec,
    /// Its `field-types` entry.
    pub entry: FieldTypeEntry,
    /// `required`, or the entry's default (`true` for a `MASTER_DETAIL` relationship).
    pub required: bool,
    /// The field's own rules (`validation` or `constraints`).
    pub rules: ValidationRules,
    /// The compiled pattern of [`Self::rules`].
    pub pattern: Option<Pattern>,
    /// The entry's type rules (spec p2/05 C1): every value meets them, whatever [`Self::rules`]
    /// say; a failure is a `type` error.
    pub type_rules: ValidationRules,
    /// The compiled pattern of [`Self::type_rules`].
    pub type_pattern: Option<Pattern>,
    /// The entry's `schema` type rule (a `json` entry, spec p2/05 D16).
    pub type_schema: Option<Value>,
    /// On a companion (spec p2/05 → Companion contract): the field whose companion it is. A
    /// companion is served, written, filtered and sorted like a field, but is not a field: it
    /// has no row, no `required`, default or own rules, and no other definition names it.
    pub companion_of: Option<String>,
    /// The column.
    pub column: String,
    /// One of the four audit fields (R2).
    pub audit: bool,
    /// A user collection's field's `applicableWhen` (kn-dev spec p8/13): the BOOLEAN formula over
    /// the record while which the field applies. `None` on a system collection, a companion and a
    /// field without one. A field that has one is not `required` at stage 7: stage 8a′ decides.
    pub applicable_when: Option<String>,
    /// A user collection's field's `derive` (kn-dev spec p8/16): the formula and lookups write
    /// stage 6c stores the field's value from. `None` on a system collection, a companion and a
    /// field without one.
    pub derive: Option<crate::spec::DeriveSpec>,
    /// The currencies of the tenant this field was resolved for (kn-dev spec p10/03 R12): a
    /// `MONEY` field reads its exponents here, so a currency the tenant added is valid and a
    /// tenant's exponent is its own. `None` on a system collection and a companion: the pod's
    /// packaged table.
    pub currencies: Option<std::sync::Arc<core_catalogs::money::CurrencyTable>>,
}

impl Field {
    /// The currency table this field's values are read against (spec p10/03 R12).
    pub fn currency_table(&self) -> std::sync::Arc<core_catalogs::money::CurrencyTable> {
        self.currencies
            .clone()
            .unwrap_or_else(core_catalogs::money::CurrencyTable::current)
    }

    /// The field name.
    pub fn name(&self) -> &str {
        &self.spec.name
    }

    /// The logical validation representation. Computed fields have no physical storage type.
    pub fn storage(&self) -> StorageType {
        self.entry
            .storage_type
            .unwrap_or_else(|| match self.spec.formula.as_ref().map(|formula| formula.return_type) {
                Some(crate::spec::FormulaReturnType::Text) => StorageType::Text,
                Some(crate::spec::FormulaReturnType::Number) => StorageType::Decimal,
                Some(crate::spec::FormulaReturnType::Boolean) => StorageType::Boolean,
                // A computed value has no column; a money result is served as its wire object.
                Some(crate::spec::FormulaReturnType::Money) => StorageType::Json,
                None => StorageType::Json,
            })
    }

    /// The entry's storage parameters.
    pub fn config(&self) -> StorageConfig {
        self.entry.config()
    }

    /// A written value before it is checked (R13): the storage type's coercion, then the entry's
    /// codec's (kn-dev spec ops/ui-portability R27: rich text's HTML is imported, its document made
    /// canonical). `null` stays `null`.
    pub fn coerce(&self, value: Value) -> Value {
        if self.storage() == StorageType::Money {
            return self.coerce_money(value);
        }
        let value = self.storage().coerce(&self.config(), value);
        match self.entry.codec {
            Some(codec) if !value.is_null() => codec.coerce(value),
            _ => value,
        }
    }

    /// A money object in its canonical form (spec p10/03 R4, R5): a fixed field's missing currency
    /// taken from its code, the amount printed with exactly the currency's exponent. A value that
    /// is not a valid money object, or whose amount is not exact, stays as sent, and the checks
    /// refuse it: nothing is rounded here.
    fn coerce_money(&self, value: Value) -> Value {
        use core_catalogs::money::{Money, parse_amount, to_wire};
        let Some((amount, currency)) = core_catalogs::money::wire_members(&value) else {
            return value;
        };
        let fixed = match self.spec.money.as_ref().map(|m| &m.currency) {
            Some(crate::spec::MoneyCurrency::Fixed { code }) => Some(code.as_str()),
            _ => None,
        };
        let Some(code) = currency.or(fixed) else {
            return value;
        };
        let table = self.currency_table();
        let Some(exponent) = table.exponent(code) else {
            return value;
        };
        match parse_amount(amount, exponent) {
            Ok(minor) => to_wire(
                &Money {
                    minor,
                    currency: code.to_owned(),
                },
                exponent,
            ),
            Err(_) => value,
        }
    }

    /// A stored value as served: the storage type's normal form, then the codec's served form
    /// (ops/ui-portability R31: a value of a column not yet converted is converted on read).
    pub fn served(&self, value: &Value) -> Value {
        let value = self.storage().normalize(&self.config(), value);
        match self.entry.codec {
            Some(codec) if !value.is_null() => codec.served(&value),
            _ => value,
        }
    }

    /// The relationship of a reference field.
    pub fn relationship(&self) -> Option<Relationship> {
        self.entry.relationship
    }

    /// The collection a reference field (`LOOKUP`, `MASTER_DETAIL`) points at: stored as the
    /// target's id. A `STRING` field's reference is by key ([`Field::key_reference`]).
    pub fn target(&self) -> Option<&str> {
        self.relationship()?;
        self.spec.reference.as_ref().and_then(|r| r.collection.as_deref())
    }

    /// A polymorphic reference's type field (kn-dev spec p3/11 C3): the sibling field holding the
    /// target collection's name.
    pub fn type_field(&self) -> Option<&str> {
        self.relationship()?;
        self.spec.reference.as_ref().and_then(|r| r.type_field.as_deref())
    }

    /// The reference of a `STRING` field, which stores the target's natural key (spec p2/08).
    pub fn key_reference(&self) -> Option<&crate::spec::ReferenceSpec> {
        if self.relationship().is_some() {
            return None;
        }
        self.spec.reference.as_ref()
    }

    /// What a delete of this field's target does (spec p2/08): `reference.onDelete`, else
    /// `cascade` for a `MASTER_DETAIL` and `restrict` for every other reference.
    pub fn on_delete(&self) -> crate::spec::OnDelete {
        use crate::spec::OnDelete;
        self.spec.reference.as_ref().and_then(|r| r.on_delete).unwrap_or(
            if self.relationship() == Some(Relationship::MasterDetail) {
                OnDelete::Cascade
            } else {
                OnDelete::Restrict
            },
        )
    }

    /// The Postgres column type.
    pub fn column_type(&self) -> Option<String> {
        self.entry.column_type()
    }

    /// The live backtrack limit its patterns check under (spec p1/03 Q16).
    pub fn backtrack_limit(&self) -> usize {
        self.type_pattern
            .as_ref()
            .or(self.pattern.as_ref())
            .map_or(DEFAULT_REGEX_BACKTRACK_LIMIT, Pattern::backtrack_limit)
    }

    /// Whether the field has a unique index: its `uniqueConstraint`, or its entry's `unique`
    /// (spec p2/05 → Storage contract additions).
    pub fn has_unique_index(&self) -> bool {
        self.companion_of.is_none()
            && (self.spec.unique
                || (self.entry.is_unique() && !self.spec.auto_number.as_ref().is_some_and(|spec| spec.scope.is_some())))
    }
}

/// The immutable authorization/served-metadata bundle a runtime collection came from.
/// Internal only: never serialized as metadata or accepted from an API request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthorizationVersion {
    /// Local follower epoch. A recovered identical durable revision cannot reuse an old scope.
    pub follower_epoch: u64,
    /// Durable JSON-safe tenant revision.
    pub generation: u64,
    /// Complete deterministic compiler input fingerprint.
    pub input_hash: [u8; 32],
}

/// A collection resolved against the catalog: its definition and its fields, the four audit
/// fields first (R2; not on a platform resource).
#[derive(Clone, Debug)]
pub struct Collection {
    /// The `collection` row of a user collection: the identity a sealed value binds (spec p2/21
    /// R18). `None` on a system collection.
    pub id: Option<Uuid>,
    /// Runtime authorization bundle provenance. The real record gate requires a current
    /// matching stamp; build-time/framework collections have none.
    pub authorization_version: Option<AuthorizationVersion>,
    /// The definition.
    pub spec: CollectionSpec,
    /// The fields, in order.
    pub fields: Vec<Field>,
    /// Where it comes from.
    pub origin: Origin,
    /// A user collection's `uniqueConstraints` (spec p2/05): each a composite unique index.
    pub unique_keys: Vec<UniqueKey>,
    /// A user collection's `rangeKeys` (kn-dev spec p2/48): each an exclusion constraint.
    pub range_keys: Vec<RangeKey>,
    /// A user collection's `ledger` attribute (kn-dev spec p10/04 R1): append-only entries in balanced groups.
    pub ledger: Option<crate::Ledger>,
    /// Whether an erasure may delete this collection's records (kn-dev spec p10/08 R13): `false`
    /// anonymizes them instead. Forced `false` on a ledger (R44).
    pub erasure_delete_allowed: bool,
    /// Its tree settings (kn-dev spec p9/03 R13, R14): a system collection's are
    /// [`crate::Tree::ROOT`], a user collection's its `treeScope` and `treeReads`.
    pub tree: crate::Tree,
    /// Its to-many relationships (spec p2/03 → Inverse name contract, item 7): one per reference
    /// field of another collection (or of this one) that names this collection with an
    /// `inverseName`, in name order. The system-collection registry derives a system
    /// collection's from the kernel and the package; the query engine adds a user collection's
    /// from the tenant's user-collection registry when it resolves one.
    pub to_many: Vec<ToMany>,
    /// Who may open a row beside its owner (kn-dev spec p11/02 R8), of a system collection that
    /// declares `sharing`, resolved with its shares' columns.
    pub sharing: Option<std::sync::Arc<crate::Sharing>>,
    /// The collection whose shares this one holds (its `sharing.shares` names this one).
    pub shares_of: Option<String>,
    /// The rollups of other collections that read this one's rows, in parent and field order
    /// (spec p2/27). Added like [`Self::to_many`], from the user-collection registry.
    pub rollups: Vec<ChildRollup>,
    /// A user collection's active validation rules, in name order (spec p2/26).
    pub rules: Vec<ValidationRule>,
    /// A user collection's active seal rules, in name order (kn-dev spec p2/47).
    pub seals: Vec<SealRule>,
    /// A user collection's active lifecycles, in name order (kn-dev spec p10/01): each binds one
    /// picklist field to a graph of states and transitions.
    pub lifecycles: Vec<Lifecycle>,
    /// A user collection's module bindings, in run order (kn-dev spec p4/11): the wasm hooks and
    /// validators of the tenant's enabled installs. Empty on a system collection, which never
    /// binds.
    pub extensions: Vec<crate::ModuleBinding>,
    /// The `collection` row and the definition version a user collection was resolved from: what
    /// its compiled rules are held under (spec p2/26). `None` for a system collection.
    pub definition_stamp: Option<(Uuid, i32)>,
    /// A user collection's definition rows (spec p2/30 → Seams); `None` on a system collection.
    pub identity: Option<CollectionIdentity>,
    /// The reference data a formula of this collection may read (kn-dev spec p10/05 R2, R26): the
    /// tenant's lookup tables and decision tables as the registry held them when it resolved the
    /// collection. Opaque here; `core-metadata` fills and reads it.
    pub host_data: HostSlot,
    /// The wire id prefixes of the collections this one was resolved beside (kn-dev spec p10/09
    /// R10, R14, R15): every system collection's, and a tenant's own once the query engine attaches
    /// them. A reference's target prefix and a path or body id's check read it.
    pub prefixes: std::sync::Arc<crate::Prefixes>,
}

/// An opaque, shared payload a [`Collection`] carries for a crate above `core-model` (kn-dev spec
/// p10/05): `core-model` knows no formula types.
#[derive(Clone, Default)]
pub struct HostSlot(pub Option<std::sync::Arc<dyn std::any::Any + Send + Sync>>);

impl std::fmt::Debug for HostSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "HostSlot(set)"
        } else {
            "HostSlot(none)"
        })
    }
}

impl HostSlot {
    /// The payload as `T`, when it is one.
    pub fn get<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.0.as_deref().and_then(|any| any.downcast_ref::<T>())
    }

    /// A slot holding `value`.
    pub fn of<T: Send + Sync + 'static>(value: T) -> Self {
        Self(Some(std::sync::Arc::new(value)))
    }
}

/// The writes a validation rule runs on (spec p2/26).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleEvent {
    /// Creates only.
    Create,
    /// Updates only.
    Update,
    /// Both.
    CreateAndUpdate,
}

impl RuleEvent {
    /// The stored `evaluateOn` value; anything else is the default, both.
    pub fn parse(value: &str) -> Self {
        match value {
            "CREATE" => Self::Create,
            "UPDATE" => Self::Update,
            _ => Self::CreateAndUpdate,
        }
    }

    /// The stored `evaluateOn` value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Create => "CREATE",
            Self::Update => "UPDATE",
            Self::CreateAndUpdate => "CREATE_AND_UPDATE",
        }
    }

    /// Whether a create (`true`) or an update (`false`) runs the rule.
    pub fn runs_on(self, create: bool) -> bool {
        match self {
            Self::Create => create,
            Self::Update => !create,
            Self::CreateAndUpdate => true,
        }
    }
}

/// What a true validation rule does (spec p2/26).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleSeverity {
    /// Refuses the write.
    Error,
    /// Reports and stores.
    Warning,
}

impl RuleSeverity {
    /// The stored `severity` value; anything else is the default, `ERROR`.
    pub fn parse(value: &str) -> Self {
        if value == "WARNING" { Self::Warning } else { Self::Error }
    }

    /// The stored `severity` value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warning => "WARNING",
        }
    }
}

/// One active `validation-rules` row, as a write runs it (spec p2/26).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationRule {
    /// `name`, unique in the collection.
    pub name: String,
    /// `errorConditionFormula`: true when the record is invalid.
    pub expression: String,
    /// `errorMessage`, served as written.
    pub message: String,
    /// `errorField`: the attribute the failure points at; `None` for the record.
    pub field: Option<String>,
    /// `evaluateOn`.
    pub evaluate_on: RuleEvent,
    /// `severity`.
    pub severity: RuleSeverity,
    /// `enforceOnClient`.
    pub enforce_on_client: bool,
}

/// The writes a seal rule refuses while its condition holds (kn-dev spec p2/47 R1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SealOperations {
    /// Updates are refused.
    pub update: bool,
    /// Deletes are refused.
    pub delete: bool,
}

impl SealOperations {
    /// Both writes; the default.
    pub const BOTH: Self = Self {
        update: true,
        delete: true,
    };

    /// The stored `operations` array; an empty or unreadable list is both (a stored rule was
    /// checked on save to name at least one).
    pub fn parse(values: &[String]) -> Self {
        let update = values.iter().any(|v| v == "update");
        let delete = values.iter().any(|v| v == "delete");
        if update || delete {
            Self { update, delete }
        } else {
            Self::BOTH
        }
    }
}

/// One active `seal-rules` row, as a write runs it (kn-dev spec p2/47 R1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SealRule {
    /// `name`, unique in the collection.
    pub name: String,
    /// `condition`: true while the stored record is sealed.
    pub condition: String,
    /// `operations`.
    pub operations: SealOperations,
    /// `allowedFields`: the fields that may still change while sealed.
    pub allowed_fields: Vec<String>,
    /// `overrideBy`: the permission that passes the seal.
    pub override_by: Option<String>,
    /// `errorMessage`, served as written.
    pub message: String,
    /// `allowErasure` (kn-dev spec p10/08 R43): an erasure's anonymizing write passes this seal
    /// for the fields it clears.
    pub allow_erasure: bool,
}

/// Whether a transition asks for a statement or a date (kn-dev spec p10/01 R7).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Need {
    /// Not asked for; a request that sends it is refused.
    #[default]
    None,
    /// Accepted.
    Optional,
    /// Must be sent.
    Required,
}

impl Need {
    /// `none`, `optional` or `required`; anything else is `none`.
    pub fn parse(value: &str) -> Self {
        match value {
            "optional" => Self::Optional,
            "required" => Self::Required,
            _ => Self::None,
        }
    }

    /// The stored word.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Optional => "optional",
            Self::Required => "required",
        }
    }
}

/// One state of a lifecycle (kn-dev spec p10/01 R3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LifecycleState {
    /// An option of the bound picklist.
    pub name: String,
    /// No transition leaves it.
    pub is_final: bool,
}

/// One named transition of a lifecycle (kn-dev spec p10/01 R4).
#[derive(Clone, Debug, PartialEq)]
pub struct Transition {
    /// Unique in the lifecycle.
    pub name: String,
    /// The label a client shows.
    pub display_name: String,
    /// The states it leaves.
    pub from: Vec<String>,
    /// The state it enters.
    pub to: String,
    /// A boolean formula over the record after the transition's own changes.
    pub guard: Option<String>,
    /// Served as written when the guard is false.
    pub guard_message: Option<String>,
    /// The permission the caller must hold.
    pub permission: Option<String>,
    /// Whether the request carries a reason.
    pub reason: Need,
    /// Whether the request carries an effective date.
    pub effective_date: Need,
    /// The fields the request may set in the same write.
    pub inputs: Vec<String>,
    /// Fixed field changes applied on every firing, in order.
    pub set: Vec<(String, serde_json::Value)>,
    /// Only an approval outcome fires it.
    pub approval_only: bool,
}

/// One active `lifecycles` row, as a write runs it (kn-dev spec p10/01 R1).
#[derive(Clone, Debug, PartialEq)]
pub struct Lifecycle {
    /// `name`, unique in the tenant.
    pub name: String,
    /// The bound picklist field.
    pub field: String,
    /// The state a create without one takes.
    pub initial_state: String,
    /// The states a record may be created in.
    pub create_states: Vec<String>,
    /// The states.
    pub states: Vec<LifecycleState>,
    /// The transitions.
    pub transitions: Vec<Transition>,
}

impl Lifecycle {
    /// The transition named `name`.
    pub fn transition(&self, name: &str) -> Option<&Transition> {
        self.transitions.iter().find(|t| t.name == name)
    }
}

/// The rows a user collection's definition came from: record history reads no control table on
/// a record's write, so the registry carries these (spec p2/30 → Seams, S2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionIdentity {
    /// The `collection` row.
    pub id: uuid::Uuid,
    /// `trackHistory`.
    pub track_history: bool,
    /// Each served field's `field` row by name, the four audit fields included.
    pub fields: std::collections::BTreeMap<String, uuid::Uuid>,
}

/// A to-many relationship (spec p2/03 → Terms): the records of `child` whose reference field
/// `field` holds this record's id, named `name` (the field's `inverseName`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ToMany {
    /// The relationship name: the child field's `inverseName`.
    pub name: String,
    /// The child collection.
    pub child: String,
    /// The child's reference field.
    pub field: String,
}

/// The to-many relationships the reference fields of `collections` give `target`, in name
/// order: each field whose reference names `target` by id (a `LOOKUP` or `MASTER_DETAIL`) and
/// has an `inverseName`.
pub fn to_many_of<'a>(target: &str, collections: impl IntoIterator<Item = &'a Collection>) -> Vec<ToMany> {
    let mut found: Vec<ToMany> = collections
        .into_iter()
        .flat_map(|child| {
            child.fields.iter().filter_map(move |field| {
                let reference = field.spec.reference.as_ref()?;
                let inverse = reference.inverse_name.as_ref()?;
                (field.relationship().is_some() && reference.collection.as_deref() == Some(target)).then(|| ToMany {
                    name: inverse.clone(),
                    child: child.name().to_owned(),
                    field: field.name().to_owned(),
                })
            })
        })
        .collect();
    found.sort();
    found
}

/// A rollup that reads a collection's rows, as its child sees it (spec p2/27).
#[derive(Clone, Debug, PartialEq)]
pub struct ChildRollup {
    /// The parent collection.
    pub parent: String,
    /// The rollup field of the parent.
    pub field: String,
    /// Its configuration.
    pub spec: crate::spec::RollupSpec,
}

/// One item of a user collection's `uniqueConstraints` (spec p2/05 → Unique constraints contract).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UniqueKey {
    /// Its field names, in index column order.
    pub fields: Vec<String>,
    /// Their columns, in the same order.
    pub columns: Vec<String>,
    /// Where it holds (kn-dev spec p9/03 R31).
    pub scope: crate::UniqueScope,
}

/// The type of a range key's `from` and `to`, and so its bounds (kn-dev spec p2/48 R5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RangeKind {
    /// `DATE`: closed at both ends.
    Date,
    /// `DATETIME`: half-open.
    DateTime,
}

/// One item of a user collection's `rangeKeys` (kn-dev spec p2/48), resolved against its fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RangeKey {
    /// The key's field names, in index column order.
    pub key: Vec<String>,
    /// Their columns, in the same order.
    pub key_columns: Vec<String>,
    /// The field that starts the period, and its column.
    pub from: String,
    /// `from`'s column.
    pub from_column: String,
    /// The field that ends the period.
    pub to: String,
    /// `to`'s column.
    pub to_column: String,
    /// The fields' type.
    pub kind: RangeKind,
    /// Where it holds.
    pub scope: crate::UniqueScope,
}

impl RangeKey {
    /// Every field of the item: the key first, then `from`, then `to`.
    pub fn fields(&self) -> Vec<&str> {
        self.key
            .iter()
            .map(String::as_str)
            .chain([self.from.as_str(), self.to.as_str()])
            .collect()
    }
}

impl Collection {
    /// The collection name.
    pub fn name(&self) -> &str {
        &self.spec.name
    }

    /// The table.
    pub fn table(&self) -> &str {
        &self.spec.table
    }

    /// Whether the platform's packages keep their unedited rows of it once, for every tenant
    /// (kn-dev spec ops/tenant-provisioning A1).
    pub fn shares_package_rows(&self) -> bool {
        self.spec.package_rows == Some(crate::spec::PackageRows::Shared)
    }

    /// What an unlocked read selects from: the table, or, where package rows are shared, the view
    /// of the tenant's rows and the package rows it never touched (A2).
    pub fn read_table(&self) -> std::borrow::Cow<'_, str> {
        if self.shares_package_rows() {
            format!("{}_live", self.spec.table).into()
        } else {
            self.table().into()
        }
    }

    /// The view of the shared package rows each tenant never touched (A2).
    pub fn untouched_view(&self) -> String {
        format!("{}_untouched", self.spec.table)
    }

    /// The platform table of its shared package rows (A1).
    pub fn packaged_table(&self) -> String {
        format!("{}_packaged", self.spec.table)
    }

    /// The kind.
    pub fn kind(&self) -> Kind {
        self.spec.kind
    }

    /// The tenancy.
    pub fn tenancy(&self) -> Tenancy {
        self.spec.tenancy
    }

    /// Whether a binding below the root may write a row of this `root-write` collection (kn-dev
    /// spec p11/02 R10): one a person owns, or a share of one. The write judge refuses the rows
    /// that have no owner.
    pub fn owned_below_root(&self) -> bool {
        self.sharing.is_some() || self.shares_of.is_some()
    }

    /// The field named `name`, or the companion attribute named `name`.
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.spec.name == name)
    }

    /// The to-many relationship named `name`.
    pub fn to_many(&self, name: &str) -> Option<&ToMany> {
        self.to_many.iter().find(|r| r.name == name)
    }

    /// The field named `name`, never a companion.
    pub fn own_field(&self, name: &str) -> Option<&Field> {
        self.field(name).filter(|f| f.companion_of.is_none())
    }

    /// The companions of field `name`, in entry order.
    pub fn companions_of<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Field> + 'a {
        self.fields
            .iter()
            .filter(move |f| f.companion_of.as_deref() == Some(name))
    }

    /// The names of the server-only fields.
    pub fn server_only(&self) -> Vec<String> {
        self.fields
            .iter()
            .filter(|f| f.spec.server_only)
            .map(|f| f.spec.name.clone())
            .collect()
    }

    /// The names of the package server-only fields: server-only and not encrypted, so a caller's
    /// value is dropped (spec p2/21 R11). A tenant secret is encrypted and is not one.
    pub fn package_server_only(&self) -> Vec<String> {
        self.fields
            .iter()
            .filter(|f| f.spec.server_only && !f.spec.encrypted)
            .map(|f| f.spec.name.clone())
            .collect()
    }

    /// The fields whose values leave no write: the server-only and the encrypted (spec p2/21 C6).
    pub fn withheld(&self) -> Vec<String> {
        self.fields
            .iter()
            .filter(|f| f.spec.server_only || f.spec.encrypted)
            .map(|f| f.spec.name.clone())
            .collect()
    }

    /// The protected fields: every encrypted one, each companion included (spec p2/21 R5).
    pub fn protected(&self) -> impl Iterator<Item = &Field> {
        self.fields.iter().filter(|f| f.spec.encrypted)
    }

    /// Whether the collection has a protected field.
    pub fn has_protected(&self) -> bool {
        self.protected().next().is_some()
    }

    /// Whether `field` is immutable, at collection or field level (one rule, C8).
    pub fn is_immutable(&self, field: &str) -> bool {
        self.spec.immutable_fields.iter().any(|f| f == field) || self.field(field).is_some_and(|f| f.spec.immutable)
    }

    /// The fields a list and a `_history` list never answer (`listOmit`, kn-dev spec p6/12 C9).
    pub fn list_omit(&self) -> &[String] {
        &self.spec.list_omit
    }

    /// The natural key's fields.
    pub fn natural_key(&self) -> Vec<String> {
        self.spec.natural_key_fields().unwrap_or_default()
    }

    /// The `MASTER_DETAIL` fields (the `parents` of a `ConfigChanged`).
    pub fn master_detail_fields(&self) -> impl Iterator<Item = &Field> {
        self.fields
            .iter()
            .filter(|f| f.relationship() == Some(Relationship::MasterDetail))
    }
}

/// The kernel and one package, resolved and checked.
#[derive(Clone, Debug)]
pub struct SystemCollectionRegistry {
    collections: Vec<Collection>,
    index: BTreeMap<String, usize>,
    platform: Vec<(PlatformResource, Collection)>,
    catalog: FieldTypeCatalog,
    package: Package,
    content_packages: Vec<Package>,
    /// The setup-grade permission names of the aggregate package (core's and the distribution
    /// modules'), sorted: [`Self::setup_grade`].
    setup_grade: Vec<String>,
    /// Every system collection's wire id prefix (kn-dev spec p10/09 R10).
    prefixes: std::sync::Arc<Prefixes>,
    backtrack_limit: Live<usize>,
}

impl SystemCollectionRegistry {
    /// Resolves Core and explicitly ordered system modules as one checked collection graph.
    ///
    /// The aggregate package is a validation/read view; original packages remain available
    /// through [`Self::content_packages`] so installs preserve their own provenance keys.
    /// Any module content change changes the graph hash checked by migrate/provision.
    pub fn build_with_modules(
        core: Package,
        modules: Vec<Package>,
        platform: Vec<PlatformResource>,
        reserved_segments: &[String],
        backtrack_limit: impl Into<Live<usize>>,
    ) -> Result<Self, Vec<String>> {
        if modules.is_empty() {
            return Self::build(core, platform, reserved_segments, backtrack_limit);
        }
        let mut content_packages = vec![core.clone()];
        let mut view = core;
        let mut ids = BTreeSet::from([view.key().to_owned()]);
        for module in modules {
            if !ids.insert(module.key().to_owned()) {
                return Err(vec![format!("package {} is declared twice", module.key())]);
            }
            // Kn-dev spec p5/13 C24: `nativeWrite` is core's own package's.
            let native: Vec<String> = module
                .collections
                .iter()
                .filter(|spec| spec.native_write.is_some())
                .map(|spec| {
                    format!(
                        "package {}: collection {}: nativeWrite is core's package's only",
                        module.key(),
                        spec.name
                    )
                })
                .collect();
            if !native.is_empty() {
                return Err(native);
            }
            view.collections.extend(module.collections.iter().cloned());
            for file in &module.records {
                if let Some(merged) = view
                    .records
                    .iter_mut()
                    .find(|merged| merged.collection == file.collection)
                {
                    merged.records.extend(file.records.iter().cloned());
                } else {
                    view.records.push(file.clone());
                }
            }
            content_packages.push(module);
        }
        view.hash = crate::canonical::content_hash(&serde_json::json!(
            content_packages
                .iter()
                .map(|package| (package.key(), &package.hash))
                .collect::<Vec<_>>()
        ));
        let mut registry = Self::build(view, platform, reserved_segments, backtrack_limit)?;
        registry.content_packages = content_packages;
        Ok(registry)
    }

    /// Resolves the kernel and `package`. `platform` are the declared platform resources;
    /// `reserved_segments` the first path segments under `/api/` of the core routes that are
    /// not collection routes (package check 2). Patterns check with `backtrack_limit`, read at
    /// every check.
    pub fn build(
        package: Package,
        platform: Vec<PlatformResource>,
        reserved_segments: &[String],
        backtrack_limit: impl Into<Live<usize>>,
    ) -> Result<Self, Vec<String>> {
        let backtrack_limit = backtrack_limit.into();
        let mut problems = Vec::new();
        let catalog = match package.records_of(FIELD_TYPES).map(catalog_of) {
            Some(Ok(catalog)) => catalog,
            Some(Err(mut catalog_problems)) => {
                problems.append(&mut catalog_problems);
                return Err(problems);
            }
            None => {
                problems.push(format!("the package has no records/{FIELD_TYPES}.json: no field types"));
                return Err(problems);
            }
        };
        let kernel = kernel::collections();
        let specs: Vec<(&CollectionSpec, Origin)> = kernel
            .iter()
            .map(|s| (s, Origin::Kernel))
            .chain(package.collections.iter().map(|s| (s, Origin::Package)))
            .collect();

        // Check 2: names.
        let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
        let mut tables: BTreeMap<&str, &str> = BTreeMap::new();
        for (spec, _) in &specs {
            *seen.entry(spec.name.as_str()).or_default() += 1;
            if let Some(other) = tables.insert(spec.table.as_str(), spec.name.as_str()) {
                problems.push(format!(
                    "collection {}: table {} is also {other}'s",
                    spec.name, spec.table
                ));
            }
            if reserved_segments.contains(&spec.name) {
                problems.push(format!("collection {}: the name is a core route segment", spec.name));
            }
            if platform.iter().any(|p| p.name == spec.name) {
                problems.push(format!("collection {}: the name is a platform resource", spec.name));
            }
        }
        for (name, n) in &seen {
            if *n > 1 {
                problems.push(format!("collection {name} is declared {n} times"));
            }
        }
        let tenancy_of: BTreeMap<&str, Tenancy> = specs.iter().map(|(s, _)| (s.name.as_str(), s.tenancy)).collect();

        let mut collections = Vec::with_capacity(specs.len());
        for (spec, origin) in &specs {
            collections.push(resolve(
                spec,
                *origin,
                &catalog,
                &tenancy_of,
                &backtrack_limit,
                &mut problems,
            ));
        }

        let mut resolved_platform = Vec::with_capacity(platform.len());
        let mut platform_names = BTreeSet::new();
        // A platform resource's LOOKUP may name another platform resource (spec p2/06: a tier
        // value's tier).
        let resource_names: Vec<String> = platform.iter().map(|r| r.name.clone()).collect();
        let mut platform_tenancy = tenancy_of.clone();
        for name in &resource_names {
            platform_tenancy.insert(name.as_str(), Tenancy::Tenant);
        }
        for resource in platform {
            if !platform_names.insert(resource.name.clone()) {
                problems.push(format!("platform resource {} is declared twice", resource.name));
            }
            let spec = CollectionSpec {
                tree_scope: None,
                range_keys: Vec::new(),
                tree_reads: None,
                name: resource.name.clone(),
                display_name: resource.name.clone(),
                description: None,
                table: resource.table.clone(),
                read_only: true,
                module_write: None,
                package_rows: None,
                writable_by: None,
                native_write: None,
                analytics_exposable: false,
                apply_after: Vec::new(),
                field_grants: false,
                tenancy: Tenancy::Tenant,
                kind: Kind::Config,
                display_field: None,
                // A lookup in the natural key is stored as its id field (spec p2/06).
                natural_key: Some(
                    resource
                        .natural_key
                        .iter()
                        .map(|f| {
                            resource
                                .lookups
                                .iter()
                                .find(|l| &l.field == f)
                                .map_or_else(|| f.clone(), |l| l.id_field.clone())
                        })
                        .collect(),
                ),
                natural_key_separator: None,
                immutable_fields: Vec::new(),
                list_omit: Vec::new(),
                owner: None,
                read_permission: None,
                write_permission: None,
                personal_field: None,
                personal_read: None,
                node_field: None,
                sharing: None,
                grants: false,
                read_through: None,
                flow_access: crate::FlowAccess::None,
                agent: None,
                icon: None,
                deprecated: false,
                id_prefix: None,
                fields: resource.fields.clone(),
            };
            let collection = resolve(
                &spec,
                Origin::Platform,
                &catalog,
                &platform_tenancy,
                &backtrack_limit,
                &mut problems,
            );
            resolved_platform.push((resource, collection));
        }

        // Spec p2/03 → Inverse name contract: each system collection's to-many relationships.
        check_inverse_names(&collections, &mut problems);
        let derived: Vec<Vec<ToMany>> = collections.iter().map(|c| to_many_of(c.name(), &collections)).collect();
        for (collection, to_many) in collections.iter_mut().zip(derived) {
            collection.to_many = to_many;
        }

        // Kn-dev spec p11/02 R8: each `sharing` with its shares.
        crate::sharing::resolve(&mut collections, &mut problems);

        // Kn-dev spec p10/09 R10: the system collections' prefixes, carried by each.
        // The register's resources (record versions, tokens, …) join them (R11).
        let prefixes = std::sync::Arc::new(Prefixes::of(
            collections
                .iter()
                .filter_map(|c| Some((c.name(), c.spec.id_prefix.as_deref()?)))
                .chain(crate::prefixes::REGISTER.iter().copied()),
        ));
        for collection in &mut collections {
            collection.prefixes = prefixes.clone();
        }

        let index: BTreeMap<String, usize> = collections
            .iter()
            .enumerate()
            .map(|(i, c)| (c.spec.name.clone(), i))
            .collect();

        // Check 9 and the record files.
        check_namespaces(&package, &mut problems);
        check_permissions(&specs, &package, &mut problems);
        check_native_write(&specs, &mut problems);
        check_catalog(&package, &mut problems);
        let file_keys: BTreeMap<&str, BTreeSet<String>> = package
            .records
            .iter()
            .filter_map(|file| {
                let collection = &collections[*index.get(&file.collection)?];
                let keys = file.records.iter().filter_map(|r| record_key(collection, r)).collect();
                Some((file.collection.as_str(), keys))
            })
            .collect();
        for file in &package.records {
            match index.get(&file.collection) {
                Some(&i) => check_record_file(&collections[i], file, &file_keys, &mut problems),
                None => problems.push(format!(
                    "records/{}.json: {} is not a collection",
                    file.collection, file.collection
                )),
            }
        }
        if let Err(cycle) = record_order(&package, &collections, &index) {
            problems.push(format!(
                "records/: the record files of {} reference each other in a cycle",
                cycle.join(", ")
            ));
        }
        check_platform_files(&package, &resolved_platform, &mut problems);
        // Spec p1/11: the shell's routes and setup categories.
        problems.extend(crate::ui_routes::check(&package));
        problems.extend(crate::components::check(&package, &[]));
        problems.extend(crate::activity_sources::check(&package));
        // Kn-dev spec p3/12 C9: titles name enum attributes and messages the package seeds.
        problems.extend(crate::activity_sources::copy_problems(
            &package,
            &|collection, attribute| {
                let collection = collections.get(*index.get(collection)?)?;
                Some(crate::activity_sources::enum_values(collection, attribute))
            },
            &crate::activity_sources::message_keys(&package),
        ));

        if problems.is_empty() {
            Ok(Self {
                collections,
                index,
                platform: resolved_platform,
                catalog,
                content_packages: vec![package.clone()],
                setup_grade: setup_grade_permissions(&package).into_iter().collect(),
                package,
                prefixes,
                backtrack_limit,
            })
        } else {
            Err(problems)
        }
    }

    /// A tenant's user collection, resolved against this registry's field-type catalog (spec
    /// p1/08: the write pipeline and the query engine run on it as on a system collection).
    /// `spec` is built from the tenant's definition rows, which spec p1/07's rules checked when
    /// they were written; this reports only what makes it unservable (an unknown field type, a
    /// pattern that does not compile). A reference to a collection this registry does not know
    /// is a user collection's.
    pub fn resolve_user(&self, spec: &CollectionSpec) -> Result<Collection, Vec<String>> {
        self.resolve_user_in(spec, &self.catalog)
    }

    /// [`Self::resolve_user`] against `catalog`: this registry's catalog with the tenant's own
    /// field types added ([`FieldTypeCatalog::with_tenant_entries`], spec p2/05 → Tenant field
    /// types contract).
    pub fn resolve_user_in(
        &self,
        spec: &CollectionSpec,
        catalog: &FieldTypeCatalog,
    ) -> Result<Collection, Vec<String>> {
        let tenancy_of: BTreeMap<&str, Tenancy> = self.collections.iter().map(|c| (c.name(), c.tenancy())).collect();
        let mut problems = Vec::new();
        let collection = resolve(
            spec,
            Origin::User,
            catalog,
            &tenancy_of,
            &self.backtrack_limit,
            &mut problems,
        );
        if problems.is_empty() {
            let mut collection = collection;
            // A user collection's own prefix joins the system ones until the engine attaches the
            // tenant's whole table.
            let mut table = (*self.prefixes).clone();
            if let Some(prefix) = spec.id_prefix.as_deref() {
                table.insert(&spec.name, prefix);
            }
            collection.prefixes = std::sync::Arc::new(table);
            Ok(collection)
        } else {
            Err(problems)
        }
    }

    /// The system collections' wire id prefixes (kn-dev spec p10/09 R10).
    pub fn prefixes(&self) -> &std::sync::Arc<Prefixes> {
        &self.prefixes
    }

    /// The collection named `name`.
    pub fn get(&self, name: &str) -> Option<&Collection> {
        self.index.get(name).map(|&i| &self.collections[i])
    }

    /// Every collection: the kernel's, then the package's, in file order.
    pub fn collections(&self) -> &[Collection] {
        &self.collections
    }

    /// The declared platform resource named `name`, resolved.
    pub fn platform_resource(&self, name: &str) -> Option<(&PlatformResource, &Collection)> {
        self.platform.iter().find(|(r, _)| r.name == name).map(|(r, c)| (r, c))
    }

    /// The declared platform resources.
    pub fn platform_resources(&self) -> impl Iterator<Item = (&PlatformResource, &Collection)> {
        self.platform.iter().map(|(r, c)| (r, c))
    }

    /// The problems of another package's platform content against this registry's declared
    /// platform resources: its setting namespaces and check 9 of its platform files, as
    /// [`SystemCollectionRegistry::build`] checks the registry's own package. A system module's
    /// package (spec p1/04 Q5) is checked this way before `migrate` applies it.
    pub fn platform_problems(&self, package: &Package) -> Vec<String> {
        let mut problems = Vec::new();
        check_namespaces(package, &mut problems);
        check_platform_files(package, &self.platform, &mut problems);
        problems
    }

    /// The catalog the fields resolved against: the package's `field-types` records.
    pub fn catalog(&self) -> &FieldTypeCatalog {
        &self.catalog
    }

    /// The package.
    pub fn package(&self) -> &Package {
        &self.package
    }

    /// Original Core/module packages in declared order, retaining their install identities.
    pub fn content_packages(&self) -> &[Package] {
        &self.content_packages
    }

    /// The setup-grade permission names, sorted (spec p2/41 → Setup-grade permissions): every
    /// `permissions` record marked `setupGrade` in the aggregate package, so core's and each
    /// distribution module's (kn-dev spec p5/12 D16). Built with the registry from the binary's
    /// packages and the distribution set, never from a tenant row.
    pub fn setup_grade(&self) -> &[String] {
        &self.setup_grade
    }

    /// Whether `name` is in [`Self::setup_grade`].
    pub fn is_setup_grade(&self, name: &str) -> bool {
        self.setup_grade
            .binary_search_by(|held| held.as_str().cmp(name))
            .is_ok()
    }

    /// The package's record files in install order: a file after every file whose records its
    /// reference values name (spec p1/06 X1: grants after their profiles); otherwise file order.
    pub fn record_files(&self) -> Vec<&RecordFile> {
        let order = record_order(&self.package, &self.collections, &self.index)
            .unwrap_or_else(|_| (0..self.package.records.len()).collect());
        order.into_iter().map(|i| &self.package.records[i]).collect()
    }
}

/// The indexes of `package.records` in install order (Kahn, stable on file order), or the
/// collections of the files left in a cycle.
fn record_order(
    package: &Package,
    collections: &[Collection],
    index: &BTreeMap<String, usize>,
) -> Result<Vec<usize>, Vec<String>> {
    let files = &package.records;
    let position: BTreeMap<&str, usize> = files
        .iter()
        .enumerate()
        .map(|(i, f)| (f.collection.as_str(), i))
        .collect();
    let depends_on: Vec<BTreeSet<usize>> = files
        .iter()
        .map(|file| {
            index
                .get(&file.collection)
                .map(|&c| {
                    collections[c]
                        .fields
                        .iter()
                        .filter(|f| !is_tenant_column(f))
                        .filter_map(|f| position.get(f.target()?).copied())
                        .filter(|&target| files[target].collection != file.collection)
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect();
    let mut done = vec![false; files.len()];
    let mut order = Vec::with_capacity(files.len());
    while order.len() < files.len() {
        let next = (0..files.len()).find(|&i| !done[i] && depends_on[i].iter().all(|&d| done[d]));
        match next {
            Some(i) => {
                done[i] = true;
                order.push(i);
            }
            None => {
                return Err((0..files.len())
                    .filter(|&i| !done[i])
                    .map(|i| files[i].collection.clone())
                    .collect());
            }
        }
    }
    Ok(order)
}

/// Whether `field` is the declared tenant column (`users.tenantId`), which a transaction sets
/// and a package record never carries.
fn is_tenant_column(field: &Field) -> bool {
    field.column == "tenant_id"
}

/// The catalog of a `field-types` record file.
pub fn catalog_of(file: &RecordFile) -> Result<FieldTypeCatalog, Vec<String>> {
    let mut problems = Vec::new();
    let mut entries = Vec::with_capacity(file.records.len());
    for (i, record) in file.records.iter().enumerate() {
        match serde_json::from_value::<FieldTypeEntry>(Value::Object(record.clone())) {
            Ok(entry) => entries.push(entry),
            Err(e) => problems.push(format!("records/{FIELD_TYPES}.json record {i}: {e}")),
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    FieldTypeCatalog::new(entries).map_err(|p| {
        p.into_iter()
            .map(|p| format!("records/{FIELD_TYPES}.json: {p}"))
            .collect()
    })
}

fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c == '_')
        && s.len() <= 63
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn is_collection_name(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && s.len() <= 100
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

pub(crate) fn is_field_name(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic())
        && s.len() <= 100
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn too_long(s: &Option<String>, max: usize) -> bool {
    s.as_ref().is_some_and(|s| s.chars().count() > max)
}

/// Spec p2/03 → Inverse name contract, items 2–4, across the kernel and the package: an
/// `inverseName` only on a reference by id, a valid relationship name that is not reserved,
/// and unique among the target's field names and inverse names.
fn check_inverse_names(collections: &[Collection], problems: &mut Vec<String>) {
    let mut taken: BTreeMap<(&str, &str), String> = BTreeMap::new();
    for child in collections {
        for field in &child.fields {
            let Some(reference) = field.spec.reference.as_ref() else {
                continue;
            };
            let Some(inverse) = reference.inverse_name.as_deref() else {
                continue;
            };
            let at = format!("collection {}: field {}", child.name(), field.name());
            let Some(target) = reference
                .collection
                .as_deref()
                .filter(|_| field.relationship().is_some())
            else {
                problems.push(format!("{at}: inverseName applies only to a reference field"));
                continue;
            };
            if !is_field_name(inverse) || RESERVED_FIELD_NAMES.contains(&inverse) || inverse == "links" {
                problems.push(format!("{at}: inverseName {inverse} is not a valid relationship name"));
            }
            match collections.iter().find(|c| c.name() == target) {
                Some(t) if t.field(inverse).is_some() => {
                    problems.push(format!(
                        "{at}: '{inverse}' is already a field or relationship of '{target}'"
                    ));
                }
                _ => {}
            }
            if let Some(other) = taken.insert((target, inverse), at.clone()) {
                problems.push(format!(
                    "{at}: '{inverse}' is already a field or relationship of '{target}' ({other})"
                ));
            }
        }
    }
}

/// Resolves one definition, reporting checks 1 (keys' values), 3 to 7 (patterns) for it.
fn resolve(
    spec: &CollectionSpec,
    origin: Origin,
    catalog: &FieldTypeCatalog,
    tenancy_of: &BTreeMap<&str, Tenancy>,
    backtrack_limit: &Live<usize>,
    problems: &mut Vec<String>,
) -> Collection {
    let name = &spec.name;
    let mut report = |problem: String| problems.push(format!("collection {name}: {problem}"));
    // A user collection's name and labels were checked when its definition was written.
    if origin != Origin::Platform && origin != Origin::User {
        if !is_collection_name(name) {
            report("the name must match ^[a-z][a-z0-9-]*$ and be at most 100 characters".to_owned());
        }
        if spec.display_name.chars().count() > 100 {
            report("displayName is longer than 100".to_owned());
        }
        if too_long(&spec.description, 500) {
            report("description is longer than 500".to_owned());
        }
    }
    // A user table is named as its collection, kebab-case included (kn-db `UserTable`).
    if origin != Origin::User && !is_identifier(&spec.table) {
        report(format!("table {} is not a Postgres identifier", spec.table));
    }
    // Check 5.
    match (origin, spec.tenancy) {
        (Origin::Package, Tenancy::SelfScoped) => report("tenancy must be \"tenant\" in a package file".to_owned()),
        (Origin::Kernel, Tenancy::SelfScoped) if spec.name != kernel::TENANTS => {
            report("only the kernel tenants collection is self-scoped".to_owned());
        }
        _ => {}
    }
    // A package file lists at least one field (spec p1/03 → Package format). A user collection
    // may have none (spec p1/07): its audit fields are its fields, and its records are served.
    if spec.fields.is_empty() && origin != Origin::User {
        report("a collection needs at least one field".to_owned());
    }

    let declared = if origin == Origin::Platform {
        Vec::new()
    } else {
        audit_fields()
    };
    // Kn-dev spec p9/03 R16: every record of a user collection serves `orgNode`. A packaged
    // `node` collection declares its own (kn-dev spec p9/06 R9, p9/07 R14; check below).
    let org_node: Vec<FieldSpec> = if origin == Origin::User {
        vec![crate::tree::org_node_field(), crate::tree::erased_at_field()]
    } else {
        Vec::new()
    };
    let mut names = BTreeSet::new();
    let mut fields = Vec::with_capacity(declared.len() + org_node.len() + spec.fields.len());
    for (field, audit) in declared
        .iter()
        .map(|f| (f, true))
        .chain(org_node.iter().map(|f| (f, false)))
        .chain(spec.fields.iter().map(|f| (f, false)))
    {
        let fname = &field.name;
        // Check 3.
        if !names.insert(fname.clone()) {
            report(format!("field {fname} is declared twice"));
        }
        if !audit {
            if !is_field_name(fname) {
                report(format!(
                    "field {fname}: the name must match ^[a-zA-Z][a-zA-Z0-9_]*$ and be at most 100 characters"
                ));
            }
            if origin == Origin::Package && RESERVED_FIELD_NAMES.contains(&fname.as_str()) {
                report(format!("field {fname}: the name is reserved"));
            } else if AUDIT_FIELDS.contains(&fname.as_str()) {
                report(format!("field {fname}: audit fields are implicit"));
            }
        }
        if let Some(column) = &field.column
            && !is_identifier(column)
        {
            report(format!("field {fname}: column {column} is not a Postgres identifier"));
        }
        if too_long(&field.description, 500) {
            report(format!("field {fname}: description is longer than 500"));
        }
        // Check 4.
        let Some(entry) = catalog.get(&field.type_key) else {
            report(format!(
                "field {fname}: type {} is not a field-types key",
                field.type_key
            ));
            continue;
        };
        if entry.computed != field.formula.is_some() {
            report(format!(
                "field {fname}: formula configuration is required only on computed entries"
            ));
        }
        if let Some(formula) = &field.formula {
            if formula.expression.trim().is_empty() || formula.expression.len() > 1_048_576 {
                report(format!(
                    "field {fname}: formula expression must be nonblank and at most 1048576 bytes"
                ));
            }
            if field.required == Some(true)
                || field.column.is_some()
                || field.unique
                || field.default.is_some()
                || field.reference.is_some()
                || field.validation.is_some()
                || field.enum_values.is_some()
                || field.picklist.is_some()
                || field.schema.is_some()
                || field.schema_from.is_some()
                || field.type_config.is_some()
            {
                report(format!(
                    "field {fname}: computed fields cannot have stored-value constraints, defaults or references"
                ));
            }
        }
        if matches!(field.type_key.as_str(), "PICKLIST" | "MULTI_PICKLIST") != field.picklist.is_some() {
            report(format!(
                "field {fname}: picklist configuration is required only on PICKLIST and MULTI_PICKLIST"
            ));
        }
        if let Some(config) = &field.picklist {
            match serde_json::from_value::<crate::picklists::Picklist>(config.clone()) {
                Ok(config) => {
                    if let Some(error) = config.config_error() {
                        report(format!("field {fname}: {error}"));
                    }
                    if config.global.is_none()
                        && let Some(default) = &field.default
                        && let Some(error) = config.selection_error(
                            default,
                            None,
                            entry.storage_config.as_ref().is_some_and(|c| c.many),
                            field.required.unwrap_or(false),
                        )
                    {
                        report(format!("field {fname}: invalid default: {error}"));
                    }
                }
                Err(error) => report(format!("field {fname}: invalid picklist configuration: {error}")),
            }
        }
        // Kn-dev spec p2/42 C4: a tree is a LOOKUP on its own collection.
        if field.hierarchical
            && !(entry.relationship == Some(Relationship::Lookup)
                && field.reference.as_ref().and_then(|r| r.collection.as_deref()) == Some(spec.name.as_str()))
        {
            report(format!(
                "field {fname}: hierarchical applies only to a LOOKUP field that references its own collection"
            ));
        }
        match (entry.relationship, &field.reference) {
            (Some(_), None) => report(format!("field {fname}: a {} field needs a reference", field.type_key)),
            // Spec p2/08: a STRING field may reference an item by natural key, or a platform
            // row; P11 (core-metadata) checks its target.
            (None, Some(reference)) => {
                if entry.storage_type != Some(StorageType::String) {
                    report(format!(
                        "field {fname}: only a reference field or a STRING field has a reference"
                    ));
                }
                if reference.collection.is_some() == reference.resource.is_some() {
                    report(format!(
                        "field {fname}: a reference names one collection or one platform resource"
                    ));
                }
            }
            // A polymorphic reference: its target is the sibling field's value.
            (Some(Relationship::Lookup), Some(reference))
                if reference.type_field.is_some() && reference.collection.is_none() && reference.resource.is_none() =>
            {
                if origin == Origin::User {
                    report(format!("field {fname}: typeField is for a system collection's field"));
                }
            }
            (Some(_), Some(reference)) if reference.collection.is_none() || reference.resource.is_some() => report(
                format!("field {fname}: a {} field references one collection", field.type_key),
            ),
            (Some(_), Some(reference)) if reference.within.is_some() => {
                report(format!("field {fname}: within is for a STRING field's reference"));
            }
            (Some(relationship), Some(reference)) => match tenancy_of.get(reference.target()) {
                // A user collection's target may be another user collection.
                None if origin == Origin::User => {}
                None => report(format!(
                    "field {fname}: reference collection {} is not a known collection",
                    reference.target()
                )),
                // Check 5.
                Some(Tenancy::SelfScoped) if relationship == Relationship::MasterDetail => report(format!(
                    "field {fname}: a MASTER_DETAIL target must be a tenant collection"
                )),
                Some(_) => {}
            },
            (None, None) => {}
        }
        let rules = field.rules();
        // Check 7 (patterns, C9).
        let mut compile = |rules: &ValidationRules, of: &str| match rules
            .pattern
            .as_deref()
            .map(|p| Pattern::compile(p, backtrack_limit.clone()))
        {
            Some(Ok(pattern)) => Some(pattern),
            Some(Err(e)) => {
                report(format!("field {fname}: {of}pattern does not compile: {e}"));
                None
            }
            None => None,
        };
        let pattern = compile(&rules, "");
        let type_rules = entry.type_rules();
        let type_pattern = compile(&type_rules, "the type's ");
        let column = field.column_name();
        // Spec p2/05 → Companion contract: one more column and attribute per companion.
        let companions: Vec<Field> = entry
            .companions()
            .iter()
            .map(|companion| {
                let rules = companion.validation.clone().unwrap_or_default();
                Field {
                    id: None,
                    spec: FieldSpec {
                        display_name: Some(companion.display_name.clone()),
                        column: Some(format!("{column}_{}", companion.suffix)),
                        // Spec p2/21 R14: a companion inherits its field's protection.
                        encrypted: field.encrypted,
                        server_only: field.server_only,
                        classification: field.classification,
                        ..FieldSpec::new(&format!("{fname}_{}", companion.suffix), &entry.key)
                    },
                    entry: FieldTypeEntry {
                        key: format!("{}.{}", entry.key, companion.suffix),
                        display_name: companion.display_name.clone(),
                        description: None,
                        computed: false,
                        platform_derived: false,
                        storage_type: Some(companion.storage_type),
                        storage_config: companion.storage_config.clone(),
                        validation: companion.validation.clone(),
                        companions: None,
                        unique: None,
                        schema: None,
                        codec: None,
                        aliases: None,
                        relationship: None,
                        renderer: None,
                        formatter: None,
                        masking: None,
                        search: None,
                        active: None,
                        behavior: None,
                    },
                    required: false,
                    rules: ValidationRules::default(),
                    pattern: None,
                    type_pattern: compile(&rules, "a companion's "),
                    type_rules: rules,
                    type_schema: None,
                    column: format!("{column}_{}", companion.suffix),
                    audit: false,
                    companion_of: Some(fname.clone()),
                    applicable_when: None,
                    derive: None,
                    currencies: None,
                }
            })
            .collect();
        // Kn-dev spec p8/43 R9, R13: every field the platform declares has a name in words, a user
        // collection's audit and node fields included; a tenant's own keeps what its author gave it.
        let mut labelled = field.clone();
        if origin != Origin::User || audit || org_node.iter().any(|f| f.name == *fname) {
            labelled.display_name = Some(crate::labels::label_of(field));
        }
        fields.push(Field {
            id: None,
            required: field
                .required
                .unwrap_or(entry.relationship == Some(Relationship::MasterDetail)),
            rules,
            pattern,
            type_rules,
            type_pattern,
            type_schema: entry.schema.clone(),
            column,
            audit,
            companion_of: None,
            applicable_when: None,
            derive: None,
            currencies: catalog.currencies(),
            entry: entry.clone(),
            spec: labelled,
        });
        fields.extend(companions);
    }

    let fields_by_name: BTreeMap<String, (String, StorageType)> = fields
        .iter()
        .filter(|f| f.companion_of.is_none())
        .filter_map(|f| Some((f.name().to_owned(), (f.column.clone(), f.entry.storage_type?))))
        .collect();
    let collection = Collection {
        id: None,
        authorization_version: None,
        spec: spec.clone(),
        fields,
        origin,
        unique_keys: Vec::new(),
        range_keys: package_range_keys(spec, &fields_by_name),
        ledger: None,
        erasure_delete_allowed: true,
        // A user collection's settings replace it when it is resolved from its row.
        tree: if origin == Origin::User {
            crate::Tree::default()
        } else {
            // Kn-dev spec p9/05 R26, p9/07 R14: the package's `treeScope`, `root` when absent;
            // `node` with its `treeReads`.
            match spec.tree_scope {
                Some(crate::SystemTreeScope::Node) => crate::Tree::stored(Some("node"), spec.tree_reads.as_deref()),
                Some(scope) => scope.tree(),
                None => crate::Tree::ROOT,
            }
        },
        to_many: Vec::new(),
        sharing: None,
        shares_of: None,
        rollups: Vec::new(),
        rules: Vec::new(),
        seals: Vec::new(),
        lifecycles: Vec::new(),
        extensions: Vec::new(),
        definition_stamp: None,
        host_data: HostSlot::default(),
        prefixes: std::sync::Arc::default(),
        identity: None,
    };
    // Check 6.
    let field_names: Vec<&str> = collection.fields.iter().map(|f| f.name()).collect();
    let has = |f: &str| field_names.contains(&f);
    match spec.natural_key_fields() {
        Some(key) if key.is_empty() => report("naturalKey is empty".to_owned()),
        Some(key) => {
            for f in key.iter().filter(|f| !has(f)) {
                report(format!("naturalKey names {f}, which is not a field"));
            }
        }
        None if origin != Origin::Platform && origin != Origin::User && spec.kind != Kind::Log => {
            report("naturalKey is required when there is no name field".to_owned());
        }
        None => {}
    }
    if let Some(f) = spec.display_field.as_deref().filter(|f| !has(f)) {
        report(format!("displayField names {f}, which is not a field"));
    }
    for f in spec.immutable_fields.iter().filter(|f| !has(f)) {
        report(format!("immutableFields names {f}, which is not a field"));
    }
    for f in spec.list_omit.iter().filter(|f| !has(f)) {
        report(format!("listOmit names {f}, which is not a field"));
    }
    // Kn-dev spec p9/07 R14: a package collection placed in the tree carries the `orgNode`
    // LOOKUP on `org_node_id`, which its table's tree policies read; `treeReads` needs it.
    if spec.tree_scope == Some(crate::SystemTreeScope::Node) || spec.tree_reads.is_some() {
        let placed = spec.tree_scope == Some(crate::SystemTreeScope::Node)
            && origin != Origin::User
            && spec.fields.iter().any(|f| {
                f.name == crate::tree::ORG_NODE_FIELD
                    && f.column.as_deref() == Some(crate::tree::ORG_NODE_COLUMN)
                    && f.reference
                        .as_ref()
                        .is_some_and(|r| r.collection.as_deref() == Some(crate::tree::ORG_NODES))
            })
            && matches!(spec.tree_reads.as_deref(), None | Some("down" | "down-and-up"));
        if !placed {
            report("treeScope node needs an orgNode LOOKUP to org-nodes on org_node_id".to_owned());
        }
    }
    if let Some(owner) = &spec.owner {
        if spec.kind == Kind::Config {
            report("owner is not allowed on a config collection".to_owned());
        }
        match collection.field(&owner.field) {
            None => report(format!("owner.field names {}, which is not a field", owner.field)),
            Some(f) if f.relationship() != Some(Relationship::Lookup) || f.target() != Some(USERS) => {
                report(format!("owner.field {} must be a LOOKUP to users", owner.field));
            }
            // `updatedBy` changes on every write (spec p2/25 R11).
            Some(f) if f.audit && f.name() != OWNER_AUDIT_FIELD => {
                report(format!(
                    "owner.field {} must be createdBy or not an audit field",
                    owner.field
                ));
            }
            Some(f) if f.spec.server_only || f.config().many => {
                report(format!("owner.field {} could never match a caller", owner.field));
            }
            Some(_) => {}
        }
    }
    collection
}

/// Check 9 of `package`'s platform files against the declared `platform` resources: each file is a
/// declared resource, each record sets only its fields (never the system-maintained owner field)
/// and has a natural key listed once, and the resource's own check passes.
fn check_platform_files(package: &Package, platform: &[(PlatformResource, Collection)], problems: &mut Vec<String>) {
    for file in &package.platform {
        let Some((resource, collection)) = platform.iter().find(|(r, _)| r.name == file.resource) else {
            problems.push(format!(
                "platform/{}.json: {} is not a declared platform resource",
                file.resource, file.resource
            ));
            continue;
        };
        let mut keys = BTreeSet::new();
        for (i, record) in file.records.iter().enumerate() {
            for attribute in record.keys() {
                if resource.owner_field.as_deref() == Some(attribute.as_str()) {
                    problems.push(format!(
                        "platform/{}.json record {i}: {attribute} is system-maintained: the loader sets it",
                        file.resource
                    ));
                } else if collection.field(attribute).is_none()
                    && !resource.lookups.iter().any(|l| &l.field == attribute)
                {
                    problems.push(format!(
                        "platform/{}.json record {i}: {attribute} is not a field of {}",
                        file.resource, file.resource
                    ));
                }
            }
            match resource.natural_key_of(record) {
                Some(key) if !keys.insert(key.clone()) => {
                    problems.push(format!("platform/{}.json: {key} is listed twice", file.resource))
                }
                Some(_) => {}
                None => problems.push(format!(
                    "platform/{}.json record {i}: no natural key ({})",
                    file.resource,
                    resource.natural_key.join(", ")
                )),
            }
        }
        if let Some(check) = resource.check {
            for problem in check(package, &file.records) {
                problems.push(format!("platform/{}.json: {problem}", file.resource));
            }
        }
    }
}

/// The permissions catalog (spec p2/04 → The `permissions` catalog): its records declare the
/// system permissions a package knows.
pub const PERMISSIONS: &str = "permissions";

/// The collection of the system grants: one record per permission a profile holds.
pub const SYSTEM_PERMISSIONS: &str = "profile-system-permissions";

/// The record actions a catalog entry's `dataActions` may list (spec p2/04 → Access model).
pub const RECORD_ACTIONS: [&str; 4] = ["read", "create", "edit", "delete"];

/// The system permissions `package` knows: the `name` of every `permissions` record it ships
/// (spec p2/04 C1). Data, never a list in code.
pub fn known_permissions(package: &Package) -> BTreeSet<String> {
    catalog_entries(package).map(|(name, _)| name.to_owned()).collect()
}

/// The `permissions` records of `package`: each name with whether it is `platformOnly`.
fn catalog_entries(package: &Package) -> impl Iterator<Item = (&str, bool)> {
    package
        .records_of(PERMISSIONS)
        .into_iter()
        .flat_map(|file| file.records.iter())
        .filter_map(|record| {
            let name = record.get("name").and_then(Value::as_str)?;
            let platform_only = record.get("platformOnly").and_then(Value::as_bool).unwrap_or(false);
            Some((name, platform_only))
        })
}

/// The permission a member holds to use the API at all (spec p2/04).
const API_ACCESS: &str = "API_ACCESS";
/// The permission that opens the setup area (spec p2/09a).
const VIEW_SETUP: &str = "VIEW_SETUP";

/// The setup-grade permissions of `package`: each catalog entry with `setupGrade: true` (spec
/// p2/41 → Setup-grade permissions). A setup route may list only these, and only these open
/// setup. Data, never a list in code.
pub fn setup_grade_permissions(package: &Package) -> BTreeSet<String> {
    package
        .records_of(PERMISSIONS)
        .into_iter()
        .flat_map(|file| file.records.iter())
        .filter(|record| record.get("setupGrade").and_then(Value::as_bool) == Some(true))
        .filter_map(|record| record.get("name").and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}

/// The permissions of `package` no module's service principal may be granted: each catalog entry
/// with `serviceGrantable: false` (kn-dev spec p4/02 C15a; an entry without it is grantable). A
/// module's consent plan refuses them. Data, never a list in code.
pub fn not_service_grantable(package: &Package) -> BTreeSet<String> {
    package
        .records_of(PERMISSIONS)
        .into_iter()
        .flat_map(|file| file.records.iter())
        .filter(|record| record.get("serviceGrantable").and_then(Value::as_bool) == Some(false))
        .filter_map(|record| record.get("name").and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}

/// The permissions of `package` no module may use for a caller: each catalog entry with
/// `delegationGrantable: false` (kn-dev spec p5/01 C2; an entry without it is grantable). Data,
/// never a list in code.
pub fn not_delegation_grantable(package: &Package) -> BTreeSet<String> {
    package
        .records_of(PERMISSIONS)
        .into_iter()
        .flat_map(|file| file.records.iter())
        .filter(|record| record.get("delegationGrantable").and_then(Value::as_bool) == Some(false))
        .filter_map(|record| record.get("name").and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}

/// Spec p2/41 R6: no seeded profile that holds `API_ACCESS` and not `VIEW_SETUP` (an ordinary
/// member's profile) holds a setup-grade permission, so the flag never opens setup to a member.
pub fn no_ordinary_profile_holds_a_setup_grade_permission(package: &Package) -> Vec<String> {
    let grade = setup_grade_permissions(package);
    let mut held: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for record in package
        .records_of(SYSTEM_PERMISSIONS)
        .into_iter()
        .flat_map(|f| f.records.iter())
    {
        let profile = record.get("profileId").and_then(Value::as_str).unwrap_or_default();
        let name = record.get("permissionName").and_then(Value::as_str).unwrap_or_default();
        held.entry(profile).or_default().insert(name);
    }
    let mut problems = Vec::new();
    for (profile, names) in held {
        if !names.contains(API_ACCESS) || names.contains(VIEW_SETUP) {
            continue;
        }
        for name in names.into_iter().filter(|name| grade.contains(*name)) {
            problems.push(format!(
                "records/{SYSTEM_PERMISSIONS}.json: profile {profile} is an ordinary member's (API_ACCESS without {VIEW_SETUP}) and holds the setup-grade {name}"
            ));
        }
    }
    problems
}

/// Spec p2/04 C1, C14: each catalog entry's `dataActions` is an array of distinct record
/// actions; each `profile-system-permissions` record names a catalog entry that is not
/// `platformOnly`. Spec p2/41 C7: each catalog entry states `setupGrade`.
fn check_catalog(package: &Package, problems: &mut Vec<String>) {
    for record in package
        .records_of(PERMISSIONS)
        .into_iter()
        .flat_map(|f| f.records.iter())
    {
        let name = record.get("name").and_then(Value::as_str).unwrap_or_default();
        if !record.get("setupGrade").is_some_and(Value::is_boolean) {
            problems.push(format!(
                "records/{PERMISSIONS}.json: {name}: setupGrade must be stated, true or false"
            ));
        }
        let Some(actions) = record.get("dataActions").filter(|v| !v.is_null()) else {
            continue;
        };
        let mut seen = BTreeSet::new();
        let valid = actions.as_array().is_some_and(|items| {
            items.iter().all(|a| {
                a.as_str()
                    .is_some_and(|a| RECORD_ACTIONS.contains(&a) && seen.insert(a))
            })
        });
        if !valid {
            problems.push(format!(
                "records/{PERMISSIONS}.json: {name}: dataActions must be distinct values of read, create, edit, delete"
            ));
        }
    }
    let catalog: BTreeMap<&str, bool> = catalog_entries(package).collect();
    for record in package
        .records_of(SYSTEM_PERMISSIONS)
        .into_iter()
        .flat_map(|f| f.records.iter())
    {
        let name = record.get("permissionName").and_then(Value::as_str).unwrap_or_default();
        match catalog.get(name) {
            None => problems.push(format!(
                "records/{SYSTEM_PERMISSIONS}.json: {name} is not a known system permission"
            )),
            Some(true) => problems.push(format!(
                "records/{SYSTEM_PERMISSIONS}.json: {name} is held only through the platform-admin grant"
            )),
            Some(false) => {}
        }
    }
    problems.extend(no_ordinary_profile_holds_a_setup_grade_permission(package));
}

fn is_permission_name(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_uppercase())
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// Check 10 (spec p1/08 Q9): each `readPermission` and `writePermission` is a non-empty list of
/// distinct system-permission names the package knows ([`known_permissions`]).
fn check_permissions(specs: &[(&CollectionSpec, Origin)], package: &Package, problems: &mut Vec<String>) {
    let known = known_permissions(package);
    let copying: BTreeSet<&str> = package
        .records_of(PERMISSIONS)
        .into_iter()
        .flat_map(|file| file.records.iter())
        .filter(|record| {
            record
                .get("copies")
                .and_then(Value::as_array)
                .is_some_and(|c| !c.is_empty())
        })
        .filter_map(|record| record.get("name").and_then(Value::as_str))
        .collect();
    for (spec, _) in specs {
        if let Some(sharing) = &spec.sharing {
            for (attribute, name) in [
                ("createPermission", &sharing.create_permission),
                ("sharePermission", &sharing.share_permission),
            ] {
                if !known.contains(name) {
                    problems.push(format!(
                        "collection {}: sharing.{attribute} {name} is not a known system permission",
                        spec.name
                    ));
                }
            }
        }
        for (attribute, names) in [
            ("readPermission", &spec.read_permission),
            ("writePermission", &spec.write_permission),
        ] {
            let Some(names) = names else { continue };
            if names.is_empty() {
                problems.push(format!("collection {}: {attribute} is empty", spec.name));
            }
            let mut seen = BTreeSet::new();
            for name in names {
                if !seen.insert(name) {
                    problems.push(format!("collection {}: {attribute} lists {name} twice", spec.name));
                } else if !is_permission_name(name) {
                    problems.push(format!(
                        "collection {}: {attribute} {name} must match ^[A-Z][A-Z0-9_]*$",
                        spec.name
                    ));
                } else if !known.contains(name) {
                    problems.push(format!(
                        "collection {}: {attribute} {name} is not a known system permission",
                        spec.name
                    ));
                } else if copying.contains(name.as_str()) {
                    // Spec p2/24 → Copies: losing a copying permission must lose only its copies.
                    problems.push(format!(
                        "collection {}: {attribute} {name} lists copies, so it cannot gate a collection",
                        spec.name
                    ));
                }
            }
        }
    }
}

/// Kn-dev spec p5/13 C24: `nativeWrite` lists distinct declared fields of its collection, none an
/// audit field. That only core's own package declares it is [`SystemCollectionRegistry::build_with_modules`]'s
/// check and the module package check's.
fn check_native_write(specs: &[(&CollectionSpec, Origin)], problems: &mut Vec<String>) {
    for (spec, _) in specs {
        let Some(native) = &spec.native_write else { continue };
        if native.fields.is_empty() {
            problems.push(format!("collection {}: nativeWrite lists no field", spec.name));
        }
        let mut seen = BTreeSet::new();
        for name in &native.fields {
            if !seen.insert(name) {
                problems.push(format!("collection {}: nativeWrite lists {name} twice", spec.name));
            } else if spec.field(name).is_none() {
                problems.push(format!(
                    "collection {}: nativeWrite field {name} is not a field of the collection",
                    spec.name
                ));
            }
        }
    }
}

fn check_namespaces(package: &Package, problems: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    for namespace in &package.manifest.setting_namespaces {
        if !is_collection_name(namespace) {
            problems.push(format!(
                "package.json: setting namespace {namespace} must match ^[a-z][a-z0-9-]*$"
            ));
        }
        if !seen.insert(namespace) {
            problems.push(format!("package.json: setting namespace {namespace} is listed twice"));
        }
    }
}

/// A record file's checks. A reference value is the natural key of a record of the target's own
/// record file in the same package, never an id: ids differ per tenant (spec p1/06 X1). The
/// loader resolves it in the tenant being installed.
fn check_record_file(
    collection: &Collection,
    file: &RecordFile,
    file_keys: &BTreeMap<&str, BTreeSet<String>>,
    problems: &mut Vec<String>,
) {
    let path = format!("records/{}.json", file.collection);
    let key = collection.natural_key();
    let mut keys = BTreeSet::new();
    for (i, record) in file.records.iter().enumerate() {
        for (attribute, value) in record {
            match collection.field(attribute) {
                None => problems.push(format!(
                    "{path} record {i}: {attribute} is not a field of {}",
                    file.collection
                )),
                Some(f) if f.audit || attribute == "id" || is_tenant_column(f) => {
                    problems.push(format!("{path} record {i}: {attribute} is set by the platform"));
                }
                Some(f) => {
                    let Some(target) = f.target() else { continue };
                    if value.is_null() {
                        continue;
                    }
                    match (value.as_str(), file_keys.get(target)) {
                        (Some(name), Some(names)) if names.contains(name) => {}
                        (Some(name), Some(_)) => problems.push(format!(
                            "{path} record {i}: {attribute} names {name}, which is no record of records/{target}.json"
                        )),
                        (Some(_), None) => problems.push(format!(
                            "{path} record {i}: {attribute} references {target}, which has no record file in the package"
                        )),
                        (None, _) => problems.push(format!(
                            "{path} record {i}: {attribute} must be the natural key of a {target} record"
                        )),
                    }
                }
            }
        }
        match record_key(collection, record) {
            Some(k) if !keys.insert(k.clone()) => problems.push(format!("{path}: {k} is listed twice")),
            Some(_) => {}
            None => problems.push(format!("{path} record {i}: no natural key ({})", key.join(", "))),
        }
    }
}

/// The natural key of a package record. Its reference parts are already natural keys (the
/// record file's form); a stored row's key resolves them first (core-metadata's loader). An
/// optional part with no value adds no part, as core-metadata's `natural_key::parts` (kn-dev spec
/// p9/08 R11: `ui-messages`' `messageSet`).
pub fn record_key(collection: &Collection, record: &Map<String, Value>) -> Option<String> {
    let key = collection.natural_key();
    if key.is_empty() {
        return None;
    }
    let mut parts = Vec::with_capacity(key.len());
    for field in &key {
        let value = record.get(field).filter(|v| !v.is_null());
        let Some(value) = value else {
            if collection.field(field).is_some_and(|f| f.spec.required != Some(true)) {
                continue;
            }
            return None;
        };
        parts.push(match value {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            _ => return None,
        });
    }
    // A key with no part at all names nothing.
    (!parts.is_empty()).then(|| parts.join(collection.spec.natural_key_separator()))
}

#[cfg(test)]
mod tests;

/// A packaged collection's range keys, resolved against its fields (kn-dev spec p10/03 C6); an
/// item naming an unknown field is left out and the package check reports it.
fn package_range_keys(spec: &CollectionSpec, fields: &BTreeMap<String, (String, StorageType)>) -> Vec<RangeKey> {
    spec.range_keys
        .iter()
        .filter_map(|item| {
            let column = |name: &str| fields.get(name).map(|(column, _)| column.clone());
            let kind = match fields.get(&item.from)?.1 {
                StorageType::Datetime => RangeKind::DateTime,
                _ => RangeKind::Date,
            };
            Some(RangeKey {
                key: item.key.clone(),
                key_columns: item.key.iter().map(|n| column(n)).collect::<Option<_>>()?,
                from: item.from.clone(),
                from_column: column(&item.from)?,
                to: item.to.clone(),
                to_column: column(&item.to)?,
                kind,
                scope: if item.scope == "node" {
                    crate::UniqueScope::Node
                } else {
                    crate::UniqueScope::Tenant
                },
            })
        })
        .collect()
}
