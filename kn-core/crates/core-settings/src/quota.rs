//! Quotas as settings (kn-dev spec p2/06): a quota is a setting definition with a `quota` member
//! (the counter, as data), its limit is the setting's effective value (`null`: no limit).
//!
//! - [`QuotaSpec`]: the `quota` member and definition check 7 ([`check_definition`]).
//! - [`Quotas`]: the catalog of every definition with a `quota`, read from `setting_definition`
//!   at startup and changed only by its `ConfigChanged` handler ([`Quotas::apply`], rule 3). It
//!   is the [`QuotaRules`] of the write pipeline's quota stage (core-metadata `quota`).
//! - [`usage`]: a quota's usage for `meta.usage` on admin reads.
//! - [`QuotaMeter`]: `consume` and `record` of a `period` quota, on the tenant table
//!   `quota_usage`.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, OnceLock};

use core_events::{ConfigDelivery, ConfigRegistry};
use core_metadata::WriteError;
use core_metadata::quota::{QuotaRule, QuotaRules};
use core_metadata::store::{self, Matching, Tx};
use core_model::{CollectionSpec, SystemCollectionRegistry, Tenancy};
use futures::future::BoxFuture;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};
use kn_db::{Db, TenantId, TenantTx};
use kn_settings::{Definition, Exposure, Scope, Settings, SettingsError};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The `quota` category every quota definition carries.
pub const CATEGORY: &str = "quota";

/// The label of the catalog's platform transaction.
pub const CATALOG_TX: &str = "settings.quotas";

/// How a quota counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Counter {
    /// The matching rows of a collection, counted live.
    Count,
    /// Usage recorded per UTC period in `quota_usage`.
    Period,
}

impl Counter {
    /// The JSON form.
    pub fn as_str(self) -> &'static str {
        match self {
            Counter::Count => "count",
            Counter::Period => "period",
        }
    }
}

/// A UTC calendar period of a `period` quota.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Period {
    /// A UTC day.
    Day,
    /// A UTC calendar month.
    Month,
}

impl Period {
    fn first_day(self, date: Date) -> Date {
        match self {
            Period::Day => date,
            Period::Month => date.first_of_month(),
        }
    }

    /// The start of the period holding `at`.
    pub fn start_of(self, at: Timestamp) -> Timestamp {
        let date = self.first_day(at.to_zoned(TimeZone::UTC).date());
        date.to_zoned(TimeZone::UTC).map(|z| z.timestamp()).unwrap_or(at)
    }

    /// The end (exclusive) of the period starting at `start`.
    pub fn end_of(self, start: Timestamp) -> Timestamp {
        let zoned = start.to_zoned(TimeZone::UTC);
        let next = match self {
            Period::Day => zoned.checked_add(1.day()),
            Period::Month => zoned.checked_add(1.month()),
        };
        next.map(|z| z.timestamp()).unwrap_or(start)
    }

    /// Whether `at` is the start of a period.
    pub fn is_start(self, at: Timestamp) -> bool {
        self.start_of(at) == at
    }
}

/// The `count` quotas whose `collection` is a resource its owner counts, not a collection: no
/// write runs the quota stage on it, and its usage comes from the owner's [`OwnedCount`]
/// (`module-versions`: a tenant's own module versions, spec p4/01 C19).
pub const OWNED_COUNTS: &[&str] = &["module-versions"];

/// The live count of an owner-counted resource (one of [`OWNED_COUNTS`]) in the transaction's
/// tenant.
pub trait OwnedCount: Send + Sync {
    /// How many the tenant holds.
    fn count<'a>(&'a self, tx: &'a mut TenantTx<'_>) -> BoxFuture<'a, Result<i64, WriteError>>;
}

/// A definition's `quota` member (spec p2/06 → Quota definition contract).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuotaSpec {
    /// `count` or `period`.
    pub counter: Counter,
    /// `count`: the collection counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<String>,
    /// `count`: field → the values a counted row's field holds.
    #[serde(default, rename = "where", skip_serializing_if = "Option::is_none")]
    pub matching: Option<BTreeMap<String, Vec<Value>>>,
    /// `count`: the field the limit applies to separately.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per: Option<String>,
    /// `count`: a `DATETIME` field; a row whose value is set and past does not count (kn-dev spec
    /// p5/11: an expired signup holds no seat).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
    /// `period`: `day` or `month`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period: Option<Period>,
}

/// The JSON type of a scalar field type's values; `None` for a type a `where` cannot name.
fn scalar_kind(type_key: &str) -> Option<&'static str> {
    match type_key {
        "BOOLEAN" => Some("boolean"),
        "INTEGER" | "LONG" | "DOUBLE" | "NUMBER" | "PERCENT" => Some("number"),
        "LOOKUP" | "MASTER_DETAIL" | "JSON" | "ARRAY" | "MULTI_PICKLIST" => None,
        _ => Some("string"),
    }
}

fn kind_of(value: &Value) -> &'static str {
    match value {
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        _ => "other",
    }
}

/// Definition check 7 (spec p2/06): `quota` (the record's member, as written) of `definition`,
/// against `collections`, the collections of the owner's package (kernel ones for core).
pub fn check_definition(quota: &Value, definition: &Definition, collections: &[CollectionSpec]) -> Vec<String> {
    let mut problems = Vec::new();
    let spec: QuotaSpec = match serde_json::from_value(quota.clone()) {
        Ok(spec) => spec,
        Err(error) => return vec![format!("quota: {error}")],
    };
    // `null` is "no limit"; a quota with a measured ceiling (kn-dev spec p9/01 R23:
    // `quota.max-org-nodes`) is a plain integer, never unlimited.
    let schema_ok = definition.schema.as_object().is_some_and(|schema| {
        (schema.get("type") == Some(&json!(["integer", "null"])) || schema.get("type") == Some(&json!("integer")))
            && schema.get("minimum") == Some(&json!(0))
            && schema
                .keys()
                .all(|k| ["type", "minimum", "maximum", "title", "description"].contains(&k.as_str()))
    });
    if !schema_ok {
        problems.push(
            "a quota's schema is {\"type\": [\"integer\", \"null\"] or \"integer\", \"minimum\": 0} (maximum, title and description allowed)"
                .to_owned(),
        );
    }
    if definition
        .allowed_scopes
        .iter()
        .any(|s| !matches!(s, Scope::Platform | Scope::Tier | Scope::Tenant))
    {
        problems.push("a quota's allowedScopes are platform, tier and tenant only".to_owned());
    }
    if !definition.protected {
        problems.push("a quota is protected".to_owned());
    }
    if definition.category != CATEGORY {
        problems.push(format!("a quota's category is {CATEGORY}"));
    }
    if definition.exposure == Exposure::Client {
        problems.push("a quota's exposure is admin or platform".to_owned());
    }
    match spec.counter {
        Counter::Period => {
            if spec.collection.is_some() || spec.matching.is_some() || spec.per.is_some() {
                problems.push("quota: a period quota has no collection, where or per".to_owned());
            }
            if spec.period.is_none() {
                problems.push("quota: a period quota names its period (day or month)".to_owned());
            }
        }
        Counter::Count => {
            if spec.period.is_some() {
                problems.push("quota: a count quota has no period".to_owned());
            }
            let Some(name) = &spec.collection else {
                problems.push("quota: a count quota names its collection".to_owned());
                return problems;
            };
            if OWNED_COUNTS.contains(&name.as_str()) {
                if spec.matching.is_some() || spec.per.is_some() || spec.expires.is_some() {
                    problems.push(format!("quota: {name} is counted by its owner, with no where or per"));
                }
                return problems;
            }
            let Some(collection) = collections.iter().find(|c| &c.name == name) else {
                problems.push(format!("quota: collection {name} is not a collection of its package"));
                return problems;
            };
            if collection.tenancy != Tenancy::Tenant {
                problems.push(format!("quota: collection {name} is not a tenant collection"));
            }
            for (field, values) in spec.matching.iter().flatten() {
                let Some(spec) = collection.fields.iter().find(|f| &f.name == field) else {
                    problems.push(format!("quota: where names {field}, not a field of {name}"));
                    continue;
                };
                // Kn-dev spec p11/02 R32: a reference is only asked to be empty.
                if spec.reference.is_some() && values.as_slice() == [Value::Null] {
                    continue;
                }
                let kind = match (&spec.reference, scalar_kind(&spec.type_key)) {
                    (None, Some(kind)) => kind,
                    _ => {
                        problems.push(format!("quota: where field {field} is not a scalar field"));
                        continue;
                    }
                };
                if values.is_empty() {
                    problems.push(format!("quota: where {field} lists no value"));
                }
                if values.iter().any(|v| kind_of(v) != kind) {
                    problems.push(format!("quota: where {field} holds a value that is not a {kind}"));
                }
            }
            if let Some(expires) = &spec.expires {
                match collection.fields.iter().find(|f| &f.name == expires) {
                    Some(f) if f.type_key == "DATETIME" => {}
                    Some(_) => problems.push(format!("quota: expires {expires} is not a DATETIME field")),
                    None => problems.push(format!("quota: expires names {expires}, not a field of {name}")),
                }
            }
            if let Some(per) = &spec.per {
                match collection.fields.iter().find(|f| &f.name == per) {
                    Some(f) if f.type_key == "LOOKUP" || f.type_key == "MASTER_DETAIL" => {}
                    Some(_) => problems.push(format!("quota: per {per} is not a LOOKUP or MASTER_DETAIL field")),
                    None => problems.push(format!("quota: per names {per}, not a field of {name}")),
                }
            }
        }
    }
    problems
}

/// One quota of the catalog.
#[derive(Clone, Debug, PartialEq)]
pub struct Quota {
    /// The setting key.
    pub key: String,
    /// The setting's label.
    pub label: String,
    /// Its `quota` member.
    pub spec: QuotaSpec,
}

impl Quota {
    fn rule(&self) -> Option<QuotaRule> {
        if self.spec.counter != Counter::Count
            || self
                .spec
                .collection
                .as_deref()
                .is_some_and(|c| OWNED_COUNTS.contains(&c))
        {
            return None;
        }
        Some(QuotaRule {
            key: self.key.clone(),
            label: self.label.clone(),
            collection: self.spec.collection.clone()?,
            matching: self
                .spec
                .matching
                .iter()
                .flatten()
                .map(|(field, values)| (field.clone(), values.clone()))
                .collect(),
            per: self.spec.per.clone(),
            expires: self.spec.expires.clone(),
        })
    }
}

/// The catalog: every quota by key, and the `count` rules by collection.
#[derive(Debug, Default)]
pub struct Catalog {
    by_key: BTreeMap<String, Quota>,
    by_collection: HashMap<String, Arc<[QuotaRule]>>,
}

impl Catalog {
    /// The catalog of `quotas`.
    pub fn of(quotas: impl IntoIterator<Item = Quota>) -> Self {
        let by_key: BTreeMap<String, Quota> = quotas.into_iter().map(|q| (q.key.clone(), q)).collect();
        let mut rules: HashMap<String, Vec<QuotaRule>> = HashMap::new();
        for rule in by_key.values().filter_map(Quota::rule) {
            rules.entry(rule.collection.clone()).or_default().push(rule);
        }
        Self {
            by_key,
            by_collection: rules.into_iter().map(|(c, r)| (c, Arc::from(r))).collect(),
        }
    }

    /// The quota `key`.
    pub fn get(&self, key: &str) -> Option<&Quota> {
        self.by_key.get(key)
    }

    /// Every quota, by key.
    pub fn iter(&self) -> impl Iterator<Item = &Quota> {
        self.by_key.values()
    }
}

/// The keys of the embedded `period` quotas whose period is a month: the quota retention type
/// reads a period's length from them (spec p3/04 C13).
pub fn monthly_keys() -> Vec<String> {
    embedded()
        .into_iter()
        .filter(|q| q.spec.counter == Counter::Period && q.spec.period == Some(Period::Month))
        .map(|q| q.key)
        .collect()
}

/// The quotas of the embedded core package's definitions: the catalog before the first load.
pub fn embedded() -> Vec<Quota> {
    let Ok(package) = core_model::package::core() else {
        return Vec::new();
    };
    package
        .platform
        .iter()
        .filter(|file| file.resource == crate::definitions::RESOURCE)
        .flat_map(|file| file.records.iter())
        .filter_map(quota_of_record)
        .collect()
}

fn quota_of_record(record: &Map<String, Value>) -> Option<Quota> {
    let spec = serde_json::from_value(record.get("quota")?.clone()).ok()?;
    Some(Quota {
        key: record.get("key")?.as_str()?.to_owned(),
        label: record
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        spec,
    })
}

/// The owners' counts of [`OWNED_COUNTS`], by resource name.
#[derive(Clone, Default)]
pub struct OwnedCounts(BTreeMap<String, Arc<dyn OwnedCount>>);

impl OwnedCounts {
    /// Adds `counter` as the count of `resource`, one of [`OWNED_COUNTS`].
    #[must_use]
    pub fn with(mut self, resource: &str, counter: Arc<dyn OwnedCount>) -> Self {
        debug_assert!(OWNED_COUNTS.contains(&resource), "{resource} is not an owned count");
        self.0.insert(resource.to_owned(), counter);
        self
    }

    /// The count of `resource`.
    pub fn get(&self, resource: &str) -> Option<&dyn OwnedCount> {
        self.0.get(resource).map(AsRef::as_ref)
    }
}

/// The quota catalog (rule 3: it changes only in [`Quotas::apply`]).
#[derive(Clone)]
pub struct Quotas {
    db: Option<Db>,
    settings: Settings,
    inner: Arc<Inner>,
    owned: OwnedCounts,
}

struct Inner {
    /// The embedded definitions' quotas: the catalog before the load.
    fallback: Arc<Catalog>,
    registry: OnceLock<ConfigRegistry<Catalog>>,
    init: tokio::sync::Mutex<()>,
}

impl Inner {
    fn new(fallback: Catalog) -> Arc<Self> {
        Arc::new(Self {
            fallback: Arc::new(fallback),
            registry: OnceLock::new(),
            init: tokio::sync::Mutex::new(()),
        })
    }
}

impl std::fmt::Debug for Quotas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Quotas").finish_non_exhaustive()
    }
}

impl Quotas {
    /// The catalog over `db`, holding the embedded definitions' quotas until [`Quotas::load`];
    /// limits come from `settings`.
    pub fn new(db: Db, settings: Settings) -> Self {
        Self {
            db: Some(db),
            settings,
            inner: Inner::new(Catalog::of(embedded())),
            owned: OwnedCounts::default(),
        }
    }

    /// A fixed catalog (tests): never loads.
    pub fn fixed(quotas: Vec<Quota>, settings: Settings) -> Self {
        Self {
            db: None,
            settings,
            inner: Inner::new(Catalog::of(quotas)),
            owned: OwnedCounts::default(),
        }
    }

    /// The owners' counts a quota's usage reads (spec p4/01 C19).
    #[must_use]
    pub fn with_owned(mut self, owned: OwnedCounts) -> Self {
        self.owned = owned;
        self
    }

    /// The owners' counts.
    pub fn owned(&self) -> &OwnedCounts {
        &self.owned
    }

    /// The current catalog.
    pub fn catalog(&self) -> Arc<Catalog> {
        match self.inner.registry.get() {
            Some(registry) => registry.get(),
            None => self.inner.fallback.clone(),
        }
    }

    async fn read(&self) -> Result<Catalog, SettingsError> {
        let Some(db) = &self.db else {
            return Ok(Catalog::of(self.catalog().iter().cloned()));
        };
        let mut tx = db.begin_platform(CATALOG_TX).await.map_err(SettingsError::source)?;
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT key, label, quota::text FROM setting_definition WHERE quota IS NOT NULL ORDER BY key",
        )
        .fetch_all(tx.conn())
        .await
        .map_err(SettingsError::source)?;
        tx.commit().await.map_err(SettingsError::source)?;
        let mut quotas = Vec::new();
        for (key, label, quota) in rows {
            match serde_json::from_str(&quota) {
                Ok(spec) => quotas.push(Quota { key, label, spec }),
                Err(error) => tracing::warn!(%error, key, "skip an unreadable quota"),
            }
        }
        Ok(Catalog::of(quotas))
    }

    /// The startup load (subscribe the handler first: an event that arrives during the load is
    /// applied after it). A second call does nothing.
    pub async fn load(&self) -> Result<(), SettingsError> {
        let _init = self.inner.init.lock().await;
        if self.inner.registry.get().is_some() {
            return Ok(());
        }
        let catalog = self.read().await?;
        let _ = self.inner.registry.set(ConfigRegistry::new(catalog));
        Ok(())
    }

    /// The `ConfigChanged` handler of `setting-definitions` (and `reloaded`): re-reads the
    /// catalog, the only way it changes (rule 3).
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), SettingsError> {
        let registry = match self.inner.registry.get() {
            Some(registry) => registry,
            None => {
                let _init = self.inner.init.lock().await;
                match self.inner.registry.get() {
                    Some(registry) => registry,
                    None => return Ok(()),
                }
            }
        };
        registry.apply(delivery, |_, _| self.read()).await?;
        Ok(())
    }

    /// `tenant`'s limit of `key`: `None` is no limit.
    pub async fn limit_of(&self, tenant: TenantId, key: &str) -> Result<Option<i64>, SettingsError> {
        let view = self.settings.tenant(tenant).await?;
        view.get::<Option<i64>>(key).map_err(SettingsError::source)
    }
}

impl QuotaRules for Quotas {
    fn rules(&self, collection: &str) -> Arc<[QuotaRule]> {
        self.catalog()
            .by_collection
            .get(collection)
            .cloned()
            .unwrap_or_else(|| Arc::from(Vec::new()))
    }

    fn limit_in<'a>(
        &'a self,
        tx: &'a mut core_metadata::store::Tx<'_, '_>,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<i64>, WriteError>> {
        Box::pin(async move {
            let view = crate::hooks::view_for_tx(&self.settings, tx).await?;
            view.get::<Option<i64>>(key)
                .map_err(|e| WriteError::Internal(format!("quota {key}: {e}")))
        })
    }

    fn limit<'a>(&'a self, tenant: TenantId, key: &'a str) -> BoxFuture<'a, Result<Option<i64>, WriteError>> {
        Box::pin(async move {
            self.limit_of(tenant, key)
                .await
                .map_err(|e| WriteError::Internal(format!("quota {key}: the limit is unreadable: {e}")))
        })
    }
}

/// A quota's usage in the transaction's tenant, as `meta.usage` (spec p2/06 → Reads with usage).
pub async fn usage(
    tx: &mut TenantTx<'_>,
    registry: &SystemCollectionRegistry,
    owned: &OwnedCounts,
    quota: &Quota,
    now: Timestamp,
) -> Result<Value, WriteError> {
    match quota.spec.counter {
        Counter::Period => {
            let period = quota.spec.period.unwrap_or(Period::Day);
            let start = period.start_of(now);
            let used = period_used(tx, &quota.key, start).await?;
            Ok(json!({
                "counter": "period",
                "used": used,
                "periodStart": start.to_string(),
                "periodEnd": period.end_of(start).to_string(),
            }))
        }
        Counter::Count => {
            let name = quota.spec.collection.as_deref().unwrap_or_default();
            if OWNED_COUNTS.contains(&name) {
                let counter = owned
                    .get(name)
                    .ok_or_else(|| WriteError::Internal(format!("quota {}: no count of {name}", quota.key)))?;
                let used = counter.count(tx).await?;
                return Ok(json!({"counter": "count", "used": used}));
            }
            let collection = registry
                .get(name)
                .ok_or_else(|| WriteError::Internal(format!("quota {}: no collection {name}", quota.key)))?;
            let mut fields = Vec::new();
            for (field, values) in quota.spec.matching.iter().flatten() {
                let field = collection
                    .field(field)
                    .ok_or_else(|| WriteError::Internal(format!("quota {}: {name} has no field {field}", quota.key)))?;
                fields.push((field, values.as_slice()));
            }
            let matching: Vec<Matching<'_>> = fields;
            let expires = match &quota.spec.expires {
                Some(field) => Some(collection.field(field).ok_or_else(|| {
                    WriteError::Internal(format!("quota {}: {name} has no field {field}", quota.key))
                })?),
                None => None,
            };
            let mut tx = Tx::Tenant(tx);
            match &quota.spec.per {
                Some(per) => {
                    let field = collection.field(per).ok_or_else(|| {
                        WriteError::Internal(format!("quota {}: {name} has no field {per}", quota.key))
                    })?;
                    let top = store::top_group(&mut tx, collection, &matching, expires, field).await?;
                    let mut usage =
                        json!({"counter": "count", "used": top.as_ref().map_or(0, |(_, n)| *n), "per": per});
                    if let (Some((parent, _)), Some(usage)) = (top, usage.as_object_mut()) {
                        usage.insert("parentId".into(), json!(parent));
                    }
                    Ok(usage)
                }
                None => {
                    let used = store::count_unexpired(&mut tx, collection, &matching, expires, None).await?;
                    Ok(json!({"counter": "count", "used": used}))
                }
            }
        }
    }
}

async fn period_used(tx: &mut TenantTx<'_>, key: &str, start: Timestamp) -> Result<i64, WriteError> {
    let used: Option<i64> = sqlx::query_scalar(
        "SELECT used FROM quota_usage WHERE tenant_id = $1 AND key = $2 AND period_start = $3::timestamptz",
    )
    .bind(tx.tenant().as_uuid())
    .bind(key)
    .bind(start.to_string())
    .fetch_optional(tx.conn())
    .await?;
    Ok(used.unwrap_or(0))
}

/// A `period` quota's usage after a consume or a record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Usage {
    /// The quota key.
    pub key: String,
    /// The period's start.
    pub period_start: Timestamp,
    /// The usage of that period.
    pub used: i64,
    /// The tenant's limit (`None`: no limit).
    pub limit: Option<i64>,
}

/// Why a meter call failed.
#[derive(Debug, thiserror::Error)]
pub enum MeterError {
    /// The key is not a `period` quota (a programming error).
    #[error("{0} is not a period quota")]
    NotPeriod(String),
    /// A consume past the limit.
    #[error("quota {key} allows {limit}; {used} in use")]
    Exceeded {
        /// The quota key.
        key: String,
        /// The limit.
        limit: i64,
        /// The usage before the refused consume.
        used: i64,
    },
    /// The tenant's limit could not be read.
    #[error(transparent)]
    Settings(#[from] SettingsError),
    /// The database failed.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// `consume` and `record` of `period` quotas (spec p2/06 → Usage), on the caller's `TenantTx`.
#[derive(Clone, Debug)]
pub struct QuotaMeter {
    quotas: Quotas,
}

impl QuotaMeter {
    /// The meter over `quotas`.
    pub fn new(quotas: Quotas) -> Self {
        Self { quotas }
    }

    fn period_of(&self, key: &str) -> Result<Period, MeterError> {
        let catalog = self.quotas.catalog();
        match catalog.get(key) {
            Some(Quota {
                spec:
                    QuotaSpec {
                        counter: Counter::Period,
                        period: Some(period),
                        ..
                    },
                ..
            }) => Ok(*period),
            _ => Err(MeterError::NotPeriod(key.to_owned())),
        }
    }

    /// The period of `key` a report's `periodStart` may name: a `period` quota, `at` a period
    /// boundary not after the current period. `None` when it may not.
    pub fn reportable(&self, key: &str, at: Timestamp, now: Timestamp) -> bool {
        self.period_of(key)
            .is_ok_and(|period| period.is_start(at) && at <= period.start_of(now))
    }

    /// Adds `amount` to the current period, refusing when the usage would pass the limit.
    pub async fn consume(&self, tx: &mut TenantTx<'_>, key: &str, amount: i64) -> Result<Usage, MeterError> {
        let period = self.period_of(key)?;
        let limit = self.quotas.limit_of(tx.tenant(), key).await?;
        let start = period.start_of(Timestamp::now());
        let used = add(tx, key, start, amount, limit).await?;
        match (used, limit) {
            (Some(used), _) => Ok(Usage {
                key: key.to_owned(),
                period_start: start,
                used,
                limit,
            }),
            (None, Some(limit)) => Err(MeterError::Exceeded {
                key: key.to_owned(),
                limit,
                used: period_used(tx, key, start).await.unwrap_or(limit),
            }),
            (None, None) => Err(MeterError::NotPeriod(key.to_owned())),
        }
    }

    /// Adds `amount` to the current period without refusing.
    pub async fn record(&self, tx: &mut TenantTx<'_>, key: &str, amount: i64) -> Result<Usage, MeterError> {
        let period = self.period_of(key)?;
        self.record_at(tx, key, period.start_of(Timestamp::now()), amount).await
    }

    /// Adds `amount` to the period starting at `start` without refusing (the internal report).
    pub async fn record_at(
        &self,
        tx: &mut TenantTx<'_>,
        key: &str,
        start: Timestamp,
        amount: i64,
    ) -> Result<Usage, MeterError> {
        self.period_of(key)?;
        let used = add(tx, key, start, amount, None).await?.unwrap_or(0);
        Ok(Usage {
            key: key.to_owned(),
            period_start: start,
            used,
            limit: None,
        })
    }

    /// Kn-dev spec p9/11 R26: adds a reported `amount` to `node`'s row of `key`'s period starting
    /// at `start` (`org_node_period_usage`), with no limit; the caller records the tenant's total
    /// with [`QuotaMeter::record_at`]. `false`, writing nothing, when the tenant has no such node
    /// (one deleted since the edge counted): the tenant's total stands alone.
    pub async fn record_node_at(
        &self,
        tx: &mut TenantTx<'_>,
        node: Uuid,
        key: &str,
        start: Timestamp,
        amount: i64,
    ) -> Result<bool, MeterError> {
        self.period_of(key)?;
        let written: Option<i64> = sqlx::query_scalar(
            "WITH node AS (SELECT id FROM org_node WHERE tenant_id = $2 AND id = $3 FOR KEY SHARE) \
             INSERT INTO org_node_period_usage AS u \
                 (id, tenant_id, org_node_id, key, period_start, used, updated_at) \
             SELECT $1, $2, node.id, $4, $5::timestamptz, $6, now() FROM node \
             ON CONFLICT (tenant_id, org_node_id, key, period_start) \
             DO UPDATE SET used = u.used + EXCLUDED.used, updated_at = now() \
             RETURNING used",
        )
        .bind(Uuid::now_v7())
        .bind(tx.tenant().as_uuid())
        .bind(node)
        .bind(key)
        .bind(start.to_string())
        .bind(amount)
        .fetch_optional(tx.conn())
        .await?;
        Ok(written.is_some())
    }
}

/// One upsert: adds `amount` to `(tenant, key, start)` unless the result would pass `limit`.
/// `None` when it would. A negative `amount` gives back what an earlier call added, never below
/// zero, and only updates: Postgres checks `used >= 0` on the row an upsert proposes, before it
/// finds the one to add to.
async fn add(
    tx: &mut TenantTx<'_>,
    key: &str,
    start: Timestamp,
    amount: i64,
    limit: Option<i64>,
) -> Result<Option<i64>, sqlx::Error> {
    if amount < 0 {
        let left: Option<i64> = sqlx::query_scalar(
            "UPDATE quota_usage SET used = GREATEST(used + $4, 0), updated_at = now() \
             WHERE tenant_id = $1 AND key = $2 AND period_start = $3::timestamptz RETURNING used",
        )
        .bind(tx.tenant().as_uuid())
        .bind(key)
        .bind(start.to_string())
        .bind(amount)
        .fetch_optional(tx.conn())
        .await?;
        return Ok(Some(left.unwrap_or(0)));
    }
    sqlx::query_scalar(
        "INSERT INTO quota_usage AS q (id, tenant_id, key, period_start, used, updated_at) \
         SELECT $1, $2, $3, $4::timestamptz, $5, now() WHERE $6::bigint IS NULL OR $5 <= $6 \
         ON CONFLICT (tenant_id, key, period_start) \
         DO UPDATE SET used = q.used + EXCLUDED.used, updated_at = now() \
         WHERE $6::bigint IS NULL OR q.used + EXCLUDED.used <= $6 \
         RETURNING used",
    )
    .bind(Uuid::now_v7())
    .bind(tx.tenant().as_uuid())
    .bind(key)
    .bind(start.to_string())
    .bind(amount)
    .bind(limit)
    .fetch_optional(tx.conn())
    .await
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn embedded_definition(key: &str) -> Definition {
        let package = core_model::package::core().unwrap();
        let record = package
            .platform
            .iter()
            .filter(|file| file.resource == crate::definitions::RESOURCE)
            .flat_map(|file| file.records.iter())
            .find(|record| record.get("key").and_then(Value::as_str) == Some(key))
            .unwrap();
        crate::definitions::parse(record, "core").unwrap()
    }

    fn ts(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    #[test]
    fn periods_are_utc_calendar_periods() {
        let at = ts("2026-11-02T13:45:00Z");
        assert_eq!(Period::Day.start_of(at), ts("2026-11-02T00:00:00Z"));
        assert_eq!(
            Period::Day.end_of(ts("2026-11-02T00:00:00Z")),
            ts("2026-11-03T00:00:00Z")
        );
        assert_eq!(Period::Month.start_of(at), ts("2026-11-01T00:00:00Z"));
        assert_eq!(
            Period::Month.end_of(ts("2026-12-01T00:00:00Z")),
            ts("2027-01-01T00:00:00Z")
        );
        assert!(Period::Day.is_start(ts("2026-11-02T00:00:00Z")));
        assert!(!Period::Month.is_start(ts("2026-11-02T00:00:00Z")));
    }

    #[test]
    fn the_core_package_declares_its_quotas() {
        let catalog = Catalog::of(embedded());
        let keys: Vec<&str> = catalog.iter().map(|q| q.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "quota.analytics-schemas",
                "quota.api-calls-per-day",
                "quota.apis",
                "quota.calculation-subjects-per-month",
                "quota.calendar-days-per-calendar",
                "quota.calendar-rules-per-calendar",
                "quota.calendars",
                "quota.connectors",
                "quota.credentials",
                "quota.custom-domain-adds-per-day",
                "quota.cutoff-rules-per-calendar",
                "quota.egress-hosts",
                "quota.email-domain-adds-per-day",
                "quota.llm-models",
                "quota.llm-prompts",
                "quota.llm-tokens-per-month",
                "quota.max-collections",
                "quota.max-custom-domains",
                "quota.max-email-domains",
                "quota.max-fields-per-collection",
                "quota.max-org-nodes",
                "quota.max-portal-users",
                "quota.max-sandboxes",
                "quota.max-users",
                "quota.module-installs",
                "quota.module-versions",
                "quota.record-entries",
                "quota.reports",
                "quota.schedules-per-calendar",
                "quota.ui-messages",
                "quota.ui-record-actions",
                "quota.ui-routes",
                "quota.ui-slot-assignments",
                "quota.ui-view-templates",
            ]
        );
        assert_eq!(catalog.by_collection.get("users").map(|r| r.len()), Some(2));
        let fields = catalog.by_collection.get("fields").unwrap();
        assert_eq!(fields[0].per.as_deref(), Some("collectionId"));
        // Spec p4/01 C19: module versions are counted by their owner, never by the write stage.
        let versions = catalog.get("quota.module-versions").unwrap();
        assert_eq!(versions.spec.counter, Counter::Count);
        assert_eq!(versions.spec.collection.as_deref(), Some("module-versions"));
        assert!(!catalog.by_collection.contains_key("module-versions"));
    }

    #[test]
    fn an_owned_count_takes_no_where_or_per() {
        let definition = embedded_definition("quota.module-versions");
        assert!(
            check_definition(
                &json!({"counter": "count", "collection": "module-versions"}),
                &definition,
                &[]
            )
            .is_empty()
        );
        let problems = check_definition(
            &json!({"counter": "count", "collection": "module-versions", "per": "moduleId"}),
            &definition,
            &[],
        );
        assert_eq!(
            problems,
            ["quota: module-versions is counted by its owner, with no where or per"]
        );
    }

    struct Fixed(i64);

    impl OwnedCount for Fixed {
        fn count<'a>(&'a self, _tx: &'a mut TenantTx<'_>) -> BoxFuture<'a, Result<i64, WriteError>> {
            Box::pin(async move { Ok(self.0) })
        }
    }

    #[test]
    fn owned_counts_find_their_resource() {
        let owned = OwnedCounts::default().with("module-versions", Arc::new(Fixed(3)));
        assert!(owned.get("module-versions").is_some());
        assert!(owned.get("tenant-modules").is_none());
    }
}
