//! Public opaque engine facade. No AST, bytecode or host extension surface is exported.
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};

use crate::Limits;
use crate::ast::{Ast, Node, NodeId};
use crate::builtins::{Builtin, RegexCache};
use crate::context::{FieldValues, ReadBudget};
use crate::env::{Env, parse_date_text, time_zone};
use crate::error::{ErrorKind, FormulaError};
use crate::program::{FnRef, NoHost, Program, Resolver};
use crate::types::{FieldSchema, Inferred, ValueType, analyze};
use crate::value::{Fields, Value, format_timestamp};

/// Coordinated native/WASM engine revision.
pub const ENGINE_VERSION: &str = "1.0.0";

/// The exact bundled time-zone database revision, independent of the host system.
pub fn tzdb_version() -> &'static str {
    jiff_tzdb::VERSION.unwrap_or("unknown")
}

/// A safe structured diagnostic. Runtime messages never interpolate record values.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Diagnostic {
    /// Stable uppercase language error code.
    pub code: String,
    /// Human-readable explanation without record data.
    pub message: String,
    /// Optional UTF-16 offset into the original expression.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<u32>,
}

impl Diagnostic {
    fn from_error(error: FormulaError, runtime: bool) -> Self {
        let code = match error.kind {
            _ if error.code.is_some() => error.code.unwrap_or_default().to_string(),
            ErrorKind::NotBoolean => "TYPE".to_string(),
            _ => error.kind.as_str().to_ascii_uppercase(),
        };
        let message = if runtime && error.code.is_none() {
            match error.kind {
                ErrorKind::DivisionByZero => "Division by zero",
                ErrorKind::DependencyError => "A formula dependency failed",
                ErrorKind::Overflow => "Numeric overflow",
                ErrorKind::InvalidRegex => "Invalid regular expression",
                ErrorKind::InvalidDate => "Invalid date value",
                ErrorKind::Limit => "Formula resource limit exceeded",
                ErrorKind::MoneyCurrencyMismatch => "Amounts are in different currencies",
                ErrorKind::MoneyScale => "Amount has more digits than the currency allows",
                ErrorKind::MoneyCurrency => "Unknown currency",
                ErrorKind::MoneyCurrenciesUnavailable => "No currency table was supplied",
                ErrorKind::FxRateNotFound => "No exchange rate is valid for that day",
                ErrorKind::FxSourceRequired => "No exchange-rate source was named",
                _ => "Formula value has an incompatible type",
            }
            .to_string()
        } else {
            error.message
        };
        Self {
            code,
            message,
            position: error.position,
        }
    }
}

/// Explicit request-wide clock and tenant time zone.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    /// RFC3339 UTC timestamp, normalized to exact milliseconds.
    pub now: String,
    /// UTC, a fixed offset, or an IANA name from the bundled database.
    pub tz: String,
    /// The currency exponents (code to ISO 4217 exponent) the host reads: an input like the clock
    /// (kn-dev spec p10/03 R21). `MONEY()` and `CONVERT()` need it; a host that passes none gets
    /// `MONEY_CURRENCIES_UNAVAILABLE` there, and a money field read takes its exponent from the
    /// amount's own digits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currencies: Option<std::collections::BTreeMap<String, u8>>,
    /// The `fx-rates` rows `CONVERT` and `FXRATE` resolve against (R15).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rates: Vec<crate::money::RateRow>,
    /// The setting `money.fx.default-source` (R15); the source when a call names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_source: Option<String>,
    /// The host that answers `LOOKUP` and `DECIDE` (kn-dev spec p10/05 C1); never serialized, and
    /// absent on every client surface.
    #[serde(skip)]
    pub host: Option<Arc<dyn crate::host::FormulaHost>>,
}

impl Environment {
    /// Capture an explicit instant and validated zone without reading ambient time.
    pub fn new(now: &str, tz: &str) -> Result<Self, Diagnostic> {
        let timestamp = now.parse::<jiff::Timestamp>().map_err(|_| {
            Diagnostic::from_error(
                FormulaError::new(ErrorKind::InvalidDate, "Invalid evaluation clock"),
                false,
            )
        })?;
        time_zone(tz).map_err(|error| Diagnostic::from_error(error, false))?;
        let timestamp = jiff::Timestamp::from_millisecond(timestamp.as_millisecond()).map_err(|_| {
            Diagnostic::from_error(
                FormulaError::new(ErrorKind::InvalidDate, "Invalid evaluation clock"),
                false,
            )
        })?;
        Ok(Self {
            now: format_timestamp(timestamp),
            tz: tz.to_string(),
            currencies: None,
            rates: Vec::new(),
            default_source: None,
            host: None,
        })
    }

    fn internal(&self) -> Result<Env, Diagnostic> {
        let now = self.now.parse::<jiff::Timestamp>().map_err(|_| {
            Diagnostic::from_error(
                FormulaError::new(ErrorKind::InvalidDate, "Invalid evaluation clock"),
                false,
            )
        })?;
        let mut env =
            Env::from_millis(now.as_millisecond(), &self.tz).map_err(|error| Diagnostic::from_error(error, false))?;
        env.currencies = self.currencies.clone().map(Arc::new);
        env.rates = Arc::from(self.rates.clone());
        env.default_source = self.default_source.as_deref().map(Arc::from);
        env.host = self.host.clone();
        Ok(env)
    }
}

struct Builtins;
impl Resolver for Builtins {
    fn resolve(&self, upper_name: &str) -> Option<FnRef> {
        Builtin::lookup(upper_name).map(FnRef::Builtin)
    }
}

/// The rule-only resolver: [`Builtins`] plus the comparison `ISCHANGED` compiles to.
struct RuleBuiltins;
impl Resolver for RuleBuiltins {
    fn resolve(&self, upper_name: &str) -> Option<FnRef> {
        Builtin::lookup_rule(upper_name).map(FnRef::Builtin)
    }
}

/// The prefix of the private field name a rule's `PRIORVALUE(x)` reads (kn-dev spec p2/47 R16):
/// `__prior__x`. A host that evaluates a rule compiled with [`Engine::compile_rule`] supplies the
/// stored values under these names ([`CompiledFormula::prior_refs`]), or evaluates through
/// [`Engine::evaluate_rule`].
pub const PRIOR_PREFIX: &str = "__prior__";

fn prior_unavailable() -> FormulaError {
    FormulaError::new(
        ErrorKind::PriorValueUnavailable,
        "PRIORVALUE and ISCHANGED are valid only in a validation rule",
    )
}

/// Whether `name` is one of the two prior-value functions, as written.
fn is_prior_function(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper == "PRIORVALUE" || upper == "ISCHANGED"
}

/// Outside a rule: a call of a prior-value function anywhere in the expression is refused.
fn refuse_prior(ast: &Ast) -> crate::error::Result<()> {
    for node in &ast.nodes {
        if let Node::Call(name, _) = node
            && is_prior_function(name)
        {
            return Err(prior_unavailable());
        }
    }
    Ok(())
}

/// One name of the grammar: `[A-Za-z_][A-Za-z0-9_]*`.
fn is_name(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Gives an error about a name the place where the expression names it (kn-dev spec p8/40 R19).
fn placed(mut error: FormulaError, expression: &str) -> FormulaError {
    if error.position.is_none()
        && let Some(name) = error.name.as_deref()
    {
        error.position = crate::parser::position_of(expression, name);
    }
    error
}

/// In a rule: `PRIORVALUE(x)` becomes a read of the private name `__prior__x`, and `ISCHANGED(x)`
/// the comparison of `x` with it. The argument is a literal field name. Returns the new tree, the
/// fields read as prior values and the schema extended with them (the stored value has the
/// field's type and may be null).
fn rewrite_prior(
    ast: &Ast,
    schema: Option<&Arc<FieldSchema>>,
) -> crate::error::Result<(Ast, Vec<String>, Option<Arc<FieldSchema>>)> {
    let mut nodes: Vec<Node> = Vec::with_capacity(ast.nodes.len());
    let mut map: Vec<NodeId> = Vec::with_capacity(ast.nodes.len());
    let mut priors: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for node in &ast.nodes {
        let rewritten = match node {
            Node::Literal(value) => Node::Literal(value.clone()),
            Node::Field(name) => Node::Field(name.clone()),
            Node::Binary(op, left, right) => Node::Binary(*op, map[*left as usize], map[*right as usize]),
            Node::Unary(op, operand) => Node::Unary(*op, map[*operand as usize]),
            Node::Call(name, args) if is_prior_function(name) => {
                let upper = name.to_ascii_uppercase();
                let [argument] = args.as_slice() else {
                    return Err(FormulaError::new(
                        ErrorKind::Arity,
                        format!("{upper} takes one field name"),
                    ));
                };
                let Node::Field(field) = &ast.nodes[*argument as usize] else {
                    return Err(FormulaError::type_err(format!("{upper} takes a literal field name")));
                };
                // Kn-dev spec p8/40 R43: only the record itself has a stored value to compare with.
                if field.contains('.') {
                    return Err(FormulaError::coded(
                        crate::host::RELATED_UNAVAILABLE,
                        format!("{upper} takes a field of this record, not of a related one"),
                    )
                    .about(field));
                }
                if schema.is_some_and(|schema| !schema.contains_key(field.as_ref())) {
                    return Err(
                        FormulaError::new(ErrorKind::UnknownField, format!("Unknown field: {field}")).about(field),
                    );
                }
                priors.insert(field.to_string());
                nodes.push(Node::Field(Arc::from(format!("{PRIOR_PREFIX}{field}"))));
                let prior = (nodes.len() - 1) as NodeId;
                if upper == "PRIORVALUE" {
                    map.push(prior);
                    continue;
                }
                Node::Call(
                    Arc::from(Builtin::IsChanged.name()),
                    vec![map[*argument as usize], prior],
                )
            }
            Node::Call(name, args) => Node::Call(name.clone(), args.iter().map(|a| map[*a as usize]).collect()),
        };
        nodes.push(rewritten);
        map.push((nodes.len() - 1) as NodeId);
    }
    let root = map[ast.root as usize];
    let extended = schema.map(|schema| {
        let mut extended = (**schema).clone();
        for field in &priors {
            if let Some(kind) = schema.get(field) {
                extended.insert(
                    format!("{PRIOR_PREFIX}{field}"),
                    crate::FieldType {
                        value_type: kind.value_type,
                        nullable: true,
                    },
                );
            }
        }
        Arc::new(extended)
    });
    Ok((Ast { nodes, root }, priors.into_iter().collect(), extended))
}

/// Process-local compiled handle. Its syntax tree and instructions are private.
#[derive(Clone)]
pub struct CompiledFormula {
    program: Arc<Program>,
    schema: Option<Arc<FieldSchema>>,
    refs: Arc<[String]>,
    /// The fields a rule reads as prior values (`PRIORVALUE`, `ISCHANGED`); empty outside a rule.
    priors: Arc<[String]>,
    inferred: Inferred,
}

impl std::fmt::Debug for CompiledFormula {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CompiledFormula(opaque)")
    }
}

impl CompiledFormula {
    /// Unique references in first-appearance order, including all supplied arguments.
    pub fn field_refs(&self) -> &[String] {
        &self.refs
    }
    /// The fields this rule formula reads through `PRIORVALUE` or `ISCHANGED`: the host supplies
    /// each one's stored value under [`PRIOR_PREFIX`] and the name (kn-dev spec p2/47 R16). Empty
    /// for every formula compiled outside a rule.
    pub fn prior_refs(&self) -> &[String] {
        &self.priors
    }
    /// Statically inferred logical result type.
    pub fn inferred_type(&self) -> ValueType {
        self.inferred.kind
    }
    /// Whether successful evaluation may return null.
    pub fn nullable(&self) -> bool {
        self.inferred.nullable
    }
}

/// Non-persisted syntax and schema check result.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckReport {
    /// Whether compilation succeeded.
    pub valid: bool,
    /// Inferred result type when valid.
    pub inferred_type: Option<ValueType>,
    /// Whether a successful result can be null.
    pub nullable: bool,
    /// Unique references in first-appearance order.
    pub field_refs: Vec<String>,
    /// Static diagnostics, ordered by source position and code.
    pub diagnostics: Vec<Diagnostic>,
}

/// Opaque cumulative VM/data/output capacity for one requested evaluation, including
/// dependency work and retried prefixes. It exposes no instructions, source values or hosts.
pub struct EvaluationBudget {
    inner: crate::limits::Budget,
}
impl EvaluationBudget {
    /// Start one portable budget. Reuse this same value across all dependency attempts.
    pub fn new(limits: Limits) -> Result<Self, Diagnostic> {
        crate::limits::Budget::new(limits)
            .map(|inner| Self { inner })
            .map_err(|error| Diagnostic::from_error(error, false))
    }
}

/// Portable engine with bounded internal regular-expression compilation reuse.
#[derive(Default)]
pub struct Engine {
    regexes: RegexCache,
    capabilities: crate::host::Capabilities,
}

impl Engine {
    /// An engine whose compiled expressions may call the host functions `capabilities` names
    /// (kn-dev spec p10/05 C1). [`Engine::default`] has none: it is the pure engine every client
    /// surface uses.
    pub fn with_capabilities(capabilities: crate::host::Capabilities) -> Self {
        Self {
            regexes: RegexCache::default(),
            capabilities,
        }
    }

    /// Compile against optional active field definitions using explicit effective limits.
    pub fn compile(
        &self,
        expression: &str,
        schema: Option<&FieldSchema>,
        limits: Limits,
    ) -> Result<CompiledFormula, Diagnostic> {
        let limits = limits
            .validate()
            .map_err(|error| Diagnostic::from_error(error, false))?;
        if expression.len() > limits.max_expression_bytes as usize {
            return Err(Diagnostic::from_error(crate::limits::exceeded(), false));
        }
        self.compile_shared(expression, schema.cloned().map(Arc::new), limits)
    }

    /// Compile against one immutable schema shared by a collection's formula handles. Sharing
    /// changes no language behavior and avoids cloning every field definition per formula.
    pub fn compile_shared(
        &self,
        expression: &str,
        schema: Option<Arc<FieldSchema>>,
        limits: Limits,
    ) -> Result<CompiledFormula, Diagnostic> {
        self.compile_in(expression, schema, limits, false)
    }

    /// [`Engine::compile`] for a validation rule's `errorConditionFormula` (kn-dev spec p2/47
    /// R16): `PRIORVALUE(field)` and `ISCHANGED(field)` compile here and nowhere else. Evaluate the
    /// handle with [`Engine::evaluate_rule`], or supply [`CompiledFormula::prior_refs`]'s values.
    pub fn compile_rule(
        &self,
        expression: &str,
        schema: Option<&FieldSchema>,
        limits: Limits,
    ) -> Result<CompiledFormula, Diagnostic> {
        self.compile_in(expression, schema.cloned().map(Arc::new), limits, true)
    }

    /// [`Engine::compile_shared`] for a rule: see [`Engine::compile_rule`].
    pub fn compile_rule_shared(
        &self,
        expression: &str,
        schema: Option<Arc<FieldSchema>>,
        limits: Limits,
    ) -> Result<CompiledFormula, Diagnostic> {
        self.compile_in(expression, schema, limits, true)
    }

    fn compile_in(
        &self,
        expression: &str,
        schema: Option<Arc<FieldSchema>>,
        limits: Limits,
        rule: bool,
    ) -> Result<CompiledFormula, Diagnostic> {
        let compile = || {
            let limits = limits.validate()?;
            if expression.len() > limits.max_expression_bytes as usize {
                return Err(crate::limits::exceeded());
            }
            if let Some(schema) = schema.as_deref() {
                for (name, field) in schema {
                    if !name.split('.').all(is_name) || matches!(field.value_type, ValueType::Null | ValueType::Unknown)
                    {
                        return Err(FormulaError::type_err("Invalid field schema"));
                    }
                }
            }
            let ast = crate::parser::parse_with_limit(expression, limits.max_nesting)?;
            // The references of the expression as written: naming a field in a prior-value
            // function counts as a read of it (kn-dev spec p2/47 R17).
            let refs: Arc<[String]> = ast.field_refs().into();
            let schema = self.with_paths(expression, &refs, schema)?;
            let (ast, priors, schema) = if rule {
                rewrite_prior(&ast, schema.as_ref()).map_err(|error| placed(error, expression))?
            } else {
                refuse_prior(&ast)?;
                (ast, Vec::new(), schema)
            };
            let ast = crate::host::prepare(&ast, &self.capabilities)?;
            let inferred = analyze(&ast, schema.as_deref(), rule).map_err(|error| placed(error, expression))?;
            let program = if rule {
                Arc::new(Program::compile(&ast, &RuleBuiltins)?)
            } else {
                Arc::new(Program::compile(&ast, &Builtins)?)
            };
            Ok(CompiledFormula {
                program,
                schema,
                refs,
                priors: priors.into(),
                inferred,
            })
        };
        compile().map_err(|error| Diagnostic::from_error(error, false))
    }

    /// Kn-dev spec p8/40 R40–R43: every path of `refs` the schema does not hold already is
    /// resolved by the host's catalog and joins the schema; a host without one refuses it. An
    /// expression compiled without a schema is not checked, as its own names are not.
    fn with_paths(
        &self,
        expression: &str,
        refs: &[String],
        schema: Option<Arc<FieldSchema>>,
    ) -> crate::error::Result<Option<Arc<FieldSchema>>> {
        let Some(schema) = schema else { return Ok(None) };
        let mut paths = refs
            .iter()
            .filter(|name| name.contains('.') && !schema.contains_key(name.as_str()))
            .peekable();
        if paths.peek().is_none() {
            return Ok(Some(schema));
        }
        let mut extended = (*schema).clone();
        for path in paths {
            let resolved = match &self.capabilities.related {
                Some(catalog) => catalog.resolve(path),
                None => Err(crate::host::Refusal::new(
                    crate::host::RELATED_UNAVAILABLE,
                    "A field of a related record cannot be read here",
                )),
            };
            let kind = resolved.map_err(|refusal| {
                placed(
                    FormulaError::coded(refusal.code, refusal.message).about(path),
                    expression,
                )
            })?;
            // The reference may be empty and the related record gone: never non-null (R43).
            extended.insert(path.clone(), crate::FieldType { nullable: true, ..kind });
        }
        Ok(Some(Arc::new(extended)))
    }

    /// Check without exposing or persisting compilation internals.
    pub fn check(&self, expression: &str, schema: Option<&FieldSchema>, limits: Limits) -> CheckReport {
        match self.compile(expression, schema, limits) {
            Ok(compiled) => CheckReport {
                valid: true,
                inferred_type: Some(compiled.inferred_type()),
                nullable: compiled.nullable(),
                field_refs: compiled.field_refs().to_vec(),
                diagnostics: Vec::new(),
            },
            Err(diagnostic) => CheckReport {
                valid: false,
                inferred_type: None,
                nullable: true,
                field_refs: self.extract_field_refs(expression, limits).unwrap_or_default(),
                diagnostics: vec![diagnostic],
            },
        }
    }

    /// Extract syntactic references, including all branches and ignored extra arguments.
    pub fn extract_field_refs(&self, expression: &str, limits: Limits) -> Result<Vec<String>, Diagnostic> {
        let parse = || {
            let limits = limits.validate()?;
            if expression.len() > limits.max_expression_bytes as usize {
                return Err(crate::limits::exceeded());
            }
            crate::parser::parse_with_limit(expression, limits.max_nesting).map(|ast| ast.field_refs())
        };
        parse().map_err(|error| Diagnostic::from_error(error, false))
    }

    /// The lookup and decision-table calls of `expression` that name their table by a text
    /// literal (kn-dev spec p10/05 R12): the edges a table, a field or a key has from formulas.
    pub fn extract_host_refs(&self, expression: &str, limits: Limits) -> Result<Vec<crate::host::HostRef>, Diagnostic> {
        let parse = || {
            let limits = limits.validate()?;
            if expression.len() > limits.max_expression_bytes as usize {
                return Err(crate::limits::exceeded());
            }
            crate::parser::parse_with_limit(expression, limits.max_nesting).map(|ast| crate::host::host_refs(&ast))
        };
        parse().map_err(|error| Diagnostic::from_error(error, false))
    }

    /// Evaluate records under one supplied environment, with one budget per record.
    pub fn evaluate_many(
        &self,
        compiled: &CompiledFormula,
        values: &[Map<String, Json>],
        environment: &Environment,
        limits: Limits,
    ) -> Vec<Result<Json, Diagnostic>> {
        values
            .iter()
            .map(|values| self.evaluate(compiled, values, environment, limits))
            .collect()
    }

    /// Evaluate a compiled handle with explicit values, environment and resource limits.
    pub fn evaluate(
        &self,
        compiled: &CompiledFormula,
        values: &Map<String, Json>,
        environment: &Environment,
        limits: Limits,
    ) -> Result<Json, Diagnostic> {
        self.evaluate_context(compiled, values, environment, limits)
    }

    /// Evaluate a rule compiled with [`Engine::compile_rule`]: `values` is the record as the write
    /// would leave it and `prior` the stored record, `None` on a create (kn-dev spec p2/47 R16).
    pub fn evaluate_rule(
        &self,
        compiled: &CompiledFormula,
        values: &Map<String, Json>,
        prior: Option<&Map<String, Json>>,
        environment: &Environment,
        limits: Limits,
    ) -> Result<Json, Diagnostic> {
        let mut merged = values.clone();
        for field in compiled.prior_refs() {
            let stored = prior.and_then(|prior| prior.get(field)).cloned().unwrap_or(Json::Null);
            merged.insert(format!("{PRIOR_PREFIX}{field}"), stored);
        }
        self.evaluate_context(compiled, &merged, environment, limits)
    }

    /// Evaluate against an immutable lazy record reader with the same typed/budget rules.
    pub fn evaluate_context(
        &self,
        compiled: &CompiledFormula,
        values: &dyn FieldValues,
        environment: &Environment,
        limits: Limits,
    ) -> Result<Json, Diagnostic> {
        self.evaluate_value(compiled, values, environment, limits)
            .map(|value| value.to_json())
    }

    /// Evaluate using the same opaque cumulative budget across dependency attempts.
    pub fn evaluate_context_in(
        &self,
        compiled: &CompiledFormula,
        values: &dyn FieldValues,
        environment: &Environment,
        budget: &mut EvaluationBudget,
    ) -> Result<Json, Diagnostic> {
        let env = environment.internal()?;
        let fields = TypedFields {
            schema: compiled.schema.as_deref(),
            values,
            currencies: env.currencies.as_deref(),
        };
        compiled
            .program
            .run_budgeted(&fields, &env, &NoHost, &self.regexes, &mut budget.inner)
            .map(|value| value.to_json())
            .map_err(|error| Diagnostic::from_error(error, true))
    }

    /// Require a boolean while reading only the immutable fields actually needed.
    pub fn evaluate_boolean_context(
        &self,
        compiled: &CompiledFormula,
        values: &dyn FieldValues,
        environment: &Environment,
        limits: Limits,
    ) -> Result<bool, Diagnostic> {
        match self.evaluate_value(compiled, values, environment, limits)? {
            Value::Bool(value) => Ok(value),
            _ => Err(Diagnostic::from_error(
                FormulaError::new(ErrorKind::NotBoolean, "Boolean result required"),
                true,
            )),
        }
    }

    /// Evaluate requiring an actual boolean result rather than truthiness coercion.
    pub fn evaluate_boolean(
        &self,
        compiled: &CompiledFormula,
        values: &Map<String, Json>,
        environment: &Environment,
        limits: Limits,
    ) -> Result<bool, Diagnostic> {
        self.evaluate_boolean_context(compiled, values, environment, limits)
    }

    fn evaluate_value(
        &self,
        compiled: &CompiledFormula,
        values: &dyn FieldValues,
        environment: &Environment,
        limits: Limits,
    ) -> Result<Value, Diagnostic> {
        let env = environment.internal()?;
        let fields = TypedFields {
            schema: compiled.schema.as_deref(),
            values,
            currencies: env.currencies.as_deref(),
        };
        compiled
            .program
            .run_bounded(&fields, &env, &NoHost, &self.regexes, limits)
            .map_err(|error| Diagnostic::from_error(error, true))
    }
}

struct TypedFields<'a> {
    schema: Option<&'a FieldSchema>,
    values: &'a dyn FieldValues,
    currencies: Option<&'a std::collections::BTreeMap<String, u8>>,
}
impl Fields for TypedFields<'_> {
    fn get_bounded(&self, name: &str, budget: &mut crate::limits::Budget) -> crate::error::Result<Value> {
        let value = self.values.read(name, ReadBudget::new(budget)).map_err(|diagnostic| {
            let kind = match diagnostic.code.as_str() {
                "LIMIT" => ErrorKind::Limit,
                "DEPENDENCY_ERROR" => ErrorKind::DependencyError,
                _ => ErrorKind::Type,
            };
            FormulaError::new(kind, "Formula field read failed")
        })?;
        let Some(value) = value.filter(|value| !value.is_null()) else {
            if self
                .schema
                .and_then(|schema| schema.get(name))
                .is_some_and(|field| !field.nullable)
            {
                return Err(FormulaError::type_err("Nonnullable field has no value"));
            }
            return Ok(Value::Null);
        };
        let value = value.as_ref();
        match value {
            Json::Number(_) => budget.work(1)?,
            Json::String(text) => {
                budget.work(text.len())?;
                budget.output(text.len())?;
            }
            value @ (Json::Array(_) | Json::Object(_)) => {
                crate::text::canonical_json(value, budget)?;
            }
            _ => {}
        }
        let Some(field) = self.schema.and_then(|schema| schema.get(name)) else {
            return Value::from_json(value);
        };
        let invalid = || FormulaError::type_err("Field value does not match its declared type");
        match field.value_type {
            ValueType::Text => value.as_str().map(Value::text).ok_or_else(invalid),
            ValueType::Number => match value {
                Json::Number(number) => crate::value::json_number_to_decimal(number).map(Value::Number),
                Json::String(text) => crate::coerce::parse_number_text(text)
                    .map(Value::Number)
                    .ok_or_else(invalid),
                _ => Err(invalid()),
            },
            ValueType::Boolean => value.as_bool().map(Value::Bool).ok_or_else(invalid),
            ValueType::Date => value
                .as_str()
                .and_then(parse_date_text)
                .map(Value::Date)
                .ok_or_else(invalid),
            ValueType::Datetime => value
                .as_str()
                .and_then(|text| text.parse().ok())
                .map(Value::DateTime)
                .ok_or_else(invalid),
            ValueType::Json => Ok(Value::Json(Arc::new(value.clone()))),
            ValueType::Money => {
                let object = value.as_object().ok_or_else(invalid)?;
                let amount = object.get("amount").and_then(Json::as_str).ok_or_else(invalid)?;
                let currency = object.get("currency").and_then(Json::as_str).ok_or_else(invalid)?;
                crate::money::Money::from_wire(amount, currency, self.currencies)
                    .map(Value::Money)
                    .map_err(|error| {
                        if error.kind == ErrorKind::Type {
                            invalid()
                        } else {
                            error
                        }
                    })
            }
            _ => Err(invalid()),
        }
    }

    fn get(&self, _name: &str) -> crate::error::Result<Value> {
        Err(crate::limits::exceeded())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    #[test]
    fn an_opaque_budget_carries_real_work_across_evaluation_attempts() {
        let engine = Engine::default();
        let compiled = engine.compile("1", None, Limits::default()).unwrap();
        let mut budget = EvaluationBudget::new(Limits {
            max_evaluation_steps: 1,
            ..Limits::default()
        })
        .unwrap();
        assert_eq!(
            engine
                .evaluate_context_in(&compiled, &Map::new(), &environment(), &mut budget)
                .unwrap(),
            json!(1)
        );
        assert_eq!(
            engine
                .evaluate_context_in(&compiled, &Map::new(), &environment(), &mut budget)
                .unwrap_err()
                .code,
            "LIMIT"
        );
    }

    #[test]
    fn collection_handles_share_one_immutable_schema() {
        let schema = Arc::new(FieldSchema::from([(
            "Amount".to_owned(),
            crate::FieldType {
                value_type: ValueType::Number,
                nullable: false,
            },
        )]));
        let engine = Engine::default();
        let first = engine
            .compile_shared("Amount + 1", Some(schema.clone()), Limits::default())
            .unwrap();
        let second = engine
            .compile_shared("Amount + 2", Some(schema.clone()), Limits::default())
            .unwrap();
        assert!(Arc::ptr_eq(first.schema.as_ref().unwrap(), &schema));
        assert!(Arc::ptr_eq(second.schema.as_ref().unwrap(), &schema));
        assert_eq!(first.field_refs(), ["Amount"]);
        assert_eq!(first.inferred_type(), ValueType::Number);
    }

    use super::*;
    use crate::FieldType;
    use serde_json::json;

    fn environment() -> Environment {
        Environment::new("2026-11-03T00:30:00.123456Z", "America/New_York").unwrap()
    }
    fn evaluate(expression: &str) -> Json {
        let engine = Engine::default();
        let handle = engine.compile(expression, None, Limits::default()).unwrap();
        engine
            .evaluate(&handle, &Map::new(), &environment(), Limits::default())
            .unwrap()
    }

    #[test]
    fn native_public_boundary_is_exact_and_explicit() {
        assert_eq!(evaluate("0.1 + 0.2"), json!(0.3));
        assert_eq!(evaluate("TEXT(null)"), json!("null"));
        assert_eq!(evaluate("1234567890123456"), json!("1234567890123456"));
        assert_eq!(evaluate("ROUND(-2.5, 0)"), json!(-3));
        assert_eq!(evaluate("TODAY()"), json!("2026-11-02"));
        assert_eq!(evaluate("NOW()"), json!("2026-11-03T00:30:00.123Z"));
        assert_eq!(environment().now, "2026-11-03T00:30:00.123Z");
    }

    #[test]
    fn schema_types_numeric_strings_and_checks_all_lazy_branches() {
        let schema = FieldSchema::from([
            (
                "Amount".into(),
                FieldType {
                    value_type: ValueType::Number,
                    nullable: false,
                },
            ),
            (
                "Code".into(),
                FieldType {
                    value_type: ValueType::Text,
                    nullable: false,
                },
            ),
        ]);
        let engine = Engine::default();
        let numeric = engine.compile("Amount + 1", Some(&schema), Limits::default()).unwrap();
        let text = engine.compile("Code + 1", Some(&schema), Limits::default()).unwrap();
        let values = json!({"Amount":"9007199254740993", "Code":"12"});
        assert_eq!(
            engine
                .evaluate(&numeric, values.as_object().unwrap(), &environment(), Limits::default())
                .unwrap(),
            json!("9007199254740994")
        );
        assert_eq!(
            engine
                .evaluate(&text, values.as_object().unwrap(), &environment(), Limits::default())
                .unwrap(),
            json!("121")
        );
        assert_eq!(
            engine
                .compile("IF(true, 1, Missing)", Some(&schema), Limits::default())
                .unwrap_err()
                .code,
            "UNKNOWN_FIELD"
        );
        assert_eq!(
            engine
                .compile("IF(true, 1, false)", Some(&schema), Limits::default())
                .unwrap_err()
                .code,
            "TYPE"
        );
        assert_eq!(
            engine
                .compile("IF(true, 1, 2, Missing)", Some(&schema), Limits::default())
                .unwrap_err()
                .code,
            "UNKNOWN_FIELD"
        );
    }

    #[test]
    fn strict_comparisons_reject_impossible_types_without_restricting_untyped_compile() {
        let engine = Engine::default();
        let schema = FieldSchema::new();
        for expression in [
            "true < 1",
            "1 > NOW()",
            "DATEDIFF(false, TODAY())",
            "IF(true, 1, false)",
        ] {
            assert_eq!(
                engine
                    .compile(expression, Some(&schema), Limits::default())
                    .unwrap_err()
                    .code,
                "TYPE",
                "{expression}"
            );
            assert!(
                engine.compile(expression, None, Limits::default()).is_ok(),
                "{expression}"
            );
        }
        let schema = FieldSchema::from([(
            "Payload".into(),
            FieldType {
                value_type: ValueType::Json,
                nullable: true,
            },
        )]);
        assert_eq!(
            engine
                .compile("Payload < null", Some(&schema), Limits::default())
                .unwrap_err()
                .code,
            "TYPE"
        );
        assert!(
            engine
                .compile("TEXT(Payload)", Some(&schema), Limits::default())
                .is_ok()
        );
    }

    #[test]
    fn typed_nullability_and_primitive_number_budgets_match_logical_values() {
        let engine = Engine::default();
        let schema = FieldSchema::from([(
            "Amount".into(),
            FieldType {
                value_type: ValueType::Number,
                nullable: false,
            },
        )]);
        let compiled = engine.compile("Amount", Some(&schema), Limits::default()).unwrap();
        assert!(!compiled.nullable());
        assert_eq!(
            engine
                .evaluate(&compiled, &Map::new(), &environment(), Limits::default())
                .unwrap_err()
                .code,
            "TYPE"
        );
        let limits = Limits {
            max_evaluation_steps: 2,
            ..Limits::default()
        };
        for source in [r#"{"Amount":1}"#, r#"{"Amount":1.0}"#, r#"{"Amount":1e0}"#] {
            let values = serde_json::from_str(source).unwrap();
            assert_eq!(
                engine.evaluate(&compiled, &values, &environment(), limits).unwrap(),
                json!(1)
            );
        }
        let schema = FieldSchema::from([(
            "Amount".into(),
            FieldType {
                value_type: ValueType::Number,
                nullable: true,
            },
        )]);
        let compiled = engine.compile("Amount", Some(&schema), Limits::default()).unwrap();
        assert!(compiled.nullable());
        assert_eq!(
            engine
                .evaluate(&compiled, &Map::new(), &environment(), Limits::default())
                .unwrap(),
            Json::Null
        );
    }

    #[test]
    fn lazy_snapshot_reader_never_observes_unused_invalid_or_large_fields() {
        use std::borrow::Cow;
        use std::cell::Cell;
        struct Snapshot {
            reads: Cell<usize>,
            converted: Cell<bool>,
        }
        impl FieldValues for Snapshot {
            fn read<'a>(&'a self, _name: &str, budget: ReadBudget<'_>) -> Result<Option<Cow<'a, Json>>, Diagnostic> {
                self.reads.set(self.reads.get() + 1);
                budget.check_output(16_777_217)?;
                self.converted.set(true);
                Err(Diagnostic {
                    code: "TYPE".into(),
                    message: "sensitive-record-value".into(),
                    position: None,
                })
            }
        }
        let snapshot = Snapshot {
            reads: Cell::new(0),
            converted: Cell::new(false),
        };
        let schema = FieldSchema::from([(
            "Hidden".into(),
            FieldType {
                value_type: ValueType::Json,
                nullable: true,
            },
        )]);
        let engine = Engine::default();
        for expression in [
            "IF(true, 1, LEN(TEXT(Hidden)))",
            "false AND LEN(TEXT(Hidden))",
            "BLANKVALUE('present',TEXT(Hidden))",
            "IF(true,1,2,Hidden)",
        ] {
            let compiled = engine.compile(expression, Some(&schema), Limits::default()).unwrap();
            assert!(
                engine
                    .evaluate_context(&compiled, &snapshot, &environment(), Limits::default())
                    .is_ok()
            );
        }
        assert_eq!(snapshot.reads.get(), 0);
        let compiled = engine
            .compile("TEXT(Hidden)", Some(&schema), Limits::default())
            .unwrap();
        let diagnostic = engine
            .evaluate_context(&compiled, &snapshot, &environment(), Limits::default())
            .unwrap_err();
        assert_eq!(diagnostic.code, "LIMIT");
        assert_eq!(snapshot.reads.get(), 1);
        assert!(!snapshot.converted.get());
    }

    #[test]
    fn reader_errors_are_redacted_and_dependency_errors_remain_lazy() {
        use std::borrow::Cow;
        struct Failed;
        impl FieldValues for Failed {
            fn read<'a>(&'a self, _name: &str, _budget: ReadBudget<'_>) -> Result<Option<Cow<'a, Json>>, Diagnostic> {
                Err(Diagnostic {
                    code: "DEPENDENCY_ERROR".into(),
                    message: "sensitive-record-value".into(),
                    position: None,
                })
            }
        }
        let engine = Engine::default();
        let compiled = engine.compile("IF(true,1,Source)", None, Limits::default()).unwrap();
        assert_eq!(
            engine
                .evaluate_context(&compiled, &Failed, &environment(), Limits::default())
                .unwrap(),
            json!(1)
        );
        let compiled = engine.compile("Source + 1", None, Limits::default()).unwrap();
        let diagnostic = engine
            .evaluate_context(&compiled, &Failed, &environment(), Limits::default())
            .unwrap_err();
        assert_eq!(diagnostic.code, "DEPENDENCY_ERROR");
        assert!(!diagnostic.message.contains("sensitive"));
    }

    #[test]
    fn evaluation_stays_lazy_and_errors_do_not_expose_record_values() {
        let engine = Engine::default();
        let handle = engine
            .compile("IF(true, 1, VALUE(Secret))", None, Limits::default())
            .unwrap();
        let values = json!({"Secret":"sensitive-nonnumeric-value"});
        assert_eq!(
            engine
                .evaluate(&handle, values.as_object().unwrap(), &environment(), Limits::default())
                .unwrap(),
            json!(1)
        );
        let handle = engine.compile("VALUE(Secret)", None, Limits::default()).unwrap();
        let diagnostic = engine
            .evaluate(&handle, values.as_object().unwrap(), &environment(), Limits::default())
            .unwrap_err();
        assert_eq!(diagnostic.code, "TYPE");
        assert!(!serde_json::to_string(&diagnostic).unwrap().contains("sensitive"));
    }

    #[test]
    fn flat_vm_and_generated_text_consume_real_budgets() {
        let engine = Engine::default();
        let handle = engine.compile("1 + 2 + 3", None, Limits::default()).unwrap();
        let limits = Limits {
            max_evaluation_steps: 2,
            ..Limits::default()
        };
        assert_eq!(
            engine
                .evaluate(&handle, &Map::new(), &environment(), limits)
                .unwrap_err()
                .code,
            "LIMIT"
        );
        let handle = engine.compile("UPPER('abcdefgh')", None, Limits::default()).unwrap();
        let limits = Limits {
            max_output_bytes: 4,
            ..Limits::default()
        };
        assert_eq!(
            engine
                .evaluate(&handle, &Map::new(), &environment(), limits)
                .unwrap_err()
                .code,
            "LIMIT"
        );
        let source = format!("{}1{}", "IF(true,".repeat(512), ",0)".repeat(512));
        let handle = engine.compile(&source, None, Limits::default()).unwrap();
        assert_eq!(
            engine
                .evaluate(&handle, &Map::new(), &environment(), Limits::default())
                .unwrap(),
            json!(1)
        );
    }
}
