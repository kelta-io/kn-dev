//! The one error type of the formula language.
//!
//! Every failure — syntax, unknown function, arity, type coercion, division by zero, overflow,
//! bad regex, bad date, nesting limit — is a [`FormulaError`]. The Java reference leaked
//! `ClassCastException`, `DateTimeParseException`, `PatternSyntaxException` and
//! `StackOverflowError`; the TS reference leaked `SyntaxError` and `RangeError`. Here nothing
//! else escapes, and nothing panics.

use std::fmt;

/// What went wrong. Stable, machine-readable; `as_str` is the wire form (`kind` in WASM).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ErrorKind {
    /// The expression does not parse.
    Syntax,
    /// A function name that is not registered.
    UnknownFunction,
    /// A name absent from the active field schema.
    UnknownField,
    /// Too few arguments for a function.
    Arity,
    /// A value could not be coerced (e.g. `'abc' * 2`, `true + 1`, comparing a date with a number).
    Type,
    /// `x / 0`.
    DivisionByZero,
    /// A requested computed field failed in its own evaluation.
    DependencyError,
    /// A number outside the decimal range (about ±7.9e28, 28 fractional digits).
    Overflow,
    /// `REGEX` pattern that does not compile, or exceeds the size limit.
    InvalidRegex,
    /// A value that cannot be read as a date / timestamp.
    InvalidDate,
    /// `evaluateBoolean` on an expression whose result is not a boolean.
    NotBoolean,
    /// Nesting depth or another hard limit exceeded.
    Limit,
    /// `PRIORVALUE` or `ISCHANGED` outside a validation rule (kn-dev spec p2/47 R16).
    PriorValueUnavailable,
    /// `money * number`, `money / number`: a product has no minor-unit value until a mode is chosen.
    MoneyRoundingRequired,
    /// A rounding mode that is not one of the closed set, or not a literal.
    MoneyRoundingMode,
    /// A money function that needs the currency table, evaluated by a host that passed none.
    MoneyCurrenciesUnavailable,
    /// `money + money` (or a comparison) across two currencies.
    MoneyCurrencyMismatch,
    /// An amount with a non-zero digit beyond its currency's exponent.
    MoneyScale,
    /// An unknown currency.
    MoneyCurrency,
    /// `CONVERT` / `FXRATE`: no rate is valid on the day, or the host has no rates.
    FxRateNotFound,
    /// `CONVERT` / `FXRATE`: neither an argument nor the default setting names a source.
    FxSourceRequired,
    /// A host function (`LOOKUP`, `DECIDE`; kn-dev spec p10/05): the wire code is `FormulaError::code`.
    Host,
    /// Registering a function whose name is reserved (a built-in).
    #[cfg(any(test, feature = "conformance"))]
    Registration,
}

impl ErrorKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            ErrorKind::Syntax => "syntax",
            ErrorKind::UnknownFunction => "unknown_function",
            ErrorKind::UnknownField => "unknown_field",
            ErrorKind::Arity => "arity",
            ErrorKind::Type => "type",
            ErrorKind::DivisionByZero => "division_by_zero",
            ErrorKind::DependencyError => "dependency_error",
            ErrorKind::Overflow => "overflow",
            ErrorKind::InvalidRegex => "invalid_regex",
            ErrorKind::InvalidDate => "invalid_date",
            ErrorKind::NotBoolean => "not_boolean",
            ErrorKind::Limit => "limit",
            ErrorKind::PriorValueUnavailable => "prior_value_unavailable",
            ErrorKind::MoneyRoundingRequired => "money_rounding_required",
            ErrorKind::MoneyRoundingMode => "money_rounding_mode",
            ErrorKind::MoneyCurrenciesUnavailable => "money_currencies_unavailable",
            ErrorKind::MoneyCurrencyMismatch => "money_currency_mismatch",
            ErrorKind::MoneyScale => "money_scale",
            ErrorKind::MoneyCurrency => "money_currency",
            ErrorKind::FxRateNotFound => "fx_rate_not_found",
            ErrorKind::FxSourceRequired => "fx_source_required",
            ErrorKind::Host => "host",
            #[cfg(any(test, feature = "conformance"))]
            ErrorKind::Registration => "registration",
        }
    }
}

/// A formula failure. `position` is a UTF-16 code-unit offset into the original expression
/// (what a browser editor needs to place a squiggle), present for syntax errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FormulaError {
    pub(crate) kind: ErrorKind,
    pub(crate) message: String,
    pub(crate) position: Option<u32>,
    /// A stable wire code that replaces the kind's (host functions, kn-dev spec p10/05 C2).
    pub(crate) code: Option<&'static str>,
    /// The field or path the error is about, so the engine can place it.
    pub(crate) name: Option<std::sync::Arc<str>>,
}

impl FormulaError {
    /// An error with its own wire `code` (`LOOKUP_NOT_FOUND`, `DECISION_NO_MATCH`, ...).
    pub(crate) fn coded(code: &'static str, message: impl Into<String>) -> Self {
        FormulaError {
            kind: ErrorKind::Host,
            message: message.into(),
            position: None,
            code: Some(code),
            name: None,
        }
    }

    pub(crate) fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        FormulaError {
            kind,
            message: message.into(),
            position: None,
            code: None,
            name: None,
        }
    }

    pub(crate) fn at(kind: ErrorKind, message: impl Into<String>, position: u32) -> Self {
        FormulaError {
            kind,
            message: message.into(),
            position: Some(position),
            code: None,
            name: None,
        }
    }

    /// Names the field or path the error is about.
    pub(crate) fn about(mut self, name: &str) -> Self {
        self.name = Some(std::sync::Arc::from(name));
        self
    }

    pub(crate) fn type_err(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Type, message)
    }

    pub(crate) fn overflow() -> Self {
        Self::new(ErrorKind::Overflow, "Numeric overflow")
    }
}

impl fmt::Display for FormulaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for FormulaError {}

pub(crate) type Result<T> = std::result::Result<T, FormulaError>;
