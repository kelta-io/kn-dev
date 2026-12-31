//! The parts of a caller's catalog and which of them a call reads (kn-dev spec p8/37 R1–R5a; a
//! security path).
//!
//! [`needs`] is the one table: a closed `match` from a tool to its parts. A tool without an arm
//! has no needs, so a call of it is unknown before any read. [`Source`] reads the parts, the ones
//! a call needs together (R4), from the platform or from the process's [`CatalogCache`]; the
//! catalog built from them answers as the whole catalog would (R5).
//!
//! Core's definitions list names every active collection, readable or not. A name leaves kn-mcp
//! only through [`Catalog::enum_of`] and [`Catalog::list_collections`], which filter by the
//! caller's permissions (R5a).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use futures::future::BoxFuture;
use http::StatusCode;
use serde_json::Value;

use crate::automation::{self, Automation, Flows};
use crate::cache::{CatalogCache, Key, What};
use crate::catalog::{self, Catalog, ConfigType};
use crate::metrics::{CacheOutcome, CatalogPart, Metrics};
use crate::platform::{Api, ApiCall, ApiError};
use crate::servers::Address;
use crate::tree::Reach;
use crate::{components, describe, operations, view};

/// The attributes of the index read (R6: core answers this fieldset without building a schema).
pub const INDEX_FIELDS: &str = "name,displayName,systemCollection";
/// The attributes of the summary read: the schema only for its `description`, which core serves
/// nowhere else, and is dropped at once.
pub const SUMMARY_FIELDS: &str = "name,displayName,systemCollection,schema,schemaHash";
/// The attributes of a definition read.
pub const DEFINITION_FIELDS: &str = "name,schema";

/// Which collections a call reads the definition of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Defined {
    /// None.
    Nothing,
    /// The one its `collection` argument names.
    Argument,
    /// The ones the view it draws names (R3), read once the definition is known.
    View,
    /// Every one: the whole catalog the narrow ones are compared with.
    #[cfg(test)]
    Every,
}

/// The parts one call reads beside the permissions (R2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Needs {
    /// The summary in place of the index.
    pub summary: bool,
    /// The definitions.
    pub definitions: Defined,
    /// `GET /api/me`.
    pub me: bool,
    /// The launchable flows.
    pub flows: bool,
    /// The direct module actions.
    pub actions: bool,
    /// The config types, for a config reader.
    pub config_types: bool,
}

impl Needs {
    /// The index and the permissions: what every call reads.
    pub const INDEX: Self = Self {
        summary: false,
        definitions: Defined::Nothing,
        me: false,
        flows: false,
        actions: false,
        config_types: false,
    };
    /// Every part a listing is built from.
    pub const LIST: Self = Self {
        me: true,
        flows: true,
        actions: true,
        config_types: true,
        ..Self::INDEX
    };
    /// Every part a listing at `address` is built from (kn-dev spec p8/41 R15): the config types
    /// are the admin address's, the caller's id, flows and actions the user address's.
    pub fn list(address: Address) -> Self {
        let user = address == Address::User;
        Self {
            me: user,
            flows: user,
            actions: user,
            config_types: !user,
            ..Self::LIST
        }
    }
    /// `list_collections` and `kn://collections`.
    pub const SUMMARY: Self = Self {
        summary: true,
        ..Self::INDEX
    };
    /// Every part there is (R5's test).
    #[cfg(test)]
    pub(crate) const WHOLE: Self = Self {
        summary: true,
        definitions: Defined::Every,
        ..Self::LIST
    };
}

/// The parts a call of `tool` reads (R2), `None` for a name that is no tool of this binary: the
/// call is then the unknown-tool error, before any read. A new tool gets its arm here, or
/// `catalog::tests::each_tool_reads_its_parts_and_no_other` fails.
pub fn needs(tool: &str) -> Option<Needs> {
    let index = Needs::INDEX;
    Some(match tool {
        catalog::LIST_COLLECTIONS => Needs::SUMMARY,
        catalog::DESCRIBE_COLLECTION
        | catalog::LIST_RECORDS
        | catalog::GET_RECORD
        | catalog::DELETE_RECORD => index,
        catalog::CREATE_RECORD | catalog::UPDATE_RECORD => Needs {
            definitions: Defined::Argument,
            ..index
        },
        catalog::SEED_RECORDS => Needs {
            definitions: Defined::Argument,
            config_types: true,
            ..index
        },
        catalog::LIST_CONFIG_TYPES
        | catalog::DESCRIBE_CONFIG_TYPE
        | catalog::LIST_CONFIG_ITEMS
        | catalog::GET_CONFIG_ITEM
        | catalog::PLAN_CONFIG
        | catalog::APPLY_CONFIG
        | catalog::EXPORT_CONFIG => Needs {
            config_types: true,
            ..index
        },
        view::SHOW_VIEW | view::SHOW_RECORD | crate::open::VIEW_OPEN => Needs {
            definitions: Defined::View,
            ..index
        },
        view::VIEW_REQUEST
        | components::DESCRIBE_VIEW_COMPONENTS
        | crate::reports::DESCRIBE_REPORT_FORMAT
        | crate::reports::SHOW_REPORT => index,
        automation::DESCRIBE_FLOW | automation::RUN_FLOW | automation::LIST_FLOW_RUNS => Needs {
            flows: true,
            ..index
        },
        automation::LIST_APPROVALS => Needs { me: true, ..index },
        // Kn-dev spec p8/41 R5: what a listing reads, from the cache; the transport narrows it to
        // the address ([`Needs::list`]).
        describe::DESCRIBE_TOOL => Needs::LIST,
        automation::GET_FLOW_RUN | automation::SUBMIT_FOR_APPROVAL | automation::SEARCH => index,
        action if automation::is_action_name(action) => Needs {
            actions: true,
            ..index
        },
        operation
            if operations::generated(operation).is_some()
                || operations::draft(operation).is_some() =>
        {
            index
        }
        _ => return None,
    })
}

/// The name of one part of one caller's catalog.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PartKey {
    /// The collections core lists.
    Index,
    /// The caller's permissions.
    Permissions,
    /// One collection's schema.
    Definition(String),
    /// The index with each description and schema hash.
    Summary,
    /// The caller's id.
    Me,
    /// The flows the caller may launch.
    Flows,
    /// The direct module actions the caller may call.
    Actions,
    /// The served config types.
    ConfigTypes,
}

impl PartKey {
    /// The metrics' label of this part: no collection is one.
    pub fn label(&self) -> CatalogPart {
        match self {
            Self::Index => CatalogPart::Index,
            Self::Permissions => CatalogPart::Permissions,
            Self::Definition(_) => CatalogPart::Definition,
            Self::Summary => CatalogPart::Summary,
            Self::Me => CatalogPart::Me,
            Self::Flows => CatalogPart::Flows,
            Self::Actions => CatalogPart::Actions,
            Self::ConfigTypes => CatalogPart::ConfigTypes,
        }
    }

    /// The bytes the name itself holds.
    pub fn weight(&self) -> usize {
        match self {
            Self::Definition(name) => name.len() * 2,
            _ => 0,
        }
    }
}

/// One collection of the index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Its name.
    pub name: String,
    /// Its label.
    pub display_name: Option<String>,
    /// A system collection.
    pub system: bool,
    /// Its schema's `description` (the summary only).
    pub description: Option<String>,
    /// `schemaHash` (the summary only).
    pub schema_hash: Option<String>,
}

impl Entry {
    /// The entry of a `collection-definitions` resource, `None` without a name.
    pub fn of(resource: &Value) -> Option<Self> {
        let attributes = resource.get("attributes")?;
        let text = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            name: text(attributes.get("name")).or_else(|| text(resource.get("id")))?,
            display_name: text(attributes.get("displayName")),
            system: attributes
                .get("systemCollection")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            description: text(attributes.pointer("/schema/description")),
            schema_hash: text(attributes.get("schemaHash")),
        })
    }
}

/// The collections core lists, by name, at most `max-collections`. It names collections the
/// caller cannot read: only [`Catalog`]'s permission filter may show a name of it (R5a).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Index {
    /// The collections.
    pub entries: Vec<Entry>,
    /// Core listed more.
    pub truncated: bool,
}

impl Index {
    /// The index of `entries`, sorted, the first `max` kept.
    pub fn of(mut entries: Vec<Entry>, max: usize) -> Self {
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        entries.dedup_by(|a, b| a.name == b.name);
        let truncated = entries.len() > max;
        entries.truncate(max);
        entries.shrink_to_fit();
        Self { entries, truncated }
    }
}

/// The value of one part. Nothing but a part of the catalog can be one, so nothing else can be
/// kept (R7).
#[derive(Clone, Debug)]
pub enum Part {
    /// [`PartKey::Index`] or [`PartKey::Summary`].
    Index(Arc<Index>),
    /// [`PartKey::Permissions`]: the `principal-permissions` attributes.
    Permissions(Arc<Value>),
    /// [`PartKey::Definition`]: the collection's schema.
    Definition(Arc<Value>),
    /// [`PartKey::Me`].
    Me(Option<Arc<str>>),
    /// [`PartKey::Flows`].
    Flows(Arc<Flows>),
    /// [`PartKey::Actions`].
    Actions(Arc<Vec<automation::Action>>),
    /// [`PartKey::ConfigTypes`].
    ConfigTypes(Arc<Vec<ConfigType>>),
}

impl Part {
    /// About how many bytes this part holds.
    pub fn weight(&self) -> usize {
        let text = |text: &Option<String>| text.as_ref().map_or(0, String::len);
        match self {
            Self::Index(index) => index
                .entries
                .iter()
                .map(|entry| {
                    size_of::<Entry>()
                        + entry.name.len()
                        + text(&entry.display_name)
                        + text(&entry.description)
                        + text(&entry.schema_hash)
                })
                .sum(),
            Self::Permissions(value) | Self::Definition(value) => weigh(value),
            Self::Me(id) => id.as_ref().map_or(0, |id| id.len()),
            Self::Flows(flows) => flows
                .list
                .iter()
                .map(|flow| {
                    size_of::<automation::Flow>()
                        + flow.id.len()
                        + flow.name.len()
                        + flow.display_name.len()
                        + weigh(&flow.description)
                        + text(&flow.collection)
                        + flow.input_schema.as_ref().map_or(0, weigh)
                })
                .sum(),
            Self::Actions(actions) => actions
                .iter()
                .map(|action| {
                    size_of::<automation::Action>()
                        + action.key.len()
                        + action.module.len()
                        + action.display_name.len()
                        + action.description.len()
                        + weigh(&action.input_schema)
                })
                .sum(),
            Self::ConfigTypes(types) => types
                .iter()
                .map(|one| size_of::<ConfigType>() + one.name.len())
                .sum(),
        }
    }
}

/// About how many bytes `value` holds on the heap and in its own place.
pub fn weigh(value: &Value) -> usize {
    // One member of a map beside its key's text and its value: the key's own place, its hash and
    // its slot in the index.
    const MEMBER: usize = size_of::<String>() + 24;
    size_of::<Value>()
        + match value {
            Value::String(text) => text.capacity(),
            Value::Array(items) => items.iter().map(weigh).sum(),
            Value::Object(members) => members
                .iter()
                .map(|(key, member)| MEMBER + key.len() + weigh(member))
                .sum(),
            _ => 0,
        }
}

/// The definitions of some collections, by name.
pub type Schemas = BTreeMap<String, Arc<Value>>;

/// Reads definitions for a view's check (R3).
pub trait Definitions: Send + Sync {
    /// The schemas of `names`, or of every collection for `None`; a collection core does not
    /// answer is left out.
    ///
    /// # Errors
    /// The platform's [`ApiError`].
    fn schemas<'a>(
        &'a self,
        names: Option<Vec<String>>,
    ) -> BoxFuture<'a, Result<Schemas, ApiError>>;
}

/// The bounds the parts are read with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// The record catalog's.
    pub catalog: catalog::Limits,
    /// The automation catalog's.
    pub automation: automation::Limits,
}

/// The process's cache and whose entries a call may use.
#[derive(Clone, Debug)]
pub struct Kept {
    /// The cache.
    pub cache: CatalogCache,
    /// The call's key.
    pub key: Key,
}

/// The parts of one call, built.
#[derive(Clone, Debug)]
pub struct Read {
    /// The record catalog.
    pub catalog: Catalog,
    /// The automation catalog; the parts the call did not need are empty in it.
    pub automation: Automation,
}

/// Reads the parts one call needs.
pub struct Source<'a> {
    api: &'a dyn Api,
    kept: Option<&'a Kept>,
    bounds: Bounds,
    reach: Reach,
    metrics: &'a Metrics,
    deadline: Option<tokio::time::Instant>,
    /// Reads every part again and stores it (R8, R10).
    fresh: bool,
    held: AtomicBool,
    parts: AtomicUsize,
    cached: AtomicUsize,
    spent: Mutex<Duration>,
}

impl<'a> Source<'a> {
    /// The parts of the caller of `api`, without a cache.
    pub fn new(api: &'a dyn Api, bounds: Bounds, reach: Reach, metrics: &'a Metrics) -> Self {
        Self {
            api,
            kept: None,
            bounds,
            reach,
            metrics,
            deadline: None,
            fresh: false,
            held: AtomicBool::new(false),
            parts: AtomicUsize::new(0),
            cached: AtomicUsize::new(0),
            spent: Mutex::new(Duration::ZERO),
        }
    }

    /// This source with the process's cache; a call waits for another's read until `deadline`.
    #[must_use]
    pub fn with_cache(
        mut self,
        kept: Option<&'a Kept>,
        deadline: Option<tokio::time::Instant>,
    ) -> Self {
        self.kept = kept;
        self.deadline = deadline;
        self
    }

    /// This source answering nothing from the cache; what it reads is stored (R8, R10).
    #[must_use]
    pub fn fresh(mut self) -> Self {
        self.fresh = true;
        self
    }

    /// The address the call came to (kn-dev spec p8/41 R14).
    pub fn address(&self) -> Address {
        self.bounds.catalog.address
    }

    /// Whether any part so far was read before this call began (a kept part, or another call's
    /// read this one joined): a refusal that rests on one is decided again (R10).
    pub fn held(&self) -> bool {
        self.held.load(Ordering::Relaxed)
    }

    /// The time this source has waited for parts.
    pub fn spent(&self) -> Duration {
        *self
            .spent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The parts of `needs`, sent together (R4), built into the caller's catalogs. `collection` is
    /// the call's `collection` argument, for [`Defined::Argument`].
    ///
    /// # Errors
    /// The [`ApiError`] of the index, the permissions, a definition, `GET /api/me` or the flows,
    /// in that order. A failed actions read leaves the action tools out, a failed types read the
    /// config tools; below the root a `403` of `me` or the flows leaves their tools out (p9/06
    /// R54).
    pub async fn read(&self, needs: Needs, collection: Option<&str>) -> Result<Read, ApiError> {
        let started = Instant::now();
        let read = self.read_parts(needs, collection).await;
        self.count(started.elapsed());
        // The floor of every `tools/list`, and of a `tools/call` the cache does not answer.
        tracing::info!(
            duration_ms = started.elapsed().as_secs_f64() * 1000.0,
            collections = read
                .as_ref()
                .map_or(0, |read| read.catalog.collections().len()),
            parts = self.parts.load(Ordering::Relaxed),
            cached = self.cached.load(Ordering::Relaxed),
            "mcp catalog read"
        );
        read
    }

    async fn read_parts(&self, needs: Needs, collection: Option<&str>) -> Result<Read, ApiError> {
        // Kn-dev spec p9/06 R54: below the root a refused definitions read is not asked.
        let refused = self.reach.catalog_refused();
        let index = async {
            if refused {
                return Ok(Arc::new(Index::default()));
            }
            let part = if needs.summary {
                PartKey::Summary
            } else {
                PartKey::Index
            };
            match self.one(part).await? {
                Part::Index(index) => Ok(index),
                _ => Err(ApiError::Answer),
            }
        };
        let permissions = async {
            let permissions = match self.one(PartKey::Permissions).await {
                Ok(Part::Permissions(permissions)) => permissions,
                Ok(_) => return (Err(ApiError::Answer), None),
                Err(error) => return (Err(error), None),
            };
            // The one read that waits for another: only a config reader's.
            let types = if needs.config_types
                && !refused
                && catalog::holds(&permissions, catalog::VIEW_SETUP)
            {
                match self.one(PartKey::ConfigTypes).await {
                    Ok(Part::ConfigTypes(types)) => Some(types),
                    _ => None,
                }
            } else {
                None
            };
            (Ok(permissions), types)
        };
        let definition = async {
            match (needs.definitions, collection) {
                (Defined::Argument, Some(name)) if !refused && !name.is_empty() => {
                    self.definitions(Some(vec![name.to_owned()])).await
                }
                #[cfg(test)]
                (Defined::Every, _) if !refused => self.definitions(None).await,
                _ => Ok(Schemas::new()),
            }
        };
        let me = async {
            if !needs.me {
                return Ok(None);
            }
            match self.one(PartKey::Me).await? {
                Part::Me(id) => Ok(id),
                _ => Err(ApiError::Answer),
            }
        };
        let flows = async {
            if !needs.flows {
                return Ok(Arc::default());
            }
            match self.one(PartKey::Flows).await? {
                Part::Flows(flows) => Ok(flows),
                _ => Err(ApiError::Answer),
            }
        };
        let actions = async {
            if !needs.actions || self.bounds.automation.max_action_tools == 0 {
                return Arc::default();
            }
            match self.one(PartKey::Actions).await {
                Ok(Part::Actions(actions)) => actions,
                Ok(_) => Arc::default(),
                Err(error) => {
                    tracing::warn!(error = ?error, "the module actions could not be read; the action tools are left out");
                    Arc::default()
                }
            }
        };
        let (index, (permissions, types), definition, me, flows, actions) =
            futures::join!(index, permissions, definition, me, flows, actions);
        let mut catalog = Catalog::from_parts(index?.as_ref(), permissions?)
            .with_types(types)
            .with_bounds(self.bounds.catalog);
        catalog.define(&definition?);
        let below = |error: &ApiError| {
            self.reach.is_below_root()
                && matches!(error, ApiError::Api { status, .. } if *status == StatusCode::FORBIDDEN)
        };
        let limits = self.bounds.automation;
        let automation = match (me, flows) {
            (Ok(me), Ok(flows)) => Automation::from_parts(&catalog, me, flows, actions, limits),
            (Err(error), _) | (Ok(_), Err(error)) => {
                if !below(&error) {
                    return Err(error);
                }
                Automation::refused(&catalog, limits)
            }
        };
        Ok(Read {
            catalog,
            automation,
        })
    }

    fn count(&self, spent: Duration) {
        *self
            .spent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) += spent;
    }

    async fn one(&self, part: PartKey) -> Result<Part, ApiError> {
        let label = part.label();
        let what = What::One(part);
        let parts = self.ask(&what, label).await?;
        parts
            .first()
            .map(|(_, part)| part.clone())
            .ok_or(ApiError::Answer)
    }

    /// The schemas of `names`, each kept one from the cache and the others in one read; every
    /// collection's for `None`, always read again (R3's last check decides a refusal).
    async fn definitions(&self, names: Option<Vec<String>>) -> Result<Schemas, ApiError> {
        let mut found = Schemas::new();
        let mut take = |parts: &[(PartKey, Part)]| {
            for (key, part) in parts {
                if let (PartKey::Definition(name), Part::Definition(schema)) = (key, part) {
                    found.insert(name.clone(), schema.clone());
                }
            }
        };
        let what = match names {
            None => What::EveryDefinition,
            Some(mut names) => {
                names.sort();
                names.dedup();
                if let Some(kept) = self.kept.filter(|_| !self.fresh) {
                    let held = kept.cache.held_definitions(&kept.key, &names);
                    for _ in &held {
                        self.seen(CatalogPart::Definition, CacheOutcome::Hit);
                    }
                    names.retain(|name| {
                        !held.iter().any(
                            |(key, _)| matches!(key, PartKey::Definition(held) if held == name),
                        )
                    });
                    take(&held);
                }
                if names.is_empty() {
                    return Ok(found);
                }
                What::Definitions(names)
            }
        };
        let parts = self.ask(&what, CatalogPart::Definition).await?;
        take(&parts);
        Ok(found)
    }

    fn seen(&self, part: CatalogPart, outcome: CacheOutcome) {
        self.parts.fetch_add(1, Ordering::Relaxed);
        if matches!(outcome, CacheOutcome::Hit | CacheOutcome::Joined) {
            self.held.store(true, Ordering::Relaxed);
            self.cached.fetch_add(1, Ordering::Relaxed);
        }
        self.metrics.catalog_cache(part, outcome);
    }

    async fn ask(&self, what: &What, label: CatalogPart) -> Result<crate::cache::Parts, ApiError> {
        let fresh = self.fresh || *what == What::EveryDefinition;
        let send = || -> BoxFuture<'_, Result<Vec<(PartKey, Part)>, ApiError>> {
            Box::pin(send(self.api, what, self.bounds))
        };
        let (answer, outcome) = match self.kept {
            Some(kept) => {
                kept.cache
                    .read(&kept.key, what, fresh, self.deadline, send)
                    .await
            }
            None => (send().await.map(Arc::new), CacheOutcome::Bypass),
        };
        self.seen(label, outcome);
        if !matches!(outcome, CacheOutcome::Hit | CacheOutcome::Joined) {
            self.metrics.catalog_read(label, answer.is_ok());
        }
        answer
    }
}

impl Definitions for Source<'_> {
    fn schemas<'a>(
        &'a self,
        names: Option<Vec<String>>,
    ) -> BoxFuture<'a, Result<Schemas, ApiError>> {
        Box::pin(async move {
            let started = Instant::now();
            let read = self.definitions(names).await;
            self.count(started.elapsed());
            read
        })
    }
}

/// Sends the read of `what` and builds its parts. A part is whole or an error, never cut short.
async fn send(
    api: &dyn Api,
    what: &What,
    bounds: Bounds,
) -> Result<Vec<(PartKey, Part)>, ApiError> {
    let max = bounds.catalog.max_collections;
    let part = match what {
        What::Definitions(names) => return definitions(api, Some(names), max).await,
        What::EveryDefinition => return definitions(api, None, max).await,
        What::One(PartKey::Definition(name)) => {
            return definitions(api, Some(std::slice::from_ref(name)), max).await;
        }
        What::One(part) => part,
    };
    let value = match part {
        PartKey::Index | PartKey::Summary => {
            let fields = if *part == PartKey::Index {
                INDEX_FIELDS
            } else {
                SUMMARY_FIELDS
            };
            let mut entries = Vec::new();
            pages(api, fields, None, max, |resource| {
                entries.extend(Entry::of(&resource));
            })
            .await?;
            Part::Index(Arc::new(Index::of(entries, max)))
        }
        PartKey::Permissions => {
            let mut document = api
                .send(ApiCall::get(&["me", "permissions"], Vec::new()))
                .await?;
            Part::Permissions(Arc::new(
                document
                    .pointer_mut("/data/attributes")
                    .map(Value::take)
                    .unwrap_or(Value::Null),
            ))
        }
        PartKey::Me => {
            let document = api.send(ApiCall::get(&["me"], Vec::new())).await?;
            Part::Me(
                document
                    .pointer("/data/id")
                    .and_then(Value::as_str)
                    .map(Arc::from),
            )
        }
        PartKey::Flows => {
            let max = bounds.automation.max_flows;
            let read = automation::launchable_flows(api, max).await?;
            Part::Flows(Arc::new(Flows::of(&read, max)))
        }
        PartKey::Actions => {
            let max = bounds.automation.max_action_tools;
            let read = automation::pages(api, &["module-actions"], Vec::new(), max).await?;
            Part::Actions(Arc::new(automation::Action::list(&read, max)))
        }
        PartKey::ConfigTypes => {
            let document = api
                .send(ApiCall::get(&["admin", "config", "types"], Vec::new()))
                .await?;
            Part::ConfigTypes(Arc::new(
                ConfigType::list(&document).ok_or(ApiError::Answer)?,
            ))
        }
        PartKey::Definition(_) => return Err(ApiError::Answer),
    };
    Ok(vec![(part.clone(), value)])
}

async fn definitions(
    api: &dyn Api,
    names: Option<&[String]>,
    max: usize,
) -> Result<Vec<(PartKey, Part)>, ApiError> {
    let filter = match names {
        None => None,
        Some([name]) => Some(("filter[name]".to_owned(), name.clone())),
        Some(names) => Some(("filter[name][in]".to_owned(), names.join(","))),
    };
    let mut found = Vec::new();
    pages(api, DEFINITION_FIELDS, filter, max, |mut resource| {
        let name = resource
            .pointer("/attributes/name")
            .or_else(|| resource.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let schema = resource
            .pointer_mut("/attributes/schema")
            .map(Value::take)
            .unwrap_or(Value::Null);
        if let Some(name) = name {
            found.push((
                PartKey::Definition(name),
                Part::Definition(Arc::new(schema)),
            ));
        }
    })
    .await?;
    Ok(found)
}

/// The definitions pages with the sparse fieldset `fields`, until there are more than `max` (one
/// more than the bound tells a full list from a cut one) or the last page. Each resource is moved
/// out of its page, never copied: a page's schemas are what bounds kn-mcp's memory.
async fn pages(
    api: &dyn Api,
    fields: &str,
    filter: Option<(String, String)>,
    max: usize,
    mut each: impl FnMut(Value),
) -> Result<(), ApiError> {
    let page_size = catalog::DEFINITIONS_PAGE_SIZE.min(max.max(1));
    let mut read = 0usize;
    let mut number = 1usize;
    while read <= max {
        let mut query = vec![
            ("page[size]".to_owned(), page_size.to_string()),
            ("page[number]".to_owned(), number.to_string()),
            (
                "fields[collection-definitions]".to_owned(),
                fields.to_owned(),
            ),
        ];
        query.extend(filter.clone());
        let mut document = api
            .send(ApiCall::get(&["collection-definitions"], query))
            .await?;
        let page = match document.get_mut("data").map(Value::take) {
            Some(Value::Array(page)) => page,
            _ => return Err(ApiError::Answer),
        };
        let last = page.len() < page_size || document.pointer("/links/next").is_none();
        read += page.len();
        page.into_iter().for_each(&mut each);
        if last {
            break;
        }
        number += 1;
    }
    Ok(())
}
