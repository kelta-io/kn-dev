//! Conditions and sort keys, evaluated on the raw values, never the formatted ones (spec p6/12
//! C12), with the record API's operators (spec p2/03): `contains` is case-sensitive, a null value
//! fails every comparison but `isNull`, and text orders by its bytes (the `C` collation).

use std::cmp::Ordering;

use serde_json::Value as Json;

use crate::template::{Condition, Direction, Op, SortKey};
use crate::values::{Fields, Member, Record, lookup};

/// Whether `condition` holds for the record whose members are `fields`.
pub fn holds(condition: &Condition, fields: &Fields) -> bool {
    match condition {
        Condition::All { all } => all.iter().all(|c| holds(c, fields)),
        Condition::Any { any } => any.iter().any(|c| holds(c, fields)),
        Condition::Not { not } => !holds(not, fields),
        Condition::Compare { path, op, value } => compare(lookup(fields, path).member(), *op, value.as_ref()),
    }
}

fn compare(member: Option<&Member>, op: Op, operand: Option<&Json>) -> bool {
    let Some(member) = member else {
        return op == Op::IsNull;
    };
    match op {
        Op::IsNull => false,
        Op::IsNotNull => true,
        Op::In => match operand {
            Some(Json::Array(items)) => items.iter().any(|item| equals(member, item)),
            _ => false,
        },
        Op::Contains => match (member, operand) {
            (Member::Text { value }, Some(Json::String(needle))) => value.contains(needle.as_str()),
            (Member::Picklist { codes, .. }, Some(Json::String(code))) => codes.iter().any(|c| c == code),
            (Member::Picklist { codes, .. }, Some(Json::Array(wanted))) => wanted
                .iter()
                .all(|w| w.as_str().is_some_and(|w| codes.iter().any(|c| c == w))),
            _ => false,
        },
        Op::Eq => operand.is_some_and(|operand| equals(member, operand)),
        Op::Ne => operand.is_some_and(|operand| !equals(member, operand)),
        Op::Gt | Op::Gte | Op::Lt | Op::Lte => {
            let Some(order) = operand.and_then(|operand| order_against(member, operand)) else {
                return false;
            };
            match op {
                Op::Gt => order == Ordering::Greater,
                Op::Gte => order != Ordering::Less,
                Op::Lt => order == Ordering::Less,
                _ => order != Ordering::Greater,
            }
        }
    }
}

fn equals(member: &Member, operand: &Json) -> bool {
    match (member, operand) {
        (Member::Boolean { value }, Json::Bool(operand)) => value == operand,
        (Member::Picklist { codes, .. }, Json::String(code)) => codes.len() == 1 && codes[0] == *code,
        (Member::Picklist { codes, .. }, Json::Array(wanted)) => {
            codes.len() == wanted.len() && codes.iter().zip(wanted).all(|(c, w)| w.as_str() == Some(c.as_str()))
        }
        _ => order_against(member, operand) == Some(Ordering::Equal),
    }
}

/// The member's order against a literal operand of the template.
fn order_against(member: &Member, operand: &Json) -> Option<Ordering> {
    match (member, operand) {
        (Member::Text { value }, Json::String(operand)) => Some(value.as_bytes().cmp(operand.as_bytes())),
        (Member::Integer { value } | Member::Decimal { value } | Member::Currency { value, .. }, Json::Number(n)) => {
            Some(decimal_cmp(value, &n.to_string()))
        }
        (Member::Integer { value } | Member::Decimal { value } | Member::Currency { value, .. }, Json::String(n))
            if is_decimal(n) =>
        {
            Some(decimal_cmp(value, n))
        }
        (Member::Date { value }, Json::String(operand)) => Some(value.as_str().cmp(operand.as_str())),
        (Member::Datetime { value }, Json::String(operand)) => Some(instant(value)?.cmp(&instant(operand)?)),
        _ => None,
    }
}

/// The order of two members of one field, for a table's `sort`.
fn order_members(a: &Member, b: &Member) -> Ordering {
    match (a, b) {
        (Member::Text { value: a }, Member::Text { value: b }) => a.as_bytes().cmp(b.as_bytes()),
        (
            Member::Integer { value: a } | Member::Decimal { value: a } | Member::Currency { value: a, .. },
            Member::Integer { value: b } | Member::Decimal { value: b } | Member::Currency { value: b, .. },
        ) => decimal_cmp(a, b),
        (Member::Boolean { value: a }, Member::Boolean { value: b }) => a.cmp(b),
        (Member::Date { value: a }, Member::Date { value: b }) => a.cmp(b),
        (Member::Datetime { value: a }, Member::Datetime { value: b }) => instant(a).cmp(&instant(b)),
        (Member::Picklist { value: a, .. }, Member::Picklist { value: b, .. }) => a.cmp(b),
        _ => Ordering::Equal,
    }
}

/// The rows a table shows: `filter` kept, in `sort` order (stable: equal rows keep the order
/// kn-core read them in, which is by id). Nulls sort last in either direction.
pub fn rows<'a>(rows: &'a [Record], filter: Option<&Condition>, sort: &[SortKey]) -> Vec<&'a Record> {
    let mut kept: Vec<&Record> = rows
        .iter()
        .filter(|row| filter.is_none_or(|filter| holds(filter, &row.fields)))
        .collect();
    kept.sort_by(|a, b| {
        for key in sort {
            let order = match (
                lookup(&a.fields, &key.path).member(),
                lookup(&b.fields, &key.path).member(),
            ) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => match key.direction {
                    Direction::Asc => order_members(a, b),
                    Direction::Desc => order_members(b, a),
                },
            };
            if order != Ordering::Equal {
                return order;
            }
        }
        Ordering::Equal
    });
    kept
}

fn is_decimal(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    !whole.is_empty() && whole.bytes().all(|b| b.is_ascii_digit()) && fraction.bytes().all(|b| b.is_ascii_digit())
}

/// Compares two decimals written as text (`-12.50`, `3`, a JSON number such as `1e3` is compared
/// by its digits only when it has no exponent; the template's operands are plain numbers).
pub fn decimal_cmp(a: &str, b: &str) -> Ordering {
    let (a_negative, a_whole, a_fraction) = parts(a);
    let (b_negative, b_whole, b_fraction) = parts(b);
    let a_zero = a_whole.is_empty() && a_fraction.is_empty();
    let b_zero = b_whole.is_empty() && b_fraction.is_empty();
    let a_negative = a_negative && !a_zero;
    let b_negative = b_negative && !b_zero;
    let magnitude = a_whole
        .len()
        .cmp(&b_whole.len())
        .then_with(|| a_whole.cmp(b_whole))
        .then_with(|| a_fraction.cmp(b_fraction));
    match (a_negative, b_negative) {
        (false, false) => magnitude,
        (true, true) => magnitude.reverse(),
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
    }
}

/// The sign, the whole digits without leading zeros, the fraction without trailing zeros.
fn parts(text: &str) -> (bool, &str, &str) {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    (negative, whole.trim_start_matches('0'), fraction.trim_end_matches('0'))
}

/// Seconds since 1970 of a local date-time with its offset.
fn instant(value: &str) -> Option<i64> {
    let (date, time, offset) = crate::format::parse_datetime(value)?;
    let days = days_from_civil(
        i64::from(date.year().extended_year()),
        i64::from(date.month().ordinal),
        i64::from(date.day_of_month().0),
    );
    let local = days * 86_400
        + i64::from(time.hour.number()) * 3600
        + i64::from(time.minute.number()) * 60
        + i64::from(time.second.number());
    Some(local - i64::from(offset) * 60)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;

    fn record(fields: serde_json::Value) -> Record {
        serde_json::from_value(json!({"type": "record", "fields": fields})).unwrap()
    }

    fn condition(value: serde_json::Value) -> Condition {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn decimals_compare_by_value() {
        assert_eq!(decimal_cmp("10", "9.99"), Ordering::Greater);
        assert_eq!(decimal_cmp("-10", "-9.99"), Ordering::Less);
        assert_eq!(decimal_cmp("2.50", "2.5"), Ordering::Equal);
        assert_eq!(decimal_cmp("-0", "0.0"), Ordering::Equal);
        assert_eq!(decimal_cmp("007", "7"), Ordering::Equal);
        assert_eq!(decimal_cmp("-1", "0"), Ordering::Less);
    }

    #[test]
    fn datetimes_compare_by_instant() {
        assert_eq!(
            instant("2026-03-29T01:30:00+01:00").unwrap() + 3600,
            instant("2026-03-29T03:30:00+02:00").unwrap()
        );
        assert_eq!(instant("1970-01-01T00:00:00+00:00"), Some(0));
    }

    #[test]
    fn operators_on_raw_values() {
        let row = record(json!({
            "amount": {"type": "decimal", "value": "12.50"},
            "name": {"type": "text", "value": "Acme BV"},
            "paid": {"type": "boolean", "value": true},
            "status": {"type": "picklist", "value": ["Paid"], "codes": ["paid"]},
            "due": {"type": "date", "value": "2026-12-01"},
            "none": null,
        }));
        let f = &row.fields;
        assert!(holds(&condition(json!({"path": "amount", "op": "gt", "value": 12})), f));
        assert!(holds(
            &condition(json!({"path": "amount", "op": "eq", "value": 12.5})),
            f
        ));
        assert!(!holds(
            &condition(json!({"path": "amount", "op": "lt", "value": "12.5"})),
            f
        ));
        assert!(holds(
            &condition(json!({"path": "name", "op": "contains", "value": "BV"})),
            f
        ));
        assert!(!holds(
            &condition(json!({"path": "name", "op": "contains", "value": "bv"})),
            f
        ));
        assert!(holds(&condition(json!({"path": "paid", "op": "eq", "value": true})), f));
        assert!(holds(
            &condition(json!({"path": "status", "op": "eq", "value": "paid"})),
            f
        ));
        assert!(
            !holds(&condition(json!({"path": "status", "op": "eq", "value": "Paid"})), f),
            "the label is not the value"
        );
        assert!(holds(
            &condition(json!({"path": "status", "op": "in", "value": ["open", "paid"]})),
            f
        ));
        assert!(holds(
            &condition(json!({"path": "due", "op": "gte", "value": "2026-12-01"})),
            f
        ));
        assert!(holds(&condition(json!({"path": "none", "op": "isNull"})), f));
        assert!(holds(&condition(json!({"path": "missing.hop", "op": "isNull"})), f));
        assert!(
            !holds(&condition(json!({"path": "none", "op": "ne", "value": 1})), f),
            "null fails every comparison"
        );
        assert!(holds(
            &condition(
                json!({"all": [{"path": "paid", "op": "isNotNull"}, {"not": {"path": "none", "op": "isNotNull"}}]})
            ),
            f
        ));
        assert!(holds(
            &condition(
                json!({"any": [{"path": "none", "op": "eq", "value": 1}, {"path": "paid", "op": "eq", "value": true}]})
            ),
            f
        ));
    }

    #[test]
    fn rows_filter_then_sort_with_nulls_last() {
        let rows: Vec<Record> = [("b", Some("2")), ("a", None), ("c", Some("10")), ("d", Some("1"))]
            .into_iter()
            .map(|(name, qty)| {
                let mut fields = BTreeMap::new();
                fields.insert("name".to_owned(), Some(Member::Text { value: name.to_owned() }));
                fields.insert("qty".to_owned(), qty.map(|q| Member::Decimal { value: q.to_owned() }));
                Record {
                    fields,
                    ..Record::default()
                }
            })
            .collect();
        let sort: Vec<SortKey> = serde_json::from_value(json!([{"path": "qty", "direction": "desc"}])).unwrap();
        let names = |kept: Vec<&Record>| -> Vec<String> {
            kept.iter()
                .map(|r| match lookup(&r.fields, "name").member() {
                    Some(Member::Text { value }) => value.clone(),
                    _ => String::new(),
                })
                .collect()
        };
        assert_eq!(names(rows_of(&rows, None, &sort)), ["c", "b", "d", "a"]);
        let filter = condition(json!({"path": "qty", "op": "lt", "value": 5}));
        assert_eq!(names(rows_of(&rows, Some(&filter), &sort)), ["b", "d"]);
    }

    fn rows_of<'a>(rows: &'a [Record], filter: Option<&Condition>, sort: &[SortKey]) -> Vec<&'a Record> {
        super::rows(rows, filter, sort)
    }
}
