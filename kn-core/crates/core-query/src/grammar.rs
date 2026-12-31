//! The list grammar (spec p1/08 R8–R18, R14a, C9–C17, C33): `page[number]`, `page[size]`,
//! `sort`, `filter[…]`, `fields`, `fields[…]`; `include` is [`crate::include`]'s (spec p2/03).
//!
//! A query names fields by their API name and never reaches SQL as text: each name is looked
//! up in the definition and replaced by the field's column (C19a). Server-only fields are
//! unknown to queries (C15). Filter values are typed here, before any SQL (C12).

use std::collections::{BTreeMap, BTreeSet};

use core_catalogs::{Codec, StorageConfig, StorageType};
use core_model::Collection;
use serde_json::Value;
use uuid::Uuid;

use crate::error::QueryError;
use crate::operator::{ACCEPTED, Operator};
use crate::scope::ReadScope;

/// A field a query may name: a served field, or `id`.
#[derive(Clone, Debug, PartialEq)]
pub struct QueryField {
    /// The API name.
    pub name: String,
    /// The column (from the definition, never from the request).
    pub column: String,
    /// The storage type.
    pub storage: StorageType,
    /// The storage parameters.
    pub config: StorageConfig,
    /// The type as messages name it: the field-type key, `ID` for `id`.
    pub type_name: String,
    /// The entry's value codec, which narrows the operators (kn-dev spec ops/ui-portability Q2).
    pub codec: Option<Codec>,
    /// Which member of a `MONEY` field this name addresses (kn-dev spec p10/03 R27): the amount
    /// column in minor units, or the currency column; `None` for any other field.
    pub money: Option<MoneyPart>,
    /// The declared filter key of a `DEFINED_VALUES` field this name addresses (kn-dev spec
    /// p10/11 R34): `column` is the field's column, the key is read from its `values`.
    pub defined: Option<DefinedKey>,
}

/// A key of a `DEFINED_VALUES` field's `values` a query names (kn-dev spec p10/11 R34).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefinedKey {
    /// The item key.
    pub key: String,
    /// The cast of the expression, and of its index.
    pub cast: kn_db::KeyCast,
}

/// A member of a `MONEY` field a query names (kn-dev spec p10/03 R27).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoneyPart {
    /// `<f>.amount`: the minor-unit column (`bigint`).
    Amount,
    /// `<f>.currency`: the currency column (`char(3)`).
    Currency,
}

/// The field a query name addresses: the name with a `.amount` or `.currency` member of a `MONEY`
/// field cut off, else the name as sent. Visibility (hidden fields, a guest's readable set) is a
/// property of the field, so every check of it reads this name.
pub fn base_name<'a>(collection: &Collection, name: &'a str) -> &'a str {
    money_member(collection, name)
        .map(|(base, _)| base)
        .or_else(|| defined_member(collection, name).map(|(base, _, _)| base))
        .unwrap_or(name)
}

/// `<field>.<key>` where `field` is a `DEFINED_VALUES` field that declares `key` a filter key
/// (kn-dev spec p10/11 R34): the field, the key and its declared storage and cast.
fn defined_member<'a>(collection: &Collection, name: &'a str) -> Option<(&'a str, DefinedKey, StorageType)> {
    let (base, key) = name.rsplit_once('.')?;
    let field = collection.field(base).filter(|f| f.entry.is_defined_values())?;
    let config =
        core_metadata::defined::parse_config(field.spec.type_config.clone().map(Value::Object).as_ref()).ok()?;
    let (_, type_key) = config.filter_keys.iter().find(|(k, _)| k == key)?;
    let (storage, cast) = core_metadata::defined::key_storage(type_key)?;
    Some((
        base,
        DefinedKey {
            key: key.to_owned(),
            cast,
        },
        storage,
    ))
}

fn money_member<'a>(collection: &Collection, name: &'a str) -> Option<(&'a str, MoneyPart)> {
    let (base, part) = name.rsplit_once('.')?;
    let part = match part {
        "amount" => MoneyPart::Amount,
        "currency" => MoneyPart::Currency,
        _ => return None,
    };
    collection
        .field(base)
        .is_some_and(|f| f.storage() == StorageType::Money)
        .then_some((base, part))
}

/// Whether a sparse projection may name this served logical field, including formulas.
pub fn served_field(collection: &Collection, name: &str) -> bool {
    name == "id" || collection.field(name).is_some_and(|field| !field.spec.server_only)
}

/// The refusal of a query naming `name`: an encrypted field is named as one, and any other field
/// `query_field` left out answers `unknown`, so a secret reads as a field that does not exist
/// (spec p2/21 R8).
pub fn refused_field(collection: &Collection, parameter: &str, name: &str, unknown: String) -> QueryError {
    let encrypted = collection
        .field(name)
        .is_some_and(|field| field.spec.encrypted && !field.spec.server_only);
    let detail = if encrypted {
        format!("Field '{name}' is encrypted and cannot be queried")
    } else {
        unknown
    };
    QueryError::new(parameter, detail).at(name)
}

/// The physical fields a filter, sort or aggregate may name; computed output has no SQL column,
/// and an encrypted one holds ciphertext (spec p2/21 R8). This is the one chokepoint, so a row
/// condition cannot name one either.
pub fn query_field(collection: &Collection, name: &str) -> Option<QueryField> {
    if name == "id" {
        return Some(QueryField {
            name: "id".into(),
            column: "id".into(),
            storage: StorageType::Uuid,
            config: StorageConfig::default(),
            type_name: "ID".into(),
            codec: None,
            money: None,
            defined: None,
        });
    }
    if let Some((base, part)) = money_member(collection, name) {
        let field = collection
            .field(base)
            .filter(|f| !f.spec.server_only && !f.entry.computed && !f.spec.encrypted)?;
        // Spec p10/03 R27: one chokepoint resolves the two members to the two columns, never from
        // the request text.
        let (column, storage, type_name) = match part {
            MoneyPart::Amount => (field.column.clone(), StorageType::Integer, "MONEY"),
            MoneyPart::Currency => (format!("{}_currency", field.column), StorageType::String, "MONEY"),
        };
        return Some(QueryField {
            name: name.to_owned(),
            column,
            storage,
            config: StorageConfig::default(),
            type_name: type_name.into(),
            codec: None,
            money: Some(part),
            defined: None,
        });
    }
    if let Some((base, key, storage)) = defined_member(collection, name) {
        let field = collection
            .field(base)
            .filter(|f| !f.spec.server_only && !f.entry.computed && !f.spec.encrypted)?;
        return Some(QueryField {
            name: name.to_owned(),
            column: field.column.clone(),
            storage,
            config: StorageConfig::default(),
            type_name: "DEFINED_VALUES".into(),
            codec: None,
            money: None,
            defined: Some(key),
        });
    }
    let field = collection
        .field(name)
        .filter(|f| !f.spec.server_only && !f.entry.computed && !f.spec.encrypted)?;
    Some(QueryField {
        name: field.name().to_owned(),
        column: field.column.clone(),
        storage: field.storage(),
        config: field.config(),
        type_name: field.spec.type_key.clone(),
        codec: field.entry.codec,
        money: None,
        defined: None,
    })
}

/// A filter value, typed for its column.
#[derive(Clone, Debug, PartialEq)]
pub enum Typed {
    /// Text (`STRING`, `TEXT`), as sent.
    Text(String),
    /// An integer.
    Integer(i64),
    /// A float.
    Float(f64),
    /// A decimal, as its checked text (bound as `numeric`, so no precision is lost).
    Decimal(String),
    /// A boolean.
    Boolean(bool),
    /// A date, `YYYY-MM-DD`.
    Date(String),
    /// An instant, RFC 3339 in UTC.
    Instant(String),
    /// An id.
    Uuid(Uuid),
    /// The text a `JSON` column is compared as.
    Json(String),
}

/// One filter condition; the conditions of a query are ANDed (R13).
#[derive(Clone, Debug, PartialEq)]
pub enum Condition {
    /// `field <op> value` for every operator but `in` and `isnull`.
    Compare {
        /// The field.
        field: QueryField,
        /// The operator.
        op: Operator,
        /// The value.
        value: Typed,
    },
    /// Native many-string comparison; values remain ordered for equality.
    Array {
        /// The field.
        field: QueryField,
        /// One of the many-string operators.
        op: Operator,
        /// Exact string operands.
        values: Vec<String>,
    },
    /// `field IN (values)`; never empty.
    In {
        /// The field.
        field: QueryField,
        /// The values.
        values: Vec<Typed>,
    },
    /// `field IS NULL` (`true`) or `IS NOT NULL`.
    IsNull {
        /// The field.
        field: QueryField,
        /// Whether null matches.
        null: bool,
    },
    /// Matches no row: `eq` with a value that is no id on `id` or a reference, or an `in` list
    /// left empty by dropping such values (R17, finding 5).
    Nothing,
    /// Any of the conditions holds. The access stage's disjunctions only, never parsed from a
    /// query: owner scope or a pending approver (kn-dev spec p3/11 C14), an approval row's
    /// participants (C13). Never empty.
    Any(Vec<Condition>),
    /// The row is a record of `collection` (a user collection's name, its natural key) with a
    /// `PENDING` approval request of `tenant` that has a `PENDING` assignment of `approver`
    /// (kn-dev spec p3/11 C14). The access stage's only. In memory, `pending` decides it: the
    /// approver's pending records of the collection, when loaded; without them no image can, and
    /// the caller re-reads (realtime).
    PendingApprover {
        /// The tenant.
        tenant: Uuid,
        /// The collection's name.
        collection: String,
        /// The approver.
        approver: Uuid,
        /// The approver's pending records of `collection`, when loaded.
        pending: Option<std::sync::Arc<BTreeSet<Uuid>>>,
    },
    /// `ancestorsOf` or `descendantOf` on a hierarchical self lookup (kn-dev spec p2/42 R11, R13):
    /// one recursive walk, matching no row until the read path binds it
    /// ([`crate::hierarchy::bind`]).
    Hierarchy(crate::hierarchy::Walk),
    /// The row is an `approval-requests` row of `tenant` with an assignment of `approver`, of any
    /// step and status (kn-dev spec p3/11 C13). The access stage's only; no image decides it.
    Assigned {
        /// The tenant.
        tenant: Uuid,
        /// The approver.
        approver: Uuid,
    },
    /// The row sits in a binding's reach (kn-dev spec p9/03 R20): the access stage's only, on a
    /// `node` collection, for a binding below the root. A root binding carries none.
    Reach(Reach),
    /// The row (an `org_node`) is `node` or below it in `tenant`'s tree: `id IN (SELECT
    /// c.descendant_id FROM public.org_node_closure c …)` (kn-dev spec p9/07 R10). The access
    /// stage's only, for a node admin; no image decides it.
    Subtree {
        /// The tenant.
        tenant: Uuid,
        /// The bound node.
        node: Uuid,
    },
    /// The row (a `platform_user`) holds an assignment at `node` or below it in `tenant`'s tree:
    /// `EXISTS (SELECT 1 FROM org_assignment a WHERE a.tenant_id = <tenant> AND a.user_id = "t"."id"
    /// AND a.org_node_id IN (<the closure of node>))` (kn-dev spec p9/07 R16, the directory). It
    /// carries the reach condition itself, so it isolates without RLS. The access stage's only; no
    /// image decides it.
    Directory {
        /// The tenant.
        tenant: Uuid,
        /// The bound node.
        node: Uuid,
    },
    /// The row of a `sharing` collection is the caller's, or a share names them, or it has no
    /// owner (kn-dev spec p11/02 R8). The access stage's only. An image decides the owner's half;
    /// a share is never on it, so the rest is undecidable there and the caller re-reads.
    Shared(Shared),
    /// The row's stored uuid `column` is `id` (kn-dev spec p9/07 R14: a caller's own
    /// assignments, visible at every node). The access stage's only.
    Column {
        /// The column.
        column: String,
        /// The value.
        id: Uuid,
    },
}

/// Who asks for a row of a `sharing` collection (kn-dev spec p11/02 R8).
#[derive(Clone, Debug, PartialEq)]
pub struct Shared {
    /// The tenant.
    pub tenant: Uuid,
    /// The user.
    pub user: Uuid,
    /// The profile of the assignment they work in.
    pub profile: Option<Uuid>,
    /// The node they are bound to; `None` for a caller an org node share never reaches.
    pub node: Option<Uuid>,
    /// Whether a row with no owner is theirs to open.
    pub ownerless: bool,
    /// The owner's column and the shares'.
    pub sharing: std::sync::Arc<core_model::Sharing>,
}

/// A non-root binding's reach as a row condition (kn-dev spec p9/03 R20, spike 00 A1, A2).
#[derive(Clone, Debug, PartialEq)]
pub enum Reach {
    /// At most `org-tree.reach-array-max` nodes, read in the request's transaction:
    /// `org_node_id = ANY($ids)`.
    Nodes(std::sync::Arc<[Uuid]>),
    /// More: the closure subquery of the binding's node, with `up` its ancestors too.
    Subtree {
        /// The tenant.
        tenant: Uuid,
        /// The bound node.
        node: Uuid,
        /// `down-and-up`.
        up: bool,
        /// The bound assignment whose live extra nodes' subtrees join the reach (kn-dev spec
        /// p10/10 R15); `None` when it has none.
        assignment: Option<Uuid>,
    },
}

/// The machine values of `name`'s options in option order, retired ones included (kn-dev spec p8/36
/// R41); empty for a field that is not a single-valued picklist. The resolved definition holds a
/// global list's options, so a dependent or global picklist uses its own list's order.
pub fn option_order(collection: &Collection, name: &str) -> Vec<String> {
    collection
        .field(name)
        .filter(|field| field.spec.type_key == "PICKLIST")
        .and_then(|field| field.spec.picklist.as_ref()?.get("values")?.as_array())
        .into_iter()
        .flatten()
        .filter_map(|option| option.get("value")?.as_str().map(str::to_owned))
        .collect()
}

/// A resolved to-one sort target, read through its own tenant and row scope.
#[derive(Clone, Debug, PartialEq)]
pub struct RelatedSort {
    /// The foreign key column on the primary table.
    pub foreign_key: String,
    /// The related table, resolved in the request's tenant transaction.
    pub source: crate::sql::Source,
    /// The authorization conditions for related rows.
    pub conditions: Vec<Condition>,
    /// The related field to sort by.
    pub field: QueryField,
    /// The related field's options, as [`SortKey::options`].
    pub options: Vec<String>,
}

/// A sort key.
#[derive(Clone, Debug, PartialEq)]
pub struct SortKey {
    /// The field.
    pub field: QueryField,
    /// Descending.
    pub descending: bool,
    /// The related read, when this key names a to-one field.
    pub related: Option<RelatedSort>,
    /// A `PICKLIST` field's machine values in option order (kn-dev spec p8/36 R41): the key orders
    /// by the option's position, then by value. Empty for any other field.
    pub options: Vec<String>,
}

/// A parsed list query (the page is [`crate::pagination::Page`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListQuery {
    /// The conditions, ANDed.
    pub filters: Vec<Condition>,
    /// The sort keys as sent; empty means the default order (R11).
    pub sort: Vec<SortKey>,
    /// The sparse fieldset, when one applies (R18, C16).
    pub fields: Option<BTreeSet<String>>,
    /// `page[number]` as sent (the last value).
    pub page_number: Option<String>,
    /// `page[size]` as sent (the last value).
    pub page_size: Option<String>,
    /// `page[after]` as sent (the last value): a cursor page (kn-dev spec ops/db-query-load C1).
    pub page_after: Option<String>,
}

fn split_list(value: &str) -> impl Iterator<Item = &str> {
    value.split(',').map(str::trim).filter(|s| !s.is_empty())
}

/// The sparse fieldset of a request on `collection` (R18, C16; spec p2/40 rule 9):
/// `fields[<collection>]`; a bracket naming another type is ignored (no other type is served).
/// Plain `fields` never reaches here: kn-jsonapi's admission refuses it (A6). A name the
/// collection does not serve is `400`. A field keeps its companions (spec p2/05 C5).
pub fn sparse_fields(
    params: &[(String, String)],
    collection: &Collection,
) -> Result<Option<BTreeSet<String>>, QueryError> {
    let typed = format!("fields[{}]", collection.name());
    let chosen = params.iter().rev().find(|(k, _)| *k == typed);
    let Some((parameter, value)) = chosen else {
        return Ok(None);
    };
    let mut names = BTreeSet::new();
    for name in split_list(value) {
        // Spec p2/03: a fieldset may name a to-many relationship.
        if !served_field(collection, name) && collection.to_many(name).is_none() {
            return Err(QueryError::new(
                parameter,
                format!("Requested field does not exist in collection '{}'", collection.name()),
            )
            .at(name));
        }
        names.insert(name.to_owned());
        // Spec p2/05 C5: a field brings its companions; a companion named alone comes alone.
        names.extend(collection.companions_of(name).map(|c| c.name().to_owned()));
    }
    Ok(Some(names))
}

/// The checks of a `GET` by id: the sparse fieldset (C16); `include` is spec p2/03's
/// ([`crate::include`]).
pub fn get_params(
    params: &[(String, String)],
    collection: &Collection,
) -> Result<Option<BTreeSet<String>>, QueryError> {
    sparse_fields(params, collection)
}

/// The names and directions from the last sort parameter, in order.
pub fn sort_entries(params: &[(String, String)]) -> impl Iterator<Item = (&str, bool)> {
    params
        .iter()
        .rev()
        .find(|(key, _)| key == "sort")
        .into_iter()
        .flat_map(|(_, value)| split_list(value))
        .map(|entry| match entry.strip_prefix('-') {
            Some(name) => (name.trim(), true),
            None => (entry.strip_prefix('+').unwrap_or(entry).trim(), false),
        })
}

fn sort_keys(
    params: &[(String, String)],
    collection: &Collection,
    related_sorts: &BTreeMap<String, RelatedSort>,
) -> Result<Vec<SortKey>, QueryError> {
    let mut keys = Vec::new();
    for (name, descending) in sort_entries(params) {
        if let Some(related) = related_sorts.get(name) {
            keys.push(SortKey {
                field: related.field.clone(),
                descending,
                related: Some(related.clone()),
                options: related.options.clone(),
            });
            continue;
        }
        let field = query_field(collection, name).ok_or_else(|| {
            refused_field(
                collection,
                "sort",
                name,
                format!("Sort field does not exist in collection '{}'", collection.name()),
            )
        })?;
        if field.config.many {
            return Err(QueryError::new("sort", "A many-valued field cannot be sorted").at(name));
        }
        // Kn-dev spec p10/03 R27: a money field orders by currency code, then minor units (a
        // stable order that never mixes currencies); its amount alone needs a closed currency.
        if field.storage == StorageType::Money {
            for member in ["currency", "amount"] {
                let field = query_field(collection, &format!("{name}.{member}"))
                    .ok_or_else(|| QueryError::new("sort", "A MONEY field cannot be sorted").at(name))?;
                keys.push(SortKey {
                    field,
                    descending,
                    related: None,
                    options: Vec::new(),
                });
            }
            continue;
        }
        if field.money == Some(MoneyPart::Amount) {
            let base = base_name(collection, name);
            let closed = collection
                .field(base)
                .is_some_and(|f| closed_currency(f, &request_pins(params, collection)).is_some());
            if !closed {
                return Err(currency_open("sort", base));
            }
        }
        // Kn-dev spec p9/03 R16.
        if field.name == core_model::tree::ORG_NODE_FIELD {
            return Err(QueryError::new("sort", "orgNode cannot be sorted").at(name));
        }
        let options = option_order(collection, &field.name);
        keys.push(SortKey {
            field,
            descending,
            related: None,
            options,
        });
    }
    Ok(keys)
}

/// `filter[<field>]` or `filter[<field>][<op>]`: the field and the operator as sent (`""` for
/// `filter[f][]`, `None` for the `eq` shorthand). `None` when the key is malformed.
fn filter_key(key: &str) -> Option<(&str, Option<&str>)> {
    let rest = key.strip_prefix("filter[")?;
    let (field, rest) = rest.split_once(']')?;
    if field.is_empty() || field.contains('[') {
        return None;
    }
    if rest.is_empty() {
        return Some((field, None));
    }
    let op = rest.strip_prefix('[')?.strip_suffix(']')?;
    if op.contains('[') || op.contains(']') {
        return None;
    }
    Some((field, Some(op)))
}

/// What an id-typed filter value must look like (kn-dev spec p10/09 R16, R23).
enum IdRule {
    /// A plain `UUID` field (R16), or a collection with no prefix in the table: a bare UUID.
    Bare,
    /// The wire id of this prefix: `id`, and a reference to a collection of known prefix.
    Wire(kn_wire_id::Prefix),
    /// A polymorphic reference: a wire id of any collection's prefix.
    Any,
}

impl IdRule {
    fn of(collection: &Collection, field: &QueryField) -> Self {
        if field.name == "id" {
            return collection
                .prefixes
                .prefix_of(collection.name())
                .map_or(Self::Bare, Self::Wire);
        }
        match collection.field(&field.name) {
            Some(real) if field.storage == StorageType::Reference => match real.target() {
                Some(target) => collection.prefixes.prefix_of(target).map_or(Self::Bare, Self::Wire),
                None => Self::Any,
            },
            _ => Self::Bare,
        }
    }

    /// The value as the stored id: `Ok(None)` when it is no id of a bare field, an error naming
    /// the reason and the expected prefix for a wire one.
    fn read(&self, field: &QueryField, parameter: &str, raw: &str) -> Result<Option<Typed>, QueryError> {
        match self {
            Self::Bare => Ok(typed(field, raw)),
            Self::Wire(expected) => kn_wire_id::decode_as(*expected, raw.trim())
                .map(|id| Some(Typed::Uuid(id)))
                .map_err(|error| {
                    QueryError::new(
                        parameter,
                        format!(
                            "filter value for field '{}' must be an id of the form {expected}_…",
                            field.name
                        ),
                    )
                    .at(&field.name)
                    .bad_id(error.reason(), Some(expected.to_string()))
                }),
            Self::Any => kn_wire_id::decode(raw.trim())
                .map(|(_, id)| Some(Typed::Uuid(id)))
                .map_err(|error| {
                    QueryError::new(
                        parameter,
                        format!("filter value for field '{}' must be an id", field.name),
                    )
                    .at(&field.name)
                    .bad_id(error.reason(), None)
                }),
        }
    }
}

const MALFORMED: &str = "malformed filter parameter; expected filter[field][op]=value | filter[field]=value";

/// A filter value read as `field`'s type with today's coercion (spec p1/03 R12), after trimming
/// (text is taken as sent). `None` when it does not parse (C12).
pub(crate) fn typed(field: &QueryField, raw: &str) -> Option<Typed> {
    let storage = field.storage;
    let config = &field.config;
    let read = |raw: &str| -> Option<Value> {
        let coerced = storage.coerce(config, Value::String(raw.to_owned()));
        storage
            .accepts(config, &coerced)
            .then(|| storage.normalize(config, &coerced))
    };
    match storage {
        StorageType::String | StorageType::Text => Some(Typed::Text(raw.to_owned())),
        StorageType::Json => Some(Typed::Json(raw.to_owned())),
        StorageType::Integer => read(raw.trim())?.as_i64().map(Typed::Integer),
        StorageType::Float => read(raw.trim())?.as_f64().map(Typed::Float),
        StorageType::Decimal => {
            let raw = raw.trim();
            read(raw)?;
            Some(Typed::Decimal(raw.to_owned()))
        }
        StorageType::Boolean => read(raw.trim())?.as_bool().map(Typed::Boolean),
        StorageType::Date => read(raw.trim())?.as_str().map(|s| Typed::Date(s.to_owned())),
        StorageType::Datetime => read(raw.trim())?.as_str().map(|s| Typed::Instant(s.to_owned())),
        StorageType::Uuid | StorageType::Reference => Uuid::try_parse(raw.trim()).ok().map(Typed::Uuid),
        // Spec p10/03 R27 (`<f>.amount`, `<f>.currency`) is not built: no filter value types.
        StorageType::Vector | StorageType::Bytes | StorageType::Money => None,
    }
}

/// The form a value of `field` must take, for C12's message.
fn expected_form(field: &QueryField) -> &'static str {
    match field.storage {
        StorageType::Integer => "an integer",
        StorageType::Float | StorageType::Decimal => "a number",
        StorageType::Boolean => "true or false",
        StorageType::Date => "a date (YYYY-MM-DD)",
        StorageType::Datetime => "a date-time (RFC 3339) or a date",
        _ => "a value of its type",
    }
}

fn wrong_value(parameter: &str, field: &QueryField) -> QueryError {
    QueryError::new(
        parameter,
        format!(
            "filter value for field '{}' must be {}",
            field.name,
            expected_form(field)
        ),
    )
    .at(&field.name)
}

/// `true`, `false`, `1` or `0`, in any case, trimmed (C13).
fn isnull_value(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

/// One `filter[…]` group: every value sent for one (field, operator), in order.
struct Group<'p> {
    parameter: &'p str,
    field: &'p str,
    op: Operator,
    values: Vec<&'p str>,
}

fn condition(
    group: &Group<'_>,
    collection: &Collection,
    in_max: usize,
    pins: &BTreeMap<String, String>,
) -> Result<Condition, QueryError> {
    let parameter = group.parameter;
    let field = query_field(collection, group.field).ok_or_else(|| {
        refused_field(
            collection,
            parameter,
            group.field,
            format!("Filter field does not exist in collection '{}'", collection.name()),
        )
    })?;
    let op = group.op;
    if field.storage == StorageType::Money || field.money.is_some() {
        return money_condition(group, collection, field, in_max, pins);
    }
    // Kn-dev spec p9/03 R16: `orgNode` takes `eq`, `neq` and `in` only.
    if field.name == core_model::tree::ORG_NODE_FIELD && !matches!(op, Operator::Eq | Operator::Neq | Operator::In) {
        return Err(QueryError::new(
            parameter,
            format!("operator '{}' does not apply to orgNode", op.as_str()),
        )
        .at(&field.name));
    }
    if op.is_hierarchy() {
        return walk(group, collection, field);
    }
    // The shared scalar/many-string matrix is also published in collection metadata (p2/15).
    if !op.applies_to_field(field.storage, field.config.many, field.codec) {
        return Err(QueryError::new(
            parameter,
            format!(
                "operator '{}' does not apply to field '{}' of type {}",
                op.as_str(),
                field.name,
                field.type_name
            ),
        )
        .at(&field.name));
    }
    let is_id = matches!(field.storage, StorageType::Uuid | StorageType::Reference);
    let rule = IdRule::of(collection, &field);
    // Every operator but `in` keeps the last value of a repeated parameter (R15).
    let last = group.values.last().copied().unwrap_or_default();
    if field.config.many && op != Operator::IsNull {
        let values = if op == Operator::Contains {
            vec![last.to_owned()]
        } else {
            serde_json::from_str::<Vec<String>>(last)
                .map_err(|_| QueryError::new(parameter, "Expected a JSON string array").at(&field.name))?
        };
        return Ok(Condition::Array { field, op, values });
    }
    match op {
        Operator::IsNull => {
            let null = isnull_value(last)
                .ok_or_else(|| QueryError::new(parameter, "isnull takes true, false, 1 or 0").at(&field.name))?;
            Ok(Condition::IsNull { field, null })
        }
        Operator::In => {
            if group.values.iter().all(|v| v.is_empty()) {
                return Err(QueryError::new(parameter, "'in' filter requires at least one value").at(&field.name));
            }
            let mut seen = BTreeSet::new();
            let raw: Vec<&str> = group
                .values
                .iter()
                .flat_map(|v| split_list(v))
                .filter(|v| seen.insert(*v))
                .collect();
            if raw.is_empty() {
                return Err(
                    QueryError::new(parameter, "'in' filter requires at least one non-blank value").at(&field.name),
                );
            }
            if raw.len() > in_max {
                return Err(QueryError::new(
                    parameter,
                    format!("'in' filter accepts at most {in_max} values, got {}", raw.len()),
                )
                .at(&field.name));
            }
            let mut values = Vec::with_capacity(raw.len());
            for value in raw {
                if let Some(v) = rule.read(&field, parameter, value)? {
                    values.push(v);
                } else if !is_id {
                    return Err(wrong_value(parameter, &field));
                }
                // A bare-UUID field's value that is no id matches no row (finding 5).
            }
            if values.is_empty() {
                Ok(Condition::Nothing)
            } else {
                Ok(Condition::In { field, values })
            }
        }
        _ => match rule.read(&field, parameter, last)? {
            Some(value) => Ok(Condition::Compare { field, op, value }),
            None if is_id && op == Operator::Eq => Ok(Condition::Nothing),
            // `neq` with a value that is no id: every row that has a value (finding 5).
            None if is_id && op == Operator::Neq => Ok(Condition::IsNull { field, null: false }),
            None => Err(wrong_value(parameter, &field)),
        },
    }
}

/// The currencies a request pins (kn-dev spec p10/03 R25): `filter[<f>.currency][eq]=<code>`, by
/// the field's name.
fn currency_pins(groups: &[Group<'_>], collection: &Collection) -> BTreeMap<String, String> {
    groups
        .iter()
        .filter(|g| g.op == Operator::Eq)
        .filter_map(|g| {
            let (base, part) = money_member(collection, g.field)?;
            (part == MoneyPart::Currency).then(|| {
                (
                    base.to_owned(),
                    g.values.last().copied().unwrap_or_default().trim().to_owned(),
                )
            })
        })
        .collect()
}

/// [`currency_pins`] of the raw parameters, for a sort that has no filter groups.
pub fn request_pins(params: &[(String, String)], collection: &Collection) -> BTreeMap<String, String> {
    params
        .iter()
        .filter_map(|(key, value)| {
            let (field, op) = filter_key(key)?;
            if !matches!(op, None | Some("eq")) {
                return None;
            }
            let (base, part) = money_member(collection, field)?;
            (part == MoneyPart::Currency).then(|| (base.to_owned(), value.trim().to_owned()))
        })
        .collect()
}

/// The currency an amount of `field` is read in (kn-dev spec p10/03 R25): the fixed code, or the
/// one the request pins. `None` is an open field: `moneyCurrencyOpen`.
pub fn closed_currency(field: &core_model::Field, pins: &BTreeMap<String, String>) -> Option<String> {
    match field.spec.money.as_ref().map(|m| &m.currency) {
        Some(core_model::MoneyCurrency::Fixed { code }) => Some(code.clone()),
        _ => pins.get(field.name()).cloned(),
    }
}

/// The refusal of an amount operation on a field that is not currency-closed (R25).
pub fn currency_open(parameter: &str, name: &str) -> QueryError {
    QueryError::new(
        parameter,
        format!(
            "'{name}' holds amounts in more than one currency. Make the request currency-closed: \
             filter[{name}.currency][eq]=<code>, group by {name}.currency, or use a field fixed to one currency"
        ),
    )
    .at(name)
    .coded("moneyCurrencyOpen")
}

/// A filter on a `MONEY` field (kn-dev spec p10/03 R27): `<f>.currency` takes `eq`, `neq`, `in`
/// and `isnull`; `<f>.amount` takes the comparisons too, in minor units, in a currency-closed
/// request; `<f>` alone takes `isnull`.
fn money_condition(
    group: &Group<'_>,
    collection: &Collection,
    field: QueryField,
    in_max: usize,
    pins: &BTreeMap<String, String>,
) -> Result<Condition, QueryError> {
    let parameter = group.parameter;
    let op = group.op;
    let last = group.values.last().copied().unwrap_or_default();
    if op == Operator::IsNull {
        let null = isnull_value(last)
            .ok_or_else(|| QueryError::new(parameter, "isnull takes true, false, 1 or 0").at(&field.name))?;
        return Ok(Condition::IsNull { field, null });
    }
    let Some(part) = field.money else {
        return Err(QueryError::new(
            parameter,
            format!(
                "'{0}' is a MONEY field: filter {0}.amount or {0}.currency (isnull takes the whole field)",
                field.name
            ),
        )
        .at(&field.name));
    };
    let comparison = matches!(op, Operator::Gt | Operator::Gte | Operator::Lt | Operator::Lte);
    let allowed = match part {
        MoneyPart::Currency => matches!(op, Operator::Eq | Operator::Neq | Operator::In),
        MoneyPart::Amount => comparison || matches!(op, Operator::Eq | Operator::Neq | Operator::In),
    };
    if !allowed {
        return Err(QueryError::new(
            parameter,
            format!("operator '{}' does not apply to field '{}'", op.as_str(), field.name),
        )
        .at(&field.name));
    }
    let base = base_name(collection, &field.name);
    let source = collection
        .field(base)
        .ok_or_else(|| QueryError::new(parameter, "unknown MONEY field"))?;
    let read = |raw: &str| -> Result<Typed, QueryError> {
        match part {
            MoneyPart::Currency => {
                let code = raw.trim();
                if code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase()) {
                    Ok(Typed::Text(code.to_owned()))
                } else {
                    Err(wrong_value(parameter, &field))
                }
            }
            MoneyPart::Amount => {
                let code = closed_currency(source, pins).ok_or_else(|| currency_open(parameter, base))?;
                let exponent = source.currency_table().exponent(&code).ok_or_else(|| {
                    QueryError::new(parameter, format!("{code} is not a known currency")).at(&field.name)
                })?;
                core_catalogs::money::parse_amount(raw.trim(), exponent)
                    .map(Typed::Integer)
                    .map_err(|_| {
                        QueryError::new(
                            parameter,
                            format!(
                                "filter value for field '{}' must be an amount with at most {exponent} digits after the point; it is never rounded",
                                field.name
                            ),
                        )
                        .at(&field.name)
                    })
            }
        }
    };
    if op == Operator::In {
        let raw: Vec<&str> = group.values.iter().flat_map(|v| split_list(v)).collect();
        if raw.is_empty() {
            return Err(
                QueryError::new(parameter, "'in' filter requires at least one non-blank value").at(&field.name),
            );
        }
        if raw.len() > in_max {
            return Err(QueryError::new(
                parameter,
                format!("'in' filter accepts at most {in_max} values, got {}", raw.len()),
            )
            .at(&field.name));
        }
        let values = raw.into_iter().map(read).collect::<Result<Vec<_>, _>>()?;
        return Ok(Condition::In { field, values });
    }
    Ok(Condition::Compare {
        value: read(last)?,
        field,
        op,
    })
}

/// Whether `name` is a `LOOKUP` of `collection` on `collection` itself, marked `hierarchical`
/// (kn-dev spec p2/42 R12, C4).
pub fn hierarchical(collection: &Collection, name: &str) -> bool {
    collection.field(name).is_some_and(|field| {
        field.spec.hierarchical
            && field.spec.type_key == "LOOKUP"
            && field
                .spec
                .reference
                .as_ref()
                .and_then(|reference| reference.collection.as_deref())
                == Some(collection.name())
    })
}

/// An `ancestorsOf` or `descendantOf` group (kn-dev spec p2/42 R11–R13): only on a hierarchical
/// self lookup, else R12's refusal in the matrix's own words. The last value is the start; a
/// value that is no id matches no row (finding 5).
fn walk(group: &Group<'_>, collection: &Collection, field: QueryField) -> Result<Condition, QueryError> {
    use crate::hierarchy::{Direction, Walk};
    let op = group.op;
    if !hierarchical(collection, &field.name) {
        return Err(QueryError::new(
            group.parameter,
            format!(
                "operator '{}' does not apply to field '{}' of type {}",
                op.as_str(),
                field.name,
                field.type_name
            ),
        )
        .at(&field.name));
    }
    let last = group.values.last().copied().unwrap_or_default();
    // Kn-dev spec p10/09 R23: the start is a wire id of the field's own collection.
    let start = match collection.prefixes.stored_or_bare(collection.name(), last.trim()) {
        Ok(start) => start,
        Err(core_model::IdProblem::NoPrefix) => return Ok(Condition::Nothing),
        Err(problem) => {
            return Err(
                QueryError::new(group.parameter, "filter value must be an id of the field's collection")
                    .at(&field.name)
                    .bad_id(problem.reason(), problem.expected().map(|p| p.to_string())),
            );
        }
    };
    let direction = if op == Operator::AncestorsOf {
        Direction::Ancestors
    } else {
        Direction::Descendants
    };
    Ok(Condition::Hierarchy(Walk {
        field,
        direction,
        start,
        bound: None,
    }))
}

/// The `filter[…]` conditions of a request (R13–R17), as the list reads them: the aggregate's
/// filters too (spec p2/03).
pub fn filters(
    params: &[(String, String)],
    collection: &Collection,
    in_max: usize,
) -> Result<Vec<Condition>, QueryError> {
    let mut groups: Vec<Group<'_>> = Vec::new();
    let mut index: BTreeMap<(&str, Operator), usize> = BTreeMap::new();
    for (key, value) in params {
        if key != "filter" && !key.starts_with("filter[") {
            continue;
        }
        let (field, op) = filter_key(key).ok_or_else(|| QueryError::new(key, MALFORMED))?;
        let op = match op {
            None => Operator::Eq,
            Some("") => {
                return Err(QueryError::new(
                    key,
                    format!("filter operator is required; accepted: {ACCEPTED}"),
                ));
            }
            Some(name) => Operator::parse(name).ok_or_else(|| {
                QueryError::new(key, format!("unknown filter operator '{name}'; accepted: {ACCEPTED}"))
            })?,
        };
        match index.get(&(field, op)) {
            Some(&i) => {
                groups[i].values.push(value);
                groups[i].parameter = key;
            }
            None => {
                index.insert((field, op), groups.len());
                groups.push(Group {
                    parameter: key,
                    field,
                    op,
                    values: vec![value],
                });
            }
        }
    }
    let pins = currency_pins(&groups, collection);
    groups.iter().map(|g| condition(g, collection, in_max, &pins)).collect()
}

/// Step 3 of a read (spec p2/24 §7): the sent parameters that name a field `scope` hides, one
/// `403` each, sorted. It runs before the grammar, because a typed value error on a hidden field
/// would disclose its type. `names` lists the query's other naming parameters (`sort`, `groupBy`,
/// a measure) with the names each sends. A filter key of the wrong shape needs no definition,
/// so it stays the `400` it was.
pub fn hidden_names(
    params: &[(String, String)],
    collection: &Collection,
    scope: &ReadScope,
    naming: &[&str],
) -> Result<Vec<QueryError>, QueryError> {
    let mut hidden = BTreeSet::new();
    for (key, value) in params {
        if key == "filter" || key.starts_with("filter[") {
            let (field, _) = filter_key(key).ok_or_else(|| QueryError::new(key, MALFORMED))?;
            if scope.hides(collection, base_name(collection, field)) || denies_key(scope, collection, field) {
                hidden.insert(key.clone());
            }
        } else if naming.contains(&key.as_str()) {
            let name = |name: &str| name.strip_prefix('-').unwrap_or(name).to_owned();
            if split_list(value).any(|sent| {
                scope.hides(collection, base_name(collection, &name(sent)))
                    || denies_key(scope, collection, &name(sent))
            }) {
                hidden.insert(key.clone());
            }
        }
    }
    Ok(hidden
        .into_iter()
        .map(|parameter| QueryError::hidden(&parameter, collection.name()))
        .collect())
}

/// Whether `name` is a declared key of a `DEFINED_VALUES` field that `scope` may not read (kn-dev
/// spec p10/11 R25, R34): a filter or a sort on it would tell the caller what it holds.
pub fn denies_key(scope: &ReadScope, collection: &Collection, name: &str) -> bool {
    defined_member(collection, name)
        .is_some_and(|(base, key, _)| scope.denied_keys(base).is_some_and(|denied| denied.contains(&key.key)))
}

/// Whether every name of the list `value` is one a guest may read of `collection`.
pub fn guest_reads_all(collection: &Collection, scope: &ReadScope, value: &str) -> bool {
    split_list(value).all(|name| guest_reads(collection, scope, name))
}

fn guest_reads(collection: &Collection, scope: &ReadScope, name: &str) -> bool {
    let name = base_name(collection, name);
    let served = served_field(collection, name) || collection.to_many(name).is_some();
    served && scope.admits_field(name)
}

/// Step 3 of a guest's read (spec p2/25 → Guest answers): every parameter that sends a name outside
/// the readable set of `collection`, hidden and absent alike, one error each, sorted. `naming`
/// lists the query's naming parameters beside `filter` and this type's `fields[...]`. The grammar
/// runs only when this is empty, so a value's typing cannot show a hidden field's type.
pub fn guest_names(
    params: &[(String, String)],
    collection: &Collection,
    scope: &ReadScope,
    naming: &[&str],
) -> Vec<QueryError> {
    let own_fields = format!("fields[{}]", collection.name());
    let mut refused = BTreeSet::new();
    for (key, value) in params {
        let readable = if key == "filter" || key.starts_with("filter[") {
            filter_key(key).is_some_and(|(field, _)| guest_reads(collection, scope, field))
        } else if naming.contains(&key.as_str()) {
            split_list(value).all(|sent| guest_reads(collection, scope, sent.strip_prefix('-').unwrap_or(sent)))
        } else if *key == own_fields {
            guest_reads_all(collection, scope, value)
        } else {
            true
        };
        if !readable {
            refused.insert(key.clone());
        }
    }
    refused
        .into_iter()
        .map(|parameter| QueryError::guest_name(&parameter))
        .collect()
}

/// Parses a list request's parameters (decoded, in order, repeats kept) for `collection`.
/// `in_max` is `query.filter.in-max-values` (C18).
pub fn parse(params: &[(String, String)], collection: &Collection, in_max: usize) -> Result<ListQuery, QueryError> {
    parse_with_related_sorts(params, collection, in_max, &BTreeMap::new())
}

/// Parses a list with the to-one sort targets already resolved and authorized by the caller.
pub fn parse_with_related_sorts(
    params: &[(String, String)],
    collection: &Collection,
    in_max: usize,
    related_sorts: &BTreeMap<String, RelatedSort>,
) -> Result<ListQuery, QueryError> {
    let fields = sparse_fields(params, collection)?;
    let sort = sort_keys(params, collection, related_sorts)?;
    let filters = filters(params, collection, in_max)?;
    let last = |name: &str| params.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    Ok(ListQuery {
        filters,
        sort,
        fields,
        page_number: last("page[number]"),
        page_size: last("page[size]"),
        page_after: last("page[after]"),
    })
}

#[cfg(test)]
mod tests;
