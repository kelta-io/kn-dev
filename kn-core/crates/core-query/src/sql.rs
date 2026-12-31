//! The SQL of record reads (spec p1/08 C19, C19a): sea-query statements built from the
//! definition. Table and column identifiers come only from the resolved collection, looked up
//! by the request's field names; every request value is a bound parameter. A read selects the
//! served columns only (`id` and every field that is not server-only), as one JSON object per
//! row, so the engine decodes every collection the same way.

use core_model::{Collection, Origin, Tenancy};
use kn_db::{DbError, TableTenancy, TenantTx};
use sea_query::extension::postgres::PgExpr as _;
use sea_query::{
    Alias, Asterisk, BinOper, Expr, ExprTrait as _, Func, IntoIden as _, LockType, NullOrdering, Order,
    PostgresQueryBuilder, Query, SelectStatement, TableName, TableRef,
};
use sea_query_sqlx::{SqlxBinder as _, SqlxValues};
use uuid::Uuid;

use crate::grammar::{Condition, ListQuery, QueryField, RelatedSort, SortKey, Typed};
use crate::operator::Operator;
use crate::pagination::Page;
use crate::scope::ReadScope;

/// The alias every statement gives the collection's table.
pub const T: &str = "t";

/// A `jsonb_build_object` call takes at most 100 arguments: 50 key and column pairs.
const PAIRS_PER_CALL: usize = 50;

/// The table a statement reads and its tenant predicate (spec p1/02 R9).
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    table: TableRef,
    tenant: Option<(&'static str, Uuid)>,
}

impl Source {
    /// The table of `collection` in `tx`: a user collection's table in the tenant's data schema
    /// (`TenantTx::user_table`), else the table in `public`; and the explicit tenant predicate.
    pub fn of(tx: &TenantTx<'_>, collection: &Collection) -> Result<Self, DbError> {
        let table = match collection.origin {
            Origin::User => tx.user_table(collection.table())?.table_ref(),
            // Kn-dev spec ops/tenant-provisioning A2: with the package rows the tenant never touched.
            _ => TableRef::Table(TableName(None, Alias::new(collection.read_table()).into_iden()), None),
        };
        let tenant = match (collection.origin, collection.tenancy()) {
            (Origin::Platform, _) => None,
            (_, Tenancy::Tenant) => Some(tx.tenant_predicate(TableTenancy::Tenant)),
            (_, Tenancy::SelfScoped) => Some(tx.tenant_predicate(TableTenancy::SelfScoped)),
        };
        Ok(Self {
            table: table.alias(Alias::new(T)),
            tenant: tenant.map(|p| (p.column(), p.value())),
        })
    }

    /// A source for tests: `table` in `public`, scoped to `tenant`.
    #[cfg(any(test, feature = "testing"))]
    pub fn for_test(table: &str, tenant: Uuid) -> Self {
        Self {
            table: TableRef::Table(
                TableName(None, Alias::new(table).into_iden()),
                Some(Alias::new(T).into_iden()),
            ),
            tenant: Some(("tenant_id", tenant)),
        }
    }

    fn select(&self) -> SelectStatement {
        let mut select = Query::select();
        select.from(self.table.clone());
        if let Some((column, tenant)) = self.tenant {
            select.and_where(column_of(column).eq(tenant));
        }
        select
    }
}

/// `"t"."<column>"`.
fn column_of(column: &str) -> Expr {
    Expr::col((Alias::new(T), Alias::new(column)))
}

/// The served columns of `collection`: `id`, then every field that is not server-only (C19).
pub fn served_columns(collection: &Collection) -> Vec<&str> {
    let mut columns = vec!["id"];
    for field in &collection.fields {
        if !field.entry.computed && !field.spec.server_only && !columns.contains(&field.column.as_str()) {
            columns.push(&field.column);
        }
    }
    columns
}

/// Whether `column` of `collection` holds an encrypted field.
fn sealed_column(collection: &Collection, column: &str) -> bool {
    collection.protected().any(|field| field.column == column)
}

/// The row as JSON text keyed by column: `CAST(jsonb_build_object('id', "t"."id", …) || … AS text)`,
/// with the keys bound. A `decimal` column goes in as its text (spec p2/05 D9).
fn row_json(collection: &Collection) -> Expr {
    // Spec p10/03 R3: a money field's currency column is read with its amount column.
    let mut columns: Vec<String> = served_columns(collection).into_iter().map(str::to_owned).collect();
    for field in &collection.fields {
        if field.storage() == core_catalogs::StorageType::Money && !field.entry.computed && !field.spec.server_only {
            columns.push(core_metadata::store::currency_column(field));
        }
    }
    let calls: Vec<Expr> = columns
        .chunks(PAIRS_PER_CALL)
        .map(|chunk| {
            let args = chunk.iter().map(String::as_str).flat_map(|c| {
                let column = if core_metadata::store::decimal_column(collection, c) {
                    Func::cast_as(column_of(c), Alias::new("text")).into()
                } else if sealed_column(collection, c) {
                    // Spec p2/21 Annex B: ciphertext, opened only by the response projection.
                    Func::cust(Alias::new("encode"))
                        .args([column_of(c), Expr::val("base64")])
                        .into()
                } else {
                    column_of(c)
                };
                [Expr::val(c), column]
            });
            Func::cust(Alias::new("jsonb_build_object")).args(args).into()
        })
        .collect();
    let mut calls = calls.into_iter();
    let first = calls.next().unwrap_or_else(|| Expr::val("{}"));
    let object = calls.fold(first, |all, next| all.concat(next));
    Func::cast_as(object, Alias::new("text")).into()
}

/// A bound filter value, cast where the bound type is not the column's.
fn value(typed: &Typed) -> Expr {
    match typed {
        Typed::Text(s) | Typed::Json(s) => Expr::val(s.as_str()),
        Typed::Integer(i) => Expr::val(*i),
        Typed::Float(f) => Expr::val(*f),
        Typed::Boolean(b) => Expr::val(*b),
        Typed::Uuid(u) => Expr::val(*u),
        Typed::Decimal(s) => Func::cast_as(Expr::val(s.as_str()), Alias::new("numeric")).into(),
        Typed::Date(s) => Func::cast_as(Expr::val(s.as_str()), Alias::new("date")).into(),
        Typed::Instant(s) => Func::cast_as(Expr::val(s.as_str()), Alias::new("timestamptz")).into(),
    }
}

/// The text of a typed value, for the text operators.
fn text_of(typed: &Typed) -> &str {
    match typed {
        Typed::Text(s) | Typed::Json(s) => s,
        // The grammar admits the text operators on text and JSON fields only (R14a).
        _ => "",
    }
}

/// The expression a field's value is read from: its column, or, for a declared key of a
/// `DEFINED_VALUES` field, the key's expression, written as its expression index writes it (kn-dev
/// spec p10/11 R34). The key and the column come from the definition, never from the request text.
pub(crate) fn field_expr(field: &QueryField) -> Expr {
    match &field.defined {
        None => column_of(&field.column),
        Some(defined) => {
            let part = kn_db::ExpressionPart::Key {
                key: defined.key.clone(),
                cast: defined.cast,
            };
            let column = format!("\"{T}\".\"{}\"", field.column.replace('"', ""));
            match part.expression(&column) {
                // The one raw-SQL site: `text` is kn-db's rendering of a key it validated against
                // `^[a-z][A-Za-z0-9_]{0,63}$` and of the field's column, so it holds no request text.
                // It must be the index's own text: a bound key would not match the index.
                #[allow(clippy::disallowed_methods)]
                Ok(text) => Expr::cust(text),
                // A key outside its pattern matches nothing: the config check refuses it on save.
                Err(_) => Expr::val(false),
            }
        }
    }
}

/// The column as the operators see it: a `JSON` column as its JSON text (R14).
fn operand(field: &QueryField) -> Expr {
    let column = field_expr(field);
    if field.storage == core_catalogs::StorageType::Json {
        Func::cast_as(column, Alias::new("text")).into()
    } else {
        column
    }
}

/// Kn-dev spec p9/03 R20: the array form at most K nodes, the closure subquery above.
fn reach_condition(reach: &crate::grammar::Reach) -> Expr {
    use sea_query::extension::postgres::PgFunc;
    match reach {
        crate::grammar::Reach::Nodes(ids) => column_of(kn_db::ORG_NODE_COLUMN).eq(PgFunc::any(Expr::val(ids.to_vec()))),
        // `kn_db::policy::reach_expression`'s text, built here from names (C19a).
        crate::grammar::Reach::Subtree {
            tenant,
            node,
            up,
            assignment,
        } => {
            let down =
                column_of(kn_db::ORG_NODE_COLUMN).in_subquery(closure(*tenant, *node, "ancestor_id", "descendant_id"));
            let own = if *up {
                down.or(column_of(kn_db::ORG_NODE_COLUMN).in_subquery(closure(
                    *tenant,
                    *node,
                    "descendant_id",
                    "ancestor_id",
                )))
            } else {
                down
            };
            match assignment {
                // Kn-dev spec p10/10 R15: `kn_db::policy::extras_expression`'s text, with the
                // tenant and the assignment as values.
                Some(assignment) => own.or(kn_db::NodePredicate::extras_for(*tenant, *assignment, None, false)),
                None => own,
            }
        }
    }
}

/// `SELECT c.<pick> FROM public.org_node_closure c WHERE c.tenant_id = <tenant> AND c.<at> = <node>`.
fn closure(tenant: Uuid, node: Uuid, at: &'static str, pick: &'static str) -> sea_query::SelectStatement {
    let c = Alias::new("c");
    Query::select()
        .column((c.clone(), Alias::new(pick)))
        .from_as((Alias::new("public"), Alias::new("org_node_closure")), c.clone())
        .and_where(Expr::col((c.clone(), Alias::new("tenant_id"))).eq(tenant))
        .and_where(Expr::col((c, Alias::new(at))).eq(node))
        .to_owned()
}

/// `%`, `_` and `\` match themselves (C10): escaped with PostgreSQL's default `LIKE` escape.
fn escape_like(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `LOWER(<expr>)` (C11: both sides folded in PostgreSQL).
fn lower(expr: Expr) -> Expr {
    Func::lower(expr).into()
}

/// The `WHERE` term of one condition.
pub(crate) fn condition(condition: &Condition) -> Expr {
    match condition {
        Condition::Nothing => Expr::val(false),
        Condition::Any(conditions) => conditions
            .iter()
            .map(self::condition)
            .reduce(|any, next| any.or(next))
            .unwrap_or_else(|| Expr::val(false)),
        Condition::PendingApprover {
            tenant,
            collection,
            approver,
            ..
        } => pending_approver(*tenant, collection, *approver),
        Condition::Assigned { tenant, approver } => assigned(*tenant, *approver),
        // A walk needs its table: [`filtered_by`] builds it; anywhere else it matches no row.
        Condition::Hierarchy(_) => Expr::val(false),
        Condition::Reach(reach) => reach_condition(reach),
        Condition::Subtree { tenant, node } => {
            column_of("id").in_subquery(closure(*tenant, *node, "ancestor_id", "descendant_id"))
        }
        Condition::Directory { tenant, node } => directory(*tenant, *node),
        Condition::Shared(shared) => self::shared(shared),
        Condition::Column { column, id } => column_of(column).eq(*id),
        Condition::Array { field, op, values } => {
            let column = column_of(&field.column);
            let values = Expr::val(values.clone());
            match op {
                Operator::Eq => column.eq(values),
                Operator::Neq => column.ne(values),
                Operator::Contains | Operator::ContainsAll => column.binary(BinOper::Custom("@>"), values),
                Operator::ContainsAny => column.binary(BinOper::Custom("&&"), values),
                _ => Expr::val(false),
            }
        }
        Condition::IsNull { field, null: true } => field_expr(field).is_null(),
        Condition::IsNull { field, null: false } => field_expr(field).is_not_null(),
        Condition::In { field, values } => operand(field).is_in(values.iter().map(value)),
        Condition::Compare { field, op, value: v } => {
            let column = operand(field);
            let text = text_of(v);
            let like = |column: Expr, pattern: Expr| column.binary(BinOper::Like, pattern);
            let contains = || Expr::val(format!("%{}%", escape_like(text)));
            let starts = || Expr::val(format!("{}%", escape_like(text)));
            let ends = || Expr::val(format!("%{}", escape_like(text)));
            match op {
                Operator::Eq => column.eq(value(v)),
                // `neq` never matches a null value: SQL's `<>` already does not.
                Operator::Neq => column.ne(value(v)),
                Operator::Gt => column.gt(value(v)),
                Operator::Gte => column.gte(value(v)),
                Operator::Lt => column.lt(value(v)),
                Operator::Lte => column.lte(value(v)),
                Operator::Contains => like(column, contains()),
                Operator::Starts => like(column, starts()),
                Operator::Ends => like(column, ends()),
                Operator::IContains => like(lower(column), lower(contains())),
                Operator::IStarts => like(lower(column), lower(starts())),
                Operator::IEnds => like(lower(column), lower(ends())),
                Operator::IEq => lower(column).eq(lower(Expr::val(text))),
                // The grammar makes these conditions of their own.
                Operator::In
                | Operator::IsNull
                | Operator::ContainsAny
                | Operator::ContainsAll
                | Operator::AncestorsOf
                | Operator::DescendantOf => Expr::val(false),
            }
        }
    }
}

/// `EXISTS (SELECT 1 FROM approval_assignment a JOIN approval_request r ON r.tenant_id =
/// a.tenant_id AND r.id = a.request_id WHERE r.tenant_id = $tenant AND r.collection_name =
/// $collection AND r.record_id = "t"."id" AND r.status = 'PENDING' AND a.approver_id = $approver
/// AND a.status = 'PENDING')` (kn-dev spec p3/11 C14).
fn pending_approver(tenant: Uuid, collection: &str, approver: Uuid) -> Expr {
    let a = |column: &str| Expr::col((Alias::new("a"), Alias::new(column)));
    let r = |column: &str| Expr::col((Alias::new("r"), Alias::new(column)));
    let mut exists = Query::select();
    exists
        .expr(Expr::val(1))
        .from_as(Alias::new("approval_assignment"), Alias::new("a"))
        .inner_join(
            TableRef::Table(
                TableName(None, Alias::new("approval_request").into_iden()),
                Some(Alias::new("r").into_iden()),
            ),
            r("tenant_id")
                .equals((Alias::new("a"), Alias::new("tenant_id")))
                .and(r("id").equals((Alias::new("a"), Alias::new("request_id")))),
        )
        .and_where(r("tenant_id").eq(tenant))
        .and_where(r("collection_name").eq(collection))
        .and_where(r("record_id").equals((Alias::new(T), Alias::new("id"))))
        .and_where(r("status").eq("PENDING"))
        .and_where(a("approver_id").eq(approver))
        .and_where(a("status").eq("PENDING"));
    Expr::exists(exists)
}

/// `EXISTS (SELECT 1 FROM public.org_assignment a WHERE a.tenant_id = $tenant AND a.user_id =
/// "t"."id" AND a.org_node_id IN (<the closure of $node>))` (kn-dev spec p9/07 R16): the directory
/// of a node admin carries the reach itself (03 R20), so the predicate isolates without RLS.
fn directory(tenant: Uuid, node: Uuid) -> Expr {
    let a = |column: &str| Expr::col((Alias::new("a"), Alias::new(column)));
    let mut exists = Query::select();
    exists
        .expr(Expr::val(1))
        .from_as((Alias::new("public"), Alias::new("org_assignment")), Alias::new("a"))
        .and_where(a("tenant_id").eq(tenant))
        .and_where(a("user_id").equals((Alias::new(T), Alias::new("id"))))
        .and_where(a("org_node_id").in_subquery(closure(tenant, node, "ancestor_id", "descendant_id")));
    Expr::exists(exists)
}

/// The row is the caller's, or has no owner, or `EXISTS (SELECT 1 FROM public.<shares> s WHERE
/// s.tenant_id = $tenant AND s.<item> = "t"."id" AND (s.<user> = $user OR s.<profile> = $profile OR
/// s.<node> = $node OR (s.<below> AND s.<node> IN (<the ancestors of $node>))))` (kn-dev spec p11/02
/// R8).
fn shared(by: &crate::grammar::Shared) -> Expr {
    let sharing = &by.sharing;
    let s = |column: &str| Expr::col((Alias::new("s"), Alias::new(column)));
    let mut names = s(&sharing.user_column).eq(by.user);
    if let Some(profile) = by.profile {
        names = names.or(s(&sharing.profile_column).eq(profile));
    }
    if let Some(node) = by.node {
        names = names.or(s(&sharing.node_column).eq(node)).or(s(&sharing.below_column)
            .eq(true)
            .and(s(&sharing.node_column).in_subquery(closure(by.tenant, node, "descendant_id", "ancestor_id"))));
    }
    let mut exists = Query::select();
    exists
        .expr(Expr::val(1))
        .from_as(
            (Alias::new("public"), Alias::new(sharing.table.as_str())),
            Alias::new("s"),
        )
        .and_where(s("tenant_id").eq(by.tenant))
        .and_where(s(&sharing.item_column).equals((Alias::new(T), Alias::new("id"))))
        .and_where(names);
    let open = column_of(&sharing.owner_column).eq(by.user).or(Expr::exists(exists));
    if by.ownerless {
        open.or(column_of(&sharing.owner_column).is_null())
    } else {
        open
    }
}

/// `EXISTS (SELECT 1 FROM approval_assignment a WHERE a.tenant_id = $tenant AND a.request_id =
/// "t"."id" AND a.approver_id = $approver)` (kn-dev spec p3/11 C13).
fn assigned(tenant: Uuid, approver: Uuid) -> Expr {
    let a = |column: &str| Expr::col((Alias::new("a"), Alias::new(column)));
    let mut exists = Query::select();
    exists
        .expr(Expr::val(1))
        .from_as(Alias::new("approval_assignment"), Alias::new("a"))
        .and_where(a("tenant_id").eq(tenant))
        .and_where(a("request_id").equals((Alias::new(T), Alias::new("id"))))
        .and_where(a("approver_id").eq(approver));
    Expr::exists(exists)
}

/// The authorized value at the row's to-one linkage, or null when the target is absent
/// or outside the read scope. The inner table uses the normal row-predicate alias.
fn related_sort(key: &RelatedSort) -> Expr {
    let mut readable = filtered_by(&key.source, &key.conditions);
    readable
        .expr(column_of("id"))
        .expr_as(column_of(&key.field.column), Alias::new("sort_value"));
    let mut value = Query::select();
    value
        .expr(Expr::col((Alias::new("r"), Alias::new("sort_value"))))
        .from_subquery(readable, Alias::new("r"))
        .and_where(Expr::col((Alias::new("r"), Alias::new("id"))).eq(column_of(&key.foreign_key)));
    Expr::SubQuery(None, Box::new(value.into()))
}

/// The direction of the tie key `id` (C9, amended by kn-dev spec ops/db-query-load B3): the
/// last explicit key's, so `-createdAt` reads `co_<t>` backwards; ascending without `sort`.
pub fn tie_direction(sort: &[SortKey]) -> Order {
    match sort.last() {
        Some(key) if key.descending => Order::Desc,
        _ => Order::Asc,
    }
}

/// `array_position($options, value)` (kn-dev spec p8/36 R41): a picklist value's place in its
/// options. A value outside them and a null have none, so they come after every option, ascending,
/// and the value itself, the next order term, puts null last. Descending is the reverse; a related
/// key keeps null last in both directions, as before.
pub(crate) fn option_place(value: Expr, options: &[String]) -> Expr {
    Func::cust(Alias::new("array_position"))
        .arg(Expr::val(options.to_vec()).cast_as(Alias::new("text[]")))
        .arg(value.cast_as(Alias::new("text")))
        .into()
}

/// The order: the sort keys then `id` (C9), or `createdAt` then `id` (R11).
fn order(select: &mut SelectStatement, collection: &Collection, sort: &[SortKey]) {
    if sort.is_empty() {
        if let Some(created) = collection.field("createdAt") {
            select.order_by_expr(column_of(&created.column), Order::Asc);
        }
    } else {
        for key in sort {
            let direction = if key.descending { Order::Desc } else { Order::Asc };
            if let Some(related) = &key.related {
                if !key.options.is_empty() {
                    let place = option_place(related_sort(related), &key.options);
                    select.order_by_expr_with_nulls(place, direction.clone(), NullOrdering::Last);
                }
                select.order_by_expr_with_nulls(related_sort(related), direction, NullOrdering::Last);
            } else {
                if !key.options.is_empty() {
                    let place = option_place(field_expr(&key.field), &key.options);
                    select.order_by_expr(place, direction.clone());
                }
                select.order_by_expr(field_expr(&key.field), direction);
            }
        }
    }
    if !sort.iter().any(|k| k.related.is_none() && k.field.column == "id") {
        select.order_by_expr(column_of("id"), tie_direction(sort));
    }
}

fn filtered(source: &Source, query: &ListQuery) -> SelectStatement {
    filtered_by(source, &query.filters)
}

/// The `WHERE` text of `filters` ANDed over the alias `t`, values inlined and escaped by sea-query
/// (kn-dev spec p10/17 R11): a published view's definition cannot bind a parameter, and no part of
/// the text comes from a caller but through the grammar's typed conditions.
pub fn filter_text(filters: &[Condition]) -> String {
    let mut select = Query::select();
    select.expr(Expr::val(1)).from(Alias::new(T));
    for term in filters {
        select.and_where(condition(term));
    }
    let text = select.to_string(PostgresQueryBuilder);
    text.split_once(" WHERE ")
        .map(|(_, clause)| clause.to_owned())
        .unwrap_or_default()
}

/// The table with its tenant predicate and `filters` (ANDed), selecting nothing yet.
pub fn filtered_by(source: &Source, filters: &[Condition]) -> SelectStatement {
    let mut select = source.select();
    for term in filters {
        match term {
            Condition::Hierarchy(walk) => select.and_where(crate::hierarchy::member(source, walk)),
            term => select.and_where(condition(term)),
        };
    }
    select
}

/// An ancestor walk's root-first order (kn-dev spec p2/42 R11), when the query sends no sort.
fn walk_order(select: &mut SelectStatement, source: &Source, query: &ListQuery) {
    if !query.sort.is_empty() {
        return;
    }
    let path = crate::hierarchy::walks(&query.filters)
        .find(|(walk, _)| walk.direction == crate::hierarchy::Direction::Ancestors);
    if let Some((walk, bound)) = path {
        select.order_by_expr(crate::hierarchy::depth(source, walk, bound), Order::Desc);
    }
}

/// Narrows `select` to the records `scope` admits (spec p2/02: every read path applies the
/// read decision's scope).
pub fn narrow(select: &mut SelectStatement, scope: &ReadScope) {
    for term in scope.conditions() {
        select.and_where(condition(term));
    }
}

/// `SELECT count(*)` of a list (R8).
pub fn count(source: &Source, query: &ListQuery) -> SelectStatement {
    let mut select = filtered(source, query);
    select.expr(Func::count(Expr::col(Asterisk)));
    select
}

/// The ids of a list's records, for the in-memory corpus test.
#[cfg(test)]
pub(crate) fn ids(source: &Source, query: &ListQuery) -> SelectStatement {
    let mut select = filtered(source, query);
    select.expr(column_of("id"));
    select
}

/// One page of a list (R8–R11).
pub fn page(source: &Source, collection: &Collection, query: &ListQuery, page: &Page) -> SelectStatement {
    let mut select = filtered(source, query);
    select.expr(row_json(collection));
    walk_order(&mut select, source, query);
    order(&mut select, collection, &query.sort);
    select.limit(page.size).offset(page.offset());
    select
}

/// [`page`] with one row more than the page holds, so a reader learns whether a later page has
/// any without a count (kn-dev spec p3/06 C9).
pub fn page_ahead(source: &Source, collection: &Collection, query: &ListQuery, page: &Page) -> SelectStatement {
    let mut select = filtered(source, query);
    select.expr(row_json(collection));
    walk_order(&mut select, source, query);
    order(&mut select, collection, &query.sort);
    select.limit(page.size.saturating_add(1)).offset(page.offset());
    select
}

/// One cursor page (kn-dev spec ops/db-query-load C2): the rows after `after` in `cursor`'s
/// order, `size` + 1 of them (one ahead, so the page knows whether a next row may exist). Each
/// row is the record's JSON, then, when the order holds `createdAt`, `created_at::text` for the
/// next cursor (exact to the microsecond, unlike the served value).
pub fn cursor_page(
    source: &Source,
    collection: &Collection,
    query: &ListQuery,
    cursor: &crate::cursor::CursorOrder,
    after: Option<&crate::cursor::After>,
    size: u64,
) -> SelectStatement {
    use crate::cursor::Key;
    let mut select = filtered(source, query);
    select.expr(row_json(collection));
    for (key, _) in &cursor.keys {
        if let Key::CreatedAt(column) = key {
            select.expr(Func::cast_as(column_of(column), Alias::new("text")));
        }
    }
    if let Some(after) = after {
        let value = |key: &Key| -> Expr {
            match key {
                Key::CreatedAt(_) => Func::cast_as(
                    Expr::val(after.created_at.clone().unwrap_or_default()),
                    Alias::new("timestamptz"),
                )
                .into(),
                Key::Id => Expr::val(after.id),
            }
        };
        let column = |key: &Key| match key {
            Key::CreatedAt(column) => column_of(column),
            Key::Id => column_of("id"),
        };
        let past = |column: Expr, descending: bool, value: Expr| {
            if descending { column.lt(value) } else { column.gt(value) }
        };
        let one_direction = cursor.keys.iter().all(|(_, d)| *d == cursor.keys[0].1);
        let condition = if one_direction {
            // A row comparison: one index range (`co_<t>` or `tk_<t>`).
            let columns = Expr::tuple(cursor.keys.iter().map(|(k, _)| column(k)));
            let values = Expr::tuple(cursor.keys.iter().map(|(k, _)| value(k)));
            past(columns, cursor.keys[0].1, values)
        } else {
            // Mixed directions: k1 past, or k1 equal and k2 past.
            let mut any = Expr::val(false);
            for (i, (key, descending)) in cursor.keys.iter().enumerate() {
                let mut term = past(column(key), *descending, value(key));
                for (earlier, _) in &cursor.keys[..i] {
                    term = column(earlier).eq(value(earlier)).and(term);
                }
                any = any.or(term);
            }
            any
        };
        select.and_where(condition);
    }
    for (key, descending) in &cursor.keys {
        let direction = if *descending { Order::Desc } else { Order::Asc };
        match key {
            Key::CreatedAt(column) => select.order_by_expr(column_of(column), direction),
            Key::Id => select.order_by_expr(column_of("id"), direction),
        };
    }
    select.limit(size.saturating_add(1));
    select
}

/// The record `id` (R5).
pub fn by_id(source: &Source, collection: &Collection, id: Uuid) -> SelectStatement {
    let mut select = source.select();
    select.expr(row_json(collection)).and_where(column_of("id").eq(id));
    select
}

/// The record whose `field` equals `value` (R6: a unique, required display field).
pub fn by_field(source: &Source, collection: &Collection, field: &QueryField, value: &Typed) -> SelectStatement {
    let mut select = source.select();
    select
        .expr(row_json(collection))
        .and_where(operand(field).eq(self::value(value)))
        .order_by_expr(column_of("id"), Order::Asc)
        .limit(1);
    select
}

/// One include level's statement (spec p2/03 → Include contract, step 5): the served columns of
/// the records whose `column` holds one of `ids`, `ids` one bound array parameter (`= ANY($n)`),
/// narrowed by `scope`. A to-one level (`column` `id`) orders by `id`; a to-many level by
/// `column`, then the child list's default order, and fetches at most `limit` rows.
pub fn related(
    source: &Source,
    collection: &Collection,
    column: &str,
    ids: &[Uuid],
    scope: &ReadScope,
    limit: Option<u64>,
) -> SelectStatement {
    use sea_query::extension::postgres::PgFunc;
    let mut select = source.select();
    select
        .expr(row_json(collection))
        .and_where(column_of(column).eq(PgFunc::any(Expr::val(ids.to_vec()))));
    narrow(&mut select, scope);
    if column != "id" {
        select.order_by_expr(column_of(column), Order::Asc);
        order(&mut select, collection, &[]);
    } else {
        select.order_by_expr(column_of("id"), Order::Asc);
    }
    if let Some(limit) = limit {
        select.limit(limit);
    }
    select
}

/// The ids (as text) of the records whose `column` holds one of `ids` (C22's collection).
pub fn referrers(source: &Source, column: &str, ids: &[Uuid]) -> SelectStatement {
    let mut select = source.select();
    select
        .expr(Func::cast_as(column_of("id"), Alias::new("text")))
        .and_where(column_of(column).is_in(ids.iter().copied()))
        .order_by_expr(column_of("id"), Order::Asc);
    select
}

/// Locks `ids` in id order (C22: every cascade locks in one order, so two cannot deadlock).
pub fn lock(source: &Source, ids: &[Uuid]) -> SelectStatement {
    let mut select = source.select();
    select
        .expr(Func::cast_as(column_of("id"), Alias::new("text")))
        .and_where(column_of("id").is_in(ids.iter().copied()))
        .order_by_expr(column_of("id"), Order::Asc)
        .lock(LockType::Update);
    select
}

/// The SQL text and bound values of a statement.
pub fn build(select: &SelectStatement) -> (String, SqlxValues) {
    select.build_sqlx(PostgresQueryBuilder)
}

#[cfg(test)]
mod tests;
