//! TraceQL and LogQL, built from a small AST, never concatenated from caller text (kn-dev spec
//! p5/17 C14). **Security path** (rule 10).
//!
//! - **TraceQL:** one span selector whose first two conjuncts are always `kn.entry` and the
//!   scope's tenant; every filter is a further `&&` conjunct of a typed comparison. The only
//!   pipeline stage is `select(...)` of fixed attribute names.
//! - **LogQL:** the operator's stream selector (a guarded platform setting), then the scope's
//!   tenant as the first pipeline stage and `kn.visible` as the second; filters follow.
//! - **Literals:** every caller string is a double-quoted literal with `\`, `"` and every
//!   control character escaped; a path is a regex literal with every metacharacter escaped
//!   first. A literal over [`MAX_LITERAL_BYTES`] once rendered is refused.
use super::QueryError;
use crate::scope::TenantScope;
use kn_telemetry::tenant;

/// The longest rendered literal (C14), quotes included.
pub const MAX_LITERAL_BYTES: usize = 1024;

/// `kn.entry`.
pub const ENTRY_ATTRIBUTE: &str = "kn.entry";
/// `kn.request.id`.
pub const REQUEST_ID_ATTRIBUTE: &str = "kn.request.id";
/// `kn.route`.
pub const ROUTE_ATTRIBUTE: &str = "kn.route";
/// `kn.user.id`.
pub const USER_ATTRIBUTE: &str = crate::settings::USER_ATTRIBUTE;
/// `url.path`.
pub const PATH_ATTRIBUTE: &str = "url.path";
/// `http.request.method`.
pub const METHOD_ATTRIBUTE: &str = "http.request.method";
/// `http.response.status_code`.
pub const STATUS_ATTRIBUTE: &str = "http.response.status_code";

/// The Loki form of an OTLP attribute name: every `.` becomes `_` (Loki's OTLP ingest).
pub fn loki_name(attribute: &str) -> String {
    attribute.replace('.', "_")
}

/// The Loki label of `kn.visible` (C7): derived from kn-telemetry's attribute name.
pub fn loki_visible() -> String {
    loki_name(tenant::VISIBLE_ATTRIBUTE)
}

/// `value` as a double-quoted literal: `\` and `"` escaped, `\n`, `\r`, `\t` as such, every
/// other control character (C0, DEL, C1) as `\u00XX`. Other Unicode passes as is.
pub fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `value` with every RE2 metacharacter escaped, so it matches only itself.
pub fn regex_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if matches!(
            c,
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A typed value of a comparison.
#[derive(Clone, Debug, PartialEq)]
pub enum Operand {
    /// A caller string: quoted.
    Text(String),
    /// A substring match of a caller string: `.*<escaped>.*`, quoted.
    Contains(String),
    /// An integer, rendered from the parsed number.
    Int(i64),
    /// A boolean.
    Bool(bool),
    /// A duration in microseconds (`<n>us`).
    Micros(u64),
}

/// A comparison operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// `=`.
    Eq,
    /// `>=`.
    Ge,
    /// `<`.
    Lt,
    /// `=~`.
    Matches,
}

impl Op {
    fn as_str(self) -> &'static str {
        match self {
            Self::Eq => "=",
            Self::Ge => ">=",
            Self::Lt => "<",
            Self::Matches => "=~",
        }
    }
}

/// What a TraceQL comparison reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Field {
    /// A span attribute (`span.<name>`), named by this crate, never by a caller.
    Span(&'static str),
    /// The trace id intrinsic (`trace:id`).
    TraceId,
    /// The span duration intrinsic (`duration`).
    Duration,
}

/// One comparison, with the query parameter its value came from (for a refusal).
#[derive(Clone, Debug, PartialEq)]
pub struct Condition {
    /// The field.
    pub field: Field,
    /// The operator.
    pub op: Op,
    /// The value.
    pub value: Operand,
    /// The parameter the value came from.
    pub parameter: &'static str,
}

impl Condition {
    /// `field op value`, from `parameter`.
    pub fn new(field: Field, op: Op, value: Operand, parameter: &'static str) -> Self {
        Self {
            field,
            op,
            value,
            parameter,
        }
    }
}

fn operand(value: &Operand, parameter: &'static str) -> Result<String, QueryError> {
    let rendered = match value {
        Operand::Text(text) => quote(text),
        Operand::Contains(text) => quote(&format!(".*{}.*", regex_escape(text))),
        Operand::Int(n) => n.to_string(),
        Operand::Bool(b) => b.to_string(),
        Operand::Micros(us) => format!("{us}us"),
    };
    if rendered.len() > MAX_LITERAL_BYTES {
        return Err(QueryError::InvalidFilter { parameter });
    }
    Ok(rendered)
}

fn span_field(name: &str) -> String {
    format!("span.{name}")
}

/// The span attributes a request row reads, returned by `select(...)`.
pub fn request_attributes() -> [&'static str; 8] {
    [
        tenant::ATTRIBUTE,
        ENTRY_ATTRIBUTE,
        REQUEST_ID_ATTRIBUTE,
        ROUTE_ATTRIBUTE,
        USER_ATTRIBUTE,
        PATH_ATTRIBUTE,
        METHOD_ATTRIBUTE,
        STATUS_ATTRIBUTE,
    ]
}

/// The request search of `scope`: `{ span.kn.entry = true && span.<tenant> = "<tenant>" &&
/// <conditions> } | select(<request attributes>)`.
///
/// # Errors
/// [`QueryError::InvalidFilter`] for a literal over [`MAX_LITERAL_BYTES`].
pub fn traceql(scope: &TenantScope, conditions: &[Condition]) -> Result<String, QueryError> {
    let mut conjuncts = vec![
        format!("{} = true", span_field(ENTRY_ATTRIBUTE)),
        format!(
            "{} = {}",
            span_field(tenant::ATTRIBUTE),
            quote(&scope.tenant_text())
        ),
    ];
    for condition in conditions {
        let field = match condition.field {
            Field::Span(name) => span_field(name),
            Field::TraceId => "trace:id".to_owned(),
            Field::Duration => "duration".to_owned(),
        };
        conjuncts.push(format!(
            "{field} {} {}",
            condition.op.as_str(),
            operand(&condition.value, condition.parameter)?
        ));
    }
    let select: Vec<String> = request_attributes()
        .iter()
        .map(|name| span_field(name))
        .collect();
    Ok(format!(
        "{{ {} }} | select({})",
        conjuncts.join(" && "),
        select.join(", ")
    ))
}

/// One LogQL pipeline stage after the tenant's.
#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    /// `| <label> <op> <value>`: a label filter on a label this crate names.
    Label {
        /// The label.
        label: &'static str,
        /// The operator.
        op: Op,
        /// The value.
        value: Operand,
        /// The parameter the value came from.
        parameter: &'static str,
    },
    /// `|= "<literal>"`: a line filter.
    Contains {
        /// The literal.
        text: String,
        /// The parameter the value came from.
        parameter: &'static str,
    },
}

/// The log query of `scope`: `<selector> | <tenant label> = "<tenant>" | kn_visible = "true"
/// <stages>`. `selector` is the guarded platform setting `observability.logs.stream-selector`,
/// already checked by [`crate::settings::Values::stream_selector`].
///
/// # Errors
/// [`QueryError::InvalidFilter`] for a literal over [`MAX_LITERAL_BYTES`].
pub fn logql(scope: &TenantScope, selector: &str, stages: &[Stage]) -> Result<String, QueryError> {
    let mut out = format!(
        "{selector} | {} = {} | {} = {}",
        tenant::LOKI_ATTRIBUTE,
        quote(&scope.tenant_text()),
        loki_visible(),
        quote("true"),
    );
    for stage in stages {
        match stage {
            Stage::Label {
                label,
                op,
                value,
                parameter,
            } => {
                let value = match value {
                    // A label filter compares strings, except a numeric comparison.
                    Operand::Int(n) if *op != Op::Eq => n.to_string(),
                    Operand::Int(n) => quote(&n.to_string()),
                    other => operand(other, parameter)?,
                };
                out.push_str(&format!(" | {label} {} {value}", op.as_str()));
            }
            Stage::Contains { text, parameter } => {
                out.push_str(&format!(
                    " |= {}",
                    operand(&Operand::Text(text.clone()), parameter)?
                ));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
