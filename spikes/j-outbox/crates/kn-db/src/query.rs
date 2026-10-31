use std::collections::BTreeMap;

use sea_query::{
    Alias, Asterisk, Cond, Expr, ExprTrait, Func, Order, PostgresQueryBuilder, Query,
    SelectStatement, Value as SqValue,
};
use sea_query_sqlx::SqlxBinder;
use sqlx::postgres::PgRow;
use sqlx::{AssertSqlSafe, PgConnection, Row};
use uuid::Uuid;

use crate::collection::{CollectionDef, FieldType};
use crate::error::{DbError, Result};
use crate::tenant::TenantId;
use crate::tx::{PlatformTx, TenantTx};

/// A record value. Typed against the field definition before it is bound.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

impl Value {
    fn kind(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Bool(_) => "boolean",
            Self::Int(_) => "integer",
            Self::Float(_) => "number",
            Self::Text(_) => "string",
        }
    }
}

impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Self::Text(v.to_owned())
    }
}
impl From<String> for Value {
    fn from(v: String) -> Self {
        Self::Text(v)
    }
}
impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Self::Int(v)
    }
}
impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}
impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Self::Float(v)
    }
}

/// Filter operators (the subset of the reference `FilterOperator` this spike exercises).
#[derive(Clone, Debug, PartialEq)]
pub enum FilterOp {
    /// `col = $n`
    Eq(Value),
    /// `col LIKE '%' || v || '%'` — case-sensitive, and, like the reference, `%` / `_` in the
    /// value are **not** escaped (they act as wildcards).
    Contains(String),
    /// `col IN ($1, ..)`; an empty list matches nothing.
    In(Vec<Value>),
    /// `true` = `IS NULL`, `false` = `IS NOT NULL`.
    IsNull(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Filter {
    pub field: String,
    pub op: FilterOp,
}

impl Filter {
    pub fn new(field: &str, op: FilterOp) -> Self {
        Self {
            field: field.to_owned(),
            op,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sort {
    pub field: String,
    pub descending: bool,
}

impl Sort {
    pub fn asc(field: &str) -> Self {
        Self {
            field: field.to_owned(),
            descending: false,
        }
    }
    pub fn desc(field: &str) -> Self {
        Self {
            field: field.to_owned(),
            descending: true,
        }
    }
}

/// Page number + size, with the reference's clamps (`io.kelta.runtime.query.Pagination`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pagination {
    number: i64,
    size: i64,
}

impl Pagination {
    pub const DEFAULT_PAGE_SIZE: i64 = 20;
    /// HTTP callers are clamped to this (reference `MAX_HTTP_PAGE_SIZE`).
    pub const MAX_HTTP_PAGE_SIZE: i64 = 200;
    /// Internal callers may go up to this; beyond it is an error (reference `MAX_PAGE_SIZE`).
    pub const MAX_PAGE_SIZE: i64 = 1000;

    /// `page[number]` / `page[size]` from an HTTP request: clamped, never an error
    /// (number to `>= 1`, size to `1..=200`, defaults 1 / 20).
    pub fn from_http(number: Option<i64>, size: Option<i64>) -> Self {
        let number = Ord::max(number.unwrap_or(1), 1);
        let size = size
            .unwrap_or(Self::DEFAULT_PAGE_SIZE)
            .clamp(1, Self::MAX_HTTP_PAGE_SIZE);
        Self {
            number: Self::cap_number(number, size),
            size,
        }
    }

    /// Internal callers: `number >= 1`, `1 <= size <= 1000`, otherwise an error.
    pub fn internal(number: i64, size: i64) -> Result<Self> {
        if number < 1 {
            return Err(DbError::InvalidPagination(format!(
                "page number must be >= 1, got {number}"
            )));
        }
        if !(1..=Self::MAX_PAGE_SIZE).contains(&size) {
            return Err(DbError::InvalidPagination(format!(
                "page size must be in 1..={}, got {size}",
                Self::MAX_PAGE_SIZE
            )));
        }
        if (number - 1).checked_mul(size).is_none() {
            return Err(DbError::InvalidPagination(format!(
                "page {number} of size {size} overflows the offset"
            )));
        }
        Ok(Self { number, size })
    }

    pub fn number(&self) -> i64 {
        self.number
    }

    pub fn size(&self) -> i64 {
        self.size
    }

    pub fn offset(&self) -> i64 {
        (self.number - 1) * self.size
    }

    /// Keeps `(number - 1) * size` inside i64. The reference multiplies two Java ints and can
    /// wrap to a negative OFFSET (a 500) for a huge `page[number]`.
    fn cap_number(number: i64, size: i64) -> i64 {
        Ord::min(number, i64::MAX / size)
    }
}

impl Default for Pagination {
    fn default() -> Self {
        Self::from_http(None, None)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueryRequest {
    pub filters: Vec<Filter>,
    pub sort: Vec<Sort>,
    pub page: Pagination,
}

/// One row. `values` is keyed by the field's API name.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub id: String,
    pub tenant_id: String,
    pub values: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub records: Vec<Record>,
    pub total: i64,
}

/// How a queryable name resolves: a user field, or one of the system columns the reference
/// exposes under camelCase names (`resolveColumnName`).
enum Column<'a> {
    Field(&'a crate::collection::FieldDef),
    /// `id` (varchar) — usable in EQ / IN / ISNULL and sort.
    Id,
    /// `createdAt` / `updatedAt` (timestamp) — sort and ISNULL only (no timestamp values here).
    Timestamp(&'static str),
}

impl Column<'_> {
    fn name(&self) -> &str {
        match self {
            Self::Field(f) => f.column().as_str(),
            Self::Id => "id",
            Self::Timestamp(c) => c,
        }
    }
}

fn resolve<'a>(def: &'a CollectionDef, field: &str) -> Result<Column<'a>> {
    if let Some(f) = def.field(field) {
        return Ok(Column::Field(f));
    }
    match field {
        "id" => Ok(Column::Id),
        "createdAt" => Ok(Column::Timestamp("created_at")),
        "updatedAt" => Ok(Column::Timestamp("updated_at")),
        _ => Err(def.unknown(field)),
    }
}

/// Converts a `Value` into the bound sea-query value for a column of type `ty`.
fn typed(field: &str, ty: FieldType, v: &Value) -> Result<SqValue> {
    let mismatch = || DbError::TypeMismatch {
        field: field.to_owned(),
        expected: ty.name(),
        got: v.kind(),
    };
    Ok(match (ty, v) {
        (FieldType::String, Value::Null) => SqValue::String(None),
        (FieldType::Integer, Value::Null) => SqValue::Int(None),
        (FieldType::Long, Value::Null) => SqValue::BigInt(None),
        (FieldType::Double, Value::Null) => SqValue::Double(None),
        (FieldType::Boolean, Value::Null) => SqValue::Bool(None),
        (FieldType::String, Value::Text(s)) => SqValue::String(Some(s.clone())),
        (FieldType::Integer, Value::Int(i)) => {
            SqValue::Int(Some(i32::try_from(*i).map_err(|_| mismatch())?))
        }
        (FieldType::Long, Value::Int(i)) => SqValue::BigInt(Some(*i)),
        (FieldType::Double, Value::Float(f)) => SqValue::Double(Some(*f)),
        #[allow(clippy::cast_precision_loss)]
        (FieldType::Double, Value::Int(i)) => SqValue::Double(Some(*i as f64)),
        (FieldType::Boolean, Value::Bool(b)) => SqValue::Bool(Some(*b)),
        _ => return Err(mismatch()),
    })
}

fn typed_for(col: &Column<'_>, field: &str, v: &Value) -> Result<SqValue> {
    match col {
        Column::Field(f) => typed(field, f.ty(), v),
        Column::Id => match v {
            Value::Text(s) => Ok(SqValue::String(Some(s.clone()))),
            other => Err(DbError::TypeMismatch {
                field: field.to_owned(),
                expected: "string",
                got: other.kind(),
            }),
        },
        Column::Timestamp(_) => Err(DbError::UnsupportedOperator {
            op: "a value comparison",
            field: field.to_owned(),
        }),
    }
}

fn condition(def: &CollectionDef, filter: &Filter) -> Result<Expr> {
    let col = resolve(def, &filter.field)?;
    let c = Expr::col(Alias::new(col.name()));
    Ok(match &filter.op {
        FilterOp::Eq(Value::Null) => {
            return Err(DbError::UnsupportedOperator {
                op: "EQ null (use ISNULL)",
                field: filter.field.clone(),
            });
        }
        FilterOp::Eq(v) => c.eq(typed_for(&col, &filter.field, v)?),
        FilterOp::Contains(s) => match col {
            Column::Field(f) if f.ty() == FieldType::String => c.like(format!("%{s}%")),
            _ => {
                return Err(DbError::UnsupportedOperator {
                    op: "CONTAINS",
                    field: filter.field.clone(),
                });
            }
        },
        FilterOp::In(values) => {
            let bound = values
                .iter()
                .map(|v| match v {
                    Value::Null => Err(DbError::UnsupportedOperator {
                        op: "IN null",
                        field: filter.field.clone(),
                    }),
                    v => typed_for(&col, &filter.field, v),
                })
                .collect::<Result<Vec<_>>>()?;
            if bound.is_empty() {
                // Reference: `1 = 0`. (sea-query would render `$1 = $2` with two bound ints.)
                Expr::cust("1 = 0")
            } else {
                c.is_in(bound)
            }
        }
        FilterOp::IsNull(true) => c.is_null(),
        FilterOp::IsNull(false) => c.is_not_null(),
    })
}

fn where_clause(def: &CollectionDef, filters: &[Filter]) -> Result<Cond> {
    let mut cond = Cond::all();
    for f in filters {
        cond = cond.add(condition(def, f)?);
    }
    Ok(cond)
}

/// The planner predicate a tenant read carries in addition to RLS. RLS stays the guarantee;
/// this exists because the reference policy pair (`tenant_isolation OR admin_bypass`) is an OR
/// the planner cannot turn into an index condition, so an RLS-only read seq-scans every
/// tenant's rows. With `tenant_id = $n` ANDed in, the `(tenant_id, created_at, id)` index is
/// used. (The reference does the same for system collections: `TenantScopePolicy`.)
fn tenant_predicate(tenant: Option<TenantId>) -> Option<Expr> {
    tenant.map(|t| Expr::col(Alias::new("tenant_id")).eq(t.to_string()))
}

/// SELECT for one page. Default order is `created_at, id` (reference); an explicit sort gets
/// `id` appended as a tiebreaker so LIMIT/OFFSET pages are deterministic.
pub(crate) fn build_select(
    def: &CollectionDef,
    req: &QueryRequest,
    tenant: Option<TenantId>,
) -> Result<SelectStatement> {
    let mut cond = where_clause(def, &req.filters)?;
    if let Some(p) = tenant_predicate(tenant) {
        cond = cond.add(p);
    }
    let mut q = Query::select();
    q.column(Alias::new("id"))
        .column(Alias::new("tenant_id"))
        .columns(def.fields().iter().map(|f| f.column().alias()))
        .from(def.table().alias())
        .cond_where(cond);
    if req.sort.is_empty() {
        q.order_by(Alias::new("created_at"), Order::Asc)
            .order_by(Alias::new("id"), Order::Asc);
    } else {
        for s in &req.sort {
            let col = resolve(def, &s.field)?;
            let order = if s.descending {
                Order::Desc
            } else {
                Order::Asc
            };
            q.order_by(Alias::new(col.name()), order);
        }
        if !req.sort.iter().any(|s| s.field == "id") {
            q.order_by(Alias::new("id"), Order::Asc);
        }
    }
    let offset = u64::try_from(req.page.offset()).unwrap_or(0);
    let size = u64::try_from(req.page.size()).unwrap_or(1);
    q.limit(size).offset(offset);
    Ok(q)
}

pub(crate) fn build_count(
    def: &CollectionDef,
    filters: &[Filter],
    tenant: Option<TenantId>,
) -> Result<SelectStatement> {
    let mut cond = where_clause(def, filters)?;
    if let Some(p) = tenant_predicate(tenant) {
        cond = cond.add(p);
    }
    let mut q = Query::select();
    q.expr(Func::count(Expr::col(Asterisk)))
        .from(def.table().alias())
        .cond_where(cond);
    Ok(q)
}

fn decode(def: &CollectionDef, row: &PgRow) -> Result<Record> {
    let mut values = BTreeMap::new();
    for f in def.fields() {
        let col = f.column().as_str();
        let v = match f.ty() {
            FieldType::String => row.try_get::<Option<String>, _>(col)?.map(Value::Text),
            FieldType::Integer => row
                .try_get::<Option<i32>, _>(col)?
                .map(|i| Value::Int(i64::from(i))),
            FieldType::Long => row.try_get::<Option<i64>, _>(col)?.map(Value::Int),
            FieldType::Double => row.try_get::<Option<f64>, _>(col)?.map(Value::Float),
            FieldType::Boolean => row.try_get::<Option<bool>, _>(col)?.map(Value::Bool),
        };
        values.insert(f.name().to_owned(), v.unwrap_or(Value::Null));
    }
    Ok(Record {
        id: row.try_get("id")?,
        tenant_id: row.try_get("tenant_id")?,
        values,
    })
}

pub(crate) async fn run_query(
    conn: &mut PgConnection,
    def: &CollectionDef,
    req: &QueryRequest,
    tenant: Option<TenantId>,
) -> Result<Page> {
    let (sql, values) = build_select(def, req, tenant)?.build_sqlx(PostgresQueryBuilder);
    // Audited: sea-query output; identifiers are validated + quoted, every value is a parameter.
    let rows = sqlx::query_with(AssertSqlSafe(sql), values)
        .fetch_all(&mut *conn)
        .await?;
    let records = rows
        .iter()
        .map(|r| decode(def, r))
        .collect::<Result<Vec<_>>>()?;
    let (sql, values) = build_count(def, &req.filters, tenant)?.build_sqlx(PostgresQueryBuilder);
    let total: i64 = sqlx::query_scalar_with(AssertSqlSafe(sql), values)
        .fetch_one(&mut *conn)
        .await?;
    Ok(Page { records, total })
}

/// Inserts one record as the transaction's tenant. `tenant_id` always comes from the
/// `TenantTx`; a payload naming `tenantId` (or any undeclared field) is refused.
pub async fn insert(
    tx: &mut TenantTx,
    def: &CollectionDef,
    values: &[(&str, Value)],
) -> Result<Record> {
    let mut columns = vec![
        Alias::new("id"),
        Alias::new("tenant_id"),
        Alias::new("created_at"),
        Alias::new("updated_at"),
    ];
    let mut exprs: Vec<Expr> = vec![
        Expr::val(Uuid::now_v7().to_string()),
        Expr::val(tx.tenant().to_string()),
        Expr::current_timestamp(),
        Expr::current_timestamp(),
    ];
    for (name, v) in values {
        let f = def.field(name).ok_or_else(|| def.unknown(name))?;
        if columns.iter().any(|c| c.0 == f.column().as_str()) {
            return Err(DbError::DuplicateColumn(f.column().as_str().to_owned()));
        }
        columns.push(f.column().alias());
        exprs.push(Expr::val(typed(name, f.ty(), v)?));
    }
    let mut stmt = Query::insert();
    stmt.into_table(def.table().alias())
        .columns(columns)
        .values(exprs)
        .map_err(|e| DbError::Builder(e.to_string()))?
        .returning_all();
    let (sql, values) = stmt.build_sqlx(PostgresQueryBuilder);
    // Audited: sea-query output; identifiers validated + quoted, values bound.
    let row = sqlx::query_with(AssertSqlSafe(sql), values)
        .fetch_one(tx.conn())
        .await?;
    decode(def, &row)
}

/// Queries one page as the transaction's tenant. RLS narrows the rows; the SQL also carries
/// `tenant_id = <bound tenant>` so the planner can use the tenant index (see `tenant_predicate`).
pub async fn query(tx: &mut TenantTx, def: &CollectionDef, req: &QueryRequest) -> Result<Page> {
    let tenant = tx.tenant();
    run_query(tx.conn(), def, req, Some(tenant)).await
}

/// Queries one page across all tenants (platform reads: sweeps, migrations, ops tooling).
pub async fn platform_query(
    tx: &mut PlatformTx,
    def: &CollectionDef,
    req: &QueryRequest,
) -> Result<Page> {
    run_query(tx.conn(), def, req, None).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collection::FieldDef;

    fn def() -> CollectionDef {
        CollectionDef::new(
            "orders",
            vec![
                FieldDef::new("title", FieldType::String).unwrap(),
                FieldDef::new("qty", FieldType::Integer).unwrap(),
                FieldDef::new("orderNo", FieldType::Long).unwrap(),
                FieldDef::new("user", FieldType::String).unwrap(),
            ],
        )
        .unwrap()
    }

    #[test]
    fn select_sql_is_quoted_and_fully_parameterized() {
        let req = QueryRequest {
            filters: vec![
                Filter::new("title", FilterOp::Contains("x' OR '1'='1".into())),
                Filter::new("qty", FilterOp::In(vec![Value::Int(1), Value::Int(2)])),
                Filter::new("user", FilterOp::IsNull(false)),
                Filter::new("orderNo", FilterOp::Eq(Value::Int(7))),
            ],
            sort: vec![Sort::desc("orderNo")],
            page: Pagination::from_http(Some(3), Some(500)),
        };
        let (sql, values) = build_select(&def(), &req, None)
            .unwrap()
            .build(PostgresQueryBuilder);
        assert_eq!(
            sql,
            r#"SELECT "id", "tenant_id", "title", "qty", "order_no", "user" FROM "orders" WHERE "title" LIKE $1 AND "qty" IN ($2, $3) AND "user" IS NOT NULL AND "order_no" = $4 ORDER BY "order_no" DESC, "id" ASC LIMIT $5 OFFSET $6"#
        );
        assert_eq!(values.0.len(), 6);
        assert_eq!(values.0[0], SqValue::String(Some("%x' OR '1'='1%".into())));
        assert_eq!(values.0[4], SqValue::BigUnsigned(Some(200)));
        assert_eq!(values.0[5], SqValue::BigUnsigned(Some(400)));
    }

    #[test]
    fn empty_in_is_always_false() {
        let req = QueryRequest {
            filters: vec![Filter::new("qty", FilterOp::In(vec![]))],
            ..Default::default()
        };
        let (sql, _) = build_select(&def(), &req, None)
            .unwrap()
            .build(PostgresQueryBuilder);
        assert!(sql.contains("WHERE 1 = 0"), "{sql}");
    }

    #[test]
    fn unknown_or_mistyped_fields_are_rejected_before_sql() {
        let unknown = QueryRequest {
            filters: vec![Filter::new(
                "title\" = '' OR 1=1 --",
                FilterOp::Eq(Value::Text("x".into())),
            )],
            ..Default::default()
        };
        assert!(matches!(
            build_select(&def(), &unknown, None),
            Err(DbError::UnknownField { .. })
        ));
        let sort_unknown = QueryRequest {
            sort: vec![Sort::asc("1; DROP TABLE orders")],
            ..Default::default()
        };
        assert!(matches!(
            build_select(&def(), &sort_unknown, None),
            Err(DbError::UnknownField { .. })
        ));
        let mistyped = QueryRequest {
            filters: vec![Filter::new("qty", FilterOp::Eq(Value::Text("1".into())))],
            ..Default::default()
        };
        assert!(matches!(
            build_select(&def(), &mistyped, None),
            Err(DbError::TypeMismatch { .. })
        ));
        let contains_int = QueryRequest {
            filters: vec![Filter::new("qty", FilterOp::Contains("1".into()))],
            ..Default::default()
        };
        assert!(matches!(
            build_select(&def(), &contains_int, None),
            Err(DbError::UnsupportedOperator { .. })
        ));
    }

    #[test]
    fn pagination_clamps_like_the_reference() {
        assert_eq!(
            Pagination::from_http(None, None),
            Pagination {
                number: 1,
                size: 20
            }
        );
        assert_eq!(Pagination::from_http(Some(0), Some(0)).size(), 1);
        assert_eq!(Pagination::from_http(Some(-5), Some(500)).number(), 1);
        assert_eq!(Pagination::from_http(Some(2), Some(500)).size(), 200);
        assert_eq!(Pagination::from_http(Some(2), Some(500)).offset(), 200);
        assert!(Pagination::internal(1, 1000).is_ok());
        assert!(Pagination::internal(1, 1001).is_err());
        assert!(Pagination::internal(0, 10).is_err());
        assert!(Pagination::internal(i64::MAX, 1000).is_err());
        // Huge HTTP page numbers are capped instead of overflowing the offset.
        let p = Pagination::from_http(Some(i64::MAX), Some(200));
        assert!(p.offset() >= 0);
    }
}

// ---------------------------------------------------------------------------------------------
// Spike (j) additions: an update path (so record events cover UPDATED with row-lock ordering)
// and an unpaged platform scan for the verifier.
// ---------------------------------------------------------------------------------------------

/// Updates one record as the transaction's tenant: `counter = counter + 1` plus the plain
/// `values`, returning the record after the write, or `None` when no row has `id`.
///
/// The UPDATE takes the row lock, so two transactions updating the same record serialize: the
/// second one's statements (and so its outbox row) run only after the first committed. That is
/// what makes outbox `seq` order equal commit order per record.
pub async fn update_increment(
    tx: &mut TenantTx,
    def: &CollectionDef,
    id: &str,
    counter: &str,
    values: &[(&str, Value)],
) -> Result<Option<Record>> {
    let c = def.field(counter).ok_or_else(|| def.unknown(counter))?;
    if !matches!(c.ty(), FieldType::Long | FieldType::Integer) {
        return Err(DbError::UnsupportedOperator {
            op: "increment",
            field: counter.to_owned(),
        });
    }
    let mut stmt = Query::update();
    stmt.table(def.table().alias())
        .value(
            c.column().alias(),
            Expr::col(c.column().alias()).add(Expr::val(1i64)),
        )
        .value(Alias::new("updated_at"), Expr::current_timestamp());
    for (name, v) in values {
        let f = def.field(name).ok_or_else(|| def.unknown(name))?;
        stmt.value(f.column().alias(), Expr::val(typed(name, f.ty(), v)?));
    }
    // RLS narrows the row; the explicit predicate gives the planner the tenant (spike a §5.1).
    stmt.and_where(Expr::col(Alias::new("id")).eq(id.to_owned()))
        .and_where(Expr::col(Alias::new("tenant_id")).eq(tx.tenant().to_string()))
        .returning_all();
    let (sql, values) = stmt.build_sqlx(PostgresQueryBuilder);
    // Audited: sea-query output; identifiers validated + quoted, values bound.
    let row = sqlx::query_with(AssertSqlSafe(sql), values)
        .fetch_optional(tx.conn())
        .await?;
    row.map(|r| decode(def, &r)).transpose()
}

/// Every row of a collection, all tenants, unpaged (verifier / ops tooling only).
pub async fn platform_scan(tx: &mut PlatformTx, def: &CollectionDef) -> Result<Vec<Record>> {
    let mut stmt = Query::select();
    stmt.column(Asterisk).from(def.table().alias());
    let (sql, values) = stmt.build_sqlx(PostgresQueryBuilder);
    // Audited: sea-query output; identifiers validated + quoted.
    let rows = sqlx::query_with(AssertSqlSafe(sql), values)
        .fetch_all(tx.conn())
        .await?;
    rows.iter().map(|r| decode(def, r)).collect()
}
