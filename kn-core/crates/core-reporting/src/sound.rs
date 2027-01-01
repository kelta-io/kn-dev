//! A checked definition: every name resolved for one caller, every value typed, and what the
//! caller cannot see already taken out (kn-dev spec p11/01 R30–R33). [`crate::check`] is the only
//! maker, so whatever runs has been checked.

use core_formula::CompiledFormula;
use core_query::aggregate::buckets::Unit;
use core_query::report::{Column, Function, Join, Key as SqlKey, Listed, Scoped};
use serde_json::Value;

use crate::access::Kind;
use crate::filter::Tree;
use crate::model::{Calc, Compare, Limit, Parameter, Totals};

/// A definition a caller may run.
#[derive(Clone, Debug)]
pub struct Sound {
    pub(crate) parameters: Vec<Parameter>,
    pub(crate) datasets: Vec<Dataset>,
}

/// Why a dataset holds nothing for this caller, known before a record is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// Its collection is not theirs to read (R32).
    NoAccess,
    /// A field they cannot read decides what it holds (R31).
    Refused,
}

/// How many keys and values were taken out (R30).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Hidden {
    /// Row keys.
    pub rows: u64,
    /// Column keys.
    pub columns: u64,
    /// Values, or a detail list's fields.
    pub values: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct Dataset {
    pub key: String,
    pub title: Option<String>,
    pub body: Body,
}

#[derive(Clone, Debug)]
pub(crate) enum Body {
    Groups(Result<Box<Groups>, Stop>),
    Records(Result<Box<Records>, Stop>),
    Blend(Blend),
}

/// One key, value or field as a client prints it, and what labels its values.
#[derive(Clone, Debug)]
pub(crate) struct Shown {
    pub key: String,
    pub label: String,
    pub kind: Kind,
    pub format: Option<Value>,
    /// The collection of a reference.
    pub target: Option<String>,
    /// The field, for its values' labels; `None` for a calculation.
    pub source: Option<(String, String)>,
}

/// The rows a dataset reads, before its values are bound.
#[derive(Clone, Debug)]
pub(crate) struct Rows {
    pub root: Scoped,
    pub joins: Vec<Join>,
    pub filter: Option<Tree>,
    /// R29: a filter reads related records of which the caller sees only some.
    pub limited: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Groups {
    pub rows: Rows,
    pub keys: Vec<Key>,
    /// How many of `keys` are row keys; the rest are column keys.
    pub row_keys: usize,
    pub values: Vec<ValueOf>,
    pub compare: Option<Compare>,
    pub sort: Vec<Order>,
    pub limit: Option<Limit>,
    pub totals: Totals,
    pub hidden: Hidden,
    /// The records behind a figure (kn-dev spec p11/02 R30).
    pub drill: Drill,
}

/// The columns of the records behind a figure.
#[derive(Clone, Debug)]
pub(crate) struct Drill {
    /// The joins of the groups, and those the columns add.
    pub joins: Vec<Join>,
    pub fields: Vec<(Shown, Listed, Option<Money>)>,
    pub hidden: Hidden,
}

#[derive(Clone, Debug)]
pub(crate) struct Key {
    pub shown: Shown,
    /// The key without its cut.
    pub sql: SqlKey,
    pub cut: Option<Cut>,
}

/// How a key is cut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Cut {
    /// A calendar unit; `None` picks one.
    Time(Option<Unit>),
    /// Rising edges.
    Edges(Vec<String>),
}

#[derive(Clone, Debug)]
pub(crate) struct ValueOf {
    pub shown: Shown,
    pub what: What,
    /// Its cells add up to the figure of all of them: a count or a sum (kn-dev spec p11/04 R27).
    pub additive: bool,
}

impl What {
    /// Whether the figures of separate groups add up to the figure of all.
    pub(crate) fn additive(&self) -> bool {
        matches!(self, What::Plain(plain) if matches!(plain.function, Function::Count | Function::Sum))
    }
}

#[derive(Clone, Debug)]
pub(crate) enum What {
    /// A function of the records.
    Plain(Box<Plain>),
    /// A metric's ratio.
    Ratio(Box<(Plain, Plain)>),
    /// A calculation over the values before and after it.
    Calc(Formula),
    /// A blend's value: the member's place and the value's key there.
    From(usize, String),
}

/// A function of the records.
#[derive(Clone, Debug)]
pub(crate) struct Plain {
    pub function: Function,
    pub column: Option<Column>,
    pub follows: Option<usize>,
    pub filter: Option<Tree>,
    /// A metric's own conditions: bound already.
    pub own: Vec<core_query::report::Filter>,
    /// The same conditions as parameters of the list grammar.
    pub texts: Vec<(String, String)>,
    /// The fixed currency of a measured amount.
    pub fixed: Option<String>,
    /// The currency column of a measured amount with none.
    pub currency: Option<Column>,
    /// The currencies an amount is written by: its field's own table.
    pub table: Option<std::sync::Arc<core_catalogs::money::CurrencyTable>>,
}

/// A calculation, ready to run.
#[derive(Clone)]
pub(crate) enum Formula {
    /// A compiled formula and the values it names, as places in the value list.
    Expression(CompiledFormula, Vec<(String, usize)>),
    /// A function of one value.
    Function(Calc, usize),
}

/// One order term, resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Order {
    pub by: By,
    pub descending: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    /// A key's place.
    Key(usize),
    /// A value's place.
    Value(usize),
}

#[derive(Clone, Debug)]
pub(crate) struct Records {
    pub rows: Rows,
    pub fields: Vec<(Shown, Listed, Option<Money>)>,
    /// Places of `fields`, `true` for largest first.
    pub order: Vec<(usize, bool)>,
    pub limit: Option<u64>,
    pub hidden: Hidden,
}

/// How an amount of a detail list is written.
#[derive(Clone, Debug)]
pub(crate) struct Money {
    pub fixed: Option<String>,
    pub table: std::sync::Arc<core_catalogs::money::CurrencyTable>,
}

#[derive(Clone, Debug)]
pub(crate) struct Blend {
    /// The members, as places of the dataset list.
    pub of: Vec<usize>,
    /// Per blended key, its place among each member's row keys.
    pub on: Vec<Vec<usize>>,
    pub first_only: bool,
    pub values: Vec<ValueOf>,
    pub hidden: Hidden,
    /// Members whose rows the caller cannot see, or whose matched keys were taken out.
    pub closed: Vec<bool>,
}

impl std::fmt::Debug for Formula {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Formula::Expression(_, names) => f.debug_tuple("Expression").field(names).finish(),
            Formula::Function(calc, place) => f.debug_tuple("Function").field(calc).field(place).finish(),
        }
    }
}

impl Formula {
    /// The values it reads, as places.
    pub(crate) fn reads(&self) -> Vec<usize> {
        match self {
            Formula::Expression(_, names) => names.iter().map(|(_, place)| *place).collect(),
            Formula::Function(_, place) => vec![*place],
        }
    }
}

impl Groups {
    /// The row keys.
    pub(crate) fn row_keys(&self) -> &[Key] {
        &self.keys[..self.row_keys]
    }

    /// The column keys.
    pub(crate) fn column_keys(&self) -> &[Key] {
        &self.keys[self.row_keys..]
    }
}

/// The places of `values` in an order in which every calculation follows what it reads.
pub(crate) fn in_order(values: &[ValueOf]) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::with_capacity(values.len());
    // The checker refused a cycle, so each pass places at least one value.
    while out.len() < values.len() {
        let before = out.len();
        for (place, value) in values.iter().enumerate() {
            let ready = match &value.what {
                What::Calc(formula) => formula.reads().iter().all(|r| out.contains(r)),
                _ => true,
            };
            if ready && !out.contains(&place) {
                out.push(place);
            }
        }
        if out.len() == before {
            break;
        }
    }
    out
}

/// Whether value `place` follows the order of the rows, itself or through what it reads.
pub(crate) fn follows_order(values: &[ValueOf], place: usize) -> bool {
    match values.get(place).map(|v| &v.what) {
        Some(What::Calc(formula)) => {
            matches!(formula, Formula::Function(calc, _) if calc.follows_order())
                || formula.reads().into_iter().any(|r| follows_order(values, r))
        }
        _ => false,
    }
}
