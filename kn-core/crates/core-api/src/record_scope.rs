//! The record scope of a list (kn-dev spec p3/12 C6): a caller the access stage refuses a
//! collection's list may still read the rows about one record they read, projected, when the
//! collection names that record by a pair of fields (`flow-runs`: `collection` and `record`) and
//! the request names it by those two filters alone.
//!
//! This module only reads the request: which record the two filters name, each by one `eq` value
//! (any other operator, a repeat or a list is `400 INVALID_QUERY` at that parameter, before any
//! read), and the parameters the read then takes without them. The records route runs the
//! record's read gate, and the access stage (core-authz `read_scope`, the one maker of a
//! [`core_query::ReadScope`]) answers the scope, through [`crate::Gate::record_scope`].

use core_model::Collection;
use core_query::{QueryError, ReadScope};
use uuid::Uuid;

use crate::ApiError;

/// The fields of a collection that name one record of another: the collection's name and the
/// record's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordPair {
    /// The field holding the record's collection name.
    pub collection: &'static str,
    /// The field holding the record's id.
    pub record: &'static str,
    /// Whether a list that names the collection alone is a scope too (kn-dev spec p10/01 R28):
    /// every row of that collection, for a caller who reads it whole.
    pub whole: bool,
}

/// The record a record-scoped list names, as the access stage reads it.
#[derive(Debug)]
pub struct Through<'a> {
    /// The collection's name, as sent.
    pub collection: &'a str,
    /// The record's id, as sent.
    pub id: &'a str,
    /// The record, when the collection exists and the caller reads it; `None` answers no row.
    pub record: Option<ThroughRecord<'a>>,
}

/// A record the caller reads.
#[derive(Debug)]
pub struct ThroughRecord<'a> {
    /// Its collection, resolved.
    pub collection: &'a Collection,
    /// The caller's read scope on it.
    pub scope: &'a ReadScope,
    /// Its id.
    pub id: Uuid,
}

/// A record-scoped request's parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Scoped {
    /// A stored subject id supplied by the route after reading the row.
    pub(crate) subject_id: Option<Uuid>,
    /// The request's own parameters (a route's defaults are the admin path's): the page links'.
    pub(crate) request: Vec<(String, String)>,
    /// The two filters, as sent.
    pub(crate) consumed: Vec<(String, String)>,
    /// Every other parameter: what the read parses and checks.
    pub(crate) rest: Vec<(String, String)>,
}

impl Scoped {
    /// The scope of one row's subject, named by the row itself (kn-dev spec p10/01 R28).
    pub(crate) fn row(collection: &str, record: Uuid) -> Self {
        Self {
            subject_id: Some(record),
            request: Vec::new(),
            consumed: vec![
                ("filter[collection]".to_owned(), collection.to_owned()),
                ("filter[record]".to_owned(), record.to_string()),
            ],
            rest: Vec::new(),
        }
    }

    /// The collection's name and the record's id, as sent.
    pub(crate) fn named(&self) -> (&str, &str) {
        let value = |at: usize| self.consumed.get(at).map_or("", |(_, value)| value.as_str());
        (value(0), value(1))
    }
}

/// Whether `key` filters on `field` (`filter[<field>]` or `filter[<field>][<operator>]…`).
pub(crate) fn names(key: &str, field: &str) -> bool {
    key.strip_prefix("filter[")
        .and_then(|rest| rest.strip_prefix(field))
        .is_some_and(|rest| rest == "]" || rest.starts_with("]["))
}

/// Which of the pair's fields `params` filter on.
pub(crate) fn named(params: &[(String, String)], pair: RecordPair) -> [bool; 2] {
    [pair.collection, pair.record].map(|field| params.iter().any(|(key, _)| names(key, field)))
}

/// The pair's field `params` lack while naming the other: the admin path's `400 required`
/// (kn-dev spec p3/07 C8).
pub(crate) fn unpaired(params: &[(String, String)], pair: RecordPair) -> Option<String> {
    match named(params, pair) {
        [true, false] if pair.whole => None,
        [true, false] => Some(format!("filter[{}]", pair.record)),
        [false, true] => Some(format!("filter[{}]", pair.collection)),
        _ => None,
    }
}

/// The record scope's request (C6): `None` unless `params` filter on both of the pair's fields
/// (the list stays refused); else each named exactly once, by `filter[<field>]` or
/// `filter[<field>][eq]`, with one value, or `400 INVALID_QUERY` at each parameter that is not.
pub(crate) fn scoped(params: &[(String, String)], pair: RecordPair) -> Option<Result<Scoped, ApiError>> {
    let whole = pair.whole && named(params, pair) == [true, false];
    if named(params, pair) != [true, true] && !whole {
        return None;
    }
    let mut errors = Vec::new();
    let mut consumed = Vec::new();
    let fields: &[&str] = if whole {
        &[pair.collection]
    } else {
        &[pair.collection, pair.record]
    };
    for field in fields.iter().copied() {
        let sent: Vec<&(String, String)> = params.iter().filter(|(key, _)| names(key, field)).collect();
        if sent.len() > 1 {
            errors.extend(sent.iter().map(|(key, _)| {
                QueryError::new(
                    key,
                    format!("The record scope names one record: send filter[{field}] once"),
                )
            }));
            continue;
        }
        let Some((key, value)) = sent.first() else { continue };
        let eq = *key == format!("filter[{field}]") || *key == format!("filter[{field}][eq]");
        if !eq {
            errors.push(QueryError::new(
                key,
                format!("The record scope takes filter[{field}] or filter[{field}][eq] only"),
            ));
        } else if value.is_empty() || value.contains(',') {
            errors.push(QueryError::new(
                key,
                format!("The record scope takes one value of filter[{field}]"),
            ));
        } else {
            consumed.push(((*key).clone(), (*value).clone()));
        }
    }
    if let Some(refused) = ApiError::all(errors.into_iter().map(ApiError::from).collect()) {
        return Some(Err(refused));
    }
    let rest = params
        .iter()
        .filter(|(key, _)| !names(key, pair.collection) && !names(key, pair.record))
        .cloned()
        .collect();
    Some(Ok(Scoped {
        subject_id: None,
        request: params.to_vec(),
        consumed,
        rest,
    }))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const PAIR: RecordPair = RecordPair {
        whole: false,
        collection: "collection",
        record: "record",
    };

    fn params(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    fn parameters(error: &ApiError) -> Vec<String> {
        error
            .errors()
            .iter()
            .map(|object| {
                assert_eq!(object["status"], "400", "{object}");
                assert_eq!(object["code"], "INVALID_QUERY", "{object}");
                object["source"]["parameter"].as_str().unwrap().to_owned()
            })
            .collect()
    }

    /// Kn-dev spec p3/12 C6: one `eq` value each; the rest is the read's.
    #[test]
    fn the_record_scope_takes_one_eq_each() {
        let sent = params(&[
            ("filter[collection]", "invoices"),
            ("filter[record][eq]", "0190a0b0-0000-7000-8000-000000000001"),
            ("sort", "-queuedAt"),
        ]);
        let scoped = scoped(&sent, PAIR).unwrap().unwrap();
        assert_eq!(scoped.named(), ("invoices", "0190a0b0-0000-7000-8000-000000000001"));
        assert_eq!(scoped.rest, params(&[("sort", "-queuedAt")]));
        assert_eq!(scoped.request, sent);
    }

    /// C6: any other operator, a repeat or a list is `400` at that parameter.
    #[test]
    fn other_operators_repeats_and_lists_are_invalid() {
        for (sent, refused) in [
            (
                vec![("filter[collection]", "a"), ("filter[record][neq]", "x")],
                vec!["filter[record][neq]"],
            ),
            (
                vec![("filter[collection]", "a"), ("filter[record][in]", "x,y")],
                vec!["filter[record][in]"],
            ),
            (
                vec![("filter[collection]", "a"), ("filter[record][isnull]", "false")],
                vec!["filter[record][isnull]"],
            ),
            (
                vec![
                    ("filter[collection]", "a"),
                    ("filter[record]", "x"),
                    ("filter[record]", "y"),
                ],
                vec!["filter[record]", "filter[record]"],
            ),
            (
                vec![("filter[collection][neq]", "a"), ("filter[record]", "x")],
                vec!["filter[collection][neq]"],
            ),
            (
                vec![("filter[collection]", "a,b"), ("filter[record]", "x")],
                vec!["filter[collection]"],
            ),
            (
                vec![("filter[collection][ieq]", "a"), ("filter[record][eq]", "")],
                vec!["filter[collection][ieq]", "filter[record][eq]"],
            ),
        ] {
            let error = scoped(&params(&sent), PAIR).unwrap().unwrap_err();
            assert_eq!(parameters(&error), refused, "{sent:?}");
        }
    }

    /// C6: a query without both filters is not the record scope.
    #[test]
    fn without_both_filters_there_is_no_scope() {
        assert!(scoped(&params(&[("filter[collection]", "a")]), PAIR).is_none());
        assert!(scoped(&params(&[("filter[record][neq]", "a")]), PAIR).is_none());
        assert!(scoped(&params(&[("filter[collections]", "a"), ("filter[recordx]", "b")]), PAIR).is_none());
        assert!(scoped(&[], PAIR).is_none());
    }

    /// Spec p3/07 C8: the admin path names both or neither.
    #[test]
    fn the_record_filters_come_together() {
        assert_eq!(
            unpaired(&params(&[("filter[collection]", "a")]), PAIR).as_deref(),
            Some("filter[record]")
        );
        assert_eq!(
            unpaired(&params(&[("filter[record][eq]", "a")]), PAIR).as_deref(),
            Some("filter[collection]")
        );
        assert_eq!(
            unpaired(&params(&[("filter[collection]", "a"), ("filter[record]", "b")]), PAIR),
            None
        );
        assert_eq!(unpaired(&params(&[("filter[status]", "FAILED")]), PAIR), None);
    }
}
