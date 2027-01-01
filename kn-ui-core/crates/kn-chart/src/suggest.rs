//! Which chart fits a data set (kn-dev spec p11/04 R23): a fixed list, one opinion for the
//! automatic layout and the report builder. The layout knows the shape and not how many groups
//! there are; the builder has the figures and counts them.

use serde_json::{Value, json};

/// More groups than this are a table's.
const MOST_GROUPS: usize = 12;
/// More bars than this read better sideways.
const MOST_COLUMNS: usize = 8;
/// A chart draws this many series, and has this many measures.
const MOST_SERIES: usize = 8;

/// The forms of a data set, in the order the builder offers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Figures without groups.
    Stat,
    /// A line.
    Line,
    /// Upright bars.
    Column,
    /// Sideways bars.
    Bar,
    /// An area.
    Area,
    /// Parts of a whole.
    Share,
    /// Dots at two values.
    Scatter,
    /// The table.
    Pivot,
}

const KINDS: [Kind; 8] = [
    Kind::Stat,
    Kind::Line,
    Kind::Column,
    Kind::Bar,
    Kind::Area,
    Kind::Share,
    Kind::Scatter,
    Kind::Pivot,
];

impl Kind {
    /// Its name in the builder.
    pub fn name(self) -> &'static str {
        match self {
            Self::Stat => "stat",
            Self::Line => "line",
            Self::Column => "column",
            Self::Bar => "bar",
            Self::Area => "area",
            Self::Share => "share",
            Self::Scatter => "scatter",
            Self::Pivot => "pivot",
        }
    }
}

/// Why the first kind is first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// No key: figures.
    Figures,
    /// One key is time.
    Time,
    /// Few groups.
    Few,
    /// Few groups with long names, or too many to stand side by side.
    Long,
    /// Too many groups or series to draw.
    Many,
    /// Two keys and no time, more keys, or values that share no axis.
    Table,
}

/// Why a kind cannot draw the data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// It needs something to group by.
    NoKeys,
    /// It shows figures without groups.
    HasKeys,
    /// It has room for two keys.
    ManyKeys,
    /// A part of a whole has one key.
    SecondKey,
    /// The value does not add up to a whole.
    NotAdditive,
    /// A part cannot be below zero.
    Negative,
    /// It needs two values.
    OneValue,
}

/// A data set as `suggest` sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    /// Row keys.
    pub rows: usize,
    /// Column keys.
    pub columns: usize,
    /// The row key is cut in time.
    pub time: bool,
    /// The column key is.
    pub column_time: bool,
    /// Values.
    pub values: usize,
    /// Every value can stand on one axis.
    pub one_axis: bool,
    /// The first value adds up.
    pub additive: bool,
    /// Something of it is not shown to its reader: only the table says so.
    pub withheld: bool,
    /// Counts, when the figures are there.
    pub groups: Option<usize>,
    /// How many series, when the figures are there.
    pub series: Option<usize>,
    /// The groups' names are long.
    pub long_labels: bool,
    /// A value is below zero.
    pub negative: bool,
}

/// One kind: off when `why` is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    /// The kind.
    pub kind: Kind,
    /// Why it cannot draw the data; none when it can.
    pub why: Option<Why>,
}

impl Shape {
    /// From the JSON the web hands over; what is missing is zero, false or not known.
    pub fn from_json(value: &Value) -> Self {
        let count = |name: &str| value.get(name).and_then(crate::json::index);
        let is = |name: &str| value.get(name).and_then(Value::as_bool).unwrap_or(false);
        Self {
            rows: count("rows").unwrap_or(0),
            columns: count("columns").unwrap_or(0),
            time: is("time"),
            column_time: is("columnTime"),
            values: count("values").unwrap_or(0),
            one_axis: is("oneAxis"),
            additive: is("additive"),
            withheld: is("withheld"),
            groups: count("groups"),
            series: count("series"),
            long_labels: is("longLabels"),
            negative: is("negative"),
        }
    }

    fn best(&self) -> (Kind, Reason) {
        let keys = self.rows + self.columns;
        if keys == 0 {
            return (Kind::Stat, Reason::Figures);
        }
        // One line or group of bars per value, or per group of the second key.
        let one = match self.columns {
            0 => self.one_axis && self.values <= MOST_SERIES,
            1 => self.values == 1 && !self.column_time,
            _ => false,
        };
        if self.rows != 1 || !one || self.withheld {
            return (Kind::Pivot, Reason::Table);
        }
        if self.series.is_some_and(|series| series > MOST_SERIES) {
            return (Kind::Pivot, Reason::Many);
        }
        match (self.time, self.columns, self.groups) {
            // One point is no line.
            (true, _, Some(1)) => (Kind::Column, Reason::Few),
            (true, _, _) => (Kind::Line, Reason::Time),
            (false, 1, _) | (false, _, None) => (Kind::Pivot, Reason::Table),
            (false, _, Some(groups)) if groups > MOST_GROUPS => (Kind::Pivot, Reason::Many),
            (false, _, Some(groups)) if self.long_labels || groups > MOST_COLUMNS => {
                (Kind::Bar, Reason::Long)
            }
            _ => (Kind::Column, Reason::Few),
        }
    }

    fn why(&self, kind: Kind) -> Option<Why> {
        let keys = self.rows + self.columns;
        match kind {
            Kind::Pivot => None,
            Kind::Stat => (keys > 0).then_some(Why::HasKeys),
            _ if keys == 0 => Some(Why::NoKeys),
            _ if keys > 2 => Some(Why::ManyKeys),
            Kind::Share if keys == 2 => Some(Why::SecondKey),
            Kind::Share if !self.additive => Some(Why::NotAdditive),
            Kind::Share if self.negative => Some(Why::Negative),
            Kind::Scatter if self.values < 2 => Some(Why::OneValue),
            _ => None,
        }
    }
}

/// The kinds for a data set, the one that fits best first, and why it does; then the others that
/// can draw it, then those that cannot.
pub fn suggest(shape: &Shape) -> (Vec<Offer>, Reason) {
    let (best, reason) = shape.best();
    let mut offers: Vec<Offer> = KINDS
        .iter()
        .map(|kind| Offer {
            kind: *kind,
            why: shape.why(*kind),
        })
        .collect();
    offers.sort_by_key(|offer| (offer.kind != best, offer.why.is_some()));
    (offers, reason)
}

/// `suggest` as the web asks: `{offers: [{kind, why}], reason}`.
pub fn suggest_json(shape: &Value) -> Value {
    let (offers, reason) = suggest(&Shape::from_json(shape));
    let offers: Vec<Value> = offers
        .iter()
        .map(|offer| {
            let why = offer.why.map(|why| match why {
                Why::NoKeys => "noKeys",
                Why::HasKeys => "hasKeys",
                Why::ManyKeys => "manyKeys",
                Why::SecondKey => "secondKey",
                Why::NotAdditive => "notAdditive",
                Why::Negative => "negative",
                Why::OneValue => "oneValue",
            });
            json!({"kind": offer.kind.name(), "why": why})
        })
        .collect();
    let reason = match reason {
        Reason::Figures => "figures",
        Reason::Time => "time",
        Reason::Few => "few",
        Reason::Long => "long",
        Reason::Many => "many",
        Reason::Table => "table",
    };
    json!({"offers": offers, "reason": reason})
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spec R23: kn-protocol `ui/conformance/chart/suggest.json`, the whole list.
    #[test]
    fn table() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../kn-protocol/ui/conformance/chart/suggest.json"
        );
        let mut file: Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let write = std::env::var_os("KN_WRITE_CORE_FIXTURES").is_some();
        for case in file["cases"].as_array_mut().unwrap() {
            let got = suggest_json(&case["shape"]);
            assert_eq!(got["offers"][0]["kind"], case["best"], "{}", case["name"]);
            assert!(got["offers"][0]["why"].is_null(), "{}", case["name"]);
            if write {
                case["expected"] = got;
            } else {
                assert_eq!(got, case["expected"], "{}", case["name"]);
            }
        }
        if write {
            std::fs::write(path, serde_json::to_string_pretty(&file).unwrap() + "\n").unwrap();
        }
    }

    /// Without counts only time makes a chart: what the automatic layout has always drawn.
    #[test]
    fn without_counts() {
        let shape = Shape {
            rows: 1,
            values: 1,
            one_axis: true,
            ..Shape::default()
        };
        assert_eq!(suggest(&shape).0[0].kind, Kind::Pivot);
        assert_eq!(
            suggest(&Shape {
                time: true,
                ..shape
            })
            .0[0]
                .kind,
            Kind::Line
        );
        assert_eq!(
            suggest(&Shape {
                time: true,
                withheld: true,
                ..shape
            })
            .0[0]
                .kind,
            Kind::Pivot
        );
    }
}
