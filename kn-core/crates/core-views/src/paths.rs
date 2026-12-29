//! Paths through to-one relationships and calculated values in record blocks (kn-dev spec p8/40
//! R16, R25, R26, R41): `account.region` on a record of `deals`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_formula::{
    Capabilities, Diagnostic, Engine, FieldSchema, FieldType, Limits, Refusal, RelatedCatalog, ValueType,
};

use crate::catalog::{Catalog, CollectionField};

/// At most this many names of a path are followed when a caller loads its targets: far over what
/// any prop or setting takes, so a longer path is refused by its length alone.
const MOST_NAMES: usize = 8;

/// The settings a record page's paths are checked against.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PathLimits {
    /// `query.include.max-paths`: distinct relationship paths one page reads, prefixes counted.
    pub paths: usize,
    /// `query.include.max-depth`: relationships one path follows.
    pub depth: usize,
    /// `formulas.related.max-depth`: relationships a path in a formula follows.
    pub formula_depth: usize,
}

impl Default for PathLimits {
    /// The seeded defaults.
    fn default() -> Self {
        Self {
            paths: 10,
            depth: 3,
            formula_depth: 2,
        }
    }
}

/// Whether `name` follows a relationship.
pub(crate) fn is_path(name: &str) -> bool {
    name.contains('.')
}

/// The relationship paths `path` reads, prefixes first: `a`, `a.b` for `a.b.c`.
pub(crate) fn relationships(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('.').map(|(at, _)| &path[..at])
}

/// The field `name` of `collection`.
fn field<'c>(catalog: &'c dyn Catalog, collection: &str, name: &str) -> Option<&'c CollectionField> {
    catalog
        .collection_fields(collection)?
        .iter()
        .find(|field| field.name == name)
}

/// Why a path does not hold.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Fault {
    /// No such field.
    Unknown,
    /// This name is not a reference to one collection.
    NotAReference,
}

/// The field `path` ends on, from a record of `collection`. `Ok(None)` when the catalog does not
/// hold a target on the way: there are no names to check (kn-dev spec p8/29 R3).
pub(crate) fn follow<'c>(
    catalog: &'c dyn Catalog,
    collection: &str,
    path: &str,
) -> Result<Option<&'c CollectionField>, Fault> {
    let mut at = collection.to_owned();
    let mut names = path.split('.').peekable();
    while let Some(name) = names.next() {
        if catalog.collection_fields(&at).is_none() {
            return Ok(None);
        }
        let found = field(catalog, &at, name).ok_or(Fault::Unknown)?;
        if names.peek().is_none() {
            return Ok(Some(found));
        }
        at = found.references.clone().ok_or(Fault::NotAReference)?;
    }
    Err(Fault::Unknown)
}

/// The names and paths `expression` reads; none when it does not parse.
pub(crate) fn formula_paths(expression: &str) -> Vec<String> {
    if !is_path(expression) {
        return Vec::new();
    }
    Engine::default()
        .extract_field_refs(expression, Limits::default())
        .unwrap_or_default()
        .into_iter()
        .filter(|name| is_path(name))
        .collect()
}

/// The paths of one formula, resolved before the compile (which borrows nothing).
#[derive(Debug)]
struct Resolved(BTreeMap<String, Result<FieldType, Refusal>>);

impl RelatedCatalog for Resolved {
    fn resolve(&self, path: &str) -> Result<FieldType, Refusal> {
        self.0
            .get(path)
            .cloned()
            .unwrap_or_else(|| Err(Refusal::new("UNKNOWN_FIELD", "This field does not exist")))
    }
}

fn resolve(catalog: &dyn Catalog, collection: &str, path: &str, limits: PathLimits) -> Result<FieldType, Refusal> {
    if relationships(path).count() > limits.formula_depth {
        return Err(Refusal::new(
            "RELATED_LIMIT",
            format!("A path follows at most {} relationships", limits.formula_depth),
        ));
    }
    let end = match follow(catalog, collection, path) {
        Ok(end) => end,
        Err(Fault::Unknown) => return Err(Refusal::new("UNKNOWN_FIELD", "This field does not exist")),
        Err(Fault::NotAReference) => {
            return Err(Refusal::new(
                "RELATED_REFERENCE",
                "A path follows only references to one collection",
            ));
        }
    };
    if end.is_some_and(|end| end.protected) {
        return Err(Refusal::new(
            "PROTECTED_FIELD",
            "A formula cannot read a protected field of a related record",
        ));
    }
    if end.is_some_and(|end| end.formula) {
        return Err(Refusal::new("RELATED_FIELD", "A path cannot end on a formula field"));
    }
    Ok(FieldType {
        // A target the catalog does not hold types nothing.
        value_type: end.map_or(ValueType::Null, |end| end.value_type.unwrap_or(ValueType::Text)),
        nullable: true,
    })
}

/// What `expression` breaks over a record of `collection`; `related` says whether the surface
/// reads related records (R41), `boolean` whether it is a condition.
pub(crate) fn compile(
    catalog: &dyn Catalog,
    collection: &str,
    fields: &[CollectionField],
    expression: &str,
    related: bool,
    boolean: bool,
) -> Option<Vec<Diagnostic>> {
    let refusal = |code: &str, message: &str| {
        Some(vec![Diagnostic {
            code: code.to_owned(),
            message: message.to_owned(),
            position: None,
        }])
    };
    let schema: FieldSchema = fields
        .iter()
        .map(|field| {
            (
                field.name.clone(),
                FieldType {
                    value_type: field.value_type.unwrap_or(ValueType::Text),
                    nullable: true,
                },
            )
        })
        .collect();
    let engine = if related {
        let limits = catalog.path_limits();
        let paths = formula_paths(expression)
            .into_iter()
            .map(|path| {
                let resolved = resolve(catalog, collection, &path, limits);
                (path, resolved)
            })
            .collect();
        Engine::with_capabilities(Capabilities {
            related: Some(Arc::new(Resolved(paths))),
            ..Capabilities::default()
        })
    } else {
        Engine::default()
    };
    let compiled = match engine.compile(expression, Some(&schema), Limits::default()) {
        Ok(compiled) => compiled,
        Err(problem) => return Some(vec![problem]),
    };
    if boolean && compiled.inferred_type() != ValueType::Boolean {
        return refusal("TYPE", "visibleWhen must be a BOOLEAN formula");
    }
    compiled
        .field_refs()
        .iter()
        .any(|name| fields.iter().any(|field| &field.name == name && field.protected))
        .then(|| refusal("PROTECTED_FIELD", "A formula cannot read a protected field"))
        .flatten()
}

/// The collections still missing from `loaded` to check `pairs` ([`crate::record_paths`]): each
/// pair's own, then the target of each reference its path follows. A caller loads them and asks
/// again until nothing is missing (R25).
pub fn missing_targets(
    pairs: &[(String, String)],
    loaded: &BTreeMap<String, Vec<CollectionField>>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (collection, path) in pairs {
        let mut at = collection.as_str();
        let names: Vec<&str> = path.split('.').take(MOST_NAMES).collect();
        for (index, name) in names.iter().enumerate() {
            let Some(fields) = loaded.get(at) else {
                out.insert(at.to_owned());
                break;
            };
            if index + 1 == names.len() {
                break;
            }
            let target = fields.iter().find(|field| field.name == *name);
            let Some(target) = target.and_then(|field| field.references.as_deref()) else {
                break;
            };
            at = target;
        }
    }
    out
}
