//! When a schedule's message is sent (kn-dev spec p11/06 R7): one line over one figure of a report,
//! judged on the finished result of the person who would get it. **Security path.** What cannot be
//! judged for them, a table they may not read or one that did not finish, never sends.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{Body, Definition};

/// Which figures are looked at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Of {
    /// The figure of all.
    Total,
    /// Each group: one is enough.
    AnyGroup,
}

/// What holds of a figure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Is {
    /// More than `amount`.
    Above,
    /// Less than `amount`.
    Below,
    /// Up from the comparison by at least `amount`, a part of it: `0.1` is a tenth.
    RisesBy,
    /// Down by at least that.
    FallsBy,
    /// The data set has something in it.
    NotEmpty,
}

/// How often it is said.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Repeat {
    /// At every slot where it holds.
    Always,
    /// When it starts to hold, and again only after it has stopped.
    OnChange,
}

/// `report-schedule.v1` → `condition`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    /// The data set.
    pub dataset: String,
    /// One of its values; none for [`Is::NotEmpty`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Which of its figures; none for [`Is::NotEmpty`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<Of>,
    /// What holds.
    pub is: Is,
    /// The line, a decimal as text; none for [`Is::NotEmpty`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<String>,
    /// How often; the schedule's own default for `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<Repeat>,
}

/// What a condition says that its report cannot answer: the member at fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Misfit {
    /// No such data set.
    Dataset,
    /// No such value, or one where there is none to name.
    Value,
    /// The data set prints no total, or has no groups.
    Of,
    /// It has no comparison.
    Is,
    /// Not a number, a share below nothing, or one where there is none to give.
    Amount,
}

impl Misfit {
    /// The member's name.
    pub fn member(self) -> &'static str {
        match self {
            Misfit::Dataset => "dataset",
            Misfit::Value => "value",
            Misfit::Of => "of",
            Misfit::Is => "is",
            Misfit::Amount => "amount",
        }
    }
}

/// How a condition came out for one person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Judged {
    /// It holds.
    Holds,
    /// It does not.
    DoesNot,
    /// Their result has no answer: refused, hidden, too large or not finished.
    Unknown,
}

impl Judged {
    /// Whether to send, and whether it held as the next slot needs to know it. `held` is what this
    /// person's last answer was; one without an answer changes nothing.
    pub fn sends(self, repeat: Repeat, held: bool) -> (bool, bool) {
        match self {
            Judged::Holds => (repeat == Repeat::Always || !held, true),
            Judged::DoesNot => (false, false),
            Judged::Unknown => (false, held),
        }
    }
}

impl Condition {
    fn line(&self) -> Option<Decimal> {
        self.amount.as_deref()?.parse().ok()
    }

    /// The amount as it is read: a change in percent.
    pub fn amount_text(&self) -> String {
        let plain = self.amount.clone().unwrap_or_default();
        let percent = self.line().and_then(|share| share.checked_mul(Decimal::ONE_HUNDRED));
        match (self.is, percent) {
            (Is::RisesBy | Is::FallsBy, Some(percent)) => format!("{}%", percent.normalize()),
            _ => plain,
        }
    }

    /// Whether `definition` can answer it (R7, R16).
    pub fn fits(&self, definition: &Definition) -> Result<(), Misfit> {
        let dataset = definition.datasets.iter().find(|dataset| dataset.key == self.dataset);
        let body = &dataset.ok_or(Misfit::Dataset)?.body;
        if self.is == Is::NotEmpty {
            return match (&self.value, self.of, &self.amount) {
                (Some(_), ..) => Err(Misfit::Value),
                (_, Some(_), _) => Err(Misfit::Of),
                (.., Some(_)) => Err(Misfit::Amount),
                _ => Ok(()),
            };
        }
        let compares = matches!(self.is, Is::RisesBy | Is::FallsBy);
        // Whether it has the figure of all, groups and a comparison.
        let (values, total, grouped, compared) = match body {
            Body::Groups(groups) => (
                &groups.values,
                (groups.rows.is_empty() || groups.totals.rows) && (groups.columns.is_empty() || groups.totals.columns),
                !(groups.rows.is_empty() && groups.columns.is_empty()),
                groups.compare.is_some(),
            ),
            Body::Blend(blend) => (&blend.values, false, true, false),
            Body::Records(_) => return Err(Misfit::Is),
        };
        if !values.iter().any(|value| Some(&value.key) == self.value.as_ref()) {
            return Err(Misfit::Value);
        }
        let has = match self.of {
            Some(Of::Total) => total,
            Some(Of::AnyGroup) => grouped,
            None => false,
        };
        if !has {
            return Err(Misfit::Of);
        }
        if compares && !compared {
            return Err(Misfit::Is);
        }
        match self.line() {
            Some(line) if !compares || line > Decimal::ZERO => Ok(()),
            _ => Err(Misfit::Amount),
        }
    }

    /// Whether it holds in `result`, a `report-result.v1`.
    pub fn judge(&self, result: &Value) -> Judged {
        let datasets = result["datasets"].as_array().map(Vec::as_slice).unwrap_or_default();
        let dataset = datasets.iter().find(|one| one["key"] == *self.dataset);
        let Some(dataset) = dataset.filter(|one| one["status"] == "ok") else {
            return Judged::Unknown;
        };
        if self.is == Is::NotEmpty {
            return not_empty(dataset);
        }
        let (Some(of), Some(line)) = (self.of, self.line()) else {
            return Judged::Unknown;
        };
        let values = list(&dataset["values"]);
        let Some(place) = values
            .iter()
            .position(|value| value["key"].as_str() == self.value.as_deref())
        else {
            return Judged::Unknown;
        };
        // Without a key that was hidden from them, a group is not the group that was meant.
        let hidden = |what: &str| dataset["hidden"][what].as_u64() != Some(0);
        if of == Of::AnyGroup && (hidden("rows") || hidden("columns")) {
            return Judged::Unknown;
        }
        let mixed = list(&dataset["notes"]).iter().any(|note| note == "CURRENCIES_MIXED");
        let mut seen = false;
        for cell in figures(dataset, of) {
            let Some(cell) = cell.get(place) else {
                return Judged::Unknown;
            };
            seen = true;
            match self.holds(cell, line) {
                Some(true) => return Judged::Holds,
                Some(false) => {}
                // A total over two currencies is no figure, which is not the same as none.
                None if of == Of::Total && mixed => return Judged::Unknown,
                None => {}
            }
        }
        if seen || of == Of::AnyGroup {
            Judged::DoesNot
        } else {
            Judged::Unknown
        }
    }

    /// Whether `cell` is past `line`; `None` for a cell with no number.
    fn holds(&self, cell: &Value, line: Decimal) -> Option<bool> {
        let now = number(&cell["value"])?;
        let moved = |down: bool| {
            let before = number(&cell["previous"]).filter(|before| !before.is_zero())?;
            let change = if down {
                before.checked_sub(now)?
            } else {
                now.checked_sub(before)?
            };
            Some(change >= before.abs().checked_mul(line)?)
        };
        match self.is {
            Is::Above => Some(now > line),
            Is::Below => Some(now < line),
            Is::RisesBy => moved(false),
            Is::FallsBy => moved(true),
            Is::NotEmpty => None,
        }
    }
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// A number, or the amount of money.
fn number(datum: &Value) -> Option<Decimal> {
    datum.as_str().or_else(|| datum["amount"].as_str())?.parse().ok()
}

/// The cells `of` a table: those of its groups, or the one of all.
fn figures(dataset: &Value, of: Of) -> impl Iterator<Item = &[Value]> {
    let wanted = |keys: &str| match of {
        Of::AnyGroup if !list(&dataset[keys]).is_empty() => "group",
        _ => "total",
    };
    let (row, column) = (wanted("rowKeys"), wanted("columnKeys"));
    let places = |members: &Value, kind: &str| -> Vec<usize> {
        let members = list(members).iter().enumerate();
        members
            .filter(|(_, member)| member["kind"] == *kind)
            .map(|(at, _)| at)
            .collect()
    };
    let columns = places(&dataset["columns"], column);
    places(&dataset["rows"], row).into_iter().flat_map(move |row| {
        let cells = &dataset["cells"][row];
        columns.clone().into_iter().map(move |column| list(&cells[column]))
    })
}

/// Whether there is a record in the list, or a figure in the table that is not nothing.
fn not_empty(dataset: &Value) -> Judged {
    let some = if dataset["kind"] == "records" {
        !list(&dataset["rows"]).is_empty()
    } else if list(&dataset["rowKeys"]).is_empty() && list(&dataset["columnKeys"]).is_empty() {
        let is_something = |cell: &Value| match number(&cell["value"]) {
            Some(number) => !number.is_zero(),
            None => !cell["value"].is_null(),
        };
        figures(dataset, Of::Total).flatten().any(is_something)
    } else {
        figures(dataset, Of::AnyGroup).next().is_some()
    };
    if some { Judged::Holds } else { Judged::DoesNot }
}

#[cfg(test)]
mod tests;
