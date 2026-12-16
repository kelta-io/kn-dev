//! The collections a declaration reads, resolved for the planner (kn-dev spec p10/17 R2-R6, R11):
//! a user collection from the tenant's definition rows, a system collection from the registry, each
//! as a plain [`Source`], and the row filter rendered through the record query grammar.

use std::collections::{BTreeMap, BTreeSet};

use core_metadata::WriteError;
use core_model::{Collection, Origin, SystemCollectionRegistry, TreeScope};
use core_query::grammar;
use core_storage::definition;
use kn_db::TenantTx;
use serde_json::Value;

use crate::plan::{Filters, Sources};
use crate::source::{Source, SourceField};

/// How many values a filter's `in` takes.
const IN_MAX: usize = 100;

/// The resolved collections of one declaration.
#[derive(Debug, Default)]
pub struct World {
    collections: BTreeMap<String, Collection>,
    sources: BTreeMap<String, Source>,
}

/// A collection as the planner sees it.
pub fn source_of(collection: &Collection) -> Source {
    let system = collection.origin != Origin::User;
    let fields = collection
        .fields
        .iter()
        .filter(|f| f.companion_of.is_none() && !f.audit)
        .map(|f| {
            let config = f.config();
            SourceField {
                name: f.spec.name.clone(),
                column: f.column.clone(),
                storage: f.storage(),
                many: config.many,
                precision: config.precision(),
                scale: config.scale(),
                classification: f.spec.classification,
                encrypted: f.spec.encrypted,
                server_only: f.spec.server_only,
                active: true,
                computed: f.entry.computed,
            }
        })
        .collect();
    Source {
        name: collection.name().to_owned(),
        table: collection.table().to_owned(),
        system,
        exposable: collection.spec.analytics_exposable,
        node_scoped: collection.tree.scope == TreeScope::Node,
        fields,
    }
}

impl World {
    /// Loads the collections named in `names`; a name that is no collection is left out (the
    /// planner refuses it).
    pub async fn load(
        tx: &mut TenantTx<'_>,
        registry: &SystemCollectionRegistry,
        names: &BTreeSet<String>,
    ) -> Result<Self, WriteError> {
        let mut world = Self::default();
        for name in names {
            let collection = match registry.get(name) {
                Some(system) => Some(system.clone()),
                None => match definition::load_by_name(tx, name, false)
                    .await
                    .map_err(|e| WriteError::Internal(e.to_string()))?
                {
                    Some(user) if user.active => user.resolve(registry).ok(),
                    _ => None,
                },
            };
            if let Some(collection) = collection {
                world.sources.insert(name.clone(), source_of(&collection));
                world.collections.insert(name.clone(), collection);
            }
        }
        Ok(world)
    }

    /// The resolved collection.
    pub fn collection(&self, name: &str) -> Option<&Collection> {
        self.collections.get(name)
    }
}

impl Sources for World {
    fn source(&self, name: &str) -> Option<&Source> {
        self.sources.get(name)
    }
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The `filter[field][op]=value` parameters of a declaration's filter tree: `{"status": "RELEASED"}`
/// is an equality, `{"amount": {"gte": 10}}` an operator, a list is the `in` list.
fn params(filter: &Value) -> Result<Vec<(String, String)>, String> {
    let object = filter
        .as_object()
        .ok_or_else(|| "a filter is an object of fields".to_owned())?;
    let mut out = Vec::new();
    for (field, spec) in object {
        match spec {
            Value::Object(ops) => {
                for (op, value) in ops {
                    let text = match value {
                        Value::Array(list) => list.iter().map(scalar).collect::<Option<Vec<_>>>().map(|v| v.join(",")),
                        other => scalar(other),
                    }
                    .ok_or_else(|| format!("the value of {field} {op} is not a plain value"))?;
                    out.push((format!("filter[{field}][{op}]"), text));
                }
            }
            Value::Array(list) => {
                let text = list
                    .iter()
                    .map(scalar)
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| format!("the value of {field} is not a plain value"))?
                    .join(",");
                out.push((format!("filter[{field}][in]"), text));
            }
            other => {
                let text = scalar(other).ok_or_else(|| format!("the value of {field} is not a plain value"))?;
                out.push((format!("filter[{field}]"), text));
            }
        }
    }
    Ok(out)
}

impl Filters for World {
    fn render(&self, source: &Source, filter: &Value) -> Result<String, String> {
        let collection = self
            .collections
            .get(&source.name)
            .ok_or_else(|| "the collection is not loaded".to_owned())?;
        let params = params(filter)?;
        for (key, _) in &params {
            let field = key
                .strip_prefix("filter[")
                .and_then(|rest| rest.split(']').next())
                .unwrap_or_default();
            if let Some(found) = source.field(field)
                && (found.encrypted
                    || found.server_only
                    || found.classification == Some(core_model::Classification::Secret))
            {
                return Err(format!("Field '{field}' is protected and cannot be queried"));
            }
        }
        let conditions = grammar::filters(&params, collection, IN_MAX).map_err(|e| e.detail)?;
        Ok(core_query::sql::filter_text(&conditions))
    }
}
