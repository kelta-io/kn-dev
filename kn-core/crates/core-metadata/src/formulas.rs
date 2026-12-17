//! Formula compilation and the AST-derived dependency graph, shared by save checks and reads.
//! The graph includes every supplied argument and lazy branch, never scans expression text.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_catalogs::{Codec, StorageType};
use core_formula::{CompiledFormula, Diagnostic, Engine, Environment, FieldSchema, FieldType, Limits, ValueType};
use core_model::{Classification, Collection, FormulaReturnType};

/// One static problem on a field, without any record values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormulaProblem {
    /// Exact field name.
    pub field: String,
    /// Safe static language diagnostic.
    pub diagnostic: Diagnostic,
}

/// One immutable collection definition compiled against its complete active field schema.
#[derive(Clone, Debug)]
pub struct CollectionFormulas {
    schema: Arc<FieldSchema>,
    compiled: BTreeMap<String, CompiledFormula>,
    /// The fields whose entry names a codec: a formula reads their text (kn-dev spec
    /// ops/ui-portability R29).
    codecs: Arc<BTreeMap<String, Codec>>,
    /// The tenant's currency exponents (code to exponent), passed to the engine as an input of
    /// every evaluation (kn-dev spec p10/03 R21); `None` when the collection holds no money.
    currencies: Option<Arc<BTreeMap<String, u8>>>,
    /// What this collection's formulas may call beyond the pure language: `LOOKUP` and `DECIDE`
    /// over the tenant's reference data (kn-dev spec p10/05 C1, R8). Empty when the collection was
    /// resolved with none.
    capabilities: core_formula::Capabilities,
    /// Whether the collection's host data can read a calendar (kn-dev spec p10/20 R25): a
    /// validation rule and a seal rule's condition may then call the calendar functions.
    calendar: bool,
}

impl CollectionFormulas {
    /// The engine a surface that may read reference data compiles with (R8).
    fn hosted_engine(&self) -> Engine {
        Engine::with_capabilities(self.capabilities.clone())
    }

    /// [`Self::hosted_engine`] for a validation rule, which may also call the calendar functions
    /// (kn-dev spec p10/20 R26).
    fn rule_engine(&self) -> Engine {
        let mut capabilities = self.capabilities.clone();
        capabilities.calendar = self.calendar;
        Engine::with_capabilities(capabilities)
    }

    /// The engine a seal rule's condition compiles with: the pure language and the calendar
    /// functions, no lookup (kn-dev spec p10/20 R26, R27).
    fn seal_engine(&self) -> Engine {
        Engine::with_capabilities(core_formula::Capabilities {
            calendar: self.calendar,
            ..core_formula::Capabilities::default()
        })
    }

    /// `environment` with this collection's currency exponents (R21), when it has any money.
    pub(crate) fn environment_for(&self, environment: &Environment) -> Environment {
        match &self.currencies {
            Some(table) if environment.currencies.is_none() => {
                let mut environment = environment.clone();
                environment.currencies = Some((**table).clone());
                environment
            }
            _ => environment.clone(),
        }
    }

    /// Logical types of one already-resolved definition, including only the fields its
    /// inactive-filtering builder retained. This performs no parsing or record-data reads.
    pub fn logical_schema(collection: &Collection) -> FieldSchema {
        collection
            .fields
            .iter()
            .map(|field| {
                (
                    field.name().to_owned(),
                    FieldType {
                        value_type: Self::logical_type(field),
                        nullable: field.entry.computed || !field.required,
                    },
                )
            })
            .collect::<FieldSchema>()
    }

    /// The logical type a formula reads `field` as.
    pub fn logical_type(field: &core_model::Field) -> ValueType {
        if field.config().many {
            ValueType::Json
        } else if field.entry.codec.is_some() {
            // Kn-dev spec ops/ui-portability R29: a codec value reads as its text.
            ValueType::Text
        } else {
            match field.storage() {
                StorageType::String | StorageType::Text | StorageType::Uuid | StorageType::Reference => ValueType::Text,
                StorageType::Integer | StorageType::Float | StorageType::Decimal => ValueType::Number,
                StorageType::Boolean => ValueType::Boolean,
                StorageType::Date => ValueType::Date,
                StorageType::Datetime => ValueType::Datetime,
                // Spec p10/03 R16: a money field reads as a money value (minor units and a code).
                StorageType::Money => ValueType::Money,
                StorageType::Json | StorageType::Bytes | StorageType::Vector => ValueType::Json,
            }
        }
    }

    /// Resolve the actual prospective user definition through the storage definition builder,
    /// which removes inactive fields before constructing the compiler's logical schema.
    pub fn compile_user(
        user: &core_storage::definition::UserCollection,
        registry: &core_model::SystemCollectionRegistry,
        limits: Limits,
    ) -> Result<Self, Vec<FormulaProblem>> {
        Self::compile_user_with(user, registry, limits, None)
    }

    /// [`Self::compile_user`] with the reference data the tenant's formulas may read (kn-dev spec
    /// p10/05 R8): what a save compiles a formula against.
    pub fn compile_user_with(
        user: &core_storage::definition::UserCollection,
        registry: &core_model::SystemCollectionRegistry,
        limits: Limits,
        host: Option<&crate::lookups::HostData>,
    ) -> Result<Self, Vec<FormulaProblem>> {
        let mut collection = user.resolve(registry).map_err(|problems| {
            problems
                .into_iter()
                .map(|message| FormulaProblem {
                    field: "_definition".to_owned(),
                    diagnostic: Diagnostic {
                        code: "TYPE".to_owned(),
                        message,
                        position: None,
                    },
                })
                .collect::<Vec<_>>()
        })?;
        if let Some(host) = host {
            collection.host_data = host.clone().slot();
        }
        Self::compile(&collection, limits)
    }

    /// Compile every formula and reject return mismatches and cycles atomically. The caller
    /// supplies one tenant-scoped prospective definition, including an edited draft field.
    pub fn compile(collection: &Collection, limits: Limits) -> Result<Self, Vec<FormulaProblem>> {
        let schema = Self::logical_schema(collection);
        let schema = Arc::new(schema);
        // A formula field is a server surface (R8): it may read reference data.
        let capabilities = crate::lookups::HostData::of(collection)
            .map(crate::lookups::HostData::capabilities)
            .unwrap_or_default();
        let engine = Engine::with_capabilities(capabilities.clone());
        let mut compiled = BTreeMap::new();
        let mut problems = Vec::new();
        for field in &collection.fields {
            let Some(formula) = &field.spec.formula else {
                continue;
            };
            match engine.compile_shared(&formula.expression, Some(schema.clone()), limits) {
                Ok(program) => {
                    let expected = match formula.return_type {
                        FormulaReturnType::Text => ValueType::Text,
                        FormulaReturnType::Number => ValueType::Number,
                        FormulaReturnType::Boolean => ValueType::Boolean,
                        FormulaReturnType::Money => ValueType::Money,
                    };
                    if !matches!(program.inferred_type(), ValueType::Null) && program.inferred_type() != expected {
                        problems.push(FormulaProblem {
                            field: field.name().to_owned(),
                            diagnostic: Diagnostic {
                                code: "RETURN_TYPE".to_owned(),
                                message: "Formula result does not match its declared return type".to_owned(),
                                position: None,
                            },
                        });
                    }
                    compiled.insert(field.name().to_owned(), program);
                }
                Err(diagnostic) => problems.push(FormulaProblem {
                    field: field.name().to_owned(),
                    diagnostic,
                }),
            }
        }
        for name in cycle_members(&compiled) {
            problems.push(FormulaProblem {
                field: name,
                diagnostic: Diagnostic {
                    code: "CYCLE".to_owned(),
                    message: "Formula dependencies contain a cycle".to_owned(),
                    position: None,
                },
            });
        }
        // Spec p2/21 R16: a secret is no formula's input, directly or through another formula.
        for name in reaching_a_secret(collection, &compiled) {
            problems.push(FormulaProblem {
                field: name,
                diagnostic: Diagnostic {
                    code: "SECRET".to_owned(),
                    message: "A formula cannot read a secret field".to_owned(),
                    position: None,
                },
            });
        }
        if problems.is_empty() {
            let codecs = collection
                .fields
                .iter()
                .filter_map(|field| field.entry.codec.map(|codec| (field.name().to_owned(), codec)))
                .collect();
            let holds_money = collection.fields.iter().any(|field| {
                field.storage() == StorageType::Money
                    || field
                        .spec
                        .formula
                        .as_ref()
                        .is_some_and(|formula| formula.return_type == FormulaReturnType::Money)
            });
            let currencies = holds_money.then(|| {
                let table = collection
                    .fields
                    .iter()
                    .find_map(|field| field.currencies.clone())
                    .unwrap_or_else(core_catalogs::money::CurrencyTable::current);
                Arc::new(
                    table
                        .iter()
                        .map(|(code, info)| (code.clone(), info.exponent))
                        .collect::<BTreeMap<_, _>>(),
                )
            });
            Ok(Self {
                schema,
                compiled,
                codecs: Arc::new(codecs),
                currencies,
                capabilities,
                calendar: crate::lookups::HostData::of(collection).is_some_and(|data| data.calendars.is_some()),
            })
        } else {
            Err(problems)
        }
    }

    /// `expression` compiled against this collection's schema, as a formula field is.
    pub fn compile_expression(&self, expression: &str, limits: Limits) -> Result<CompiledFormula, Diagnostic> {
        Engine::default().compile_shared(expression, Some(self.schema.clone()), limits)
    }

    /// [`Self::compile_expression`] on a surface that may read reference data (kn-dev spec p10/05
    /// R8): a validation rule, an approval condition, a derive expression.
    pub fn compile_expression_hosted(&self, expression: &str, limits: Limits) -> Result<CompiledFormula, Diagnostic> {
        self.hosted_engine()
            .compile_shared(expression, Some(self.schema.clone()), limits)
    }

    /// [`Self::compile_rule_expression`] for a validation rule, which may read reference data (R8).
    pub fn compile_rule_expression_hosted(
        &self,
        expression: &str,
        limits: Limits,
    ) -> Result<CompiledFormula, Diagnostic> {
        self.rule_engine()
            .compile_rule_shared(expression, Some(self.schema.clone()), limits)
    }

    /// [`Self::compile_expression`] for a seal rule's condition: the calendar functions compile
    /// here (kn-dev spec p10/20 R26, R27).
    pub fn compile_seal_expression(&self, expression: &str, limits: Limits) -> Result<CompiledFormula, Diagnostic> {
        self.seal_engine()
            .compile_shared(expression, Some(self.schema.clone()), limits)
    }

    /// [`Self::compile_expression`] for a validation rule's formula (kn-dev spec p2/47 R16): the
    /// prior-value functions compile here and nowhere else.
    pub fn compile_rule_expression(&self, expression: &str, limits: Limits) -> Result<CompiledFormula, Diagnostic> {
        Engine::default().compile_rule_shared(expression, Some(self.schema.clone()), limits)
    }

    /// This plan with `roots` as extra computed names: [`CollectionFormulas::evaluate`] answers
    /// them with lazy computed sources, each under its own budget. Their expressions were
    /// compiled first, so no expression can name one.
    #[must_use]
    pub fn with_roots(mut self, roots: Vec<(String, CompiledFormula)>) -> Self {
        let mut schema = (*self.schema).clone();
        for (name, compiled) in roots {
            schema.insert(
                name.clone(),
                FieldType {
                    value_type: ValueType::Boolean,
                    nullable: true,
                },
            );
            self.compiled.insert(name, compiled);
        }
        self.schema = Arc::new(schema);
        self
    }

    /// This plan with `inputs` as extra stored names (kn-dev spec p8/16: a derivation's
    /// lookups): an expression compiled against it may read them, and
    /// [`CollectionFormulas::evaluate`] reads their values from the record it is given.
    #[must_use]
    pub fn with_inputs(mut self, inputs: Vec<(String, FieldType)>) -> Self {
        if inputs.is_empty() {
            return self;
        }
        let mut schema = (*self.schema).clone();
        for (name, field_type) in inputs {
            schema.entry(name).or_insert(field_type);
        }
        self.schema = Arc::new(schema);
        self
    }

    /// [`CollectionFormulas::with_roots`] with each root's own result type.
    #[must_use]
    pub fn with_typed_roots(mut self, roots: Vec<(String, CompiledFormula, ValueType)>) -> Self {
        let mut schema = (*self.schema).clone();
        for (name, compiled, value_type) in roots {
            schema.insert(
                name.clone(),
                FieldType {
                    value_type,
                    nullable: true,
                },
            );
            self.compiled.insert(name, compiled);
        }
        self.schema = Arc::new(schema);
        self
    }

    /// Every field `formula` reads, through computed sources, unused lazy branches included.
    pub fn closure(&self, formula: &CompiledFormula) -> BTreeSet<String> {
        let mut pending: Vec<&str> = formula.field_refs().iter().map(String::as_str).collect();
        let mut visited = BTreeSet::new();
        while let Some(field) = pending.pop() {
            if !visited.insert(field.to_owned()) {
                continue;
            }
            if let Some(source) = self.compiled.get(field) {
                pending.extend(source.field_refs().iter().map(String::as_str));
            }
        }
        visited
    }

    /// Active logical types. No physical columns or caller values are exposed.
    pub fn schema(&self) -> &FieldSchema {
        &self.schema
    }

    /// Opaque engine handle for a formula field.
    pub fn get(&self, name: &str) -> Option<&CompiledFormula> {
        self.compiled.get(name)
    }

    /// Every field `name` reads, itself included, through every formula on the way.
    pub fn closure_of(&self, name: &str) -> BTreeSet<String> {
        let mut pending = vec![name];
        let mut visited = BTreeSet::new();
        while let Some(field) = pending.pop() {
            if visited.insert(field.to_owned())
                && let Some(formula) = self.compiled.get(field)
            {
                pending.extend(formula.field_refs().iter().map(String::as_str));
            }
        }
        visited
    }

    /// Static transitive read authorization, including references in unused lazy branches.
    /// A denied dependency suppresses the result and its diagnostics before evaluation.
    pub fn is_readable(&self, name: &str, mut can_read: impl FnMut(&str) -> bool) -> bool {
        let mut pending = vec![name];
        let mut visited = BTreeSet::new();
        while let Some(field) = pending.pop() {
            if !visited.insert(field) {
                continue;
            }
            if !self.schema.contains_key(field) || !can_read(field) {
                return false;
            }
            if let Some(formula) = self.compiled.get(field) {
                pending.extend(formula.field_refs().iter().map(String::as_str));
            }
        }
        true
    }
}

/// The formulas whose dependency closure reaches a secret field.
fn reaching_a_secret(collection: &Collection, compiled: &BTreeMap<String, CompiledFormula>) -> Vec<String> {
    let secret = |name: &str| {
        collection
            .field(name)
            .is_some_and(|field| field.spec.classification == Some(Classification::Secret))
    };
    compiled
        .keys()
        .filter(|root| {
            let mut pending = vec![root.as_str()];
            let mut visited = BTreeSet::new();
            while let Some(name) = pending.pop() {
                if !visited.insert(name) {
                    continue;
                }
                if secret(name) {
                    return true;
                }
                if let Some(formula) = compiled.get(name) {
                    pending.extend(formula.field_refs().iter().map(String::as_str));
                }
            }
            false
        })
        .cloned()
        .collect()
}

// Iterative Kosaraju traversal: long chains never consume the native stack, and only
// strongly connected cycle members are marked (not acyclic downstream dependants).
fn cycle_members(compiled: &BTreeMap<String, CompiledFormula>) -> BTreeSet<String> {
    let mut reverse: BTreeMap<&str, Vec<&str>> = compiled.keys().map(|name| (name.as_str(), Vec::new())).collect();
    for (name, formula) in compiled {
        for dependency in formula.field_refs() {
            if let Some(dependants) = reverse.get_mut(dependency.as_str()) {
                dependants.push(name);
            }
        }
    }
    let mut visited = BTreeSet::new();
    let mut finished = Vec::new();
    for root in compiled.keys() {
        if !visited.insert(root.as_str()) {
            continue;
        }
        let mut stack = vec![(root.as_str(), 0usize)];
        while let Some((name, next)) = stack.last_mut() {
            let refs = compiled[*name].field_refs();
            if *next == refs.len() {
                finished.push(*name);
                stack.pop();
                continue;
            }
            let dependency = refs[*next].as_str();
            *next += 1;
            if compiled.contains_key(dependency) && visited.insert(dependency) {
                stack.push((dependency, 0));
            }
        }
    }
    visited.clear();
    let mut cycles = BTreeSet::new();
    for root in finished.into_iter().rev() {
        if !visited.insert(root) {
            continue;
        }
        let mut component = Vec::new();
        let mut pending = vec![root];
        while let Some(name) = pending.pop() {
            component.push(name);
            for dependant in &reverse[name] {
                if visited.insert(*dependant) {
                    pending.push(*dependant);
                }
            }
        }
        if component.len() > 1 || compiled[root].field_refs().iter().any(|dependency| dependency == root) {
            cycles.extend(component.into_iter().map(str::to_owned));
        }
    }
    cycles
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use core_catalogs::{FieldTypeCatalog, FieldTypeEntry};
    use core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;
    use core_model::{CollectionSpec, SystemCollectionRegistry};
    use serde_json::{Value, json};

    fn collection(fields: Value) -> Collection {
        let mut package = core_model::package::core().unwrap();
        package.platform.clear();
        let registry =
            SystemCollectionRegistry::build(package, Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap();
        let computed: FieldTypeEntry =
            serde_json::from_value(json!({"key":"FORMULA","displayName":"Formula","computed":true})).unwrap();
        let catalog = FieldTypeCatalog::new(
            registry
                .catalog()
                .entries()
                .filter(|entry| entry.key != "FORMULA")
                .cloned()
                .chain([computed]),
        )
        .unwrap();
        let spec: CollectionSpec = serde_json::from_value(
            json!({"name":"samples","displayName":"Samples","table":"samples","kind":"data","fields":fields}),
        )
        .unwrap();
        registry.resolve_user_in(&spec, &catalog).unwrap()
    }
    fn formula(name: &str, expression: &str, return_type: &str) -> Value {
        json!({"name":name,"type":"FORMULA","formula":{"expression":expression,"returnType":return_type}})
    }

    /// Spec p2/21 R16: a formula cannot reach a secret, directly or through another formula.
    #[test]
    fn a_transitive_secret_dependency_is_refused() {
        let secret = collection(json!([
            {"name":"Pin","type":"DOUBLE","encrypted":true,"serverOnly":true,"classification":"secret"},
            formula("Direct","Pin + 1","NUMBER"),
            formula("Indirect","Direct + 1","NUMBER"),
            formula("Clean","1 + 1","NUMBER"),
        ]));
        let problems = match CollectionFormulas::compile(&secret, Limits::default()) {
            Ok(_) => panic!("a formula reached a secret"),
            Err(problems) => problems,
        };
        let mut reaching: Vec<&str> = problems
            .iter()
            .filter(|problem| problem.diagnostic.code == "SECRET")
            .map(|problem| problem.field.as_str())
            .collect();
        reaching.sort_unstable();
        assert_eq!(reaching, ["Direct", "Indirect"]);
    }

    #[test]
    fn prospective_builder_excludes_inactive_sources_and_rejects_deactivation() {
        use core_storage::definition::{FieldAttributes, UserCollection, UserField};
        let mut package = core_model::package::core().unwrap();
        package.platform.clear();
        let registry =
            SystemCollectionRegistry::build(package, Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap();
        let computed: FieldTypeEntry =
            serde_json::from_value(json!({"key":"FORMULA","displayName":"Formula","computed":true})).unwrap();
        let source = UserField {
            id: uuid::Uuid::now_v7(),
            name: "Amount".to_owned(),
            column: "amount".to_owned(),
            type_key: "DOUBLE".to_owned(),
            unique: false,
            active: true,
            required: false,
            order: None,
            reference_target: None,
            attributes: FieldAttributes::default(),
        };
        let total = UserField {
            id: uuid::Uuid::now_v7(),
            name: "Total".to_owned(),
            column: "total".to_owned(),
            type_key: "FORMULA".to_owned(),
            attributes: FieldAttributes {
                formula: Some(core_model::FormulaSpec {
                    expression: "Amount + 1".to_owned(),
                    return_type: FormulaReturnType::Number,
                }),
                ..FieldAttributes::default()
            },
            ..source.clone()
        };
        let mut prospective = UserCollection {
            id: uuid::Uuid::now_v7(),
            name: "samples".to_owned(),
            active: true,
            version: 1,
            fields: vec![source, total],
            display_name: None,
            display_field: None,
            unique_constraints: Vec::new(),
            range_keys: Vec::new(),
            ledger: None,
            erasure_delete_allowed: true,
            field_types: vec![computed],
            currencies: None,
            owner_field: None,
            owner_scope: None,
            owner_scope_reads: None,
            rules: Vec::new(),
            seals: Vec::new(),
            lifecycles: Vec::new(),
            extensions: Vec::new(),
            track_history: false,
            flow_access: core_model::FlowAccess::Write,
            icon: None,
            id_prefix: None,
            tree: core_model::Tree::default(),
        };
        let active = CollectionFormulas::compile_user(&prospective, &registry, Limits::default()).unwrap();
        assert!(active.schema().contains_key("Amount"));
        prospective.fields[0].active = false;
        let problems = CollectionFormulas::compile_user(&prospective, &registry, Limits::default()).unwrap_err();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].field, "Total");
        assert_eq!(problems[0].diagnostic.code, "UNKNOWN_FIELD");
        prospective.fields[1].active = false;
        let inactive = CollectionFormulas::compile_user(&prospective, &registry, Limits::default()).unwrap();
        assert!(!inactive.schema().contains_key("Amount"));
        assert!(inactive.get("Total").is_none());
    }

    #[test]
    fn active_exact_names_and_all_lazy_branches_are_checked() {
        let fields =
            json!([{"name":"Amount","type":"DOUBLE"},formula("Total","IF(true, Amount + 1, Missing)","NUMBER")]);
        let problems = CollectionFormulas::compile(&collection(fields), Limits::default()).unwrap_err();
        assert_eq!(problems[0].diagnostic.code, "UNKNOWN_FIELD");
        let fields = json!([{"name":"Amount","type":"DOUBLE"},formula("Total","amount + 1","NUMBER")]);
        assert_eq!(
            CollectionFormulas::compile(&collection(fields), Limits::default()).unwrap_err()[0]
                .diagnostic
                .code,
            "UNKNOWN_FIELD"
        );
    }

    #[test]
    fn typed_null_is_valid_but_a_known_return_mismatch_is_not() {
        let fields = json!([
            formula("NullNumber", "null", "NUMBER"),
            formula("Wrong", "true", "TEXT")
        ]);
        let problems = CollectionFormulas::compile(&collection(fields), Limits::default()).unwrap_err();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].field, "Wrong");
        assert_eq!(problems[0].diagnostic.code, "RETURN_TYPE");
        let valid = CollectionFormulas::compile(
            &collection(json!([formula("Empty", "null", "NUMBER")])),
            Limits::default(),
        )
        .unwrap();
        assert!(valid.get("Empty").unwrap().nullable());
        assert_eq!(valid.schema()["Empty"].value_type, ValueType::Number);
    }

    #[test]
    fn cycles_include_cross_edges_but_not_acyclic_dependants() {
        let fields = json!([
            formula("A", "B + D", "NUMBER"),
            formula("B", "C", "NUMBER"),
            formula("C", "A", "NUMBER"),
            formula("D", "C", "NUMBER"),
            formula("After", "A + 1", "NUMBER"),
            formula("Self", "Self", "TEXT"),
        ]);
        let problems = CollectionFormulas::compile(&collection(fields), Limits::default()).unwrap_err();
        assert!(problems.iter().all(|problem| problem.diagnostic.code == "CYCLE"));
        assert_eq!(
            problems
                .iter()
                .map(|problem| problem.field.as_str())
                .collect::<Vec<_>>(),
            ["A", "B", "C", "D", "Self"]
        );
    }

    #[test]
    fn transitive_field_authorization_includes_unused_lazy_sources() {
        let fields = json!([
            {"name":"Secret","type":"STRING"}, {"name":"Amount","type":"DOUBLE"},
            formula("First","IF(true,1,LEN(Secret))","NUMBER"),formula("Second","First + Amount","NUMBER"),
        ]);
        let compiled = CollectionFormulas::compile(&collection(fields), Limits::default()).unwrap();
        assert!(compiled.is_readable("Second", |_| true));
        assert!(!compiled.is_readable("Second", |field| field != "Secret"));
        assert!(!compiled.is_readable("Second", |field| field != "First"));
        assert!(!compiled.is_readable("Second", |field| field != "Second"));
        assert!(!compiled.is_readable("Foreign", |_| true));
    }

    #[test]
    fn long_formula_chains_use_an_iterative_graph() {
        let mut fields = vec![formula("F0", "1", "NUMBER")];
        for index in 1..4096 {
            fields.push(formula(&format!("F{index}"), &format!("F{} + 1", index - 1), "NUMBER"));
        }
        let compiled = CollectionFormulas::compile(&collection(json!(fields)), Limits::default()).unwrap();
        assert!(compiled.is_readable("F4095", |_| true));
        assert!(!compiled.is_readable("F4095", |field| field != "F0"));
    }
}

/// Compiler-derived restrict-delete edges for a field's config item form. Invalid prospective
/// source has no edges here: the formula validator reports its structured compile diagnostics
/// before that source can be persisted. This never scans string contents with a regex.
pub fn reference_edges(
    from: &crate::graph::NodeId,
    item: &serde_json::Map<String, serde_json::Value>,
    separator: &str,
) -> Vec<crate::graph::Edge> {
    use crate::graph::{Edge, NodeId};
    let Some(owner) = item.get("collectionId").and_then(serde_json::Value::as_str) else {
        return Vec::new();
    };
    let edge = |field: &str, path: &str| Edge {
        from: from.clone(),
        to: NodeId::new("fields", &format!("{owner}{separator}{field}")),
        platform: false,
        path: path.to_owned(),
        on_delete: core_model::OnDelete::Restrict,
        // Source existence/cycles belong to the formula validator, with FORMULA_INVALID
        // diagnostics. Generic graph guards still enforce restrict-delete and key references.
        required: false,
        missing: false,
        by_key: true,
        replace_on_change: false,
    };
    // Kn-dev spec p8/13 R4: a field's `applicableWhen` restricts the deletes of what it reads too.
    let expressions: Vec<(Option<&serde_json::Value>, &str)> = match from.kind.as_str() {
        "fields" => vec![
            (
                item.get("formula").and_then(|formula| formula.get("expression")),
                "/formula/expression",
            ),
            (item.get("applicableWhen"), "/applicableWhen"),
            // Kn-dev spec p8/16 R6: a derivation's reads; its lookups' names are no fields.
            (
                item.get(crate::derive::ATTRIBUTE)
                    .and_then(|derive| derive.get("expression")),
                "/derive/expression",
            ),
        ],
        // Spec p2/26: a rule's reads, and the field it points at.
        core_model::VALIDATION_RULES => vec![(item.get("errorConditionFormula"), "/errorConditionFormula")],
        // Kn-dev spec p2/47 R1: a seal rule's reads, and the fields it lets change.
        core_model::SEAL_RULES => vec![(item.get("condition"), "/condition")],
        _ => return Vec::new(),
    };
    let target = item
        .get("errorField")
        .and_then(serde_json::Value::as_str)
        .filter(|_| from.kind == core_model::VALIDATION_RULES);
    let mut edges: Vec<Edge> = target.iter().map(|field| edge(field, "/errorField")).collect();
    let allowed = item
        .get("allowedFields")
        .and_then(serde_json::Value::as_array)
        .filter(|_| from.kind == core_model::SEAL_RULES);
    for (index, field) in allowed.into_iter().flatten().enumerate() {
        if let Some(field) = field.as_str() {
            edges.push(edge(field, &format!("/allowedFields/{index}")));
        }
    }
    let lookups = item
        .get(crate::derive::ATTRIBUTE)
        .and_then(|derive| derive.get("lookups"))
        .and_then(serde_json::Value::as_object)
        .filter(|_| from.kind == "fields");
    for (name, lookup) in lookups.into_iter().flatten() {
        if let Some(reference) = lookup.get("reference").and_then(serde_json::Value::as_str) {
            edges.push(edge(reference, &format!("/derive/lookups/{name}/reference")));
        }
    }
    let limits = Limits {
        max_expression_bytes: 1_048_576,
        ..Limits::default()
    };
    for (expression, path) in expressions {
        let Some(expression) = expression.and_then(serde_json::Value::as_str) else {
            continue;
        };
        // Kn-dev spec p10/05 R12: a lookup or decision the expression names keeps its table,
        // result field, key fields and decision table from a delete or a rename.
        if let Ok(hosts) = Engine::default().extract_host_refs(expression, limits) {
            let to = |kind: &str, key: String| Edge {
                to: NodeId::new(kind, &key),
                ..edge("", path)
            };
            for host in hosts {
                match host {
                    core_formula::HostRef::Lookup { table, field, keys, .. } => {
                        edges.push(to("collections", table.clone()));
                        for named in std::iter::once(&field).chain(keys.iter()) {
                            edges.push(to("fields", format!("{table}{separator}{named}")));
                        }
                    }
                    core_formula::HostRef::Decide { table } => edges.push(to("decision-tables", table)),
                    _ => {}
                }
            }
        }
        let Ok(refs) = Engine::default().extract_field_refs(expression, limits) else {
            continue;
        };
        edges.extend(
            refs.iter()
                .filter(|field| !lookups.is_some_and(|lookups| lookups.contains_key(field.as_str())))
                .map(|field| edge(field, path)),
        );
    }
    edges
}

mod options;
mod rules;
pub use options::FormulaOptions;
pub use rules::bind;
pub(crate) use rules::prospective as rules_prospective;
pub(crate) use rules::{Judged as FormulaJudged, judge as formula_judge};

mod evaluate;
pub use evaluate::FormulaResults;

#[cfg(test)]
mod reference_tests {
    #![allow(clippy::expect_used)]
    use super::*;
    use serde_json::json;
    #[test]
    fn config_reference_edges_come_from_ast_not_literals_and_stay_in_the_owner() {
        let from = crate::graph::NodeId::new("fields", "samples.Total");
        let item = json!({"collectionId":"samples","formula":{"expression":"IF(true, Amount, Hidden, Amount) + LEN('NotAField')","returnType":"NUMBER"}});
        let edges = reference_edges(&from, item.as_object().expect("fixture object"), ".");
        assert_eq!(
            edges.iter().map(|edge| edge.to.key.as_str()).collect::<Vec<_>>(),
            ["samples.Amount", "samples.Hidden"]
        );
        assert!(edges.iter().all(|edge| edge.from == from
            && edge.on_delete == core_model::OnDelete::Restrict
            && edge.path == "/formula/expression"));
    }

    /// Kn-dev spec p8/13 R4: a condition's reads are restrict-delete edges of its field.
    #[test]
    fn a_condition_restricts_the_deletes_of_what_it_reads() {
        let from = crate::graph::NodeId::new("fields", "employees.ssn");
        let item = json!({"collectionId":"employees","applicableWhen":"country = 'US'"});
        let edges = reference_edges(&from, item.as_object().expect("fixture object"), ".");
        assert_eq!(
            edges
                .iter()
                .map(|edge| (edge.to.key.as_str(), edge.path.as_str()))
                .collect::<Vec<_>>(),
            [("employees.country", "/applicableWhen")]
        );
    }

    /// Kn-dev spec p10/05 R12: a lookup's table, result, key fields and a decision table are
    /// restrict-delete edges of the formula field that names them.
    #[test]
    fn a_lookup_and_a_decision_are_graph_edges() {
        let from = crate::graph::NodeId::new("fields", "orders.Rate");
        let item = json!({"collectionId":"orders","formula":{"expression":"LOOKUP('rates','rate',Day,'region',Region) + DECIDE('tiers', Region)","returnType":"NUMBER"}});
        let edges = reference_edges(&from, item.as_object().expect("fixture object"), ".");
        let keys: Vec<(&str, &str)> = edges
            .iter()
            .map(|edge| (edge.to.kind.as_str(), edge.to.key.as_str()))
            .collect();
        assert!(keys.contains(&("collections", "rates")), "{keys:?}");
        assert!(keys.contains(&("fields", "rates.rate")), "{keys:?}");
        assert!(keys.contains(&("fields", "rates.region")), "{keys:?}");
        assert!(keys.contains(&("decision-tables", "tiers")), "{keys:?}");
        assert!(
            edges
                .iter()
                .all(|e| e.on_delete == core_model::OnDelete::Restrict && e.by_key)
        );
    }

    #[test]
    fn a_derivation_restricts_the_deletes_of_what_it_reads() {
        // Kn-dev spec p8/16 R6: the expression's fields and each lookup's reference, never a
        // lookup's name. A lookup's target field is the `derive` delete guard's.
        let from = crate::graph::NodeId::new("fields", "orderLines.unitPrice");
        let item = json!({"collectionId":"orderLines","derive":{
            "expression":"price * (1 - discount)",
            "lookups":{"price":{"reference":"product","field":"listPrice"}}
        }});
        let edges = reference_edges(&from, item.as_object().expect("fixture object"), ".");
        assert_eq!(
            edges
                .iter()
                .map(|edge| (edge.to.key.as_str(), edge.path.as_str()))
                .collect::<Vec<_>>(),
            [
                ("orderLines.product", "/derive/lookups/price/reference"),
                ("orderLines.discount", "/derive/expression"),
            ]
        );
    }
}
