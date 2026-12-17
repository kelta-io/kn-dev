//! The DDL engine (DDL engine contract): applies a plan in the write's own [`TenantTx`]
//! through one `kn-db` DDL session, so a definition and its table commit together (C1). The
//! session serializes the tenant's DDL and bounds every statement by the lock timeout. Errors
//! map, never leak: the caller turns a [`StorageError`] into its answer, and the whole write
//! rolls back.

use std::time::Duration;

use kn_db::{DbError, DdlOp, ReferenceTarget, TenantTx};
use sqlx::QueryBuilder;

/// Why a plan did not apply. The transaction is unusable afterwards: roll it back.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    /// `55P03`: the tenant's DDL lock or a table lock was not granted within the lock timeout,
    /// or `40P01`: a DDL statement deadlocked with another transaction (`503` `SCHEMA_BUSY`).
    #[error("The collection's table is busy; retry the change")]
    Busy,
    /// `54011`: the table has reached Postgres's column limit (Q16).
    #[error("the table has reached PostgreSQL's column limit")]
    TooManyColumns,
    /// `23505` while building a unique index: the column holds duplicates (C23).
    #[error("duplicate values in column {column}")]
    Duplicate {
        /// The column.
        column: String,
    },
    /// `23505` while building a unique key's index: rows repeat the key (spec p2/05 → Unique
    /// constraints contract).
    #[error("duplicate values in columns {columns:?}")]
    DuplicateKey {
        /// The key's columns, in order.
        columns: Vec<String>,
    },
    /// `23P01` while adding a range key's exclusion constraint: rows already overlap (kn-dev spec
    /// p2/48 R10).
    #[error("overlapping periods in columns {from} and {to}")]
    Overlap {
        /// The key's columns, in order.
        key: Vec<String>,
        /// The column that starts the period.
        from: String,
        /// The column that ends the period.
        to: String,
        /// Rows whose end is before their start (`22000`) rather than overlapping rows.
        inverted: bool,
    },
    /// `23514` while replacing a table's tree policies: a `tenant` set's `ck_<t>_root` found rows
    /// off the root (kn-dev spec p9/03 R17: `409 TREE_SCOPE_IN_USE`).
    #[error("records sit below the root")]
    OffRoot,
    /// `42830`: the target table has no unique `(tenant_id, id)` (Q8).
    #[error("Collection '{0}' cannot be a reference target")]
    NotATarget(String),
    /// Any other failure.
    #[error(transparent)]
    Db(#[from] DbError),
}

fn sqlstate(error: &DbError) -> Option<String> {
    error.sqlstate()
}

/// Whether `error` means the schema is busy: a lock not granted in time, or a deadlock.
fn busy(error: &DbError) -> bool {
    matches!(error, DbError::LockTimeout | DbError::Deadlock)
}

/// The [`StorageError`] of a DDL session that did not open.
fn open_error(error: DbError) -> StorageError {
    if busy(&error) {
        StorageError::Busy
    } else {
        StorageError::Db(error)
    }
}

/// The [`StorageError`] of `error`, raised by `op`.
fn map(error: DbError, op: &DdlOp) -> StorageError {
    if busy(&error) {
        return StorageError::Busy;
    }
    match (sqlstate(&error).as_deref(), op) {
        (Some("54011"), _) => StorageError::TooManyColumns,
        (Some("23505"), DdlOp::CreateIndex { column, .. }) => StorageError::Duplicate { column: column.clone() },
        (Some("23505"), DdlOp::CreateUniqueKey { columns, .. }) => StorageError::DuplicateKey {
            columns: columns.clone(),
        },
        (Some(code @ ("23P01" | "22000")), DdlOp::CreateRangeKey { key, from, to, .. }) => StorageError::Overlap {
            key: key.clone(),
            from: from.clone(),
            to: to.clone(),
            inverted: code == "22000",
        },
        // Kn-dev spec p9/03 R17: `ck_<t>_root` found a row off the root.
        (Some("23514"), DdlOp::ReplaceTreePolicies { .. }) => StorageError::OffRoot,
        (Some("42830"), DdlOp::AddReference { target, .. }) => StorageError::NotATarget(match target {
            ReferenceTarget::UserTable(t) | ReferenceTarget::PublicTable(t) => t.clone(),
        }),
        _ => StorageError::Db(error),
    }
}

/// Applies `ops` in order in one DDL session on `tx`'s data schema, each statement bounded by
/// `lock_timeout` (`metadata.ddl.lock-timeout-ms`). Nothing to apply opens no session.
pub async fn apply(tx: &mut TenantTx<'_>, lock_timeout: Duration, ops: &[DdlOp]) -> Result<(), StorageError> {
    if ops.is_empty() {
        return Ok(());
    }
    let mut session = tx.ddl(lock_timeout).await.map_err(open_error)?;
    for op in ops {
        session.apply(op).await.map_err(|e| map(e, op))?;
    }
    session.finish().await?;
    Ok(())
}

/// Applies `ops`, the DDL of shared `public` targets (spec p2/31 R30), under the platform lock
/// for such DDL, each statement bounded by `lock_timeout`. Runs last, just before commit: a
/// timeout is [`DbError::LockTimeout`] inside [`StorageError::Db`], and the caller rolls back.
pub async fn apply_public(tx: &mut TenantTx<'_>, lock_timeout: Duration, ops: &[DdlOp]) -> Result<(), StorageError> {
    if ops.is_empty() {
        return Ok(());
    }
    let mut session = tx.ddl(lock_timeout).await.map_err(open_error)?;
    session.lock_public_targets(lock_timeout).await?;
    for op in ops {
        session.apply(op).await.map_err(|e| map(e, op))?;
    }
    session.finish().await?;
    Ok(())
}

/// Takes the tenant's DDL lock in `tx` now, for the rest of the transaction (the advisory lock
/// of spec p1/07 Q4 is transaction-scoped), within `lock_timeout`.
///
/// A definition write takes it before it stores a row (spec p1/07 §9). Every row write of a
/// tenant table holds `ROW SHARE` on `public.tenant` until commit (the table's foreign key), and
/// a user table's `DROP TABLE` needs `ACCESS EXCLUSIVE` there. A definition write that stored
/// its row first, then waited for the DDL lock, could wait for a drop that waits for it.
pub async fn lock(tx: &mut TenantTx<'_>, lock_timeout: Duration) -> Result<(), StorageError> {
    let session = tx.ddl(lock_timeout).await.map_err(open_error)?;
    session.finish().await?;
    Ok(())
}

/// Which of `ids` exist in the user collection `table` of the transaction's tenant (kn-dev spec
/// p2/36 R14: a seed record is created once). The caller asks only of a table that exists.
pub async fn existing_ids(tx: &mut TenantTx<'_>, table: &str, ids: &[uuid::Uuid]) -> Result<Vec<uuid::Uuid>, DbError> {
    let table = tx.user_table(table)?;
    let mut qb = QueryBuilder::new(format!(
        "SELECT t.\"id\" FROM {} AS t WHERE t.\"tenant_id\" = ",
        table.quoted()
    ));
    qb.push_bind(tx.tenant().as_uuid());
    qb.push(" AND t.\"id\" = ANY(");
    qb.push_bind(ids.to_vec());
    qb.push(")");
    Ok(qb.build_query_scalar().fetch_all(tx.conn()).await?)
}

/// How many records of user table `table` sit below the tenant's root node (kn-dev spec p9/03
/// R17: a change to `tenant` is refused while any do). Read at the root binding, which reads
/// every node.
pub async fn count_off_root(tx: &mut TenantTx<'_>, table: &str) -> Result<i64, DbError> {
    let table = tx.user_table(table)?;
    let mut qb = QueryBuilder::new(format!(
        "SELECT count(*) FROM {} AS t WHERE t.\"tenant_id\" = ",
        table.quoted()
    ));
    let root = tx.tenant().as_uuid();
    qb.push_bind(root);
    qb.push(" AND t.\"org_node_id\" <> ");
    qb.push_bind(root);
    Ok(qb.build_query_scalar().fetch_one(tx.conn()).await?)
}

/// A reference whose existing values would break kn-dev spec p9/03 R28 under changed tree
/// settings (R17): the referencing collection, its field, and how many records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrokenReference {
    /// The referencing collection.
    pub collection: String,
    /// Its reference field.
    pub field: String,
    /// How many of its records would carry a reference some of their readers cannot read.
    pub records: i64,
}

const REFERENCE_PAIRS: &str = "SELECT src.name, f.name, f.column_name, src.tree_scope, src.tree_reads, \
     tgt.name, tgt.tree_scope, tgt.tree_reads \
     FROM field f \
     JOIN collection src ON src.tenant_id = f.tenant_id AND src.id = f.collection_id \
     JOIN collection tgt ON tgt.tenant_id = f.tenant_id AND tgt.name = f.reference_target \
     WHERE f.tenant_id = $1 AND coalesce(f.active, true) AND coalesce(src.active, true) \
       AND f.column_name IS NOT NULL \
       AND src.system_collection IS NOT TRUE AND tgt.system_collection IS NOT TRUE \
       AND (src.name = $2 OR tgt.name = $2) \
     ORDER BY src.name, f.name";

/// Every reference field to or from user collection `collection` whose stored values break R28
/// once `collection` has the tree settings `tree` (kn-dev spec p9/03 R17, reviewer B2: every org
/// node that reads a record reads what it references), with its count; empty when none does.
/// Read at the root.
pub async fn broken_references(
    tx: &mut TenantTx<'_>,
    collection: &str,
    tree: core_model::Tree,
) -> Result<Vec<BrokenReference>, DbError> {
    use core_model::{Tree, TreeScope};
    type Pair = (
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        String,
        Option<String>,
        Option<String>,
    );
    let tenant = tx.tenant().as_uuid();
    let pairs: Vec<Pair> = sqlx::query_as(REFERENCE_PAIRS)
        .bind(tenant)
        .bind(collection)
        .fetch_all(tx.conn())
        .await?;
    let mut broken = Vec::new();
    for (src, field, column, src_scope, src_reads, tgt, tgt_scope, tgt_reads) in pairs {
        let src_tree = if src == collection {
            tree
        } else {
            Tree::stored(src_scope.as_deref(), src_reads.as_deref())
        };
        let tgt_tree = if tgt == collection {
            tree
        } else {
            Tree::stored(tgt_scope.as_deref(), tgt_reads.as_deref())
        };
        if tgt_tree.scope != TreeScope::Node {
            continue;
        }
        // `x` the record's node, `y` the target's; `k.tenant` the tenant (the root).
        let anc = |a: &str, b: &str| {
            format!(
                "EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = k.tenant \
                 AND c.ancestor_id = {a} AND c.descendant_id = {b})"
            )
        };
        let (x, y) = ("s.\"org_node_id\"", "t.\"org_node_id\"");
        let holds = match (src_tree.scope, src_tree.up(), tgt_tree.up()) {
            (TreeScope::Node, false, false) => anc(x, y),
            (TreeScope::Node, false, true) => format!("({} OR {})", anc(x, y), anc(y, x)),
            (TreeScope::Node, true, true) => anc(y, x),
            (TreeScope::Tenant, _, true) => format!("{y} = k.tenant"),
            _ => "false".to_owned(),
        };
        let source = tx.user_table(&src)?.quoted();
        let target = tx.user_table(&tgt)?.quoted();
        let column = column.replace('"', "\"\"");
        let mut qb = QueryBuilder::<sqlx::Postgres>::new("WITH k(tenant) AS (SELECT ");
        qb.push_bind(tenant);
        qb.push(format!(
            "::uuid) SELECT count(*) FROM k, {source} AS s JOIN {target} AS t \
             ON t.\"tenant_id\" = s.\"tenant_id\" AND t.\"id\" = s.\"{column}\" \
             WHERE s.\"tenant_id\" = k.tenant AND NOT {holds}"
        ));
        let records: i64 = qb.build_query_scalar().fetch_one(tx.conn()).await?;
        if records > 0 {
            broken.push(BrokenReference {
                collection: src,
                field,
                records,
            });
        }
    }
    Ok(broken)
}

/// How many records of user table `table` the transaction's tenant has; with `columns`, how many
/// hold a value in any of them (C11, C12; spec p2/05: a field and its companions). Reads as the
/// app role, under RLS.
pub async fn count(tx: &mut TenantTx<'_>, table: &str, columns: &[String]) -> Result<i64, DbError> {
    let table = tx.user_table(table)?;
    let mut qb = QueryBuilder::new(format!(
        "SELECT count(*) FROM {} AS t WHERE t.\"tenant_id\" = ",
        table.quoted()
    ));
    qb.push_bind(tx.tenant().as_uuid());
    if !columns.is_empty() {
        let any: Vec<String> = columns
            .iter()
            .map(|c| format!("t.\"{}\" IS NOT NULL", c.replace('"', "\"\"")))
            .collect();
        qb.push(format!(" AND ({})", any.join(" OR ")));
    }
    let n: i64 = qb.build_query_scalar().fetch_one(tx.conn()).await?;
    Ok(n)
}

/// The conflicts a proposed exclusion constraint would find in existing tenant rows. Reads under
/// RLS and the config plan's statement deadline. Sorting each key group makes this a single
/// window pass, including periods that contain other periods and open-ended upper bounds.
pub async fn range_conflicts(
    tx: &mut TenantTx<'_>,
    table: &str,
    key: &[String],
    from: &str,
    to: &str,
    kind: kn_db::RangeKind,
    scope: kn_db::UniqueScope,
) -> Result<(bool, bool), DbError> {
    let table = tx.user_table(table)?.quoted();
    let quote = |name: &str| format!("t.\"{}\"", name.replace('"', "\"\""));
    let (from, to) = (quote(from), quote(to));
    let valid_key = key
        .iter()
        .map(|f| format!("{} IS NOT NULL", quote(f)))
        .collect::<Vec<_>>()
        .join(" AND ");
    let valid_key = if valid_key.is_empty() { "true" } else { &valid_key };
    let mut partition = vec![quote("tenant_id")];
    if scope == kn_db::UniqueScope::Node {
        partition.push(quote("org_node_id"));
    }
    partition.extend(key.iter().map(|name| quote(name)));
    let partition = partition.join(", ");
    let (inverted, overlaps) = match kind {
        kn_db::RangeKind::Date => ("<", "<="),
        kn_db::RangeKind::DateTime => ("<=", "<"),
    };
    let mut query = QueryBuilder::new(format!(
        "SELECT coalesce(bool_or(inverted), false), coalesce(bool_or(overlapping), false)
         FROM (
            SELECT {to} {inverted} {from} AS inverted,
                   ({valid_key}) AND
                       (bool_or({to} IS NULL) OVER prior OR {from} {overlaps} max({to}) OVER prior
                        OR ({from} IS NULL AND count(*) OVER prior > 0)) AS overlapping
            FROM {table} AS t
            WHERE t.tenant_id = "
    ));
    query.push_bind(tx.tenant().as_uuid());
    query.push(format!(
        " WINDOW prior AS (PARTITION BY {partition} ORDER BY {from} NULLS FIRST, t.id
                           ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING)
         ) AS checked"
    ));
    Ok(query.build_query_as().fetch_one(tx.conn()).await?)
}
