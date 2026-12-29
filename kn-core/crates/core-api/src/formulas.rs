//! The common post-row-authorization formula projection for primary, included and write rows.
use crate::error::ApiError;
use core_formula::Environment;
use core_metadata::formulas::{CollectionFormulas, FormulaOptions};
use core_metadata::protection::{self, Sealed};
use core_metadata::store::Record;
use core_model::Collection;
use core_protection::{FieldKeys, OpenFailure};
use core_query::ReadScope;
use kn_jsonapi::LinkBuilder;
use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};
use uuid::Uuid;

/// Request-scoped explicit environment/options; one instant is retained across C21 retries.
pub struct FormulaContext {
    /// One captured request instant with the tenant's validated zone.
    pub environment: Environment,
    /// Effective portable tenant limits.
    pub options: FormulaOptions,
}

/// `kn_field_open_failures_total{reason}` (spec p2/21 R3).
fn open_failures() -> &'static Counter<u64> {
    static COUNTER: OnceLock<Counter<u64>> = OnceLock::new();
    COUNTER.get_or_init(|| {
        opentelemetry::global::meter("kn-core")
            .u64_counter("kn.field.open.failures")
            .with_description("Stored encrypted values that did not open, by reason (spec p2/21).")
            .build()
    })
}

fn count_failure(collection: &Collection, record: Uuid, name: &str, part: &str, failure: OpenFailure) {
    let reason = failure.reason();
    open_failures().add(1, &[KeyValue::new("reason", reason)]);
    tracing::warn!(
        collection = collection.name(),
        record = %record,
        field = name,
        part,
        reason,
        "an encrypted value did not open"
    );
}

/// One row's protected values as this response may use them.
#[derive(Default)]
struct Opened {
    /// The row's formula input, with what opened; lives for this evaluation (spec p2/21 R5).
    input: Option<Record>,
    /// The values that opened, by field.
    values: BTreeMap<String, Value>,
    /// The fields that did not (spec p2/21 R3).
    failed: BTreeSet<String>,
    /// Why each one did not (spec p10/18 R9).
    reasons: BTreeMap<String, &'static str>,
    /// The fields a keyless projection left sealed (kn-dev spec p3/06 C8).
    withheld: BTreeSet<String>,
}

/// One immutable collection plan, shared by every row of a list.
pub struct Projection<'a> {
    collection: &'a Collection,
    context: &'a FormulaContext,
    plan: Option<CollectionFormulas>,
    compiler_failures: BTreeMap<String, core_formula::Diagnostic>,
    keys: Option<(&'a FieldKeys, Uuid)>,
    /// Leaves every encrypted value sealed instead of opening it ([`Projection::withholding`]).
    withhold: bool,
    /// The request's environment with the host that answered the rows' lookups ([`Projection::warm`]).
    hosted: Option<core_formula::Environment>,
    /// The related values each record's paths read, by record id ([`Projection::relate`]).
    related: BTreeMap<String, crate::related::Row>,
}
impl<'a> Projection<'a> {
    /// Compile metadata once before rendering rows, after the access stage admitted the read.
    pub fn new(collection: &'a Collection, context: &'a FormulaContext) -> Result<Self, ApiError> {
        let mut compiler_failures = BTreeMap::new();
        let plan = if collection.fields.iter().any(|field| field.entry.computed) {
            // Stored definitions are trusted metadata bounded by portable hard caps. Keep
            // their full static graph even when an administrator lowers a live tenant limit.
            let hard = core_formula::Limits {
                max_expression_bytes: 1_048_576,
                max_nesting: 512,
                ..context.options.limits
            };
            let plan = CollectionFormulas::compile(collection, hard)
                .map_err(|_| ApiError::internal(&"invalid served formula definition"))?;
            let schema = Arc::new(plan.schema().clone());
            let engine = plan.related_engine();
            for field in &collection.fields {
                if let Some(formula) = &field.spec.formula
                    && let Err(error) =
                        engine.compile_shared(&formula.expression, Some(schema.clone()), context.options.limits)
                {
                    if error.code != "LIMIT" {
                        return Err(ApiError::internal(&"invalid served formula definition"));
                    }
                    compiler_failures.insert(field.name().to_owned(), error);
                }
            }
            Some(plan)
        } else {
            None
        };
        Ok(Self {
            collection,
            context,
            plan,
            compiler_failures,
            keys: None,
            withhold: false,
            hosted: None,
            related: BTreeMap::new(),
        })
    }

    /// The paths (kn-dev spec p8/40 R45) of the formula fields this response serves: within the
    /// fieldset and the caller's scope, whatever the formula fields on the way are.
    fn served_paths(&self, fields: Option<&BTreeSet<String>>, scope: &ReadScope) -> BTreeSet<String> {
        let Some(plan) = &self.plan else {
            return BTreeSet::new();
        };
        let served = |name: &str| {
            scope.admits_field(name)
                && core_query::engine::keep(fields, name)
                && self.collection.field(name).is_some_and(|field| !field.spec.server_only)
        };
        self.collection
            .fields
            .iter()
            .map(core_model::Field::name)
            .filter(|name| plan.get(name).is_some() && served(name))
            .filter(|name| plan.is_readable(name, |read| scope.admits_field(read)))
            .flat_map(|name| plan.paths_of(name))
            .collect()
    }

    /// Reads the related records `records`' served formulas reach (kn-dev spec p8/40 R45, R47),
    /// before [`Self::warm`]: one statement per relationship path for all of them, `reads` holding
    /// what the response read already.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn relate(
        mut self,
        tx: &mut kn_db::TenantTx<'_>,
        engine: &core_query::Engine,
        scopes: &mut dyn crate::related::Scopes,
        reads: &mut crate::related::Reads,
        records: &[&Record],
        fields: Option<&BTreeSet<String>>,
        scope: &ReadScope,
    ) -> Result<Self, ApiError> {
        let names = self.served_paths(fields, scope);
        let Some(plan) = self.plan.as_ref().filter(|_| !names.is_empty()) else {
            return Ok(self);
        };
        reads.seed(self.collection.name(), records.iter().copied());
        let timeout = core_metadata::lookups::HostData::of(self.collection)
            .map(|data| data.related_limits)
            .unwrap_or_default()
            .timeout;
        let rows = reads.paths(engine, tx, scopes, plan, &names, records, timeout).await?;
        self.related = records
            .iter()
            .zip(rows)
            .filter_map(|(record, row)| Some((record.get("id")?.as_str()?.to_owned(), row)))
            .collect();
        Ok(self)
    }

    /// `record` with its paths' values, and the failures of the formulas whose path was not read.
    /// The path may stand in a branch that does not run: the formula fails all the same (R47).
    fn with_related(&self, record: &Record) -> (Option<Record>, Option<BTreeMap<String, core_formula::Diagnostic>>) {
        let Some(plan) = &self.plan else { return (None, None) };
        let readers = plan.path_readers();
        if readers.is_empty() {
            return (None, None);
        }
        let empty = crate::related::Row::default();
        let row = record
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| self.related.get(id))
            .unwrap_or(&empty);
        let mut failures = self.compiler_failures.clone();
        for reader in readers {
            // A path nobody read has no value to compute with.
            let failed = plan.paths_of(&reader).into_iter().find_map(|path| {
                row.failed
                    .get(&path)
                    .copied()
                    .or_else(|| (!row.values.contains_key(&path)).then_some(core_metadata::related::NOT_READABLE))
            });
            if let Some(code) = failed {
                failures.insert(reader, crate::related::failure(code));
            }
        }
        (
            Some(core_metadata::related::with_values(record, row.values.clone())),
            Some(failures),
        )
    }

    /// Reads the reference data `records`' formulas look up (kn-dev spec p10/05 R9, R11): one
    /// batch for the response, so an identical tuple is read once and the per-request cap holds.
    /// The rows then render synchronously from the answers. A collection with no reference data,
    /// or no formula, costs nothing.
    #[must_use]
    pub async fn warm<'r>(
        mut self,
        tx: &mut kn_db::TenantTx<'_>,
        records: impl IntoIterator<Item = &'r Record>,
    ) -> Self {
        // Kn-dev spec p10/03 R22: a `CONVERT` or `FXRATE` in a formula field resolves against the
        // tenant's rates as they stand at this read, in the transaction that read the rows.
        if self.plan.is_some() && self.converts() {
            match core_metadata::money::load_rates(tx).await {
                Ok(rates) => {
                    let mut environment = self.context.environment.clone();
                    environment.rates = rates;
                    environment.default_source = self.context.options.fx_default_source.clone();
                    self.hosted = Some(environment);
                }
                Err(error) => tracing::warn!(%error, "the exchange rates of a formula field could not be read"),
            }
        }
        let (Some(plan), Some(data)) = (&self.plan, core_metadata::lookups::HostData::of(self.collection)) else {
            return self;
        };
        if data.lookups.is_empty() && data.decisions.is_empty() {
            return self;
        }
        let records: Vec<_> = records
            .into_iter()
            .map(|record| (record, self.with_related(record)))
            .collect();
        let batch = data.batch();
        let mut environment = self.hosted.clone().unwrap_or_else(|| self.context.environment.clone());
        core_metadata::lookups::evaluate_hosted(
            tx,
            &data.lookups,
            data.calendars.as_ref(),
            &batch,
            data.limits.timeout,
            |host| {
                let mut environment = environment.clone();
                environment.host = Some(host);
                for (record, (with_values, failures)) in &records {
                    let _ = plan.evaluate_checked(
                        with_values.as_ref().unwrap_or(record),
                        None,
                        |_| true,
                        &environment,
                        self.context.options.limits,
                        failures.as_ref().unwrap_or(&self.compiler_failures),
                    );
                }
            },
        )
        .await;
        environment.host = Some(batch);
        self.hosted = Some(environment);
        self
    }

    /// Whether a formula field of the collection converts currencies.
    fn converts(&self) -> bool {
        self.collection.fields.iter().any(|field| {
            field.spec.formula.as_ref().is_some_and(|formula| {
                let text = formula.expression.to_ascii_uppercase();
                text.contains("CONVERT") || text.contains("FXRATE")
            })
        })
    }

    /// Opens encrypted values with `keys`, for `tenant`, the transaction's: the one open site of
    /// a read (spec p2/21 Annex B).
    #[must_use]
    pub fn opening(mut self, keys: Option<&'a FieldKeys>, tenant: Uuid) -> Self {
        self.keys = keys.map(|keys| (keys, tenant));
        self
    }

    /// Opens no encrypted value: each one this response would serve, and each served formula
    /// reading one, is left out and named in `meta.protectedFields`. A record tool's read
    /// (kn-dev spec p3/06 C8), whose answer lands in a run state outside the key ring.
    #[must_use]
    pub fn withholding(mut self) -> Self {
        self.keys = None;
        self.withhold = true;
        self
    }

    /// Makes the DEKs of `sealed` available to the synchronous open (spec p10/18 R8, R16): one
    /// unwrap per DEK id, single-flight, from the cache or the provider. A key that cannot be had
    /// is left to the open, which reports its reason and leaves that value out (R9).
    pub async fn unseal<'s>(self, sealed: impl IntoIterator<Item = &'s Sealed>) -> Self {
        if let Some((keys, tenant)) = self.keys {
            for row in sealed {
                for envelope in row.envelopes() {
                    // The outcome is cached or absent; the open reads it.
                    let _ = keys
                        .ensure_envelope(core_protection::Owner::Tenant(tenant), envelope)
                        .await;
                }
            }
        }
        self
    }

    /// [`Self::unseal`] for one row, by reference.
    pub async fn ensure_row(&self, sealed: &Sealed) {
        if let Some((keys, tenant)) = self.keys {
            for envelope in sealed.envelopes() {
                let _ = keys
                    .ensure_envelope(core_protection::Owner::Tenant(tenant), envelope)
                    .await;
            }
        }
    }

    /// Opens what this response serves of `sealed`: the served attributes and the dependency
    /// closure of the served formulas, and nothing else (spec p2/21 R6). A value that does not
    /// open fails alone (R3).
    fn open(
        &self,
        record: &Record,
        sealed: &Sealed,
        fields: Option<&BTreeSet<String>>,
        allowed: &impl Fn(&str) -> bool,
        formula_allowed: &impl Fn(&str) -> bool,
    ) -> Result<Opened, ApiError> {
        let mut opened = Opened::default();
        if sealed.is_empty() {
            return Ok(opened);
        }
        let served = |name: &str| allowed(name) && core_query::engine::keep(fields, name);
        let mut needed: BTreeSet<String> = self
            .collection
            .protected()
            .map(|field| field.name().to_owned())
            .filter(|name| served(name))
            .collect();
        if let Some(plan) = &self.plan {
            for field in self.collection.fields.iter().filter(|field| field.entry.computed) {
                if served(field.name()) && plan.is_readable(field.name(), formula_allowed) {
                    needed.extend(
                        plan.closure_of(field.name())
                            .into_iter()
                            .filter(|name| self.collection.field(name).is_some_and(|field| field.spec.encrypted)),
                    );
                }
            }
        }
        if needed.is_empty() {
            return Ok(opened);
        }
        if self.withhold {
            for name in needed {
                match sealed.get(&name) {
                    Some(Some(_)) => {
                        opened.withheld.insert(name);
                    }
                    // A null holds no secret: it reads as on the API.
                    Some(None) => {
                        opened.values.insert(name, Value::Null);
                    }
                    None => {}
                }
            }
            return Ok(opened);
        }
        let (keys, tenant) = self
            .keys
            .ok_or_else(|| ApiError::internal(&"a protected read needs the field keys"))?;
        let id = record
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(|| ApiError::internal(&"a protected row has no identity"))?;
        for name in needed {
            let Some(field) = self.collection.field(&name) else {
                continue;
            };
            let Some(envelope) = sealed.get(&name) else {
                continue;
            };
            let Some(envelope) = envelope else {
                opened.values.insert(name, Value::Null);
                continue;
            };
            let slot = protection::slot(tenant, self.collection, id, field)
                .ok_or_else(|| ApiError::internal(&"a protected field has no slot"))?;
            match keys.open(&slot, envelope) {
                Ok(value) => {
                    let value = field.storage().normalize(&field.config(), value.expose());
                    opened.values.insert(name, value);
                }
                Err(failure) => {
                    count_failure(self.collection, id, &name, slot.part, failure);
                    opened.reasons.insert(name.clone(), failure.reason());
                    opened.failed.insert(name);
                }
            }
        }
        if self.plan.is_some() && !opened.values.is_empty() {
            let mut input = record.clone();
            input.extend(opened.values.iter().map(|(name, value)| (name.clone(), value.clone())));
            opened.input = Some(input);
        }
        Ok(opened)
    }

    /// The fields this response serves that `missing` took away: the attribute, and each served
    /// formula reading it (spec p2/21 R3; kn-dev spec p3/06 C8).
    fn unavailable(
        &self,
        missing: &BTreeSet<String>,
        fields: Option<&BTreeSet<String>>,
        allowed: &impl Fn(&str) -> bool,
    ) -> BTreeSet<String> {
        if missing.is_empty() {
            return BTreeSet::new();
        }
        let served = |name: &str| allowed(name) && core_query::engine::keep(fields, name);
        let mut names: BTreeSet<String> = missing.iter().filter(|name| served(name)).cloned().collect();
        if let Some(plan) = &self.plan {
            names.extend(
                self.collection
                    .fields
                    .iter()
                    .filter(|field| field.entry.computed && served(field.name()))
                    .filter(|field| !plan.closure_of(field.name()).is_disjoint(missing))
                    .map(|field| field.name().to_owned()),
            );
        }
        names
    }

    /// Compute from the full immutable snapshot, then apply sparse/authorized field projection.
    pub fn resource(
        &self,
        record: &Record,
        fields: Option<&BTreeSet<String>>,
        scope: &ReadScope,
        links: &LinkBuilder,
    ) -> Result<Value, ApiError> {
        self.resource_with_formula_scope(record, &Sealed::default(), fields, scope, Some(scope), links)
    }

    /// [`Projection::resource`] of a row with its ciphertext.
    pub fn resource_sealed(
        &self,
        record: &Record,
        sealed: &Sealed,
        fields: Option<&BTreeSet<String>>,
        scope: &ReadScope,
        links: &LinkBuilder,
    ) -> Result<Value, ApiError> {
        self.resource_with_formula_scope(record, sealed, fields, scope, Some(scope), links)
    }

    /// Write admission does not imply read admission. Computed results use an independently
    /// admitted read scope while ordinary write response fields retain their existing contract.
    pub fn resource_with_formula_scope(
        &self,
        record: &Record,
        sealed: &Sealed,
        fields: Option<&BTreeSet<String>>,
        scope: &ReadScope,
        formula_scope: Option<&ReadScope>,
        links: &LinkBuilder,
    ) -> Result<Value, ApiError> {
        let allowed = |name: &str| {
            scope.admits_field(name) && self.collection.field(name).is_none_or(|field| !field.spec.server_only)
        };
        let formula_allowed = |name: &str| allowed(name) && formula_scope.is_some_and(|scope| scope.admits_field(name));
        let fields = match (fields, scope.fields()) {
            (None, None) => None,
            (Some(fields), None) | (None, Some(fields)) => Some(fields.clone()),
            (Some(fields), Some(allowed)) => Some(fields.intersection(allowed).cloned().collect()),
        };
        // Kn-dev spec p10/11 R25: the defined keys the caller may not read are absent.
        let trimmed;
        let record = if scope.denies_defined_keys() {
            let mut copy = record.clone();
            scope.omit_denied(&mut copy);
            trimmed = copy;
            &trimmed
        } else {
            record
        };
        let mut opened = self.open(record, sealed, fields.as_ref(), &allowed, &formula_allowed)?;
        for (field, value) in &mut opened.values {
            scope.omit_denied_value(field, value);
        }
        if let Some(input) = opened.input.as_mut() {
            scope.omit_denied(input);
        }
        let unavailable = self.unavailable(&opened.failed, fields.as_ref(), &allowed);
        let protected = self.unavailable(&opened.withheld, fields.as_ref(), &allowed);
        // A failed open is a denied input: its formula is suppressed, never computed (R3); so is
        // a withheld one (kn-dev spec p3/06 C8).
        let formula_allowed =
            |name: &str| formula_allowed(name) && !opened.failed.contains(name) && !opened.withheld.contains(name);
        let (with_values, failures) = self.with_related(opened.input.as_ref().unwrap_or(record));
        let mut results = self
            .plan
            .as_ref()
            .map(|plan| {
                plan.evaluate_checked(
                    with_values.as_ref().or(opened.input.as_ref()).unwrap_or(record),
                    fields.as_ref(),
                    formula_allowed,
                    self.hosted.as_ref().unwrap_or(&self.context.environment),
                    self.context.options.limits,
                    failures.as_ref().unwrap_or(&self.compiler_failures),
                )
            })
            .unwrap_or_default();
        let computed = results.values.keys().cloned().collect::<BTreeSet<_>>();
        let keep = |name: &str| {
            allowed(name)
                && core_query::engine::keep(fields.as_ref(), name)
                && (!self.collection.field(name).is_some_and(|field| field.entry.computed) || computed.contains(name))
                && (!self.collection.field(name).is_some_and(|field| field.spec.encrypted)
                    || opened.values.contains_key(name))
        };
        let mut resource = core_metadata::resource::resource_with(self.collection, links, keep, |name| {
            results
                .values
                .remove(name)
                .or_else(|| opened.values.get(name).cloned())
                .or_else(|| record.get(name).cloned())
        })
        .map_err(|_| ApiError::internal(&"formula resource construction failed"))?;
        reduce(&mut resource, scope);
        let mut meta = Map::new();
        if !results.errors.is_empty() {
            meta.insert("formulaErrors".to_owned(), json!(results.errors));
        }
        if !unavailable.is_empty() {
            meta.insert("unavailableFields".to_owned(), json!(unavailable));
            // Spec p10/18 R9: why, for the reasons a client or an admin can act on.
            let reasons: Map<String, Value> = unavailable
                .iter()
                .filter_map(|name| opened.reasons.get(name).map(|reason| (name.clone(), json!(reason))))
                .collect();
            if reasons
                .values()
                .any(|reason| reason.as_str().is_some_and(|r| r.starts_with("key-")))
            {
                meta.insert("unavailableReasons".to_owned(), Value::Object(reasons));
            }
        }
        if !protected.is_empty() {
            meta.insert("protectedFields".to_owned(), json!(protected));
        }
        if !meta.is_empty()
            && let Value::Object(object) = &mut resource
        {
            object.insert("meta".to_owned(), Value::Object(meta));
        }
        Ok(resource)
    }
}

/// Serves each reduced field's admitted members only (kn-dev spec p3/12 C6): a value that is
/// not an object serves none of them.
fn reduce(resource: &mut Value, scope: &ReadScope) {
    let Some(attributes) = resource.get_mut("attributes").and_then(Value::as_object_mut) else {
        return;
    };
    for (name, members) in scope.reductions() {
        if let Some(value) = attributes.get_mut(name) {
            *value = match value.take() {
                Value::Object(mut object) => {
                    object.retain(|member, _| members.contains(member));
                    Value::Object(object)
                }
                _ => Value::Null,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use core_model::{FieldSpec, FormulaReturnType, FormulaSpec};
    use serde_json::json;
    fn collection(expressions: &[(&str, &str)]) -> Collection {
        let mut collection = crate::testing::gadgets();
        let template = collection.field("size").unwrap().clone();
        for (name, expression) in expressions {
            let mut field = template.clone();
            field.spec = FieldSpec::new(name, "FORMULA");
            field.spec.formula = Some(FormulaSpec {
                expression: (*expression).to_owned(),
                return_type: FormulaReturnType::Number,
            });
            field.column = format!("computed_{name}");
            field.entry.key = "FORMULA".to_owned();
            field.entry.computed = true;
            field.entry.storage_type = None;
            field.entry.storage_config = None;
            field.required = false;
            collection.fields.push(field);
        }
        collection
    }
    fn context() -> FormulaContext {
        FormulaContext {
            environment: Environment::new("2026-11-03T00:30:00.123Z", "America/New_York").unwrap(),
            options: FormulaOptions {
                limits: core_formula::Limits::default(),
                time_zone: "America/New_York".to_owned(),
                fx_default_source: None,
            },
        }
    }
    fn record() -> Record {
        serde_json::from_value(
            json!({"id":"0190a0b0-0000-7000-8000-000000000001","name":"Sample","size":3,"token":"private"}),
        )
        .unwrap()
    }
    #[test]
    fn sparse_formula_computes_before_projection_without_mutating_the_snapshot() {
        let collection = collection(&[("Total", "size + 1")]);
        let context = context();
        let stored = record();
        let original = stored.clone();
        let fields = BTreeSet::from(["Total".to_owned()]);
        let value = Projection::new(&collection, &context)
            .unwrap()
            .resource(
                &stored,
                Some(&fields),
                &ReadScope::testing_all(),
                &LinkBuilder::new("acme"),
            )
            .unwrap();
        assert_eq!(value["attributes"], json!({"Total":4}));
        assert_eq!(stored, original);
        assert!(value.get("meta").is_none());
    }
    #[test]
    fn a_denied_transitive_source_removes_result_and_error_on_primary_projection() {
        let collection = collection(&[("Hidden", "10 / size"), ("Total", "Hidden + 1")]);
        let context = context();
        let scope = ReadScope::testing_all().testing_fields(&["Total", "Hidden"]);
        let value = Projection::new(&collection, &context)
            .unwrap()
            .resource(&record(), None, &scope, &LinkBuilder::new("acme"))
            .unwrap();
        assert!(value.get("attributes").is_none());
        assert!(value.get("meta").is_none());
        assert!(!value.to_string().contains("private"));
    }
    #[test]
    fn live_limit_reduction_is_a_typed_resource_error_and_remains_field_private() {
        let collection = collection(&[("Total", "size + 1")]);
        let mut context = context();
        context.options.limits.max_expression_bytes = 1;
        let projection = Projection::new(&collection, &context).unwrap();
        let value = projection
            .resource(
                &record(),
                Some(&BTreeSet::from(["Total".to_owned()])),
                &ReadScope::testing_all(),
                &LinkBuilder::new("acme"),
            )
            .unwrap();
        assert_eq!(value["attributes"], json!({"Total":null}));
        assert_eq!(value["meta"]["formulaErrors"]["Total"]["code"], json!("LIMIT"));
        let denied = projection
            .resource(
                &record(),
                None,
                &ReadScope::testing_all().testing_fields(&["Total"]),
                &LinkBuilder::new("acme"),
            )
            .unwrap();
        assert!(denied.get("attributes").is_none());
        assert!(denied.get("meta").is_none());
    }

    #[test]
    fn formula_is_a_sparse_field_but_never_a_physical_query_operand() {
        let collection = collection(&[("Total", "size + 1")]);
        let query = core_query::grammar::parse(&[("fields[gadgets]".to_owned(), "Total".to_owned())], &collection, 200)
            .unwrap();
        assert!(query.fields.unwrap().contains("Total"));
        assert!(!core_query::sql::served_columns(&collection).contains(&"computed_Total"));
        for (parameter, value) in [("sort", "Total"), ("filter[Total][eq]", "1")] {
            let error =
                core_query::grammar::parse(&[(parameter.to_owned(), value.to_owned())], &collection, 200).unwrap_err();
            assert_eq!(error.parameter, parameter);
        }
        for parameter in ["groupBy", "sumOf", "avgOf", "minOf", "maxOf"] {
            let error = core_query::aggregate::parse(
                &[(parameter.to_owned(), "Total".to_owned())],
                &collection,
                &ReadScope::testing_all(),
                core_query::aggregate::Limits::new(200, 3),
            )
            .unwrap_err();
            assert_eq!(error.parameter, parameter);
        }
    }

    #[test]
    fn runtime_failure_is_null_with_only_its_requested_resource_diagnostic() {
        let collection = collection(&[("Hidden", "10 / size"), ("Total", "Hidden + 1")]);
        let context = context();
        let mut stored = record();
        stored.insert("size".to_owned(), json!(0));
        let fields = BTreeSet::from(["Total".to_owned()]);
        let value = Projection::new(&collection, &context)
            .unwrap()
            .resource(
                &stored,
                Some(&fields),
                &ReadScope::testing_all(),
                &LinkBuilder::new("acme"),
            )
            .unwrap();
        assert_eq!(value["attributes"], json!({"Total":null}));
        assert_eq!(
            value["meta"]["formulaErrors"]["Total"]["code"],
            json!("DEPENDENCY_ERROR")
        );
        assert!(value["meta"]["formulaErrors"].get("Hidden").is_none());
        assert!(value.get("errors").is_none());
    }
}
