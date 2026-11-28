//! The cycle check of a hierarchical self lookup (kn-dev spec p2/42 R15, C4): a write that sets
//! such a field to the record itself or to one of its descendants is refused with `422
//! HIERARCHY_CYCLE` at the field. It runs in the write's own transaction, after the definition
//! check, so the walk sees the rows the write would join. The walk is the platform's integrity
//! check, not a read: it is not narrowed by the caller's read scope, and its answer discloses only
//! that the write would close a cycle.

use serde_json::Value;
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use core_model::Collection;

use crate::error::{FieldError, WriteError};
use crate::store::{self, Record, Tx, on_conn};

/// The error code (R15).
pub const HIERARCHY_CYCLE: &str = "HIERARCHY_CYCLE";

fn id_of(value: Option<&Value>) -> Option<Uuid> {
    value.and_then(Value::as_str).and_then(|s| Uuid::try_parse(s).ok())
}

/// R15 for the write of `body` over `stored` (`None` on create): each hierarchical field the write
/// sets or changes to a non-null value.
pub async fn check(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    body: &Record,
    stored: Option<&Record>,
) -> Result<(), WriteError> {
    let id = id_of(stored.and_then(|s| s.get("id"))).or_else(|| id_of(body.get("id")));
    let Some(id) = id else {
        return Ok(());
    };
    let mut errors = Vec::new();
    for field in collection.fields.iter().filter(|f| f.spec.hierarchical) {
        let name = field.name();
        let Some(parent) = id_of(body.get(name)) else {
            continue;
        };
        if stored.is_some_and(|s| id_of(s.get(name)) == Some(parent)) {
            continue;
        }
        // A new record has no descendants: only itself closes a cycle.
        let cycle = parent == id || (stored.is_some() && below(tx, collection, &field.column, id, parent).await?);
        if cycle {
            errors.push(FieldError::new(
                name,
                HIERARCHY_CYCLE,
                format!("'{name}' cannot be the record itself or one of its descendants: that would make a cycle"),
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(WriteError::Rule(errors))
    }
}

/// Whether `node` is `root` or lies below it: the walk up from `node` through `column` reaches
/// `root`. `UNION` drops a row already walked, so a cycle already in the data ends the walk.
async fn below(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    column: &str,
    root: Uuid,
    node: Uuid,
) -> Result<bool, WriteError> {
    let table = store::table_of(tx, collection)?;
    let column = store::quote(column);
    let mut qb = QueryBuilder::<Postgres>::new("WITH RECURSIVE up(id) AS (SELECT ");
    qb.push_bind(node);
    qb.push(format!(
        "::uuid UNION SELECT t.{column} FROM {table} t JOIN up ON t.\"id\" = up.id"
    ));
    store::push_where(&mut qb, tx, collection)?;
    qb.push(format!(
        " AND t.{column} IS NOT NULL) SELECT EXISTS (SELECT 1 FROM up WHERE up.id = "
    ));
    qb.push_bind(root);
    qb.push(")");
    let query = qb.build_query_scalar::<bool>();
    Ok(on_conn!(tx, |conn| query.fetch_one(conn).await)?)
}
