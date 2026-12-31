//! Collection and field definitions: the package format's collection document (spec p1/03 →
//! Package format contract, format version 1). Kernel collections are the same values written in
//! Rust ([`crate::kernel`]); package collections are `collections/<name>.json` files. The JSON
//! Schema `kn-protocol/schemas/metadata/package.v1.schema.json` is generated from these types.

use std::collections::BTreeMap;

use core_catalogs::ValidationRules;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

fn field_grants_default() -> bool {
    true
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn yes() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

/// How a collection's rows belong to tenants. There is no shared tenancy (C26) and no child
/// tenancy: a child carries `tenant_id` and references its parent by composite key (spec p1/02
/// C11).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum Tenancy {
    /// A tenant table: `tenant_id`, one `tenant_isolation` policy.
    #[default]
    #[serde(rename = "tenant")]
    Tenant,
    /// The kernel `tenants` only: a tenant reads its own row (`id`).
    #[serde(rename = "self")]
    SelfScoped,
}

impl Tenancy {
    fn is_default(&self) -> bool {
        *self == Tenancy::Tenant
    }
}

/// What a collection holds. Every kind emits the record-change event; `kind` decides only
/// metadata history and `ConfigChanged`, which `config` collections get (C11).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Configuration: history and `ConfigChanged` on every write.
    #[default]
    Config,
    /// Business or runtime data.
    Data,
    /// Append-only, written by the platform.
    Log,
}

impl Kind {
    fn is_default(&self) -> bool {
        *self == Kind::Config
    }

    /// `config`, `data` or `log`.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Config => "config",
            Kind::Data => "data",
            Kind::Log => "log",
        }
    }
}

/// Where the unedited rows of the platform's packages live (kn-dev spec ops/tenant-provisioning A1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PackageRows {
    /// Once for the platform, until a tenant edits one.
    Shared,
}

/// Who writes a module package's rows of a config type (kn-dev spec p4/03 C7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ModuleWrite {
    /// The consenting admin, as `Actor::User` with the admin's request evidence.
    User,
    /// The module host (the platform writer `MODULE_HOST`): a read-only catalog's rows.
    Host,
}

impl ModuleWrite {
    /// `user` or `host`.
    pub fn as_str(self) -> &'static str {
        match self {
            ModuleWrite::User => "user",
            ModuleWrite::Host => "host",
        }
    }
}

/// Who may write a core-package collection's records beyond the grants (kn-dev spec p4/13 C2).
/// The one value is `modules`: only the install principals of modules, under the object grants
/// their consent holds. Declared by core's own package only; a `collections` row (a user
/// collection) holds `module` or nothing, and never this.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum WritableBy {
    /// Every module install's principal, and no other caller.
    Modules,
}

/// A system collection's `treeScope` in its package (kn-dev spec p9/05 R26).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SystemTreeScope {
    /// Only a root binding reaches it through the API (the default).
    Root,
    /// Every binding reads it; only a root binding writes its shared rows.
    RootWrite,
    /// Placed in the tree (kn-dev spec p9/06 R9, p9/07 R14): only a collection whose table carries
    /// `org_node_id` and the tree policies (`org-assignments`, and p9/06's runs, signals,
    /// approvals and bulk jobs), read with its `treeReads`.
    Node,
}

impl SystemTreeScope {
    /// The tree settings it names, a `node` collection's reads `down`.
    pub fn tree(self) -> crate::Tree {
        match self {
            SystemTreeScope::Root => crate::Tree::ROOT,
            SystemTreeScope::RootWrite => crate::Tree::ROOT_WRITE,
            SystemTreeScope::Node => crate::Tree::stored(Some("node"), None),
        }
    }
}

/// A native distribution module's write access to a core-package collection (kn-dev spec p5/13
/// C24): the module that writes through core's internal module-record routes and the fields it may
/// write. Declared by core's own package only; any other package that holds it is refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeWrite {
    /// The module id: the provenance of every write (`module:<id>`).
    #[schemars(regex(pattern = r"^[a-z][a-z0-9-]{1,62}$"))]
    pub module: String,
    /// The fields the module may match on and write; each a declared field of the collection.
    #[schemars(length(min = 1), extend("uniqueItems" = true))]
    pub fields: Vec<String>,
}

/// How an agent reaches a system collection (kn-dev spec p8/04 R7, R8): kn-protocol's
/// `schemas/agent/agent-exposure.v1.schema.json#/$defs/collection`. Every collection of core's
/// package carries one (the package check); a user collection carries none and is
/// `read: true, write: direct`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentAccess {
    /// Whether an agent reads the rows (as the caller).
    pub read: bool,
    /// How an agent writes them.
    pub write: AgentWrite,
    /// Why there is no agent path; required when `read` is false or `write` is `never`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AgentReason>,
    /// Free text: who writes a read-only collection, or why the tag is what it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1))]
    pub detail: Option<String>,
}

/// How an agent writes a system collection's rows (kn-dev spec p8/04 R7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AgentWrite {
    /// Directly, as the caller.
    Direct,
    /// As a plan a person approves (decision D-A: every security-administration write).
    Plan,
    /// Never.
    Never,
}

/// Why an agent has no path (kn-dev spec p8/04 R4): a closed list; a new reason needs Craig.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AgentReason {
    /// The rows or the request carry a secret value.
    Secret,
    /// The caller's own sign-in material.
    CallerCredential,
    /// Written by a module's own principal, never by a person.
    ModulePrincipal,
    /// No caller.
    Public,
    /// Only the platform writes it (core, its package, the module host), or a platform-tier path.
    Platform,
    /// The MCP endpoint itself, or the shell's boot reads.
    Transport,
    /// The platform refuses it to a delegated caller, or to every caller; `detail` names the rule
    /// (Craig, 2026-12-01).
    Refused,
    /// A person's own approval, which no agent gives (kn-dev spec p5/01 C12; Craig, 2026-12-01).
    HumanApproval,
}

/// Which record tools of a flow may use a collection's records (spec p3/06 C12).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum FlowAccess {
    /// All five: create, update, delete, query and aggregate. A user collection's default.
    Write,
    /// `record.query` and `record.aggregate` only.
    Read,
    /// None: a system or package collection's default.
    #[default]
    None,
}

impl FlowAccess {
    fn is_default(&self) -> bool {
        *self == FlowAccess::None
    }

    /// `write`, `read` or `none`.
    pub fn as_str(self) -> &'static str {
        match self {
            FlowAccess::Write => "write",
            FlowAccess::Read => "read",
            FlowAccess::None => "none",
        }
    }

    /// The stored value; anything else is `None`.
    pub fn parse(value: &str) -> Self {
        match value {
            "write" => FlowAccess::Write,
            "read" => FlowAccess::Read,
            _ => FlowAccess::None,
        }
    }

    /// Whether the record tools that write may use it.
    pub fn writes(self) -> bool {
        self == FlowAccess::Write
    }

    /// Whether the record tools that read may use it.
    pub fn reads(self) -> bool {
        self != FlowAccess::None
    }
}

/// Who owner scoping applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "UPPERCASE")]
pub enum OwnerScope {
    /// Portal members only.
    Portal,
    /// Everyone without View/Modify All Data.
    All,
}

/// Owner scoping of a collection's records.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnerSpec {
    /// The field holding the owner: a `LOOKUP` to `users`.
    pub field: String,
    /// Who is scoped.
    pub scope: OwnerScope,
    /// Whether reads are scoped too, or only writes.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub scope_reads: bool,
    /// Whether a row with no owner is readable by every caller who may read the collection: a
    /// named exception to owner scope for a row that describes no one (kn-dev spec p4/13 C1: the
    /// tenant's default entitlements). Reads only; edit and delete stay scoped. Core's package
    /// only: a user collection's owner (`ownerField`, `ownerScope`) has no such member.
    #[serde(default, skip_serializing_if = "is_false")]
    pub null_owner_readable: bool,
}

/// `sharing` (kn-dev spec p11/02 R3, R8): a row whose `owner` is set is that user's, opened by them
/// and by whoever a row of `shares` names; a row without one is the tenant's, configuration like
/// any other. The access stage reads the rule from here, so no code names the collection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SharingSpec {
    /// The field holding the owner: a `LOOKUP` to `users`, set by the server and never in a body.
    pub owner: String,
    /// The collection of the shares: `report`-like rows, each naming one owned row and exactly one
    /// of a user, a profile and an org node. Its first `LOOKUP` to this collection names the row.
    pub shares: String,
    /// The system permission a user needs to create a row of their own, and an owner or an editor
    /// to change one. A row without an owner needs `writePermission`.
    #[schemars(regex(pattern = r"^[A-Z][A-Z0-9_]*$"))]
    pub create_permission: String,
    /// The system permission an owner needs to add or change a share. Taking one away needs none.
    #[schemars(regex(pattern = r"^[A-Z][A-Z0-9_]*$"))]
    pub share_permission: String,
    /// The fields a person with an `edit` share may change; the owner changes the rest.
    pub editable: Vec<String>,
}

/// What deleting a reference's target does to the referencing item (spec p2/08 → Guards).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum OnDelete {
    /// The delete is refused while the reference exists (`409 IN_USE`).
    Restrict,
    /// The referencing item is deleted with its target (a part-of relation).
    Cascade,
    /// The reference is emptied: the target only sorts what points at it (kn-dev spec p11/02 R5).
    /// The attribute is not required. A config plan still refuses it, as `restrict`: its tree says
    /// what each item is.
    Clear,
}

impl OnDelete {
    /// `restrict`, `cascade` or `clear`.
    pub fn as_str(self) -> &'static str {
        match self {
            OnDelete::Restrict => "restrict",
            OnDelete::Cascade => "cascade",
            OnDelete::Clear => "clear",
        }
    }
}

/// `reference.within`: the value is the last part of the target's natural key (spec p2/08 →
/// `x-kn-ref`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub enum Within {
    /// The referencing item is the rest of the target's key.
    SelfItem(SelfItemScope),
    /// Resolve an owning reference attribute to the target key's first part (p2/15).
    Attribute {
        /// The reference attribute on the owning item.
        attribute: String,
    },
}

/// The scalar spelling of the existing item-relative scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum SelfItemScope {
    /// The owning item's natural key is the target's first part.
    #[serde(rename = "self")]
    SelfItem,
}

/// A reference field's target: a collection (`LOOKUP` and `MASTER_DETAIL` by id, `STRING` by
/// natural key) or, for a `STRING` field, a declared platform resource (spec p2/08 →
/// Definition keys added).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReferenceSpec {
    /// The target collection's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<String>,
    /// The target platform resource's name (a `STRING` field only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    /// The relationship's label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relationship_name: Option<String>,
    /// The name of the to-many relationship this field gives its target collection (spec p2/03
    /// → Inverse name contract): a relationship name of the target, unique among its field
    /// names and inverse names. A reference by id only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inverse_name: Option<String>,
    /// What a delete of the target does; default `cascade` for a `MASTER_DETAIL`, else
    /// `restrict`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_delete: Option<OnDelete>,
    /// `self`: the value is the last part of the target's key (a `STRING` field only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<Within>,
    /// The `credential-types` keys a referenced credential may have (kn-dev spec p3/05 C12): a
    /// reference to `credentials` or `platform-credentials` only. A credential of another type
    /// is `400 reference`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1))]
    pub credential_types: Option<Vec<String>>,
    /// A polymorphic reference (kn-dev spec p3/11 C3: an approval request's `record`): the name of
    /// the sibling `STRING` field holding the target collection's name, in place of `collection`.
    /// A `LOOKUP` of a system collection only. It is served as a relationship of that type and set
    /// by a linkage of any type, which writes the sibling too; no foreign key, guard or include
    /// follows it: the collection's hooks resolve the target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_field: Option<String>,
}

impl ReferenceSpec {
    /// A reference to `collection`.
    pub fn to_collection(collection: &str) -> Self {
        Self {
            collection: Some(collection.to_owned()),
            resource: None,
            relationship_name: None,
            inverse_name: None,
            on_delete: None,
            within: None,
            credential_types: None,
            type_field: None,
        }
    }

    /// The target: the collection, else the platform resource.
    pub fn target(&self) -> &str {
        self.collection
            .as_deref()
            .or(self.resource.as_deref())
            .unwrap_or_default()
    }
}

/// `schemaFrom` of a `JSON` field: its value validates against the schema at `pointer` in the
/// row the reference field `field` names (spec p2/08 → `x-kn-schema-from`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SchemaFromSpec {
    /// A reference field of the same collection.
    pub field: String,
    /// A JSON pointer into the referenced row.
    pub pointer: String,
}

/// `sidecar` of a string field (spec p2/20): the value always leaves its item as a file of this
/// extension, exact bytes included. An annotation of the file format, never of validation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SidecarSpec {
    /// The file extension.
    #[schemars(regex(pattern = r"^[a-z0-9]{1,12}$"), length(max = 12))]
    pub extension: String,
}

/// A formula's immutable logical result type, independent of physical storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FormulaReturnType {
    /// Text result.
    Text,
    /// Exact decimal result (long numeric results use normalized strings on the wire).
    Number,
    /// Boolean result.
    Boolean,
    /// A money value (kn-dev spec p10/03 R16): `{amount, currency}`, served in the wire form of
    /// a `MONEY` field and never stored.
    Money,
}

/// Closed formula source configuration (spec p2/16). Save-time compilation checks semantics.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FormulaSpec {
    /// Nonblank source, bounded further by the live tenant expression limit.
    #[schemars(length(min = 1, max = 1048576), regex(pattern = r"\S"))]
    pub expression: String,
    /// Immutable logical result type.
    pub return_type: FormulaReturnType,
}

/// What an erasure does to a field's value (kn-dev spec p10/08 R1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ErasureAction {
    /// The value, and its companion columns, become null.
    Clear,
    /// The value becomes the field's `erasureReplacement`, `{id}` replaced by the record id.
    Replace,
    /// The value stays.
    Keep,
}

impl ErasureAction {
    /// The action as stored and served.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clear => "clear",
            Self::Replace => "replace",
            Self::Keep => "keep",
        }
    }

    /// The action `text` names.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "clear" => Some(Self::Clear),
            "replace" => Some(Self::Replace),
            "keep" => Some(Self::Keep),
            _ => None,
        }
    }
}

/// A field's classification (spec p2/21 R15): a closed vocabulary, each value naming enforcement
/// in code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Classification {
    /// Personal data: reported only in this slice; masking, retention and export read it later.
    Pii,
    /// Refuses `searchable`.
    Sensitive,
    /// Server-only and encrypted on a tenant field; never served.
    Secret,
}

impl Classification {
    /// The class as stored and served.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pii => "pii",
            Self::Sensitive => "sensitive",
            Self::Secret => "secret",
        }
    }

    /// The class `text` names.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "pii" => Some(Self::Pii),
            "sensitive" => Some(Self::Sensitive),
            "secret" => Some(Self::Secret),
            _ => None,
        }
    }
}

/// What a rollup computes over the children (spec p2/27).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RollupFunction {
    /// The number of children.
    Count,
    /// The sum of a numeric field.
    Sum,
    /// The mean of a numeric field, rounded half away from zero to scale 10.
    Avg,
    /// The smallest value of a numeric, date or date-time field.
    Min,
    /// The largest value of a numeric, date or date-time field.
    Max,
}

/// A field's derivation (kn-dev spec p8/16): a formula over the same record, with named one-hop
/// lookups of a field of the record a reference points to. The server stores its value on create
/// and whenever a write supplies one of its sources.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeriveSpec {
    /// The formula (spec p2/16) over the record and the lookups.
    #[schemars(length(min = 1, max = 1_048_576))]
    pub expression: String,
    /// Named one-hop reads, each an identifier of the expression.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lookups: BTreeMap<String, DeriveLookup>,
    /// Whether a caller may supply the field: a supplied value then wins and is not derived.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub editable: bool,
}

/// One lookup of a [`DeriveSpec`]: `field` of the record `reference` points to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeriveLookup {
    /// A single-valued, non-polymorphic LOOKUP or MASTER_DETAIL field of the collection.
    #[schemars(length(min = 1, max = 100))]
    pub reference: String,
    /// An active field of the reference's target.
    #[schemars(length(min = 1, max = 100))]
    pub field: String,
}

/// One condition of a rollup's filter, in the list grammar's operators (spec p2/27).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RollupCondition {
    /// A stored field of the child, not a rollup or a formula.
    #[schemars(length(min = 1, max = 100))]
    pub field: String,
    /// The operator.
    pub op: String,
    /// The operand, coerced to the field's type on save.
    pub value: Value,
}

/// Closed rollup configuration (spec p2/27): an aggregate of the master-detail children, stored
/// on the parent and exact when the child's write commits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RollupSpec {
    /// The child collection. Immutable.
    #[schemars(length(min = 1, max = 100))]
    pub child_collection: String,
    /// The child's `MASTER_DETAIL` field targeting this collection. Immutable.
    #[schemars(length(min = 1, max = 100))]
    pub relationship_field: String,
    /// What it computes.
    pub function: RollupFunction,
    /// The aggregated child field; none for `COUNT`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 100))]
    pub field: Option<String>,
    /// The conditions a counted child meets, ANDed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filter: Vec<RollupCondition>,
}

impl RollupSpec {
    /// Whether no children give `0` rather than null.
    pub fn starts_at_zero(&self) -> bool {
        matches!(self.function, RollupFunction::Count | RollupFunction::Sum)
    }

    /// The child fields whose change can change the value, the relationship field first.
    pub fn reads(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.relationship_field.as_str())
            .chain(self.field.as_deref())
            .chain(self.filter.iter().map(|condition| condition.field.as_str()))
    }
}

fn default_padding() -> u8 {
    6
}

fn default_start() -> i64 {
    1
}

/// Closed auto-number configuration (spec p2/27). `prefix` and `padding` apply to later numbers
/// only; `start_value` is immutable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AutoNumberSpec {
    /// Text before the number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 60))]
    pub prefix: Option<String>,
    /// The number's zero-padded width; a wider number keeps all its digits.
    #[serde(default = "default_padding")]
    #[schemars(range(min = 1, max = 10))]
    pub padding: u8,
    /// The first number.
    #[serde(default = "default_start")]
    #[schemars(range(min = 0))]
    pub start_value: i64,
    /// One counter per scope value (kn-dev spec p10/04 R25).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<AutoNumberScope>,
    /// A BOOLEAN formula over the record: the number is assigned by the first write after which
    /// it is true and the field is still null (kn-dev spec p10/04 R26).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assign_when: Option<String>,
    /// A numbered record cannot be deleted; `start_value` and `scope` are immutable (R27).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gapless: bool,
}

/// The scope of a number series (kn-dev spec p10/04 R25): exactly one of the two members.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AutoNumberScope {
    /// The single-valued `STRING`, `PICKLIST` or `LOOKUP` field whose value is the scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// `true`: the record's org node is the scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<bool>,
}

impl AutoNumberSpec {
    /// The stored value of `number`.
    pub fn format(&self, number: i64) -> String {
        let width = usize::from(self.padding);
        format!("{}{number:0width$}", self.prefix.as_deref().unwrap_or_default())
    }
}

/// One range key of a packaged collection (kn-dev spec p2/48, relaxed by p10/03 C6: a package may
/// declare them, as it may declare unique constraints). The table's migration creates the
/// exclusion constraint, named as kn-db's `names::range_key` computes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RangeKeySpec {
    /// The fields that must be equal for two records to compete.
    pub key: Vec<String>,
    /// The field that starts the period.
    pub from: String,
    /// The field that ends the period; absent is open-ended.
    pub to: String,
    /// `node` or `tenant`.
    #[serde(default = "tenant_scope")]
    pub scope: String,
}

fn tenant_scope() -> String {
    "tenant".to_owned()
}

/// The currency rule of a `MONEY` field (spec p10/03 R2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "mode", rename_all = "camelCase", deny_unknown_fields)]
pub enum MoneyCurrency {
    /// Every value is in `code`; a write may omit the currency.
    Fixed {
        /// A `currencies` code.
        #[schemars(regex(pattern = r"^[A-Z]{3}$"))]
        code: String,
    },
    /// The value names its currency, from `allowed` when given.
    Variable {
        /// The codes a value may use; absent means every active currency.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        allowed: Option<Vec<String>>,
    },
}

/// The closed `money` attribute of a `MONEY` field (spec p10/03 R2; kn-protocol
/// `schemas/metadata/money.v1.schema.json`). `min` and `max` are minor units and only a fixed
/// field takes them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoneySpec {
    /// Fixed or variable currency.
    pub currency: MoneyCurrency,
    /// Smallest value, in minor units (fixed only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<i64>,
    /// Largest value, in minor units (fixed only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<i64>,
}

/// One field of a collection document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FieldSpec {
    /// The attribute name.
    #[schemars(regex(pattern = r"^[a-zA-Z][a-zA-Z0-9_]*$"), length(max = 100))]
    pub name: String,
    /// A `field-types` key, canonical (no alias).
    #[serde(rename = "type")]
    pub type_key: String,
    /// The field is deprecated (kn-dev spec p10/15 R27, R28): the document marks its property
    /// `deprecated`; the API is unchanged.
    #[serde(default, skip_serializing_if = "is_false")]
    pub deprecated: bool,
    /// The column; default the snake_case of `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(regex(pattern = r"^[a-z_][a-z0-9_]{0,62}$"))]
    pub column: Option<String>,
    /// Label; default `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// One-line explanation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 500))]
    pub description: Option<String>,
    /// A value must be supplied; default `false`, `true` for a `MASTER_DETAIL` relationship.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    /// No two records hold the same value.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unique: bool,
    /// Filled on create when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    /// The allowed values.
    #[serde(default, rename = "enum", skip_serializing_if = "Option::is_none")]
    pub enum_values: Option<Vec<String>>,
    /// Formula source and immutable logical result type (spec p2/16).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formula: Option<FormulaSpec>,
    /// Rollup configuration of a `ROLLUP_SUMMARY*` field (spec p2/27).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollup: Option<RollupSpec>,
    /// Auto-number configuration of an `AUTO_NUMBER` field (spec p2/27).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_number: Option<AutoNumberSpec>,
    /// The currency rule of a `MONEY` field (spec p10/03 R2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub money: Option<MoneySpec>,
    /// Picklist source and optional controller whitelist (spec p2/15).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "picklist_schema")]
    pub picklist: Option<Value>,
    /// Validation rules over the field type's defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation: Option<ValidationRules>,
    /// The target of a `LOOKUP` or `MASTER_DETAIL` (by id), or of a `STRING` field (by natural
    /// key; spec p2/08); refused on any other type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<ReferenceSpec>,
    /// Field-level immutability: an update may resend the stored value, never change it (C8).
    #[serde(default, skip_serializing_if = "is_false")]
    pub immutable: bool,
    /// A `LOOKUP` on its own collection that is a tree (kn-dev spec p2/42 C4): the list grammar's
    /// `ancestorsOf` and `descendantOf`, and the cycle check on writes.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hierarchical: bool,
    /// Never served; a caller's value is dropped (R5).
    #[serde(default, skip_serializing_if = "is_false")]
    pub server_only: bool,
    /// The stored value is ciphertext (spec p2/21). Set when a tenant creates the field, never
    /// changed; refused on a system collection and in a package.
    #[serde(default, skip_serializing_if = "is_false")]
    pub encrypted: bool,
    /// How sensitive the value is (spec p2/21). `secret` is refused in a package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classification: Option<Classification>,
    /// What an erasure does to the value (kn-dev spec p10/08 R1): null is `clear` for a classified
    /// field and `keep` for any other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub erasure_action: Option<ErasureAction>,
    /// The value an erasure's `replace` writes, `{id}` standing for the record id (R2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub erasure_replacement: Option<String>,
    /// Only platform writers set or change it (R6).
    #[serde(default, skip_serializing_if = "is_false")]
    pub system_maintained: bool,
    /// Type-specific settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_config: Option<Map<String, Value>>,
    /// A `JSON` field's value schema: the `$id` of a kn-protocol schema kn-core embeds (spec
    /// p2/08).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// A `JSON` field whose schema is in the row a sibling reference names (spec p2/08).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_from: Option<SchemaFromSpec>,
    /// Computed from other attributes: a write may send only the computed value; never in the
    /// item form (spec p2/08).
    #[serde(default, skip_serializing_if = "is_false")]
    pub derived: bool,
    /// The value is environment-specific (spec p2/08: a config tree's overlay).
    #[serde(default, skip_serializing_if = "is_false")]
    pub environment: bool,
    /// An editor control other than the field type's renderer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(regex(pattern = r"^[a-z][a-zA-Z0-9.-]*$"), length(max = 100))]
    pub widget: Option<String>,
    /// The media type of a long `STRING` value (`text/markdown`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(regex(pattern = r"^[a-z]+/[a-zA-Z0-9.+-]+$"))]
    pub media_type: Option<String>,
    /// The value is authored text the config tree holds as a sidecar file (spec p2/20).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidecar: Option<SidecarSpec>,
    /// A change of this attribute cannot be an update: a plan replaces the item (spec p2/31 R16).
    /// Read only by the plan; stage 5 and the hooks do not see it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub replace_on_change: bool,
    /// A defaults hook sets it: a tree that omits it keeps the stored value (spec p2/31 R12).
    #[serde(default, skip_serializing_if = "is_false")]
    pub filled: bool,
    /// The value is a user's email (`x-kn-principal-email`, kn-dev spec p6/03 C11): a sandbox's
    /// copy rebinds one that names no active user of the sandbox to the owner's.
    #[serde(default, skip_serializing_if = "is_false")]
    pub principal_email: bool,
    /// The value is an icon name of the set (`x-kn-icon`, kn-dev spec p8/14 R3, R4): a write of
    /// any other name is refused `iconUnknown`, and the generated editor draws the icon picker.
    #[serde(default, skip_serializing_if = "is_false")]
    pub icon: bool,
    /// A change of this attribute changes access: a plan lists it and needs consent (spec p2/31
    /// R21; spec p3/05 C10). `true`, or only a change to or from the values `when` names (spec
    /// p3/14 C1).
    #[serde(default, skip_serializing_if = "Access::is_none")]
    pub access: Access,
}

/// `access` of a field (`x-kn-access`): whether a change of the attribute changes access.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Access {
    /// `true`: every change; `false` (the default): none.
    Always(bool),
    /// Only a change where the old or the new value has one of `when.in` at `when.pointer`.
    When {
        /// The condition.
        when: AccessWhen,
    },
}

impl Default for Access {
    fn default() -> Self {
        Access::Always(false)
    }
}

/// The condition of a conditional [`Access`]: `pointer` into the attribute's value, and the
/// values there that make a change an access change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AccessWhen {
    /// An RFC 6901 pointer into the attribute's value.
    #[schemars(regex(pattern = r"^(/([^~/]|~[01])*)+$"))]
    pub pointer: String,
    /// The values at `pointer` that make a change an access change.
    #[schemars(length(min = 1))]
    #[serde(rename = "in")]
    pub values: Vec<Value>,
}

impl Access {
    /// Whether the attribute declares `x-kn-access` at all.
    pub fn is_declared(&self) -> bool {
        matches!(self, Access::Always(true) | Access::When { .. })
    }

    fn is_none(&self) -> bool {
        !self.is_declared()
    }

    /// Whether a change from `before` to `after` (each `None` when absent: a create or a delete)
    /// changes access. Equal values never do.
    pub fn changes(&self, before: Option<&Value>, after: Option<&Value>) -> bool {
        if before == after {
            return false;
        }
        match self {
            Access::Always(declared) => *declared,
            Access::When { when } => [before, after].into_iter().flatten().any(|value| {
                value
                    .pointer(&when.pointer)
                    .is_some_and(|found| when.values.contains(found))
            }),
        }
    }

    /// The `x-kn-access` annotation of a generated type schema.
    pub fn annotation(&self) -> Option<Value> {
        match self {
            Access::Always(true) => Some(Value::Bool(true)),
            Access::When { when } => Some(serde_json::json!({
                "when": {"pointer": when.pointer, "in": when.values},
            })),
            _ => None,
        }
    }
}

// Keep package JSON values on the same published strict options contract as field rows.
fn picklist_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"anyOf": [
        {"$ref": "https://schemas.kelta.io/kn-protocol/schemas/metadata/picklist-options.v1.schema.json"},
        {"type": "null"}
    ]})
}

impl FieldSpec {
    /// A field of type `type_key` with every other key at its default.
    pub fn new(name: &str, type_key: &str) -> Self {
        Self {
            name: name.to_owned(),
            type_key: type_key.to_owned(),
            column: None,
            display_name: None,
            description: None,
            required: None,
            unique: false,
            default: None,
            enum_values: None,
            picklist: None,
            formula: None,
            rollup: None,
            auto_number: None,
            money: None,
            validation: None,
            reference: None,
            immutable: false,
            hierarchical: false,
            server_only: false,
            encrypted: false,
            classification: None,
            erasure_action: None,
            erasure_replacement: None,
            system_maintained: false,
            type_config: None,
            schema: None,
            schema_from: None,
            derived: false,
            environment: false,
            widget: None,
            media_type: None,
            sidecar: None,
            replace_on_change: false,
            filled: false,
            principal_email: false,
            icon: false,
            deprecated: false,
            access: Access::Always(false),
        }
    }

    /// The column: `column`, or the snake_case of the name.
    pub fn column_name(&self) -> String {
        self.column.clone().unwrap_or_else(|| snake_case(&self.name))
    }

    /// The label: `displayName`, or the name.
    pub fn label(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.name)
    }

    /// The field's own rules, empty when none.
    pub fn rules(&self) -> ValidationRules {
        self.validation.clone().unwrap_or_default()
    }
}

/// One collection document (`collections/<name>.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CollectionSpec {
    /// The API name: `/api/<name>`.
    #[schemars(regex(pattern = r"^[a-z][a-z0-9-]*$"), length(max = 100))]
    pub name: String,
    /// Label.
    #[schemars(length(max = 100))]
    pub display_name: String,
    /// What the collection holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 500))]
    pub description: Option<String>,
    /// Its table in `public`.
    #[schemars(regex(pattern = r"^[a-z_][a-z0-9_]{0,62}$"))]
    pub table: String,
    /// Every API write is refused (R4); platform writers still write.
    #[serde(default, skip_serializing_if = "is_false")]
    pub read_only: bool,
    /// Whether a module package may write this config type, and as whom (kn-dev spec p4/03 C7):
    /// `user` rows are written as the consenting admin, `host` rows (a read-only catalog) as
    /// the platform writer `MODULE_HOST`. Absent: a package file of this type is refused
    /// `PACKAGE_TYPE_NOT_ALLOWED`, so a type added later is closed until its slice marks it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module_write: Option<ModuleWrite>,
    /// Where an unedited package row lives (kn-dev spec ops/tenant-provisioning A1). Absent: each
    /// tenant has its own copy. `shared`: once, in the platform table `<table>_packaged`; a tenant
    /// gets a copy at its first edit, and reads go through the view `<table>_live`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_rows: Option<PackageRows>,
    /// Who may write the records beyond the grants (kn-dev spec p4/13 C2). Absent: the grants
    /// decide. Core-authz clamps every other caller's grant to read; core's own writes and its
    /// cascades are not callers' writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writable_by: Option<WritableBy>,
    /// A system collection's place in the org tree (kn-dev spec p9/03 R13, p9/05 R26). Absent:
    /// `root`, reached only by a root binding. `root-write`: every binding reads it under the
    /// profile's grants and only a root binding writes its shared rows. Core's own package only;
    /// a user collection's comes from its `collections` row. `node` (kn-dev spec p9/06 R9, p9/07
    /// R14): only on a collection whose table carries `org_node_id` and the tree policies
    /// (`org-assignments`, and p9/06's runs, signals, approvals and bulk jobs), read with its
    /// `treeReads`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree_scope: Option<SystemTreeScope>,
    /// Range keys of a packaged collection (kn-dev spec p10/03 C6).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub range_keys: Vec<RangeKeySpec>,
    /// The native distribution module that writes the records through core's internal
    /// module-record routes, and the fields it may write (kn-dev spec p5/13 C24). Core's own
    /// package only. Absent: the routes refuse the collection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_write: Option<NativeWrite>,
    /// False: a field grant on this collection is refused `400 fieldGrantsClosed`, because a route
    /// reads or writes its rows with no read scope to enforce one (spec p2/24). Absent: true.
    #[serde(default = "field_grants_default", skip_serializing_if = "is_true")]
    pub field_grants: bool,
    /// A system collection an `analytics-schemas` view may read (kn-dev spec p10/17 R2): core's
    /// package sets it for `org-nodes` and `org-node-types` only. A user collection is always
    /// exposable by the tenant; this attribute is closed on every other system collection.
    #[serde(default, skip_serializing_if = "is_false")]
    pub analytics_exposable: bool,
    /// The config types whose items a config apply writes before this type's (spec p2/08, p2/31
    /// R17): this type's save reads them by a name no reference declares. Order only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(extend("uniqueItems" = true))]
    pub apply_after: Vec<String>,
    /// `tenant`, or `self` for the kernel `tenants` only.
    #[serde(default, skip_serializing_if = "Tenancy::is_default")]
    pub tenancy: Tenancy,
    /// `config`, `data` or `log`.
    #[serde(default, skip_serializing_if = "Kind::is_default")]
    pub kind: Kind,
    /// The field shown as a record's label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_field: Option<String>,
    /// The fields that identify a record across installs; default `["name"]` when a `name`
    /// field exists. A reference field contributes its target's natural key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub natural_key: Option<Vec<String>>,
    /// How the parts of a composite natural key are joined in its string form; default `:`
    /// (R30: a field's is `<collection>.<name>`, so `fields` uses `.`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub natural_key_separator: Option<String>,
    /// Collection-level immutable fields (R7).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub immutable_fields: Vec<String>,
    /// Fields a list of the collection and a `_history` list never answer (kn-dev spec p6/12 C9):
    /// a single record's read and a single version's do. Absent: every field is listed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(extend("uniqueItems" = true))]
    pub list_omit: Vec<String>,
    /// Owner scoping.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<OwnerSpec>,
    /// The system permissions a read (list, get, `_history`, `_diff`) needs: one of them (spec
    /// p1/08 Q9). Absent: none beyond the edge's `API_ACCESS`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1), inner(regex(pattern = r"^[A-Z][A-Z0-9_]*$")), extend("uniqueItems" = true))]
    pub read_permission: Option<Vec<String>>,
    /// The system permissions a write (create, update, delete, `_revert`) needs: one of them
    /// (spec p1/08 Q9). Absent: none beyond the edge's `API_ACCESS`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1), inner(regex(pattern = r"^[A-Z][A-Z0-9_]*$")), extend("uniqueItems" = true))]
    pub write_permission: Option<Vec<String>>,
    /// A `LOOKUP` to `users`: an item with a value there is one user's, never in a config tree
    /// (spec p2/08).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personal_field: Option<String>,
    /// With `personalField` (kn-dev spec p8/27 R27): `self` makes the generic reads serve exactly
    /// the rows whose personal field is the caller, to every caller (no `VIEW_ALL_DATA` reach),
    /// and a write reaches no other row. Absent: the generic routes serve shared rows only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(regex(pattern = "^self$"))]
    pub personal_read: Option<String>,
    /// A `LOOKUP` to `org-nodes`: an item with a value there is one org node's data, never in a
    /// config tree, an export, a plan or the config graph (kn-dev spec p9/08 C14).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_field: Option<String>,
    /// A row belongs to one user, who may let others open it, or to the tenant (kn-dev spec
    /// p11/02 R8). Core's package only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharing: Option<SharingSpec>,
    /// Every item of the type grants access: a plan lists it and needs consent (spec p2/31 R21).
    #[serde(default, skip_serializing_if = "is_false")]
    pub grants: bool,
    /// A `MASTER_DETAIL` or `LOOKUP` to `collections`: a row is read only by a caller who may read
    /// the collection it names (spec p2/28 C13). The access stage adds the condition to the read
    /// scope, so the list, the get, includes and the realtime socket agree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_through: Option<String>,
    /// Which record tools of a flow may use its records (spec p3/06 C12). A package sets it for
    /// its collections (absent: `none`); a user collection's comes from its `flowAccess`.
    #[serde(default, skip_serializing_if = "FlowAccess::is_default")]
    pub flow_access: FlowAccess,
    /// How an agent reads and writes the rows (kn-dev spec p8/04 R7): required on every
    /// collection of core's package and on the kernel's, absent on a user collection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentAccess>,
    /// The collection's icon (kn-dev spec p8/14 R10): a name of the icon set, drawn beside its
    /// records' header, reference chips, related lists and menu links without an icon of their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 50))]
    pub icon: Option<String>,
    /// The collection's wire id prefix (kn-dev spec p10/09 R7-R9): three lowercase letters, unique in
    /// the tenant over every collection, set at creation and immutable. A system collection's is fixed
    /// in its package; a user collection's comes from its `collections` row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(regex(pattern = r"^[a-z]{3}$"))]
    pub id_prefix: Option<String>,
    /// The collection is deprecated (kn-dev spec p10/15 R27, R28): the tenant OpenAPI document marks
    /// its operations `deprecated` and the definition serves the flag; nothing else changes.
    #[serde(default, skip_serializing_if = "is_false")]
    pub deprecated: bool,
    /// With `treeScope: node` (kn-dev spec p9/07 R14), its `treeReads` (`down` or `down-and-up`); absent is `down`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(regex(pattern = "^(down|down-and-up)$"))]
    pub tree_reads: Option<String>,
    /// The fields, in order; the four audit fields are implicit (R2).
    #[schemars(length(min = 1))]
    pub fields: Vec<FieldSpec>,
}

impl CollectionSpec {
    /// The tree settings a packaged collection declares (kn-dev spec p9/05 R26, p9/06 R9, p9/07
    /// R14): [`crate::Tree::ROOT`] unless it says otherwise; `node` with its `treeReads`.
    pub fn package_tree(&self) -> crate::Tree {
        match self.tree_scope {
            Some(SystemTreeScope::Node) => crate::Tree::stored(Some("node"), self.tree_reads.as_deref()),
            Some(scope) => scope.tree(),
            None => crate::Tree::ROOT,
        }
    }

    /// Whether an agent writes this system collection as the caller, with the caller's own gates:
    /// `agent.write: direct` on a `kind: data` collection (kn-dev spec p8/25 R16), or on one that
    /// declares `sharing`, where a person's own rows are theirs to write (p11/02 R43).
    pub fn agent_writes_directly(&self) -> bool {
        (self.kind == crate::Kind::Data || self.sharing.is_some())
            && self
                .agent
                .as_ref()
                .is_some_and(|agent| agent.write == crate::AgentWrite::Direct)
    }

    /// The fields that put a row outside every config tree when set: `personalField` (one user's
    /// row, spec p2/22), `sharing.owner` (one user's row others may open, kn-dev spec p11/02 R3)
    /// and `nodeField` (one org node's, kn-dev spec p9/08 C14).
    pub fn row_owner_fields(&self) -> impl Iterator<Item = &str> {
        self.user_field().into_iter().chain(self.node_field.as_deref())
    }

    /// The field that, when set, makes a row one user's: `personalField` or `sharing.owner`. *Is
    /// it owned?* is the one question both ask (kn-dev spec p11/02 R3); who may read the row
    /// differs, so only `personalField` narrows a read or serves `/api/me/<type>`.
    pub fn user_field(&self) -> Option<&str> {
        self.personal_field
            .as_deref()
            .or_else(|| self.sharing.as_ref().map(|sharing| sharing.owner.as_str()))
    }

    /// The API path, always `/api/<name>`.
    pub fn path(&self) -> String {
        format!("/api/{}", self.name)
    }

    /// The natural key's fields: `naturalKey`, else `["name"]` when a `name` field exists.
    pub fn natural_key_fields(&self) -> Option<Vec<String>> {
        self.natural_key.clone().or_else(|| {
            self.fields
                .iter()
                .any(|f| f.name == "name")
                .then(|| vec!["name".to_owned()])
        })
    }

    /// The separator of a composite natural key's string form.
    pub fn natural_key_separator(&self) -> &str {
        self.natural_key_separator.as_deref().unwrap_or(":")
    }

    /// A declared field by name (audit fields are not declared).
    pub fn field(&self, name: &str) -> Option<&FieldSpec> {
        self.fields.iter().find(|f| f.name == name)
    }
}

/// `camelCase` → `snake_case`: `createdAt` → `created_at`, `ownerScopeReads` →
/// `owner_scope_reads`.
pub fn snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// The four audit field names, first in every system collection's field order (R2).
pub const AUDIT_FIELDS: [&str; 4] = ["createdAt", "createdBy", "updatedAt", "updatedBy"];

/// The four audit fields as definitions (R2): `createdAt`, `createdBy`, `updatedAt`,
/// `updatedBy`. The `*By` lookups have no foreign key (spec Field-type catalog contract).
/// The platform writes all four, so each is served `systemMaintained` and no form offers it.
pub fn audit_fields() -> Vec<FieldSpec> {
    let lookup = |name: &str, relationship: &str, description: &str| FieldSpec {
        description: Some(description.to_owned()),
        system_maintained: true,
        reference: Some(ReferenceSpec {
            relationship_name: Some(relationship.to_owned()),
            ..ReferenceSpec::to_collection(USERS)
        }),
        ..FieldSpec::new(name, "LOOKUP")
    };
    let instant = |name: &str, description: &str| FieldSpec {
        description: Some(description.to_owned()),
        system_maintained: true,
        ..FieldSpec::new(name, "DATETIME")
    };
    vec![
        instant("createdAt", "When the record was created."),
        lookup("createdBy", "Created By", "User who created the record."),
        instant("updatedAt", "When the record was last modified."),
        lookup("updatedBy", "Updated By", "User who last modified the record."),
    ]
}

/// The kernel `users` collection's name: the audit lookups' target.
pub const USERS: &str = "users";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_fields_are_system_maintained() {
        let fields = audit_fields();
        assert_eq!(fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), AUDIT_FIELDS);
        assert!(fields.iter().all(|f| f.system_maintained));
    }

    #[test]
    fn snake_case_of_field_names() {
        for (name, column) in [
            ("createdAt", "created_at"),
            ("ownerScopeReads", "owner_scope_reads"),
            ("slug", "slug"),
            ("mfaEnabled", "mfa_enabled"),
            ("parentTenantId", "parent_tenant_id"),
        ] {
            assert_eq!(snake_case(name), column);
        }
    }
}
