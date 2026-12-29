//! Host capabilities of the formula language (kn-dev spec p10/05 C1): `LOOKUP`, `LOOKUPREQUIRED`
//! and `DECIDE` need data outside the record, so they exist only where the host supplies a
//! capability. The engine itself stays pure: a host that supplies none (the browser, the wasm
//! build, [`crate::Engine::default`]) cannot compile them and gets `LOOKUP_UNAVAILABLE` /
//! `DECIDE_UNAVAILABLE`. A compiling host passes catalogs that check a call's tables, fields and
//! keys; an evaluating host passes a [`FormulaHost`] through [`crate::Environment`].
//!
//! The call is rewritten at compile time to a private builtin (`__LOOKUP`, `__LOOKUPREQUIRED`,
//! `__DECIDE`) with one trailing tag literal that carries what the catalog resolved: the result
//! type, whether the lookup is dated, and the expected argument types. No expression can name the
//! private names.

use std::sync::Arc;

use serde_json::Value as Json;

use crate::ast::{Ast, Node, NodeId};
use crate::builtins::Builtin;
use crate::env::{Env, to_date};
use crate::error::{FormulaError, Result};
use crate::types::ValueType;
use crate::value::{Value, format_date, format_timestamp};

/// One refusal a catalog or the compile pass raises: a stable code and a safe message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The diagnostic code (`LOOKUP_KEY_MISMATCH`, `DECIDE_INPUTS`, ...).
    pub code: &'static str,
    /// An explanation without record values.
    pub message: String,
}

impl Refusal {
    /// A refusal with `code` and `message`.
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// What a catalog resolved for one `LOOKUP` call.
#[derive(Debug, Clone, PartialEq)]
pub struct LookupSignature {
    /// The logical type of the result field.
    pub result: ValueType,
    /// The `asOf` type of the table's range key (`Date` or `Datetime`), `None` for the undated form.
    pub as_of: Option<ValueType>,
    /// The key fields in the order the call names them, with their logical types.
    pub keys: Vec<(String, ValueType)>,
}

/// Checks `LOOKUP` calls against the host's collections (R2, R3, R12).
pub trait LookupCatalog: Send + Sync + std::fmt::Debug {
    /// `Err` for a table, field or key set the host refuses. `dated` is false for the literal
    /// `NULL` as-of.
    fn resolve(
        &self,
        table: &str,
        field: &str,
        key_names: &[&str],
        dated: bool,
    ) -> std::result::Result<LookupSignature, Refusal>;
}

/// What a catalog resolved for one `DECIDE` call.
#[derive(Debug, Clone, PartialEq)]
pub struct DecideSignature {
    /// The logical type of the output.
    pub result: ValueType,
    /// The table's inputs in the order the call names them, with their logical types.
    pub inputs: Vec<(String, ValueType)>,
}

/// Checks `DECIDE` calls against the host's decision tables (R26).
pub trait DecideCatalog: Send + Sync + std::fmt::Debug {
    /// `Err` for an unknown table or output, a `collect` table, or a wrong input set.
    fn resolve(&self, table: &str, output: &str, input_names: &[&str])
    -> std::result::Result<DecideSignature, Refusal>;
}

/// Checks a path through to-one relationships (`account.region`, kn-dev spec p8/40 R40–R44) against
/// the collections of the host. A catalog is made for one owner collection.
pub trait RelatedCatalog: Send + Sync + std::fmt::Debug {
    /// The type of the field `path` ends on, or the refusal to report at the path.
    fn resolve(&self, path: &str) -> std::result::Result<crate::FieldType, Refusal>;
}

/// The refusal of a surface that reads no related record (kn-dev spec p8/40 R41).
pub const RELATED_UNAVAILABLE: &str = "RELATED_UNAVAILABLE";

/// What an engine may compile: its host capabilities and bounds.
#[derive(Debug, Clone)]
pub struct Capabilities {
    /// `LOOKUP` and `LOOKUPREQUIRED`, when the host reads reference data.
    pub lookup: Option<Arc<dyn LookupCatalog>>,
    /// `DECIDE`, when the host holds decision tables.
    pub decide: Option<Arc<dyn DecideCatalog>>,
    /// Paths through relationships, only where the host reads the related records first (kn-dev
    /// spec p8/40 R41). Without it a path the schema does not hold is [`RELATED_UNAVAILABLE`].
    pub related: Option<Arc<dyn RelatedCatalog>>,
    /// At most this many `LOOKUP` call sites in one expression (R9).
    pub max_lookups_per_expression: usize,
    /// At most this many key pairs in one call (R1).
    pub max_key_fields: usize,
    /// A decision table's `when`: no clock, no read, no prior value (R19).
    pub pure: bool,
    /// The calendar functions (kn-dev spec p10/20 R25), only where the host can read a calendar:
    /// a validation rule and the condition of a seal rule (R26).
    pub calendar: bool,
}

impl Default for Capabilities {
    fn default() -> Self {
        Self {
            lookup: None,
            decide: None,
            related: None,
            max_lookups_per_expression: 10,
            max_key_fields: 4,
            pure: false,
            calendar: false,
        }
    }
}

/// How a lookup's as-of argument reached the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsOf {
    /// The undated form (`NULL` literal): a unique key.
    Undated,
    /// A `DATE` day, `YYYY-MM-DD`.
    Date(String),
    /// A `DATETIME` instant, RFC 3339 UTC.
    Datetime(String),
}

/// One `LOOKUP` the engine asks its host.
#[derive(Debug, Clone, PartialEq)]
pub struct LookupCall {
    /// The table (collection name).
    pub table: String,
    /// The result field.
    pub field: String,
    /// The as-of.
    pub as_of: AsOf,
    /// Key name and value, in the call's order; no value is null.
    pub keys: Vec<(String, Json)>,
}

/// One `DECIDE` the engine asks its host.
#[derive(Debug, Clone, PartialEq)]
pub struct DecideCall {
    /// The decision table's name.
    pub table: String,
    /// The output.
    pub output: String,
    /// Input name and value, in the call's order; a null input is `null`.
    pub inputs: Vec<(String, Json)>,
}

/// A host's answer to one call.
#[derive(Debug, Clone, PartialEq)]
pub enum HostAnswer {
    /// The value, in the wire form of the resolved type.
    Found(Json),
    /// No record matches, or no row matched with `noMatch: empty`.
    NotFound,
    /// The call failed with this stable code (`LOOKUP_LIMIT`, `LOOKUP_TIMEOUT`, `DECISION_NO_MATCH`, ...).
    Failed(&'static str),
    /// The host has not read this call yet and noted it; the evaluation is to be repeated.
    Pending,
}

/// The calendar functions of kn-dev spec p10/20 R25.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalendarFn {
    /// `ISWORKINGDAY(date [, calendar])`.
    IsWorkingDay,
    /// `ADDWORKINGDAYS(date, n [, calendar])`.
    AddWorkingDays,
    /// `ROLLDATE(date, convention [, calendar])`.
    RollDate,
    /// `WORKINGDAYSBETWEEN(from, to [, calendar])`.
    WorkingDaysBetween,
    /// `CUTOFFREACHED(rule, referenceDate [, calendar])`.
    CutoffReached,
}

impl CalendarFn {
    pub(crate) const ALL: [Self; 5] = [
        Self::IsWorkingDay,
        Self::AddWorkingDays,
        Self::RollDate,
        Self::WorkingDaysBetween,
        Self::CutoffReached,
    ];

    /// The formula name.
    pub fn formula_name(self) -> &'static str {
        match self {
            Self::IsWorkingDay => "ISWORKINGDAY",
            Self::AddWorkingDays => "ADDWORKINGDAYS",
            Self::RollDate => "ROLLDATE",
            Self::WorkingDaysBetween => "WORKINGDAYSBETWEEN",
            Self::CutoffReached => "CUTOFFREACHED",
        }
    }

    /// The `calendar-evaluations` operation the function is (kn-dev spec p10/20 R10).
    pub fn operation(self) -> &'static str {
        match self {
            Self::IsWorkingDay => "is-working-day",
            Self::AddWorkingDays => "add-working-days",
            Self::RollDate => "roll",
            Self::WorkingDaysBetween => "working-days-between",
            Self::CutoffReached => "cutoff-reached",
        }
    }

    fn of_formula(upper: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.formula_name() == upper)
    }

    fn of_operation(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.operation() == text)
    }

    /// The fewest and the most arguments a call takes.
    pub(crate) fn arity(self) -> (usize, usize) {
        match self {
            Self::IsWorkingDay => (1, 2),
            _ => (2, 3),
        }
    }

    fn result(self) -> ValueType {
        match self {
            Self::IsWorkingDay | Self::CutoffReached => ValueType::Boolean,
            Self::AddWorkingDays | Self::RollDate => ValueType::Date,
            Self::WorkingDaysBetween => ValueType::Number,
        }
    }
}

/// One calendar function the engine asks its host.
#[derive(Debug, Clone, PartialEq)]
pub struct CalendarCall {
    /// The function.
    pub function: CalendarFn,
    /// The first operand: a day (`YYYY-MM-DD`), or `CUTOFFREACHED`'s rule key.
    pub first: Json,
    /// The second operand: a day, a whole number of days, a convention, or none.
    pub second: Json,
    /// The calendar key; `None` is `calendar.default` at the write's node.
    pub calendar: Option<String>,
    /// The write's instant, RFC 3339 UTC (what `CUTOFFREACHED` compares with).
    pub at: String,
}

/// Answers the calls of an evaluation. Synchronous: a host that reads a database collects the
/// calls of one pass (answering [`HostAnswer::Pending`]), reads them, and evaluates again.
pub trait FormulaHost: Send + Sync + std::fmt::Debug {
    /// Answers one lookup.
    fn lookup(&self, call: &LookupCall) -> HostAnswer;
    /// Answers one decision.
    fn decide(&self, call: &DecideCall) -> HostAnswer;
    /// Answers one calendar function; a host that reads no calendar refuses (kn-dev spec p10/20 R25).
    fn calendar(&self, _call: &CalendarCall) -> HostAnswer {
        HostAnswer::Failed("CALENDAR_UNAVAILABLE")
    }
}

const LOOKUP: &str = "LOOKUP";
const LOOKUP_REQUIRED: &str = "LOOKUPREQUIRED";
const DECIDE: &str = "DECIDE";
/// What a decision table's `when` may not call (R19).
const IMPURE: [&str; 14] = [
    "TODAY",
    "NOW",
    LOOKUP,
    LOOKUP_REQUIRED,
    DECIDE,
    "CONVERT",
    "FXRATE",
    "PRIORVALUE",
    "ISCHANGED",
    "ISWORKINGDAY",
    "ADDWORKINGDAYS",
    "ROLLDATE",
    "WORKINGDAYSBETWEEN",
    "CUTOFFREACHED",
];

pub(crate) fn private_name(upper: &str) -> Option<&'static str> {
    match upper {
        LOOKUP => Some("__LOOKUP"),
        LOOKUP_REQUIRED => Some("__LOOKUPREQUIRED"),
        DECIDE => Some("__DECIDE"),
        _ => None,
    }
}

fn type_tag(kind: ValueType) -> &'static str {
    match kind {
        ValueType::Text => "text",
        ValueType::Number => "number",
        ValueType::Boolean => "boolean",
        ValueType::Date => "date",
        ValueType::Datetime => "datetime",
        ValueType::Money => "money",
        ValueType::Json => "json",
        ValueType::Null => "null",
        ValueType::Unknown => "unknown",
    }
}

fn tag_type(tag: &str) -> ValueType {
    match tag {
        "text" => ValueType::Text,
        "number" => ValueType::Number,
        "boolean" => ValueType::Boolean,
        "date" => ValueType::Date,
        "datetime" => ValueType::Datetime,
        "money" => ValueType::Money,
        "json" => ValueType::Json,
        _ => ValueType::Unknown,
    }
}

/// The parts of a tag: `result;dated|undated;asOfType;argType,argType...`.
pub(crate) struct Tag {
    pub(crate) result: ValueType,
    pub(crate) dated: bool,
    pub(crate) as_of: ValueType,
    pub(crate) args: Vec<ValueType>,
}

pub(crate) fn parse_tag(text: &str) -> Tag {
    let mut parts = text.split(';');
    let result = tag_type(parts.next().unwrap_or(""));
    let dated = parts.next() == Some("dated");
    let as_of = tag_type(parts.next().unwrap_or(""));
    let args = parts
        .next()
        .unwrap_or("")
        .split(',')
        .filter(|part| !part.is_empty())
        .map(tag_type)
        .collect();
    Tag {
        result,
        dated,
        as_of,
        args,
    }
}

/// What a formula names in a host call (kn-dev spec p10/05 R12): the edge of the dependency graph
/// from the formula to a lookup table's fields or a decision table.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum HostRef {
    /// `LOOKUP` or `LOOKUPREQUIRED`: the table, the result field and the key field names.
    Lookup {
        /// The collection name.
        table: String,
        /// The result field.
        field: String,
        /// The key field names, in source order.
        keys: Vec<String>,
        /// Whether the call is dated (its as-of is not the `NULL` literal).
        dated: bool,
    },
    /// `DECIDE`: the decision table's name.
    Decide {
        /// The table name.
        table: String,
    },
    /// A calendar function: the literal calendar key and, for `CUTOFFREACHED`, the literal rule key
    /// (kn-dev spec p10/20 R25: a literal is checked when the rule is saved).
    Calendar {
        /// The literal calendar key, when the call names one.
        calendar: Option<String>,
        /// The literal cutoff rule key.
        rule: Option<String>,
    },
}

/// The host calls of `ast` whose names are text literals, in source order (a call with a
/// non-literal name is a compile error elsewhere and names nothing here).
pub(crate) fn host_refs(ast: &Ast) -> Vec<HostRef> {
    let mut out = Vec::new();
    for node in &ast.nodes {
        let Node::Call(name, args) = node else { continue };
        let upper = name.to_ascii_uppercase();
        if let Some(function) = CalendarFn::of_formula(&upper) {
            let (min, max) = function.arity();
            if args.len() >= min && args.len() <= max {
                out.push(HostRef::Calendar {
                    calendar: (args.len() == max)
                        .then(|| literal_text(ast, args[max - 1]))
                        .flatten()
                        .map(str::to_owned),
                    rule: (function == CalendarFn::CutoffReached)
                        .then(|| literal_text(ast, args[0]))
                        .flatten()
                        .map(str::to_owned),
                });
            }
        } else if upper == DECIDE {
            if let Some(table) = args.first().and_then(|id| literal_text(ast, *id)) {
                out.push(HostRef::Decide {
                    table: table.to_owned(),
                });
            }
        } else if upper == "LOOKUP" || upper == "LOOKUPREQUIRED" {
            if args.len() < 5 {
                continue;
            }
            let (Some(table), Some(field)) = (literal_text(ast, args[0]), literal_text(ast, args[1])) else {
                continue;
            };
            let keys = (3..args.len())
                .step_by(2)
                .filter_map(|i| literal_text(ast, args[i]))
                .map(str::to_owned)
                .collect();
            let dated = !matches!(ast.nodes[args[2] as usize], Node::Literal(Value::Null));
            out.push(HostRef::Lookup {
                table: table.to_owned(),
                field: field.to_owned(),
                keys,
                dated,
            });
        }
    }
    out
}

fn literal_text(ast: &Ast, id: NodeId) -> Option<&str> {
    match &ast.nodes[id as usize] {
        Node::Literal(Value::Text(text)) => Some(text),
        _ => None,
    }
}

/// Whether the subtree of `id` calls any of `names`.
fn calls_any(ast: &Ast, id: NodeId, names: &[&str]) -> bool {
    let mut stack = vec![id];
    while let Some(id) = stack.pop() {
        match &ast.nodes[id as usize] {
            Node::Call(name, args) => {
                if names.contains(&name.to_ascii_uppercase().as_str()) {
                    return true;
                }
                stack.extend(args.iter().copied());
            }
            Node::Binary(_, left, right) => stack.extend([*left, *right]),
            Node::Unary(_, operand) => stack.push(*operand),
            Node::Literal(_) | Node::Field(_) => {}
        }
    }
    false
}

fn refused(refusal: Refusal) -> FormulaError {
    FormulaError::coded(refusal.code, refusal.message)
}

fn arity(name: &str, needs: &str) -> FormulaError {
    FormulaError::new(crate::error::ErrorKind::Arity, format!("{name} requires {needs}"))
}

/// The compile pass: refuses what the capabilities do not allow and rewrites the calls it does.
pub(crate) fn prepare(ast: &Ast, caps: &Capabilities) -> Result<Ast> {
    let mut sites = 0usize;
    let mut nodes: Vec<Node> = Vec::with_capacity(ast.nodes.len() + 2);
    let mut map: Vec<NodeId> = Vec::with_capacity(ast.nodes.len());
    for node in &ast.nodes {
        let rewritten = match node {
            Node::Literal(value) => Node::Literal(value.clone()),
            Node::Field(name) => Node::Field(name.clone()),
            Node::Binary(op, left, right) => Node::Binary(*op, map[*left as usize], map[*right as usize]),
            Node::Unary(op, operand) => Node::Unary(*op, map[*operand as usize]),
            Node::Call(name, args) => {
                let upper = name.to_ascii_uppercase();
                if upper.starts_with("__")
                    && matches!(
                        upper.as_str(),
                        "__LOOKUP" | "__LOOKUPREQUIRED" | "__DECIDE" | "__CALENDAR"
                    )
                {
                    return Err(FormulaError::new(
                        crate::error::ErrorKind::UnknownFunction,
                        format!("Unknown function: {name}"),
                    ));
                }
                if caps.pure && IMPURE.contains(&upper.as_str()) {
                    return Err(FormulaError::coded(
                        "DECISION_PURE",
                        format!("{upper} is not allowed in a decision table: a table decides from its inputs alone"),
                    ));
                }
                let mapped: Vec<NodeId> = args.iter().map(|a| map[*a as usize]).collect();
                if let Some(function) = CalendarFn::of_formula(&upper) {
                    if !caps.calendar {
                        return Err(FormulaError::coded(
                            "CALENDAR_UNAVAILABLE",
                            format!("{upper} is available only in a validation rule and the condition of a seal rule"),
                        ));
                    }
                    let (min, max) = function.arity();
                    if args.len() < min || args.len() > max {
                        return Err(arity(&upper, &format!("{min} to {max} arguments")));
                    }
                    if function == CalendarFn::RollDate
                        && let Some(convention) = literal_text(ast, args[1])
                        && !matches!(convention, "following" | "preceding" | "modified-following")
                    {
                        return Err(FormulaError::coded(
                            "CALENDAR_ARGUMENT",
                            "ROLLDATE's convention is following, preceding or modified-following",
                        ));
                    }
                    let mut push = |node: Node| {
                        nodes.push(node);
                        (nodes.len() - 1) as NodeId
                    };
                    let name = push(Node::Literal(Value::text(function.operation())));
                    let second = if min == 1 {
                        push(Node::Literal(Value::Null))
                    } else {
                        mapped[1]
                    };
                    let calendar = if args.len() == max {
                        mapped[max - 1]
                    } else {
                        push(Node::Literal(Value::Null))
                    };
                    let tag = format!("{};undated;unknown;", type_tag(function.result()));
                    push_call(&mut nodes, "__CALENDAR", vec![name, mapped[0], second, calendar], tag)
                } else {
                    match private_name(&upper) {
                        None => Node::Call(name.clone(), mapped),
                        Some(private) if upper == DECIDE => {
                            let Some(catalog) = caps.decide.as_ref() else {
                                return Err(FormulaError::coded(
                                    "DECIDE_UNAVAILABLE",
                                    "DECIDE is not available on this surface",
                                ));
                            };
                            if args.len() < 2 || (args.len() - 2) % 2 != 0 {
                                return Err(arity("DECIDE", "a table, an output and name and value pairs"));
                            }
                            let literal = |i: usize| {
                                literal_text(ast, args[i]).ok_or_else(|| {
                                    FormulaError::coded(
                                        "DECIDE_LITERAL",
                                        "DECIDE names its table, output and inputs as text literals",
                                    )
                                })
                            };
                            let (table, output) = (literal(0)?, literal(1)?);
                            let mut names = Vec::new();
                            for pair in 0..(args.len() - 2) / 2 {
                                names.push(literal(2 + pair * 2)?);
                            }
                            let signature = catalog.resolve(table, output, &names).map_err(refused)?;
                            let mut tag = format!("{};dated;unknown;", type_tag(signature.result));
                            let order: Vec<&str> = signature.inputs.iter().map(|(n, _)| n.as_str()).collect();
                            let types: Vec<&str> = names
                                .iter()
                                .map(|n| {
                                    order
                                        .iter()
                                        .position(|o| o == n)
                                        .map_or("unknown", |i| type_tag(signature.inputs[i].1))
                                })
                                .collect();
                            tag.push_str(&types.join(","));
                            push_call(&mut nodes, private, mapped, tag)
                        }
                        Some(private) => {
                            let Some(catalog) = caps.lookup.as_ref() else {
                                return Err(FormulaError::coded(
                                    "LOOKUP_UNAVAILABLE",
                                    format!("{upper} is not available on this surface"),
                                ));
                            };
                            sites += 1;
                            if sites > caps.max_lookups_per_expression {
                                return Err(FormulaError::coded(
                                    "LOOKUP_LIMIT",
                                    format!(
                                        "An expression holds at most {} lookups",
                                        caps.max_lookups_per_expression
                                    ),
                                ));
                            }
                            if args.len() < 5 || (args.len() - 3) % 2 != 0 {
                                return Err(arity(&upper, "a table, a field, an as-of and key name and value pairs"));
                            }
                            let literal = |i: usize| {
                                literal_text(ast, args[i]).ok_or_else(|| {
                                    FormulaError::coded(
                                        "LOOKUP_LITERAL",
                                        format!("{upper} names its table, field and keys as text literals"),
                                    )
                                })
                            };
                            let (table, field) = (literal(0)?, literal(1)?);
                            let pairs = (args.len() - 3) / 2;
                            if pairs > caps.max_key_fields {
                                return Err(FormulaError::coded(
                                    "LOOKUP_KEY_MISMATCH",
                                    format!("A lookup names at most {} key fields", caps.max_key_fields),
                                ));
                            }
                            let mut names = Vec::new();
                            for pair in 0..pairs {
                                names.push(literal(3 + pair * 2)?);
                            }
                            let dated = !matches!(&ast.nodes[args[2] as usize], Node::Literal(Value::Null));
                            for argument in &args[2..] {
                                if calls_any(ast, *argument, &[LOOKUP, LOOKUP_REQUIRED, DECIDE, "CONVERT", "FXRATE"]) {
                                    return Err(FormulaError::coded(
                                        "LOOKUP_NESTED",
                                        "An argument of a lookup cannot call another lookup, DECIDE, CONVERT or FXRATE",
                                    ));
                                }
                            }
                            let signature = catalog.resolve(table, field, &names, dated).map_err(refused)?;
                            let types: Vec<&str> = names
                                .iter()
                                .map(|n| {
                                    signature
                                        .keys
                                        .iter()
                                        .find(|(name, _)| name == n)
                                        .map_or("unknown", |(_, t)| type_tag(*t))
                                })
                                .collect();
                            let tag = format!(
                                "{};{};{};{}",
                                type_tag(signature.result),
                                if dated { "dated" } else { "undated" },
                                signature.as_of.map_or("unknown", type_tag),
                                types.join(",")
                            );
                            push_call(&mut nodes, private, mapped, tag)
                        }
                    }
                }
            }
        };
        // `push_call` pushed its own tag literal first and returns the call node.
        nodes.push(rewritten);
        map.push((nodes.len() - 1) as NodeId);
    }
    Ok(Ast {
        root: map[ast.root as usize],
        nodes,
    })
}

/// Pushes the tag literal and returns the call node that carries it as its last argument.
fn push_call(nodes: &mut Vec<Node>, private: &str, mut args: Vec<NodeId>, tag: String) -> Node {
    nodes.push(Node::Literal(Value::text(tag)));
    args.push((nodes.len() - 1) as NodeId);
    Node::Call(Arc::from(private), args)
}

/// What the type analysis needs of a rewritten call: its result and its argument checks.
pub(crate) fn check_types(
    builtin: Builtin,
    ast: &Ast,
    args: &[NodeId],
    kinds: &[ValueType],
    strict: bool,
) -> Result<ValueType> {
    let Some(tag) = args.last().and_then(|id| literal_text(ast, *id)) else {
        return Err(FormulaError::type_err("A host call lost its tag"));
    };
    let tag = parse_tag(tag);
    if builtin == Builtin::Calendar {
        if strict {
            // The first operand of a day function is a day; a cutoff's is a rule key.
            let first = kinds[args[1] as usize];
            let day_like = matches!(first, ValueType::Date | ValueType::Datetime | ValueType::Text)
                || matches!(first, ValueType::Null | ValueType::Unknown);
            if !day_like {
                return Err(FormulaError::coded(
                    "CALENDAR_ARGUMENT",
                    "A calendar function takes a date as its first operand",
                ));
            }
        }
        return Ok(tag.result);
    }
    if strict {
        let compatible = |expected: ValueType, actual: ValueType| {
            matches!(actual, ValueType::Null | ValueType::Unknown)
                || expected == ValueType::Unknown
                || expected == actual
                // A text key matches a text literal; a number accepts exact decimal text.
                || (expected == ValueType::Number && actual == ValueType::Text)
                || (matches!(expected, ValueType::Date | ValueType::Datetime) && actual == ValueType::Text)
        };
        if builtin == Builtin::Decide {
            for (index, expected) in tag.args.iter().enumerate() {
                let actual = kinds[args[3 + index * 2] as usize];
                if !compatible(*expected, actual) {
                    return Err(FormulaError::coded(
                        "DECIDE_INPUT_TYPE",
                        "A DECIDE input value does not match the type its table declares",
                    ));
                }
            }
        } else {
            let as_of = kinds[args[2] as usize];
            if tag.dated {
                let ok = matches!(as_of, ValueType::Null | ValueType::Unknown) || as_of == tag.as_of;
                if !ok {
                    return Err(FormulaError::coded(
                        "LOOKUP_ASOF_TYPE",
                        "The as-of of a lookup must have the type of the table's range key",
                    ));
                }
            }
            for (index, expected) in tag.args.iter().enumerate() {
                let actual = kinds[args[4 + index * 2] as usize];
                if !compatible(*expected, actual) {
                    return Err(FormulaError::coded(
                        "LOOKUP_KEY_TYPE",
                        "A lookup key value does not match the type of its key field",
                    ));
                }
            }
        }
    }
    Ok(tag.result)
}

fn from_answer(value: &Json, kind: ValueType, env: &Env) -> Result<Value> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    let wrong = || FormulaError::type_err("A host value does not match its declared type");
    match kind {
        ValueType::Date => value
            .as_str()
            .and_then(crate::env::parse_date_text)
            .map(Value::Date)
            .ok_or_else(wrong),
        ValueType::Datetime => value
            .as_str()
            .and_then(|text| text.parse().ok())
            .map(Value::DateTime)
            .ok_or_else(wrong),
        ValueType::Money => {
            let object = value.as_object().ok_or_else(wrong)?;
            let amount = object.get("amount").and_then(Json::as_str).ok_or_else(wrong)?;
            let currency = object.get("currency").and_then(Json::as_str).ok_or_else(wrong)?;
            crate::money::Money::from_wire(amount, currency, env.currencies.as_deref()).map(Value::Money)
        }
        _ => Value::from_json(value),
    }
}

fn as_of_of(value: &Value, env: &Env) -> Result<Option<AsOf>> {
    Ok(match value {
        Value::Null => None,
        Value::Date(date) => Some(AsOf::Date(format_date(*date))),
        Value::DateTime(instant) => Some(AsOf::Datetime(format_timestamp(*instant))),
        other => Some(AsOf::Date(format_date(to_date(other, env)?))),
    })
}

fn answer(tag: &Tag, answer: HostAnswer, required: bool, env: &Env) -> Result<Value> {
    match answer {
        HostAnswer::Found(json) => from_answer(&json, tag.result, env),
        HostAnswer::NotFound if required => {
            Err(FormulaError::coded("LOOKUP_NOT_FOUND", "No record matches the lookup"))
        }
        HostAnswer::NotFound | HostAnswer::Pending => Ok(Value::Null),
        HostAnswer::Failed(code) => Err(FormulaError::coded(code, failure_message(code))),
    }
}

fn failure_message(code: &str) -> &'static str {
    match code {
        "LOOKUP_LIMIT" => "The request holds more lookups than its limit",
        "LOOKUP_TIMEOUT" => "A lookup read timed out",
        "LOOKUP_NOT_FOUND" => "No record matches the lookup",
        "DECISION_NO_MATCH" => "No row of the decision table matches",
        "DECISION_AMBIGUOUS" => "More than one row of the decision table matches",
        "DECISION_LIMIT" => "The decision table exceeded its evaluation limit",
        "DECISION_NOT_FOUND" => "The decision table does not exist",
        "DECISION_INPUT_INVALID" => "An input of the decision table is not valid",
        "LOOKUP_AMBIGUOUS" => "More than one record matches the lookup",
        "LOOKUP_UNAVAILABLE" => "The lookup could not be read",
        "CALENDAR_UNAVAILABLE" => "The calendar could not be read",
        "CALENDAR_NOT_DEFINED" => "The calendar has no rule for this date",
        "CALENDAR_UNKNOWN" => "The calendar or cutoff rule does not exist",
        "CALENDAR_ARGUMENT" => "A calendar function was given an argument it cannot use",
        "CALENDAR_LIMIT" => "The calendar function ranges over too many days",
        _ => "A host function failed",
    }
}

/// `None` when `function` is not a host function.
pub(crate) fn call(function: Builtin, args: &[Value], env: &Env) -> Option<Result<Value>> {
    match function {
        Builtin::Lookup | Builtin::LookupRequired => Some(lookup(function == Builtin::LookupRequired, args, env)),
        Builtin::Decide => Some(decide(args, env)),
        Builtin::Calendar => Some(calendar(args, env)),
        _ => None,
    }
}

fn host_of(env: &Env) -> Result<&Arc<dyn FormulaHost>> {
    env.host
        .as_ref()
        .ok_or_else(|| FormulaError::coded("LOOKUP_UNAVAILABLE", "This evaluation has no host to read data"))
}

fn text_arg(value: &Value) -> Result<&str> {
    match value {
        Value::Text(text) => Ok(text),
        _ => Err(FormulaError::type_err("A host call lost a literal")),
    }
}

fn lookup(required: bool, args: &[Value], env: &Env) -> Result<Value> {
    let Some(tag_text) = args.last() else {
        return Err(FormulaError::type_err("A host call lost its tag"));
    };
    let tag = parse_tag(text_arg(tag_text)?);
    let (table, field) = (text_arg(&args[0])?, text_arg(&args[1])?);
    let as_of = if tag.dated {
        as_of_of(&args[2], env)?
    } else {
        Some(AsOf::Undated)
    };
    let mut keys = Vec::new();
    let mut null_key = false;
    for pair in args[3..args.len() - 1].chunks(2) {
        let [name, value] = pair else {
            return Err(FormulaError::type_err("A lookup key lost its value"));
        };
        if matches!(value, Value::Null) {
            null_key = true;
        }
        keys.push((text_arg(name)?.to_owned(), value.to_json()));
    }
    // R4, R5: a null as-of or a null key value matches nothing, without a read.
    let Some(as_of) = as_of.filter(|_| !null_key) else {
        return answer(&tag, HostAnswer::NotFound, required, env);
    };
    let reply = host_of(env)?.lookup(&LookupCall {
        table: table.to_owned(),
        field: field.to_owned(),
        as_of,
        keys,
    });
    answer(&tag, reply, required, env)
}

fn calendar(args: &[Value], env: &Env) -> Result<Value> {
    let [name, first, second, calendar, tag_text] = args else {
        return Err(FormulaError::type_err("A calendar call lost its arguments"));
    };
    let tag = parse_tag(text_arg(tag_text)?);
    let function = CalendarFn::of_operation(text_arg(name)?)
        .ok_or_else(|| FormulaError::type_err("A calendar call lost its function"))?;
    let second_needed = function != CalendarFn::IsWorkingDay;
    // A blank operand has no answer, without a read.
    if matches!(first, Value::Null) || (second_needed && matches!(second, Value::Null)) {
        return Ok(Value::Null);
    }
    let day = |value: &Value| -> Result<Json> { Ok(Json::String(format_date(to_date(value, env)?))) };
    let (first, second) = match function {
        CalendarFn::IsWorkingDay => (day(first)?, Json::Null),
        CalendarFn::AddWorkingDays => (day(first)?, whole(second)?),
        CalendarFn::RollDate => (day(first)?, Json::String(text_arg(second)?.to_owned())),
        CalendarFn::WorkingDaysBetween => (day(first)?, day(second)?),
        CalendarFn::CutoffReached => (Json::String(text_arg(first)?.to_owned()), day(second)?),
    };
    let calendar = match calendar {
        Value::Null => None,
        Value::Text(key) => Some(key.to_string()),
        _ => return Err(FormulaError::type_err("A calendar is named by its key")),
    };
    let host = env
        .host
        .as_ref()
        .ok_or_else(|| FormulaError::coded("CALENDAR_UNAVAILABLE", "This evaluation has no host to read a calendar"))?;
    let reply = host.calendar(&CalendarCall {
        function,
        first,
        second,
        calendar,
        at: format_timestamp(env.now),
    });
    answer(&tag, reply, false, env)
}

/// A whole number of days as JSON.
fn whole(value: &Value) -> Result<Json> {
    let json = value.to_json();
    let number = match &json {
        Json::Number(n) => n.as_i64(),
        Json::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    };
    number
        .map(Json::from)
        .ok_or_else(|| FormulaError::coded("CALENDAR_ARGUMENT", "ADDWORKINGDAYS takes a whole number of days"))
}

fn decide(args: &[Value], env: &Env) -> Result<Value> {
    let Some(tag_text) = args.last() else {
        return Err(FormulaError::type_err("A host call lost its tag"));
    };
    let tag = parse_tag(text_arg(tag_text)?);
    let (table, output) = (text_arg(&args[0])?, text_arg(&args[1])?);
    let mut inputs = Vec::new();
    for pair in args[2..args.len() - 1].chunks(2) {
        let [name, value] = pair else {
            return Err(FormulaError::type_err("A DECIDE input lost its value"));
        };
        inputs.push((text_arg(name)?.to_owned(), value.to_json()));
    }
    let reply = host_of(env)?.decide(&DecideCall {
        table: table.to_owned(),
        output: output.to_owned(),
        inputs,
    });
    answer(&tag, reply, false, env)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use std::sync::Mutex;

    use serde_json::json;

    use super::*;
    use crate::{Engine, Environment, Limits};

    #[derive(Debug)]
    struct Catalog;

    impl LookupCatalog for Catalog {
        fn resolve(
            &self,
            table: &str,
            field: &str,
            keys: &[&str],
            dated: bool,
        ) -> std::result::Result<LookupSignature, Refusal> {
            if table != "tax-rates" {
                return Err(Refusal::new("LOOKUP_TABLE", "unknown table"));
            }
            let mut sorted = keys.to_vec();
            sorted.sort_unstable();
            if sorted != ["region"] {
                return Err(Refusal::new("LOOKUP_KEY_MISMATCH", "keys do not match"));
            }
            Ok(LookupSignature {
                result: if field == "rate" {
                    ValueType::Number
                } else {
                    ValueType::Text
                },
                as_of: dated.then_some(ValueType::Date),
                keys: vec![("region".into(), ValueType::Text)],
            })
        }
    }

    impl DecideCatalog for Catalog {
        fn resolve(
            &self,
            _table: &str,
            _output: &str,
            names: &[&str],
        ) -> std::result::Result<DecideSignature, Refusal> {
            if names != ["amount"] {
                return Err(Refusal::new("DECIDE_INPUTS", "wrong inputs"));
            }
            Ok(DecideSignature {
                result: ValueType::Number,
                inputs: vec![("amount".into(), ValueType::Number)],
            })
        }
    }

    #[derive(Debug, Default)]
    struct Days {
        seen: Mutex<Vec<CalendarCall>>,
    }

    impl FormulaHost for Days {
        fn lookup(&self, _call: &LookupCall) -> HostAnswer {
            HostAnswer::NotFound
        }
        fn decide(&self, _call: &DecideCall) -> HostAnswer {
            HostAnswer::NotFound
        }
        fn calendar(&self, call: &CalendarCall) -> HostAnswer {
            self.seen.lock().unwrap().push(call.clone());
            match call.function {
                CalendarFn::IsWorkingDay => HostAnswer::Found(json!(true)),
                CalendarFn::AddWorkingDays | CalendarFn::RollDate => HostAnswer::Found(json!("2026-01-05")),
                CalendarFn::WorkingDaysBetween => HostAnswer::Found(json!(3)),
                CalendarFn::CutoffReached => HostAnswer::Found(json!(false)),
            }
        }
    }

    fn calendar_engine() -> Engine {
        Engine::with_capabilities(Capabilities {
            calendar: true,
            ..Capabilities::default()
        })
    }

    /// R25, R26: the functions compile only where the host can read a calendar.
    #[test]
    fn calendar_functions_only_in_rules() {
        let expression = "ISWORKINGDAY(TODAY(), 'ops')";
        let plain = Engine::default().compile(expression, None, Limits::default());
        assert_eq!(plain.unwrap_err().code, "CALENDAR_UNAVAILABLE");
        let program = calendar_engine().compile(expression, None, Limits::default()).unwrap();
        assert_eq!(program.inferred_type(), ValueType::Boolean);
        for bad in [
            "ISWORKINGDAY()",
            "ROLLDATE(TODAY(), 'sideways')",
            "ADDWORKINGDAYS(TODAY())",
        ] {
            assert!(
                calendar_engine().compile(bad, None, Limits::default()).is_err(),
                "{bad}"
            );
        }
    }

    /// R25: each function reaches the host with its operands, the calendar and the instant.
    #[test]
    fn calendar_functions_ask_the_host() {
        let host = Arc::new(Days::default());
        let engine = calendar_engine();
        let environment = |host: Arc<Days>| {
            let mut environment = Environment::new("2026-01-02T10:00:00Z", "UTC").unwrap();
            environment.host = Some(host);
            environment
        };
        let run = |expression: &str| {
            let program = engine.compile(expression, None, Limits::default()).unwrap();
            engine.evaluate(
                &program,
                &serde_json::Map::new(),
                &environment(host.clone()),
                Limits::default(),
            )
        };
        assert_eq!(run("ISWORKINGDAY('2026-01-03')").unwrap(), json!(true));
        assert_eq!(
            run("ADDWORKINGDAYS('2026-01-02', 2, 'ops')").unwrap(),
            json!("2026-01-05")
        );
        assert_eq!(
            run("CUTOFFREACHED('input-window', '2026-01-02')").unwrap(),
            json!(false)
        );
        assert_eq!(run("ISWORKINGDAY(NULL)").unwrap(), serde_json::Value::Null);
        let seen = host.seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[0].calendar, None);
        assert_eq!(seen[1].calendar.as_deref(), Some("ops"));
        assert_eq!(seen[1].second, json!(2));
        assert_eq!(seen[2].first, json!("input-window"));
        assert_eq!(seen[2].at, "2026-01-02T10:00:00.000Z");
    }

    #[derive(Debug, Default)]
    struct Host {
        seen: Mutex<Vec<LookupCall>>,
        answer: Mutex<Option<HostAnswer>>,
    }

    impl FormulaHost for Host {
        fn lookup(&self, call: &LookupCall) -> HostAnswer {
            self.seen.lock().unwrap().push(call.clone());
            self.answer.lock().unwrap().clone().unwrap_or(HostAnswer::NotFound)
        }
        fn decide(&self, _call: &DecideCall) -> HostAnswer {
            HostAnswer::Found(json!(2))
        }
    }

    fn engine() -> Engine {
        Engine::with_capabilities(Capabilities {
            lookup: Some(Arc::new(Catalog)),
            decide: Some(Arc::new(Catalog)),
            ..Capabilities::default()
        })
    }

    fn schema() -> crate::FieldSchema {
        crate::FieldSchema::from([
            (
                "region".to_owned(),
                crate::FieldType {
                    value_type: ValueType::Text,
                    nullable: true,
                },
            ),
            (
                "day".to_owned(),
                crate::FieldType {
                    value_type: ValueType::Date,
                    nullable: true,
                },
            ),
            (
                "when".to_owned(),
                crate::FieldType {
                    value_type: ValueType::Datetime,
                    nullable: true,
                },
            ),
        ])
    }

    fn code(engine: &Engine, expression: &str) -> String {
        engine
            .compile(expression, Some(&schema()), Limits::default())
            .expect_err(expression)
            .code
    }

    /// C1, C2: a host that supplies no capability cannot compile the functions.
    #[test]
    fn host_capabilities_gate_functions() {
        let pure = Engine::default();
        assert_eq!(
            code(&pure, "LOOKUP('tax-rates', 'rate', day, 'region', region)"),
            "LOOKUP_UNAVAILABLE"
        );
        assert_eq!(
            code(&pure, "lookuprequired('tax-rates', 'rate', day, 'region', region)"),
            "LOOKUP_UNAVAILABLE"
        );
        assert_eq!(code(&pure, "DECIDE('t', 'o', 'amount', 1)"), "DECIDE_UNAVAILABLE");
        assert_eq!(code(&pure, "__LOOKUP('a')"), "UNKNOWN_FUNCTION");
        let compiled = engine()
            .compile(
                "LOOKUP('tax-rates', 'rate', day, 'region', region)",
                Some(&schema()),
                Limits::default(),
            )
            .unwrap();
        assert_eq!(compiled.inferred_type(), ValueType::Number);
        assert!(compiled.nullable());
        assert_eq!(compiled.field_refs(), ["day", "region"]);
    }

    /// R1, R2, R4, R5, R9: arity, literals, the as-of and key types, nesting and the call-site bound.
    #[test]
    fn lookup_arity_and_literals() {
        let e = engine();
        assert_eq!(code(&e, "LOOKUP('tax-rates', 'rate', day)"), "ARITY");
        assert_eq!(code(&e, "LOOKUP('tax-rates', 'rate', day, 'region')"), "ARITY");
        assert_eq!(
            code(&e, "LOOKUP(region, 'rate', day, 'region', region)"),
            "LOOKUP_LITERAL"
        );
        assert_eq!(
            code(&e, "LOOKUP('tax-rates', 'rate', day, region, region)"),
            "LOOKUP_LITERAL"
        );
        assert_eq!(
            code(&e, "LOOKUP('nope', 'rate', day, 'region', region)"),
            "LOOKUP_TABLE"
        );
        assert_eq!(
            code(&e, "LOOKUP('tax-rates', 'rate', day, 'country', region)"),
            "LOOKUP_KEY_MISMATCH"
        );
        assert_eq!(
            code(&e, "LOOKUP('tax-rates', 'rate', when, 'region', region)"),
            "LOOKUP_ASOF_TYPE"
        );
        assert_eq!(
            code(&e, "LOOKUP('tax-rates', 'rate', day, 'region', 5 > 3)"),
            "LOOKUP_KEY_TYPE"
        );
        assert_eq!(
            code(
                &e,
                "LOOKUP('tax-rates', 'rate', day, 'region', LOOKUP('tax-rates', 'name', day, 'region', region))"
            ),
            "LOOKUP_NESTED"
        );
        assert_eq!(
            code(
                &e,
                "LOOKUP('tax-rates', 'rate', day, 'region', TEXT(DECIDE('t', 'o', 'amount', 1)))"
            ),
            "LOOKUP_NESTED"
        );
        assert_eq!(code(&e, "DECIDE('t', 'o', 'other', 1)"), "DECIDE_INPUTS");
        assert_eq!(code(&e, "DECIDE('t', 'o', 'amount', 'x' > 'y')"), "DECIDE_INPUT_TYPE");
        // The literal NULL selects the undated form: no as-of type to match.
        assert!(
            e.compile(
                "LOOKUP('tax-rates', 'rate', NULL, 'region', region)",
                Some(&schema()),
                Limits::default()
            )
            .is_ok()
        );
        // A null as-of argument is accepted statically; at run time it is no date.
        let bounded = Engine::with_capabilities(Capabilities {
            lookup: Some(Arc::new(Catalog)),
            max_lookups_per_expression: 2,
            ..Capabilities::default()
        });
        let three = "LOOKUP('tax-rates','rate',day,'region',region) + LOOKUP('tax-rates','rate',day,'region',region) + LOOKUP('tax-rates','rate',day,'region',region)";
        assert_eq!(code(&bounded, three), "LOOKUP_LIMIT");
    }

    fn run(
        expression: &str,
        region: serde_json::Value,
        answer: Option<HostAnswer>,
    ) -> (serde_json::Value, Vec<LookupCall>) {
        let host = Arc::new(Host::default());
        *host.answer.lock().unwrap() = answer;
        let e = engine();
        let compiled = e.compile(expression, Some(&schema()), Limits::default()).unwrap();
        let mut environment = Environment::new("2026-01-15T00:00:00Z", "UTC").unwrap();
        environment.host = Some(host.clone());
        let values = json!({"region": region, "day": "2026-01-10"})
            .as_object()
            .unwrap()
            .clone();
        let out = e
            .evaluate(&compiled, &values, &environment, Limits::default())
            .unwrap_or_else(|d| json!({"error": d.code}));
        let seen = host.seen.lock().unwrap().clone();
        (out, seen)
    }

    /// R1, R4, R5: found, not found, required, and a null key or as-of reads nothing.
    #[test]
    fn lookup_results_and_null_matching() {
        let expr = "LOOKUP('tax-rates', 'rate', day, 'region', region)";
        let (value, seen) = run(expr, json!("EU"), Some(HostAnswer::Found(json!("0.07"))));
        assert_eq!(value, json!("0.07"));
        assert_eq!(
            seen,
            [LookupCall {
                table: "tax-rates".into(),
                field: "rate".into(),
                as_of: AsOf::Date("2026-01-10".into()),
                keys: vec![("region".into(), json!("EU"))],
            }]
        );
        assert_eq!(run(expr, json!("EU"), None).0, json!(null));
        let required = "LOOKUPREQUIRED('tax-rates', 'rate', day, 'region', region)";
        assert_eq!(run(required, json!("EU"), None).0, json!({"error": "LOOKUP_NOT_FOUND"}));
        let (value, seen) = run(required, json!(null), None);
        assert_eq!(value, json!({"error": "LOOKUP_NOT_FOUND"}));
        assert!(seen.is_empty(), "a null key reads nothing");
        assert_eq!(
            run(expr, json!("EU"), Some(HostAnswer::Failed("LOOKUP_LIMIT"))).0,
            json!({"error": "LOOKUP_LIMIT"})
        );
        assert_eq!(
            run(expr, json!("EU"), Some(HostAnswer::Failed("LOOKUP_TIMEOUT"))).0,
            json!({"error": "LOOKUP_TIMEOUT"})
        );
        let (value, seen) = run("LOOKUP('tax-rates', 'rate', NULL, 'region', region)", json!("EU"), None);
        assert_eq!(value, json!(null));
        assert_eq!(seen[0].as_of, AsOf::Undated);
    }

    /// R26: DECIDE returns the host's output; a private spelling is not a name.
    #[test]
    fn decide_calls_the_host() {
        let e = engine();
        let compiled = e
            .compile("DECIDE('t', 'o', 'amount', 5) + 1", Some(&schema()), Limits::default())
            .unwrap();
        let mut environment = Environment::new("2026-01-15T00:00:00Z", "UTC").unwrap();
        environment.host = Some(Arc::new(Host::default()));
        let out = e
            .evaluate(&compiled, &serde_json::Map::new(), &environment, Limits::default())
            .unwrap();
        assert_eq!(out, json!(3));
    }

    /// R19: a decision table's condition is pure.
    #[test]
    fn a_pure_engine_refuses_the_clock_and_reads() {
        let pure = Engine::with_capabilities(Capabilities {
            pure: true,
            ..Capabilities::default()
        });
        for expression in [
            "TODAY()",
            "NOW()",
            "LOOKUP('a','b',NULL,'c',1)",
            "DECIDE('a','b')",
            "FXRATE('USD','EUR',day)",
        ] {
            assert_eq!(code(&pure, expression), "DECISION_PURE", "{expression}");
        }
        assert!(
            pure.compile("region == 'EU' && LEN(region) > 1", Some(&schema()), Limits::default())
                .is_ok()
        );
    }
}
