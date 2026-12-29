//! Paths through relationships in formulas (kn-dev spec p8/40 §2 H): `account.region` in a
//! formula field, a validation rule or a derivation reads a field of the record a reference
//! points to.
//!
//! - [`Paths`] is the engine's catalog for one owner collection: it walks a path over the
//!   collections a [`TargetSource`] answers and gives the end field's type, or why the path does
//!   not stand (R43).
//! - A **save** resolves every path ([`Related::strict`]) against the definitions of its own
//!   transaction ([`for_save`]) or a config plan's end state. A **stored** formula compiles
//!   whatever its targets are: a path that does not resolve is an untyped null, so a pod whose
//!   registry has not caught up keeps serving the collection. What a caller may read is never
//!   decided here: core-authz closes the formula over every collection of the path (R46), and
//!   the reader of the rows (core-api) asks each target's read scope (R47).
//! - The engine reads nothing: whoever evaluates puts each path's value in the record under the
//!   path's own text (`"account.region"`) first (R45).

mod guard;
mod read;

pub use guard::bind;
pub use read::{Unread, WriteReads};

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use core_catalogs::Relationship;
use core_formula::{Diagnostic, Engine, FieldSchema, FieldType, Limits, Refusal, RelatedCatalog, ValueType};
use core_model::{Classification, Collection, Field, SystemCollectionRegistry};
use core_storage::definition::{self, UserCollection};
use serde_json::{Map, Value, json};

use crate::definitions::tenant_tx;
use crate::error::WriteError;
use crate::formulas::CollectionFormulas;
use crate::lookups::HostData;
use crate::store::{Record, Tx};

/// `formulas.related.max-depth`: relationships one path follows (R44).
pub const MAX_DEPTH: &str = "formulas.related.max-depth";
/// `formulas.related.max-paths`: distinct relationship paths of one collection's formula fields,
/// and of its validation rules.
pub const MAX_PATHS: &str = "formulas.related.max-paths";
/// `formulas.related.timeout-ms`: the reads of one response.
pub const TIMEOUT_MS: &str = "formulas.related.timeout-ms";
/// The deepest path any setting admits.
pub const HARD_DEPTH: usize = 3;

/// The runtime error of a target the caller cannot read, or that is gone (R47).
pub const NOT_READABLE: &str = "RELATED_NOT_READABLE";
/// The runtime error of reads past [`TIMEOUT_MS`] (R45).
pub const TIMEOUT: &str = "RELATED_TIMEOUT";
/// The save refusal of a path past a limit (R44).
pub const LIMIT: &str = "RELATED_LIMIT";

/// Whether `name`, a reference of an expression, is a path.
pub fn is_path(name: &str) -> bool {
    name.contains('.')
}

/// The relationships `path` follows, outermost first, as paths: `a.b.c` is `a`, `a.b`.
pub fn relationships(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('.').map(move |(at, _)| &path[..at])
}

/// The limits of R44.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelatedLimits {
    /// Relationships of one path.
    pub max_depth: usize,
    /// Distinct relationship paths of a collection's formula fields, and of its rules.
    pub max_paths: usize,
    /// The reads of one response or write.
    pub timeout: Duration,
}

impl Default for RelatedLimits {
    fn default() -> Self {
        Self {
            max_depth: 2,
            max_paths: 10,
            timeout: Duration::from_millis(2000),
        }
    }
}

impl RelatedLimits {
    /// The limits of a settings view, the seeded defaults where unset.
    pub fn of(view: &kn_settings::View) -> Self {
        let defaults = Self::default();
        let size = |key: &str, default: usize| usize::try_from(view.u64_or(key, default as u64)).unwrap_or(default);
        Self {
            max_depth: size(MAX_DEPTH, defaults.max_depth).min(HARD_DEPTH),
            max_paths: size(MAX_PATHS, defaults.max_paths),
            timeout: Duration::from_millis(view.u64_or(TIMEOUT_MS, 2000)),
        }
    }
}

/// Where the collections a path reaches come from.
pub trait TargetSource: Send + Sync + std::fmt::Debug {
    /// The active collection `name`, resolved.
    fn target(&self, name: &str) -> Option<Arc<Collection>>;
}

/// The user collections of one snapshot, each resolved when a path first reaches it, and the
/// system collections.
pub struct Definitions {
    users: BTreeMap<String, Arc<UserCollection>>,
    registry: Arc<SystemCollectionRegistry>,
    resolved: Mutex<BTreeMap<String, Option<Arc<Collection>>>>,
}

impl std::fmt::Debug for Definitions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Definitions")
            .field("users", &self.users.len())
            .finish_non_exhaustive()
    }
}

impl Definitions {
    /// The definitions `users` with `registry`'s system collections. An inactive one is no target.
    pub fn new(users: impl IntoIterator<Item = Arc<UserCollection>>, registry: Arc<SystemCollectionRegistry>) -> Self {
        Self {
            users: users
                .into_iter()
                .filter(|user| user.active)
                .map(|user| (user.name.clone(), user))
                .collect(),
            registry,
            resolved: Mutex::new(BTreeMap::new()),
        }
    }
}

impl TargetSource for Definitions {
    fn target(&self, name: &str) -> Option<Arc<Collection>> {
        let mut resolved = self.resolved.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = resolved.get(name) {
            return found.clone();
        }
        let found = match self.registry.get(name) {
            Some(system) => Some(Arc::new(system.clone())),
            None => self
                .users
                .get(name)
                .and_then(|user| user.resolve(&self.registry).ok())
                .map(Arc::new),
        };
        resolved.insert(name.to_owned(), found.clone());
        found
    }
}

/// `own`, a prospective definition, laid over what `rest` answers.
#[derive(Debug)]
struct Over {
    own: Arc<Collection>,
    rest: Arc<dyn TargetSource>,
}

impl TargetSource for Over {
    fn target(&self, name: &str) -> Option<Arc<Collection>> {
        if self.own.name() == name {
            Some(self.own.clone())
        } else {
            self.rest.target(name)
        }
    }
}

/// The collections a collection's paths may reach, as [`HostData`] carries them.
#[derive(Clone, Debug)]
pub struct Related {
    source: Arc<dyn TargetSource>,
    strict: bool,
}

impl Related {
    /// For stored formulas: a path that does not resolve is an untyped null.
    pub fn stored(source: Arc<dyn TargetSource>) -> Self {
        Self { source, strict: false }
    }

    /// For a save: a path that does not resolve is refused.
    pub fn strict(source: Arc<dyn TargetSource>) -> Self {
        Self { source, strict: true }
    }

    /// The collection `name`.
    pub fn target(&self, name: &str) -> Option<Arc<Collection>> {
        self.source.target(name)
    }

    /// The same with `own` laid over the source: a path that comes back to the collection being
    /// saved meets its prospective definition.
    #[must_use]
    pub fn over(&self, own: &Collection) -> Self {
        Self {
            source: Arc::new(Over {
                own: Arc::new(own.clone()),
                rest: self.source.clone(),
            }),
            strict: self.strict,
        }
    }

    /// Whether an unresolved path is refused.
    pub fn is_strict(&self) -> bool {
        self.strict
    }
}

/// The one fixed collection a to-one reference field points to by id; `None` for any other field
/// (R40): a list, a polymorphic reference, a natural key, a platform resource, the org node.
pub fn link(field: &Field) -> Option<&str> {
    let to_one = matches!(
        field.relationship(),
        Some(Relationship::Lookup | Relationship::MasterDetail)
    ) && !field.config().many
        && field.type_field().is_none()
        && field.companion_of.is_none()
        && field.name() != core_model::tree::ORG_NODE_FIELD;
    field
        .spec
        .reference
        .as_ref()
        .filter(|_| to_one)
        .and_then(|reference| reference.collection.as_deref())
}

/// The engine's catalog of one owner collection's paths.
#[derive(Clone, Debug)]
pub struct Paths {
    owner: String,
    schema: Arc<FieldSchema>,
    links: Arc<BTreeMap<String, String>>,
    related: Option<Related>,
}

/// One step of a path: the collection that holds the field, and the field.
pub type Step = (String, String);

fn unknown(name: &str) -> Refusal {
    Refusal::new("UNKNOWN_FIELD", format!("Unknown field '{name}'"))
}

fn no_reference(name: &str, money: bool) -> Refusal {
    Refusal::new(
        "RELATED_REFERENCE",
        if money {
            format!("'{name}' is an amount of money, not a reference: read its parts with AMOUNT() and CURRENCYOF()")
        } else {
            format!("'{name}' is not a reference to one record of one collection")
        },
    )
}

impl Paths {
    /// The catalog of `collection`'s paths over what `related` answers.
    pub fn of(collection: &Collection, schema: Arc<FieldSchema>, related: Option<Related>) -> Self {
        Self {
            owner: collection.name().to_owned(),
            schema,
            links: Arc::new(
                collection
                    .fields
                    .iter()
                    .filter_map(|field| Some((field.name().to_owned(), link(field)?.to_owned())))
                    .collect(),
            ),
            related,
        }
    }

    /// `path` walked: every (collection, field) it reads, its end last, and the end's type; or
    /// why it does not stand (R43). `readable` answers whether the author may read a field of a
    /// collection: one that they may not reads as unknown, so it is not confirmed.
    pub fn walk(&self, path: &str, readable: &dyn Fn(&str, &str) -> bool) -> Result<(Vec<Step>, FieldType), Refusal> {
        let names: Vec<&str> = path.split('.').collect();
        let (Some((first, rest)), Some((end, _))) = (names.split_first(), names.split_last()) else {
            return Err(unknown(path));
        };
        if !self.schema.contains_key(*first) || !readable(&self.owner, first) {
            return Err(unknown(first));
        }
        let mut steps = vec![(self.owner.clone(), (*first).to_owned())];
        let mut target = match self.links.get(*first) {
            Some(target) => target.clone(),
            None => {
                let money = self
                    .schema
                    .get(*first)
                    .is_some_and(|t| t.value_type == ValueType::Money);
                return Err(no_reference(first, money));
            }
        };
        if rest.len() > HARD_DEPTH {
            return Err(Refusal::new(
                LIMIT,
                format!("A path follows at most {HARD_DEPTH} relationships"),
            ));
        }
        for (index, name) in rest.iter().enumerate() {
            let collection = self.related.as_ref().and_then(|related| related.target(&target));
            let field = collection
                .as_ref()
                .and_then(|collection| collection.field(name))
                .filter(|field| !field.spec.server_only && readable(&target, name));
            let Some(field) = field else {
                return Err(unknown(name));
            };
            steps.push((target.clone(), (*name).to_owned()));
            if index + 1 < rest.len() {
                target = link(field)
                    .ok_or_else(|| no_reference(name, field.storage() == core_catalogs::StorageType::Money))?
                    .to_owned();
                continue;
            }
            if field.spec.formula.is_some() {
                return Err(Refusal::new(
                    "RELATED_FIELD",
                    format!("'{end}' is a formula field: a path ends on a stored field"),
                ));
            }
            // A field with definitions of its own holds values with their own permissions (p10/11).
            if field.spec.encrypted
                || field.spec.classification == Some(Classification::Secret)
                || field.entry.is_defined_values()
            {
                return Err(Refusal::new(
                    "PROTECTED_FIELD",
                    "A formula cannot read a protected field of a related record",
                ));
            }
            return Ok((
                steps,
                FieldType {
                    value_type: CollectionFormulas::logical_type(field),
                    nullable: true,
                },
            ));
        }
        Err(unknown(end))
    }

    /// No paths: a schema with no references.
    pub fn none(schema: Arc<FieldSchema>) -> Self {
        Self {
            owner: String::new(),
            schema,
            links: Arc::default(),
            related: None,
        }
    }

    /// The type `path` ends on, when it resolves.
    pub fn end_type(&self, path: &str) -> Option<ValueType> {
        self.walk(path, &|_, _| true).ok().map(|(_, end)| end.value_type)
    }

    /// The collection `name` as the paths see it.
    pub fn target(&self, name: &str) -> Option<Arc<Collection>> {
        self.related.as_ref()?.target(name)
    }

    /// The collection the owner's reference `name` points to.
    pub fn link(&self, name: &str) -> Option<&str> {
        self.links.get(name).map(String::as_str)
    }

    /// Every (collection, field) `path` reads, its own reference first; `None` when it does not
    /// resolve, which a caller treats as reading what nobody may (R46).
    pub fn steps(&self, path: &str) -> Option<Vec<Step>> {
        self.walk(path, &|_, _| true).ok().map(|(steps, _)| steps)
    }

    /// What a draft expression's paths break beyond its compile: a name the author cannot read
    /// (R43) or a path deeper than the setting (R44), at its position.
    pub fn draft_problem(
        &self,
        expression: &str,
        max_depth: usize,
        limits: Limits,
        readable: &dyn Fn(&str, &str) -> bool,
    ) -> Option<Diagnostic> {
        let engine = Engine::default();
        let refs = engine.extract_field_refs(expression, limits).ok()?;
        refs.iter().filter(|name| is_path(name)).find_map(|path| {
            let refusal = match self.walk(path, readable) {
                Err(refusal) => refusal,
                Ok(_) if relationships(path).count() > max_depth => {
                    Refusal::new(LIMIT, format!("A path follows at most {max_depth} relationships"))
                }
                Ok(_) => return None,
            };
            Some(Diagnostic {
                code: refusal.code.to_owned(),
                message: refusal.message,
                position: core_formula::position_of(expression, path),
            })
        })
    }
}

impl RelatedCatalog for Paths {
    fn resolve(&self, path: &str) -> Result<FieldType, Refusal> {
        match self.walk(path, &|_, _| true) {
            Ok((_, field_type)) => Ok(field_type),
            Err(refusal) if self.related.as_ref().is_some_and(Related::is_strict) => Err(refusal),
            Err(_) => Ok(FieldType {
                value_type: ValueType::Null,
                nullable: true,
            }),
        }
    }
}

/// Whether `expression` reads a path. One that does not parse reads none.
pub fn reads_path(expression: &str) -> bool {
    expression.contains('.')
        && Engine::default()
            .extract_field_refs(expression, crate::rules::stored_limits())
            .is_ok_and(|refs| refs.iter().any(|name| is_path(name)))
}

/// Every expression of `user` that may hold a path (R41), with where it stands: the item's type
/// and key, and the attribute.
fn expressions(user: &UserCollection) -> impl Iterator<Item = (&'static str, String, &'static str, &str)> {
    let fields = user.fields.iter().filter(|field| field.active).flat_map(|field| {
        let key = format!("{}.{}", user.name, field.name);
        let formula = field.attributes.formula.iter().map(|f| f.expression.as_str());
        let derive = field.attributes.derive.iter().map(|d| d.expression.as_str());
        formula
            .map(|e| ("/formula/expression", e))
            .chain(derive.map(|e| ("/derive/expression", e)))
            .map(move |(path, e)| ("fields", key.clone(), path, e))
            .collect::<Vec<_>>()
    });
    let rules = user.rules.iter().map(|rule| {
        (
            core_model::VALIDATION_RULES,
            format!("{}.{}", user.name, rule.name),
            "/errorConditionFormula",
            rule.expression.as_str(),
        )
    });
    fields.chain(rules)
}

/// The paths `collection`'s formula fields, derivations and rules hold.
fn paths_in(collection: &Collection) -> BTreeSet<String> {
    let fields = collection.fields.iter().flat_map(|field| {
        let formula = field.spec.formula.iter().map(|f| f.expression.as_str());
        formula.chain(field.derive.iter().map(|d| d.expression.as_str()))
    });
    let rules = collection.rules.iter().map(|rule| rule.expression.as_str());
    paths_of(fields.chain(rules))
}

/// Whether a formula field, derivation or rule of `collection` holds a path.
pub fn has_paths(collection: &Collection) -> bool {
    !paths_in(collection).is_empty()
}

/// The paths `expressions` hold.
fn paths_of<'a>(expressions: impl Iterator<Item = &'a str>) -> BTreeSet<String> {
    let engine = Engine::default();
    let limits = crate::rules::stored_limits();
    expressions
        .filter(|expression| expression.contains('.'))
        .flat_map(|expression| engine.extract_field_refs(expression, limits).unwrap_or_default())
        .filter(|name| is_path(name))
        .collect()
}

/// Every path of `collection`'s expressions, with what it reads: each (collection, field), its own
/// reference first; `None` for one that does not resolve against `related`.
pub fn collection_paths(collection: &Collection, related: Option<Related>) -> BTreeMap<String, Option<Vec<Step>>> {
    let names = paths_in(collection);
    if names.is_empty() {
        return BTreeMap::new();
    }
    let schema = Arc::new(CollectionFormulas::logical_schema(collection));
    let paths = Paths::of(collection, schema, related);
    names
        .into_iter()
        .map(|name| {
            let steps = paths.steps(&name);
            (name, steps)
        })
        .collect()
}

/// Named collections, resolved.
impl TargetSource for BTreeMap<String, Arc<Collection>> {
    fn target(&self, name: &str) -> Option<Arc<Collection>> {
        self.get(name).cloned()
    }
}

/// The user collections of the transaction's tenant with the tenant's field types, by name.
pub async fn load(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
) -> Result<Vec<Arc<UserCollection>>, WriteError> {
    let catalog = crate::fields::tenant_catalog(registry, tx).await?;
    let types: Vec<_> = catalog.entries().cloned().collect();
    Ok(definition::load_all(tenant_tx(tx)?)
        .await?
        .into_iter()
        .map(|mut user| {
            user.field_types.clone_from(&types);
            Arc::new(user)
        })
        .collect())
}

/// The collections the paths of `collection` and of `drafts` reach, as the transaction holds them
/// now (an inactive or missing one is left out). Nothing is read when there is no path.
pub async fn targets(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    collection: &Collection,
    drafts: &[&str],
) -> Result<BTreeMap<String, Arc<Collection>>, WriteError> {
    let mut names = paths_in(collection);
    names.extend(paths_of(drafts.iter().copied()));
    let mut found: BTreeMap<String, Arc<Collection>> = BTreeMap::new();
    let mut missing: BTreeSet<String> = BTreeSet::new();
    let mut types = None;
    for path in names {
        let mut at = Arc::new(collection.clone());
        for name in path.split('.').take(HARD_DEPTH) {
            let Some(target) = at.field(name).and_then(link).map(str::to_owned) else {
                break;
            };
            if target == collection.name() {
                at = Arc::new(collection.clone());
                found.insert(target, at.clone());
                continue;
            }
            if missing.contains(&target) {
                break;
            }
            if !found.contains_key(&target) {
                let resolved = match registry.get(&target) {
                    Some(system) => Some(system.clone()),
                    None if matches!(tx, Tx::Tenant(_)) => {
                        let user = definition::load_by_name(tenant_tx(tx)?, &target, false).await?;
                        match user.filter(|user| user.active) {
                            None => None,
                            Some(mut user) => {
                                if types.is_none() {
                                    let catalog = crate::fields::tenant_catalog(registry, tx).await?;
                                    types = Some(catalog.entries().cloned().collect::<Vec<_>>());
                                }
                                user.field_types = types.clone().unwrap_or_default();
                                user.resolve(registry).ok()
                            }
                        }
                    }
                    None => None,
                };
                match resolved {
                    Some(resolved) => {
                        found.insert(target.clone(), Arc::new(resolved));
                    }
                    None => {
                        missing.insert(target);
                        break;
                    }
                }
            }
            let Some(next) = found.get(&target) else { break };
            at = next.clone();
        }
    }
    Ok(found)
}

/// `host` for a save that compiles `drafts` or `user`'s stored expressions: the targets of its
/// paths are the definitions of this transaction, and a path that does not resolve is refused.
pub async fn for_save(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    host: Option<HostData>,
    user: &UserCollection,
    drafts: &[&str],
) -> Result<Option<HostData>, WriteError> {
    let Ok(collection) = user.resolve(registry) else {
        return Ok(host);
    };
    let found = targets(tx, registry, &collection, drafts).await?;
    let mut host = host.unwrap_or_default();
    host.related = Some(Related::strict(Arc::new(found)));
    Ok(Some(host))
}

/// `collection` compiled at run time against `targets`, the definitions of the write's own
/// transaction.
#[must_use]
pub fn with_targets(collection: &Collection, targets: BTreeMap<String, Arc<Collection>>) -> Collection {
    let mut collection = collection.clone();
    let mut host = HostData::of(&collection).cloned().unwrap_or_default();
    host.related = Some(Related::stored(Arc::new(targets)));
    collection.host_data = host.slot();
    collection
}

/// The definition version of each of `targets`: what a compiled plan is held by beside its own
/// collection's (R51).
pub fn stamps(targets: &BTreeMap<String, Arc<Collection>>) -> Stamps {
    targets
        .iter()
        .map(|(name, target)| (name.clone(), target.definition_stamp))
        .collect()
}

/// The versions of a plan's targets.
pub type Stamps = Vec<(String, Option<(uuid::Uuid, i32)>)>;

/// The distinct relationship paths (prefixes counted) `programs`' references follow (R44).
pub fn count<'a>(references: impl IntoIterator<Item = &'a String>) -> usize {
    references
        .into_iter()
        .filter(|name| is_path(name))
        .flat_map(|path| relationships(path))
        .collect::<BTreeSet<_>>()
        .len()
}

/// One expression that reads a field through a relationship (R51).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Reader {
    /// The config type of the item that holds the expression.
    pub kind: &'static str,
    /// Its key.
    pub key: String,
    /// The attribute of the expression.
    pub path: &'static str,
}

/// The expressions of the tenant's active collections with a path that reads field `name` of
/// `owner`: as the end, as a reference on the way, or as the path's own first reference.
pub fn readers(
    all: &[Arc<UserCollection>],
    registry: &SystemCollectionRegistry,
    owner: &str,
    name: &str,
) -> Vec<Reader> {
    let source: Arc<dyn TargetSource> = Arc::new(Definitions::new(all.iter().cloned(), Arc::new(registry.clone())));
    let limits = crate::rules::stored_limits();
    let engine = Engine::default();
    let mut found = Vec::new();
    for user in all.iter().filter(|user| user.active) {
        let mut paths = None;
        for (kind, key, at, expression) in expressions(user).filter(|(_, _, _, e)| reads_path(e)) {
            if kind == "fields" && user.name == owner && key == format!("{owner}.{name}") {
                continue;
            }
            let paths = paths.get_or_insert_with(|| {
                source.target(&user.name).map(|collection| {
                    let schema = Arc::new(CollectionFormulas::logical_schema(&collection));
                    Paths::of(&collection, schema, Some(Related::stored(source.clone())))
                })
            });
            let Some(paths) = paths else { continue };
            let reads = engine
                .extract_field_refs(expression, limits)
                .unwrap_or_default()
                .iter()
                .filter(|name| is_path(name))
                .filter_map(|path| paths.steps(path))
                .flatten()
                .any(|(collection, field)| collection == owner && field == name);
            if reads {
                found.push(Reader { kind, key, path: at });
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

/// `409 IN_USE`: `what` is read through a relationship by `readers`.
pub fn in_use(what: &str, readers: &[Reader]) -> WriteError {
    let dependants: Vec<Value> = readers
        .iter()
        .map(|reader| json!({"type": reader.kind, "key": reader.key, "path": reader.path}))
        .collect();
    let named: Vec<&str> = readers.iter().take(5).map(|reader| reader.key.as_str()).collect();
    WriteError::Conflict {
        code: crate::guards::references::IN_USE,
        detail: format!("{what} is read through a relationship by {}", named.join(", ")),
        meta: Map::from_iter([
            ("dependantCount".to_owned(), json!(dependants.len())),
            ("dependants".to_owned(), Value::Array(dependants)),
        ]),
    }
}

/// `record` with `values`, each path's value under the path's text.
#[must_use]
pub fn with_values(record: &Record, values: Map<String, Value>) -> Record {
    let mut record = record.clone();
    record.extend(values);
    record
}

/// The value a path that ends on `field` reads from `record`, the row that holds it: a codec
/// value as its text, as the field's own collection reads it.
pub fn end_value(field: &Field, record: &Record) -> Value {
    match (record.get(field.name()), field.entry.codec) {
        (None, _) => Value::Null,
        (Some(value), Some(codec)) if !value.is_null() => Value::String(codec.text(value)),
        (Some(value), _) => value.clone(),
    }
}

#[cfg(test)]
pub(crate) mod tests;
