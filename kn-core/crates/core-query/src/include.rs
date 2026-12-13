//! `include` (spec p2/03 → Include contract): relationship paths, resolved against the
//! collections and the caller's read scopes, then one query per path segment, level by level, in
//! the request's read snapshot, assembled as a JSON:API compound document's parts.
//!
//! - [`parse`] (step 1) and [`limits`] (step 2): the paths and their prefixes, in order.
//! - [`plan`] (step 3): each segment a to-one relationship (a reference field by id, `createdBy`,
//!   `updatedBy`) or a to-many relationship (an inverse name) of the collection the previous
//!   segment reached, inside the caller's read-scope field set; each target's [`ReadScope`], or
//!   denied: a denied segment runs no query, nor does any segment under it (D4).
//! - [`fieldsets`] (step 4): `fields[<type>]` of every type in the document.
//! - [`run`] (steps 5–8): one statement per level with the ids as one bound array and the
//!   level's read-scope predicate ([`crate::sql::related`]); each `(type, id)` once; complete or
//!   refused at `query.include.max-resources` readable resources.

use std::collections::{BTreeMap, BTreeSet};

use core_metadata::store::Record;
use core_model::{Collection, ToMany};
use futures::future::BoxFuture;
use serde_json::Value;
use uuid::Uuid;

use crate::error::{EngineError, QueryError};
use crate::grammar::served_field;
use crate::scope::ReadScope;

/// `query.include.max-depth`.
pub const MAX_DEPTH: &str = "query.include.max-depth";
/// `query.include.max-paths`.
pub const MAX_PATHS: &str = "query.include.max-paths";
/// `query.include.max-resources`.
pub const MAX_RESOURCES: &str = "query.include.max-resources";

/// The parameter every include error names.
const INCLUDE: &str = "include";

/// The include paths of one request, in order: each sent path after its prefixes, once.
pub type Paths = Vec<Vec<String>>;

/// Step 1: the paths of an `include` value, each preceded by its prefixes (JSON:API requires
/// the intermediate resources), duplicates once. An empty value names no path; an empty path or
/// segment is `400`.
pub fn parse(value: &str) -> Result<Paths, QueryError> {
    let mut paths: Paths = Vec::new();
    if value.trim().is_empty() {
        return Ok(paths);
    }
    for raw in value.split(',') {
        let path = raw.trim();
        let segments: Vec<String> = path.split('.').map(|s| s.trim().to_owned()).collect();
        if path.is_empty() || segments.iter().any(String::is_empty) {
            return Err(QueryError::new(
                INCLUDE,
                format!("Empty relationship name in include path '{path}'"),
            ));
        }
        for end in 1..=segments.len() {
            let prefix = segments[..end].to_vec();
            if !paths.contains(&prefix) {
                paths.push(prefix);
            }
        }
    }
    Ok(paths)
}

/// Step 2: at most `max_paths` distinct paths (prefixes included), none deeper than
/// `max_depth` segments.
pub fn limits(paths: &Paths, max_paths: usize, max_depth: usize) -> Result<(), QueryError> {
    if let Some(deep) = paths.iter().find(|p| p.len() > max_depth) {
        return Err(QueryError::new(
            INCLUDE,
            format!("Include path '{}' is deeper than {max_depth}", deep.join(".")),
        ));
    }
    if paths.len() > max_paths {
        return Err(QueryError::new(
            INCLUDE,
            format!("include names more than {max_paths} paths"),
        ));
    }
    Ok(())
}

/// One relationship of a collection.
#[derive(Clone, Debug, PartialEq)]
pub enum Relation {
    /// A reference field by id: the records its values name.
    ToOne {
        /// The field.
        field: String,
        /// Its column.
        column: String,
        /// The target collection.
        target: String,
    },
    /// An inverse name: the child records whose reference field names the record.
    ToMany(ToMany),
}

impl Relation {
    /// The collection the relationship reaches.
    pub fn target(&self) -> &str {
        match self {
            Relation::ToOne { target, .. } => target,
            Relation::ToMany(to_many) => &to_many.child,
        }
    }
}

/// The to-one relationship `name` of `collection`: a served reference field by id (`LOOKUP`,
/// `MASTER_DETAIL`, `createdBy`, `updatedBy`). A `STRING` reference by natural key or to a
/// platform resource is a relationship of the document but not includable.
pub fn to_one(collection: &Collection, name: &str) -> Option<Relation> {
    let field = collection.own_field(name).filter(|f| !f.spec.server_only)?;
    field.relationship()?;
    let target = field.spec.reference.as_ref()?.collection.clone()?;
    Some(Relation::ToOne {
        field: field.name().to_owned(),
        column: field.column.clone(),
        target,
    })
}

/// What [`plan`] needs to know of a collection a path reaches.
#[derive(Clone, Debug)]
pub struct Target {
    /// The collection.
    pub collection: Collection,
    /// The caller's read scope of it; `None` when the access stage denies the read.
    pub scope: Option<ReadScope>,
}

/// Where [`plan`] reads the collections and the read scopes a path reaches: the request's
/// collection resolution and access stage (spec p1/08 steps 5 and 7), in its transaction.
pub trait Targets: Send {
    /// The error of a resolution or an access check (the request's).
    type Error: From<QueryError> + Send;

    /// The collection `name` and the caller's scope of it; `None` when the name is no served
    /// collection.
    fn target<'a>(&'a mut self, name: &'a str) -> BoxFuture<'a, Result<Option<Target>, Self::Error>>;
}

/// One include path segment, resolved.
#[derive(Clone, Debug)]
pub struct Level {
    /// The path, dot-separated.
    pub path: String,
    /// The level the previous segment is (`None`: the primary data).
    pub parent: Option<usize>,
    /// The relationship of the parent's collection.
    pub relation: Relation,
    /// The collection it reaches.
    pub target: Collection,
    /// The scope its query reads with; `None` when it or a level above it is denied (no query).
    pub scope: Option<ReadScope>,
}

/// The resolved include paths (step 3), in the order of [`parse`].
#[derive(Clone, Debug, Default)]
pub struct Plan {
    /// The levels, each after its parent.
    pub levels: Vec<Level>,
}

impl Plan {
    /// The types the document may hold: the primary's and each level's target.
    pub fn types<'a>(&'a self, primary: &'a str) -> BTreeSet<&'a str> {
        std::iter::once(primary)
            .chain(self.levels.iter().map(|l| l.target.name()))
            .collect()
    }
}

fn unknown(name: &str, collection: &str, path: &str) -> QueryError {
    QueryError::new(
        INCLUDE,
        format!("Unknown relationship '{name}' on '{collection}' in include path '{path}'"),
    )
}

/// The relationship `name` of `collection` read through `scope` (Access contract, item 4): a
/// to-one whose field is outside the field set, or a to-many whose child field is outside the
/// child's (`child_scope`), is unknown. A denied collection's names resolve on its definition:
/// nothing under it is queried.
pub fn relation(collection: &Collection, scope: Option<&ReadScope>, name: &str) -> Option<Relation> {
    if let Some(relation) = to_one(collection, name) {
        return scope.is_none_or(|s| s.admits_field(name)).then_some(relation);
    }
    collection.to_many(name).cloned().map(Relation::ToMany)
}

/// Step 3: resolves every path against the collections and scopes `targets` answers. Every
/// error is found before any query runs.
pub async fn plan<T: Targets>(
    primary: &Collection,
    primary_scope: &ReadScope,
    paths: &Paths,
    targets: &mut T,
) -> Result<Plan, T::Error> {
    let mut plan = Plan::default();
    for path in paths {
        let text = path.join(".");
        let parent = if path.len() == 1 {
            None
        } else {
            let prefix = path[..path.len() - 1].join(".");
            plan.levels.iter().position(|l| l.path == prefix)
        };
        let (collection, scope) = match parent {
            None => (primary, Some(primary_scope)),
            Some(i) => (&plan.levels[i].target, plan.levels[i].scope.as_ref()),
        };
        let parent_denied = parent.is_some() && scope.is_none();
        let Some(name) = path.last() else {
            continue;
        };
        // Spec p2/24 §5.2: names under a denied level are neither resolved nor validated.
        if path.len() > 1 && parent.is_none() {
            continue;
        }
        // Kn-dev spec p9/03 R16: `org-nodes` is a `root` collection; its relationship is never
        // included.
        if name == core_model::tree::ORG_NODE_FIELD && collection.origin == core_model::Origin::User {
            return Err(QueryError::new(INCLUDE, "Relationship 'orgNode' cannot be included").into());
        }
        // A hidden traversal is the `403` of the parameter, at any depth, before any level is read.
        if scope.is_some_and(|scope| scope.hides(collection, name)) {
            return Err(QueryError::hidden("include", collection.name()).into());
        }
        let Some(relation) = relation(collection, scope, name) else {
            if parent_denied {
                continue;
            }
            return Err(unknown(name, collection.name(), &text).into());
        };
        let Some(Target {
            collection: target,
            scope: target_scope,
        }) = targets.target(relation.target()).await?
        else {
            if parent_denied {
                continue;
            }
            return Err(unknown(name, collection.name(), &text).into());
        };
        // An inverse relation's identity is the child's reference field, under the child's scope.
        if let (Relation::ToMany(to_many), Some(child_scope)) = (&relation, &target_scope)
            && !child_scope.admits_field(&to_many.field)
        {
            return Err(QueryError::hidden("include", collection.name()).into());
        }
        plan.levels.push(Level {
            path: text,
            parent,
            relation,
            target,
            scope: if parent_denied { None } else { target_scope },
        });
    }
    Ok(plan)
}

/// Step 4: the sparse fieldset of each type in `fields[<type>]` (the primary's is the grammar's,
/// [`crate::grammar::sparse_fields`]): a type not in the document is `400` (D11), a name its
/// collection does not serve is `400` as on the primary.
pub fn fieldsets(
    params: &[(String, String)],
    primary: &Collection,
    plan: &Plan,
) -> Result<BTreeMap<String, BTreeSet<String>>, QueryError> {
    let types = plan.types(primary.name());
    let mut sets = BTreeMap::new();
    for (key, value) in params.iter().rev() {
        let Some(kind) = key.strip_prefix("fields[").and_then(|k| k.strip_suffix(']')) else {
            continue;
        };
        if !types.contains(kind) {
            return Err(QueryError::new(
                key,
                format!("fields[{kind}] names a type that is not in the document"),
            ));
        }
        if kind == primary.name() || sets.contains_key(kind) {
            continue;
        }
        let Some(level) = plan.levels.iter().find(|l| l.target.name() == kind) else {
            continue;
        };
        let collection = &level.target;
        let mut names = BTreeSet::new();
        for name in value.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if !served_field(collection, name) && collection.to_many(name).is_none() {
                return Err(QueryError::new(
                    key,
                    format!("Requested field does not exist in collection '{}'", collection.name()),
                )
                .at(name));
            }
            names.insert(name.to_owned());
            names.extend(collection.companions_of(name).map(|c| c.name().to_owned()));
        }
        sets.insert(kind.to_owned(), names);
    }
    Ok(sets)
}

/// One include query: what [`run`] asks its [`Fetch`] to read.
#[derive(Clone, Debug)]
pub struct Query<'p> {
    /// The level.
    pub level: &'p Level,
    /// The column matched against `ids`: `id` (to-one) or the child field's (to-many).
    pub column: &'p str,
    /// The ids, distinct, in first-seen order.
    pub ids: Vec<Uuid>,
    /// The row cap of a to-many level.
    pub limit: Option<u64>,
}

/// Runs include queries: the engine in the request's transaction, a counter in tests.
pub trait Fetch: Send {
    /// The records `query` matches, served fields only, in query order.
    fn fetch<'a>(&'a mut self, query: Query<'a>) -> BoxFuture<'a, Result<Vec<Record>, EngineError>>;
}

/// A resource of the document: its type and id.
pub type Key = (String, String);

/// Each resource's to-many linkage: its key, then each relationship's members in order.
pub type Linkage = BTreeMap<Key, BTreeMap<String, Vec<Key>>>;

/// Ciphertext by collection name and record id.
pub type SealedResources = std::collections::BTreeMap<(String, String), core_metadata::protection::Sealed>;

/// What [`run`] produced: the included resources, and the to-many linkage it found.
#[derive(Debug, Default)]
pub struct Included {
    /// Each included resource once, in path order then query order, with its level's index.
    pub resources: Vec<(usize, Record)>,
    /// The ciphertext of each resource that has any (spec p2/21 Annex B).
    pub sealed: SealedResources,
    /// The to-many linkage: for a resource (in `data` or `included`), per relationship name, the
    /// child identifiers in the child list's order.
    pub to_many: Linkage,
}

fn id_of(record: &Record) -> Option<String> {
    match record.get("id") {
        Some(Value::String(id)) => Some(id.clone()),
        _ => None,
    }
}

fn uuid_of(value: Option<&Value>) -> Option<Uuid> {
    value.and_then(Value::as_str).and_then(|s| Uuid::try_parse(s).ok())
}

/// Steps 5–8: one query per level whose scope admits a read (denied levels and everything
/// under them run none), each over the ids the parent level holds; each `(type, id)` once
/// across the primary data and the included resources; past `max_resources` distinct readable
/// included resources the whole include is refused ([`EngineError::IncludeTooLarge`]).
pub async fn run<F: Fetch>(
    plan: &Plan,
    primary: &Collection,
    data: &[Record],
    max_resources: u64,
    fetch: &mut F,
) -> Result<Included, EngineError> {
    let mut seen: BTreeSet<Key> = data
        .iter()
        .filter_map(|r| id_of(r).map(|id| (primary.name().to_owned(), id)))
        .collect();
    let mut included = Included::default();
    // Each level's records (whether new to the document or not), for the levels under it.
    let mut fetched: Vec<Vec<Record>> = Vec::with_capacity(plan.levels.len());
    let too_large = || EngineError::IncludeTooLarge { limit: max_resources };
    for (index, level) in plan.levels.iter().enumerate() {
        let parents: &[Record] = match level.parent {
            None => data,
            Some(i) => &fetched[i],
        };
        if level.scope.is_none() {
            fetched.push(Vec::new());
            continue;
        }
        let (column, ids, limit) = match &level.relation {
            Relation::ToOne { field, .. } => {
                let mut ids = Vec::new();
                for id in parents.iter().filter_map(|p| uuid_of(p.get(field))) {
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
                ("id", ids, None)
            }
            Relation::ToMany(to_many) => {
                let ids: Vec<Uuid> = parents.iter().filter_map(|p| uuid_of(p.get("id"))).collect();
                let column = level
                    .target
                    .own_field(&to_many.field)
                    .map_or(to_many.field.as_str(), |f| f.column.as_str());
                // At most `remaining` new resources may come back: rows the document already holds
                // do not count, so the cap leaves room for every one of this type it has.
                let new = included.resources.len() as u64;
                let remaining = max_resources.saturating_sub(new);
                let held = seen.iter().filter(|(t, _)| t == level.target.name()).count() as u64;
                (column, ids, Some(remaining + held + 1))
            }
        };
        if ids.is_empty() {
            fetched.push(Vec::new());
            continue;
        }
        let records = fetch
            .fetch(Query {
                level,
                column,
                ids,
                limit,
            })
            .await?;
        if limit.is_some_and(|l| records.len() as u64 >= l) {
            return Err(too_large());
        }
        if let Relation::ToMany(to_many) = &level.relation {
            for parent in parents {
                let Some(parent_id) = id_of(parent) else {
                    continue;
                };
                let parent_type = match level.parent {
                    None => primary.name(),
                    Some(i) => plan.levels[i].target.name(),
                };
                let children: Vec<Key> = records
                    .iter()
                    .filter(|r| r.get(&to_many.field).and_then(Value::as_str) == Some(parent_id.as_str()))
                    .filter_map(|r| id_of(r).map(|id| (level.target.name().to_owned(), id)))
                    .collect();
                included
                    .to_many
                    .entry((parent_type.to_owned(), parent_id))
                    .or_default()
                    .insert(to_many.name.clone(), children);
            }
        }
        for record in &records {
            let Some(id) = id_of(record) else {
                continue;
            };
            if seen.insert((level.target.name().to_owned(), id)) {
                included.resources.push((index, record.clone()));
            }
        }
        if included.resources.len() as u64 > max_resources {
            return Err(too_large());
        }
        fetched.push(records);
    }
    Ok(included)
}

#[cfg(test)]
mod tests;
