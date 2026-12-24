//! The `org-node-templates` checks (kn-dev spec p9/12 R1–R5) and the pure parts a provision uses
//! (R11): the seed order and the seed ids.
//!
//! The validator `org-node-template-checks` judges a template save in the write's transaction:
//! `nodeType` is not `root` (R2); each `settings` key names a definition that takes the `org-node`
//! scope and is not `protected`, and its value passes the definition's checks (R3); each seed names
//! a user collection with `treeScope: node`, its key is unique per collection, its references name
//! seeds of the template and form no cycle (R4); `adminProfile` is no service or delegation profile
//! (R5). The writer's own right to write each value (R3's last sentence) is core-authz's
//! `setting-access` hook, which runs on every path (spec p2/31 R49), plans and applies included.
//!
//! Nothing here caches a template: a provision reads it `FOR SHARE` in its own transaction.

use std::collections::{BTreeMap, BTreeSet};

use core_metadata::hooks::{HookContext, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt;
use futures::future::BoxFuture;
use kn_settings::{Definition, Scope};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::{OrgTree, ROOT_TYPE, ROOT_TYPE_RESERVED};

/// The template collection (a config type).
pub const TEMPLATES: &str = "org-node-templates";
/// The validator's name.
pub const CHECKS_HOOK: &str = "org-node-template-checks";

/// `400` at `/data/attributes/settings/<key>`: a key that takes no node value (R3).
pub const SETTING_NOT_NODE_SCOPED: &str = "settingNotNodeScoped";
/// `400` at `/data/attributes/seed/<i>/collection`: a collection whose records do not sit at a node (R4).
pub const SEED_COLLECTION_NOT_NODE_SCOPED: &str = "seedCollectionNotNodeScoped";
/// `400` at `/data/attributes/seed/<i>/references/<field>`: a reference to no seed of the template (R4).
pub const SEED_REFERENCE: &str = "seedReference";
/// `400` at `/data/attributes/seed`: references that form a cycle (R4).
pub const SEED_CYCLE: &str = "seedCycle";
/// `400` at `/data/attributes/adminProfile`: a service or delegation profile (R5, 07 R5's code).
pub const PROFILE_NOT_ASSIGNABLE: &str = "profileNotAssignable";

/// The UUIDv5 namespace of a seed record's id (R11): UUIDv5 of `NAMESPACE_URL` over
/// `kn-org-node-seed`.
pub const SEED_NAMESPACE: Uuid = Uuid::from_u128(0xe071_d0d3_92fd_5f5d_a6cd_e516_4152_8125);

const NODE_TYPE: &str = "nodeType";
const SETTINGS: &str = "settings";
const SEED: &str = "seed";
const ADMIN_PROFILE: &str = "adminProfile";

/// A seed record's id (R11): UUIDv5 of [`SEED_NAMESPACE`] over `<node id>/<collection>/<key>`, so
/// a seed's references resolve without a lookup and one template seeds two nodes with two rows.
pub fn seed_id(node: Uuid, collection: &str, key: &str) -> Uuid {
    Uuid::new_v5(&SEED_NAMESPACE, format!("{node}/{collection}/{key}").as_bytes())
}

/// One seed of a template, as kn-protocol `org-node-template-seed.v1` holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seed {
    /// The collection, by name.
    pub collection: String,
    /// The key, unique per collection in the template.
    pub key: String,
    /// The attributes, as a create's `data.attributes`.
    pub attributes: Map<String, Value>,
    /// Each reference field and the seed it names, `(collection, key)`.
    pub references: BTreeMap<String, (String, String)>,
}

impl Seed {
    /// The seed's identity in the template.
    pub fn name(&self) -> (&str, &str) {
        (&self.collection, &self.key)
    }
}

/// The seeds of a stored `seed` value. Items the item schema refuses are skipped: the schema
/// stage answers them.
pub fn seeds(value: &Value) -> Vec<Seed> {
    let text = |item: &Value, name: &str| item.get(name).and_then(Value::as_str).map(str::to_owned);
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    Some(Seed {
                        collection: text(item, "collection")?,
                        key: text(item, "key")?,
                        attributes: item
                            .get("attributes")
                            .and_then(Value::as_object)
                            .cloned()
                            .unwrap_or_default(),
                        references: item
                            .get("references")
                            .and_then(Value::as_object)
                            .map(|rels| {
                                rels.iter()
                                    .filter_map(|(field, target)| {
                                        Some((field.clone(), (text(target, "collection")?, text(target, "key")?)))
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn at(field: String, code: &str, message: impl Into<String>) -> FieldError {
    FieldError::new(&field, code, message)
}

/// R4's checks of the seeds that need no database: a repeated key (`uniqueItems` at
/// `seed/<i>/key`), a reference to no seed (`seedReference` at `seed/<i>/references/<field>`)
/// and, when both pass, a cycle (`seedCycle` at `seed`).
pub fn seed_problems(seeds: &[Seed]) -> Vec<FieldError> {
    let mut problems = Vec::new();
    let mut seen = BTreeSet::new();
    for (index, seed) in seeds.iter().enumerate() {
        if !seen.insert(seed.name()) {
            problems.push(at(
                format!("{SEED}/{index}/key"),
                "uniqueItems",
                format!("'{}' is a key of {} twice", seed.key, seed.collection),
            ));
        }
    }
    for (index, seed) in seeds.iter().enumerate() {
        for (field, (collection, key)) in &seed.references {
            if !seen.contains(&(collection.as_str(), key.as_str())) {
                problems.push(at(
                    format!("{SEED}/{index}/references/{field}"),
                    SEED_REFERENCE,
                    format!("No seed of the template is {collection} '{key}'"),
                ));
            }
        }
    }
    if problems.is_empty() && seed_order(seeds).is_none() {
        problems.push(at(SEED.to_owned(), SEED_CYCLE, "The seeds' references form a cycle"));
    }
    problems
}

/// R11's order: the seeds' indexes, each after every seed it references, ties in template order.
/// `None` when the references form a cycle (a reference to no seed is ignored: R4 refused it at
/// save, and the pipeline answers a dangling one at provision).
pub fn seed_order(seeds: &[Seed]) -> Option<Vec<usize>> {
    let index: BTreeMap<(&str, &str), usize> = seeds.iter().enumerate().map(|(i, s)| (s.name(), i)).collect();
    let mut placed = vec![false; seeds.len()];
    let mut order = Vec::with_capacity(seeds.len());
    while order.len() < seeds.len() {
        let next = seeds.iter().enumerate().find(|(i, seed)| {
            !placed[*i]
                && seed.references.values().all(|(collection, key)| {
                    index
                        .get(&(collection.as_str(), key.as_str()))
                        .is_none_or(|target| placed[*target] || target == i)
                })
        });
        let (i, seed) = next?;
        // A seed naming itself is a cycle of one.
        if seed
            .references
            .values()
            .any(|(collection, key)| index.get(&(collection.as_str(), key.as_str())) == Some(&i))
        {
            return None;
        }
        placed[i] = true;
        order.push(i);
    }
    Some(order)
}

/// Why a settings key cannot be in a template (R3), before its value is checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyProblem {
    /// No definition, one without the `org-node` scope, or a `protected` one.
    NotNodeScoped,
    /// The value fails the definition's checks: the check's code.
    Invalid(String),
}

/// R3's checks of `settings`, given each key's verdict.
pub fn setting_problems(
    settings: &Map<String, Value>,
    judge: impl Fn(&str, &Value) -> Option<KeyProblem>,
) -> Vec<FieldError> {
    // Key order, whatever the map's own order is (serde_json's `preserve_order` may be on).
    let mut keys: Vec<(&String, &Value)> = settings.iter().collect();
    keys.sort_by(|a, b| a.0.cmp(b.0));
    keys.into_iter()
        .filter_map(|(key, value)| {
            let field = format!("{SETTINGS}/{key}");
            let mut meta = Map::new();
            meta.insert("setting".into(), json!(key));
            match judge(key, value)? {
                KeyProblem::NotNodeScoped => Some(
                    at(
                        field,
                        SETTING_NOT_NODE_SCOPED,
                        format!("Setting '{key}' takes no node value"),
                    )
                    .with_meta(meta),
                ),
                KeyProblem::Invalid(code) => {
                    Some(at(field, &code, format!("The value of '{key}' is not valid for it")).with_meta(meta))
                }
            }
        })
        .collect()
}

/// R3's first sentence: whether `definition` takes a node value.
pub fn node_scoped(definition: &Definition) -> bool {
    definition.allows(Scope::OrgNode) && !definition.protected
}

/// R5: a service or delegation profile is not assignable.
pub fn profile_problem(service: bool, delegation: bool) -> Option<FieldError> {
    (service || delegation).then(|| {
        at(
            ADMIN_PROFILE.to_owned(),
            PROFILE_NOT_ASSIGNABLE,
            "A service or delegation profile is never assigned to a person",
        )
    })
}

/// The hook.
pub(crate) struct TemplateHooks(pub(crate) OrgTree);

const COLLECTION: &str = "SELECT system_collection, tree_scope FROM collection WHERE tenant_id = $1 AND name = $2";
const PROFILE: &str = "SELECT service_principal, delegation FROM profile WHERE tenant_id = $1 AND name = $2";

fn tenant_of(tx: &Tx<'_, '_>) -> Option<Uuid> {
    tx.tenant().map(|tenant| tenant.as_uuid())
}

macro_rules! run {
    ($tx:expr, $query:expr, $fetch:ident) => {
        match $tx {
            Tx::Tenant(t) => $query.$fetch(t.conn()).await,
            Tx::PlatformFor(t, _) | Tx::Platform(t) => $query.$fetch(t.conn()).await,
        }
    };
}

impl TemplateHooks {
    async fn checks(
        &self,
        prefixes: &core_model::Prefixes,
        tx: &mut Tx<'_, '_>,
        after: &Record,
    ) -> Result<Vec<FieldError>, WriteError> {
        let mut problems = Vec::new();
        if after.get(NODE_TYPE).and_then(Value::as_str) == Some(ROOT_TYPE) {
            problems.push(at(
                NODE_TYPE.to_owned(),
                ROOT_TYPE_RESERVED,
                "A template never makes a root: its type is not 'root'",
            ));
        }
        let Some(tenant) = tenant_of(tx) else {
            return Ok(problems);
        };
        if let Some(Value::Object(settings)) = after.get(SETTINGS)
            && !settings.is_empty()
        {
            let view = core_settings::hooks::view_for_tx(&self.0.settings, tx).await?;
            problems.extend(setting_problems(settings, |key, value| {
                let definition = view.definition(key).filter(|d| node_scoped(d));
                let Some(definition) = definition else {
                    return Some(KeyProblem::NotNodeScoped);
                };
                match core_settings::service::value_ok(definition, value, Scope::OrgNode, &view) {
                    Ok(()) => None,
                    Err(failure) => Some(KeyProblem::Invalid(
                        core_settings::hooks::field_errors(prefixes, &failure)
                            .first()
                            .map_or_else(|| "VALIDATION_FAILED".to_owned(), |e| e.code().to_owned()),
                    )),
                }
            }));
        }
        if let Some(value) = after.get(SEED) {
            let seeds = seeds(value);
            let mut known: BTreeMap<String, bool> = BTreeMap::new();
            for (index, seed) in seeds.iter().enumerate() {
                let scoped = match known.get(&seed.collection) {
                    Some(scoped) => *scoped,
                    None => {
                        let query = sqlx::query_as::<_, (bool, String)>(COLLECTION)
                            .bind(tenant)
                            .bind(&seed.collection);
                        let row = run!(&mut *tx, query, fetch_optional)?;
                        // An unknown name is the reference guard's (`reference`, spec p2/08 G1).
                        let scoped = row.is_none_or(|(system, scope)| !system && scope == "node");
                        known.insert(seed.collection.clone(), scoped);
                        scoped
                    }
                };
                if !scoped {
                    problems.push(at(
                        format!("{SEED}/{index}/collection"),
                        SEED_COLLECTION_NOT_NODE_SCOPED,
                        format!("Records of {} do not sit at a node", seed.collection),
                    ));
                }
            }
            problems.extend(seed_problems(&seeds));
        }
        if let Some(name) = after.get(ADMIN_PROFILE).and_then(Value::as_str) {
            let query = sqlx::query_as::<_, (bool, bool)>(PROFILE).bind(tenant).bind(name);
            let row = run!(&mut *tx, query, fetch_optional)?;
            if let Some((service, delegation)) = row {
                problems.extend(profile_problem(service, delegation));
            }
        }
        Ok(problems)
    }
}

impl ValidatorHook for TemplateHooks {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move { self.checks(context.registry.prefixes(), tx, after).await }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // An update judges the merged template.
        StoredRead::each(
            &Trigger::AnyUpdate,
            TEMPLATES,
            &[NODE_TYPE, SETTINGS, SEED, ADMIN_PROFILE],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(collection: &str, key: &str, refs: &[(&str, &str, &str)]) -> Seed {
        Seed {
            collection: collection.to_owned(),
            key: key.to_owned(),
            attributes: Map::new(),
            references: refs
                .iter()
                .map(|(f, c, k)| ((*f).to_owned(), ((*c).to_owned(), (*k).to_owned())))
                .collect(),
        }
    }

    fn codes(errors: &[FieldError]) -> Vec<(String, String)> {
        errors
            .iter()
            .map(|e| (e.field.clone().unwrap_or_default(), e.code().to_owned()))
            .collect()
    }

    /// R4, R11: every seed after the seeds it references, ties in template order; a cycle has
    /// no order.
    #[test]
    fn seed_order_is_topological() {
        let seeds = [
            seed("tasks", "t1", &[("project", "projects", "p1")]),
            seed("projects", "p1", &[]),
            seed(
                "tasks",
                "t2",
                &[("parent", "tasks", "t1"), ("project", "projects", "p1")],
            ),
            seed("notes", "n1", &[]),
        ];
        assert_eq!(seed_order(&seeds), Some(vec![1, 0, 2, 3]));
        assert!(seed_problems(&seeds).is_empty());

        let cycle = [seed("a", "1", &[("r", "a", "2")]), seed("a", "2", &[("r", "a", "1")])];
        assert_eq!(seed_order(&cycle), None);
        assert_eq!(
            codes(&seed_problems(&cycle)),
            [("seed".to_owned(), SEED_CYCLE.to_owned())]
        );
        let own = [seed("a", "1", &[("r", "a", "1")])];
        assert_eq!(seed_order(&own), None);

        let dangling = [seed("a", "1", &[("r", "a", "missing")])];
        assert_eq!(
            codes(&seed_problems(&dangling)),
            [("seed/0/references/r".to_owned(), SEED_REFERENCE.to_owned())]
        );
        let repeated = [seed("a", "1", &[]), seed("b", "1", &[]), seed("a", "1", &[])];
        assert_eq!(
            codes(&seed_problems(&repeated)),
            [("seed/2/key".to_owned(), "uniqueItems".to_owned())]
        );
    }

    /// R5: a service or delegation profile is refused at `adminProfile`.
    #[test]
    fn admin_profile_is_assignable() {
        assert!(profile_problem(false, false).is_none());
        for (service, delegation) in [(true, false), (false, true), (true, true)] {
            let problem = profile_problem(service, delegation).unwrap_or_else(|| FieldError::new("", "", ""));
            assert_eq!(problem.pointer(), "/data/attributes/adminProfile");
            assert_eq!(problem.code(), PROFILE_NOT_ASSIGNABLE);
        }
    }

    /// R3: a key without the org-node scope, or protected, is `settingNotNodeScoped`; a value that
    /// fails its definition answers the check's code; both at `settings/<key>`.
    #[test]
    fn values_checked_against_definitions() {
        let definition = |scopes: Vec<Scope>, protected: bool| {
            let mut d: Definition = serde_json::from_value(json!({
                "key": "k", "label": "k", "description": "", "category": "c",
                "schema": {"type": "string"}, "default": "", "allowedScopes": [],
                "exposure": "admin", "writePermission": "MANAGE_SETTINGS", "owner": "core"
            }))
            .unwrap_or_else(|e| panic!("definition: {e}"));
            d.allowed_scopes = scopes;
            d.protected = protected;
            d
        };
        assert!(node_scoped(&definition(vec![Scope::Tenant, Scope::OrgNode], false)));
        assert!(!node_scoped(&definition(vec![Scope::Tenant], false)));
        assert!(!node_scoped(&definition(vec![Scope::OrgNode], true)));

        let mut settings = Map::new();
        settings.insert("branding.name".into(), json!("Acme"));
        settings.insert("ui.theme".into(), json!(7));
        settings.insert("api.limit".into(), json!(5));
        let errors = setting_problems(&settings, |key, value| match key {
            "ui.theme" if !value.is_string() => Some(KeyProblem::Invalid("type".into())),
            "api.limit" => Some(KeyProblem::NotNodeScoped),
            _ => None,
        });
        assert_eq!(
            codes(&errors),
            [
                ("settings/api.limit".to_owned(), SETTING_NOT_NODE_SCOPED.to_owned()),
                ("settings/ui.theme".to_owned(), "type".to_owned()),
            ]
        );
        assert_eq!(errors[0].pointer(), "/data/attributes/settings/api.limit");
    }

    /// R11: the id is derived from the node, the collection and the key.
    #[test]
    fn seed_id_is_derived_from_the_node() {
        assert_eq!(
            SEED_NAMESPACE,
            Uuid::new_v5(&Uuid::NAMESPACE_URL, b"kn-org-node-seed"),
            "the namespace is UUIDv5(URL, kn-org-node-seed)"
        );
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        assert_eq!(seed_id(a, "tasks", "t1"), seed_id(a, "tasks", "t1"));
        assert_ne!(seed_id(a, "tasks", "t1"), seed_id(b, "tasks", "t1"));
        assert_ne!(seed_id(a, "tasks", "t1"), seed_id(a, "notes", "t1"));
        assert_ne!(seed_id(a, "tasks", "t1"), seed_id(a, "tasks", "t2"));
        assert_eq!(
            seed_id(a, "tasks", "t1"),
            Uuid::new_v5(&SEED_NAMESPACE, format!("{a}/tasks/t1").as_bytes())
        );
    }
}
