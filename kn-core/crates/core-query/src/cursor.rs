//! Cursor pages of a record list (kn-dev spec ops/db-query-load C1–C4): `page[after]`, an
//! opaque cursor from the previous page's `links.next`. The next page is a keyset read after the
//! last row's sort values, so every page costs one index descent plus `page[size]` rows, from
//! `co_<t>` (`(tenant_id, created_at, id)`) or `tk_<t>` (`(tenant_id, id)`).
//!
//! A cursor page is admitted with no `sort` (R11's `createdAt`, then `id`) or with a `sort`
//! whose keys are `createdAt` and/or `id`. The cursor carries the collection, its definition
//! version and the order it was made for: a cursor of another collection, sort or definition
//! version is refused. It is not a secret: a forged one only moves where a read starts, and the
//! read scope still narrows every row.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use core_model::Collection;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::QueryError;
use crate::grammar::{ListQuery, SortKey};

/// The parameter.
pub const AFTER: &str = "page[after]";

const NOT_A_CURSOR: &str = "page[after] is a cursor from links.next";
const OTHER_LIST: &str = "page[after] is a cursor of another list: start again from page[after]=";
const ORDER: &str = "page[after] takes no sort, or a sort of createdAt and id only";
const WITH_NUMBER: &str = "page[after] cannot be combined with page[number]";
const WITH_WALK: &str = "page[after] cannot be combined with an ancestorsOf filter";

/// One key of a cursor order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    /// The `createdAt` field's column.
    CreatedAt(String),
    /// `id`.
    Id,
}

/// The order a cursor page reads in: `createdAt` (its column) then `id`, or `id` alone, each
/// with its direction. It is the order [`crate::sql`] sorts by (C9 with B3's tie direction).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CursorOrder {
    /// The keys, `id` last; `true` is descending.
    pub keys: Vec<(Key, bool)>,
    /// The sort as the cursor names it (`-createdAt,id`; empty for the default order).
    signature: String,
}

impl CursorOrder {
    /// Whether the order holds `createdAt`.
    pub fn has_created_at(&self) -> bool {
        self.keys.iter().any(|(k, _)| matches!(k, Key::CreatedAt(_)))
    }
}

/// The last row's sort values: `createdAt` as PostgreSQL's text of the column (exact to the
/// microsecond), and `id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct After {
    /// `created_at::text`, when the order holds it.
    pub created_at: Option<String>,
    /// The id.
    pub id: Uuid,
}

/// The cursor order of `query` on `collection`, or the `400` of `page[after]` (C1): only
/// `createdAt` and `id` keys, no `page[number]`, no ancestor walk (whose order is the walk's).
pub fn order(collection: &Collection, query: &ListQuery) -> Result<CursorOrder, QueryError> {
    if query.page_number.is_some() {
        return Err(QueryError::new(AFTER, WITH_NUMBER));
    }
    if query.sort.is_empty()
        && crate::hierarchy::walks(&query.filters)
            .any(|(walk, _)| walk.direction == crate::hierarchy::Direction::Ancestors)
    {
        return Err(QueryError::new(AFTER, WITH_WALK));
    }
    let created = collection.field("createdAt").map(|f| f.column.clone());
    let mut keys = Vec::new();
    let signature = query.sort.iter().map(signature_of).collect::<Vec<_>>().join(",");
    if query.sort.is_empty() {
        if let Some(column) = created {
            keys.push((Key::CreatedAt(column), false));
        }
        keys.push((Key::Id, false));
        return Ok(CursorOrder { keys, signature });
    }
    for key in &query.sort {
        if key.related.is_some() {
            return Err(QueryError::new(AFTER, ORDER));
        }
        match key.field.name.as_str() {
            "id" => {
                // `id` is unique: later keys never break a tie.
                keys.push((Key::Id, key.descending));
                return Ok(CursorOrder { keys, signature });
            }
            "createdAt" if created.as_deref() == Some(key.field.column.as_str()) => {
                if !keys.is_empty() {
                    return Err(QueryError::new(AFTER, ORDER));
                }
                keys.push((Key::CreatedAt(key.field.column.clone()), key.descending));
            }
            _ => return Err(QueryError::new(AFTER, ORDER)),
        }
    }
    // The tie key takes the last key's direction (B3).
    let tie = query.sort.last().is_some_and(|k| k.descending);
    keys.push((Key::Id, tie));
    Ok(CursorOrder { keys, signature })
}

fn signature_of(key: &SortKey) -> String {
    if key.descending {
        format!("-{}", key.field.name)
    } else {
        key.field.name.clone()
    }
}

/// The collection's name and definition version as a cursor names them (`0` for a system
/// collection, whose definition is the package's).
fn list_of(collection: &Collection) -> (String, i64) {
    let version = collection.definition_stamp.map_or(0, |(_, v)| i64::from(v));
    (collection.name().to_owned(), version)
}

/// The cursor after `after` (C2): opaque to the client.
pub fn encode(collection: &Collection, order: &CursorOrder, after: &After) -> String {
    let (name, version) = list_of(collection);
    let document = json!({
        "c": name,
        "v": version,
        "s": order.signature,
        "t": after.created_at,
        "i": after.id,
    });
    URL_SAFE_NO_PAD.encode(document.to_string())
}

/// The position `page[after]` names: `None` for the first page (`page[after]=`, C4), else the
/// last row before it. A cursor that does not decode, or names another collection, definition
/// version or order, is the `400` of `page[after]` (C3).
pub fn decode(collection: &Collection, order: &CursorOrder, text: &str) -> Result<Option<After>, QueryError> {
    if text.is_empty() {
        return Ok(None);
    }
    let not_a_cursor = || QueryError::new(AFTER, NOT_A_CURSOR);
    let bytes = URL_SAFE_NO_PAD.decode(text).map_err(|_| not_a_cursor())?;
    let document: Value = serde_json::from_slice(&bytes).map_err(|_| not_a_cursor())?;
    let (name, version) = list_of(collection);
    let same = document["c"].as_str() == Some(name.as_str())
        && document["v"].as_i64() == Some(version)
        && document["s"].as_str() == Some(order.signature.as_str());
    if !same {
        return Err(QueryError::new(AFTER, OTHER_LIST));
    }
    let id = document["i"]
        .as_str()
        .and_then(|i| Uuid::parse_str(i).ok())
        .ok_or_else(not_a_cursor)?;
    let created_at = match (&document["t"], order.has_created_at()) {
        (Value::String(t), true) => Some(t.clone()),
        (Value::Null, false) => None,
        _ => return Err(not_a_cursor()),
    };
    Ok(Some(After { created_at, id }))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::grammar;
    use crate::testing::{gadgets, params};

    fn query(pairs: &[(&str, &str)]) -> ListQuery {
        grammar::parse(&params(pairs), &gadgets(), 200).unwrap()
    }

    #[test]
    fn admitted_orders() {
        let collection = gadgets();
        let created = || Key::CreatedAt("created_at".into());
        assert_eq!(
            order(&collection, &query(&[])).unwrap().keys,
            [(created(), false), (Key::Id, false)]
        );
        assert_eq!(
            order(&collection, &query(&[("sort", "-createdAt")])).unwrap().keys,
            [(created(), true), (Key::Id, true)]
        );
        assert_eq!(
            order(&collection, &query(&[("sort", "createdAt,-id")])).unwrap().keys,
            [(created(), false), (Key::Id, true)]
        );
        assert_eq!(
            order(&collection, &query(&[("sort", "-id,createdAt")])).unwrap().keys,
            [(Key::Id, true)]
        );
        for refused in ["name", "createdAt,name", "-size"] {
            let error = order(&collection, &query(&[("sort", refused)])).unwrap_err();
            assert_eq!(error.parameter, AFTER, "{refused}");
        }
        let error = order(&collection, &query(&[("page[number]", "2")])).unwrap_err();
        assert_eq!((error.parameter.as_str(), error.detail.as_str()), (AFTER, WITH_NUMBER));
    }

    #[test]
    fn a_cursor_round_trips_and_names_its_list() {
        let collection = gadgets();
        let default = order(&collection, &query(&[])).unwrap();
        let after = After {
            created_at: Some("2026-12-10 10:00:00.123456+00".into()),
            id: Uuid::from_u128(7),
        };
        let text = encode(&collection, &default, &after);
        assert_eq!(decode(&collection, &default, &text).unwrap(), Some(after.clone()));
        assert_eq!(decode(&collection, &default, "").unwrap(), None);
        // Another sort.
        let descending = order(&collection, &query(&[("sort", "-createdAt")])).unwrap();
        assert_eq!(decode(&collection, &descending, &text).unwrap_err().detail, OTHER_LIST);
        // Another definition version.
        let mut changed = collection.clone();
        changed.definition_stamp = Some((Uuid::from_u128(1), 9));
        assert_eq!(decode(&changed, &default, &text).unwrap_err().detail, OTHER_LIST);
        // Not a cursor.
        for junk in ["abc", "%%", &URL_SAFE_NO_PAD.encode("[]")] {
            assert_eq!(decode(&collection, &default, junk).unwrap_err().parameter, AFTER);
        }
    }
}
