use sea_query::{ColumnDef, Index, PostgresQueryBuilder, Table};
use sqlx::AssertSqlSafe;

use crate::error::{DbError, Result};
use crate::ident::{Ident, to_snake_case};
use crate::tx::PlatformTx;

/// System columns every collection table carries (reference `PhysicalTableStorageAdapter.SYSTEM_COLUMNS`,
/// minus the ones this spike does not model). A runtime field may not map onto one of these.
pub(crate) const SYSTEM_COLUMNS: &[&str] = &[
    "id",
    "tenant_id",
    "created_at",
    "updated_at",
    "created_by",
    "updated_by",
    "record_type_id",
    "created_geo",
    "updated_geo",
];

/// Field types this spike models, with the reference's column types
/// (`CollectionTableDdl.mapFieldTypeToSql`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldType {
    /// `TEXT`
    String,
    /// `INTEGER`
    Integer,
    /// `BIGINT`
    Long,
    /// `DOUBLE PRECISION`
    Double,
    /// `BOOLEAN`
    Boolean,
}

impl FieldType {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Integer => "integer",
            Self::Long => "long",
            Self::Double => "double",
            Self::Boolean => "boolean",
        }
    }
}

/// A runtime-defined field. `name` is the API name (camelCase); the column is derived with the
/// reference's snake_case rule and validated as an identifier.
#[derive(Clone, Debug)]
pub struct FieldDef {
    name: String,
    column: Ident,
    ty: FieldType,
    nullable: bool,
    unique: bool,
}

impl FieldDef {
    pub fn new(name: &str, ty: FieldType) -> Result<Self> {
        // The API name itself must be a plain identifier; the derived column is checked again.
        Ident::column(name).map_err(|_| DbError::InvalidIdentifier {
            kind: "field",
            value: name.to_owned(),
            reason: "field names must match ^[a-zA-Z_][a-zA-Z0-9_]*$ and be at most 63 bytes",
        })?;
        let column = Ident::column(&to_snake_case(name))?;
        if SYSTEM_COLUMNS.contains(&column.as_str()) {
            return Err(DbError::ReservedColumn {
                field: name.to_owned(),
                column: column.as_str().to_owned(),
            });
        }
        Ok(Self {
            name: name.to_owned(),
            column,
            ty,
            nullable: true,
            unique: false,
        })
    }

    pub fn required(mut self) -> Self {
        self.nullable = false;
        self
    }

    pub fn unique(mut self) -> Self {
        self.unique = true;
        self
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn column(&self) -> &Ident {
        &self.column
    }

    pub fn ty(&self) -> FieldType {
        self.ty
    }

    pub fn nullable(&self) -> bool {
        self.nullable
    }
}

/// A runtime collection definition: what a tenant admin creates through the API at runtime.
#[derive(Clone, Debug)]
pub struct CollectionDef {
    name: String,
    table: Ident,
    fields: Vec<FieldDef>,
}

impl CollectionDef {
    /// The table name is the collection name, as in the reference (`getBaseTableName` without a
    /// `storageConfig.tableName` override).
    pub fn new(name: &str, fields: Vec<FieldDef>) -> Result<Self> {
        let table = Ident::table(name)?;
        let mut seen: Vec<&str> = Vec::with_capacity(fields.len());
        for f in &fields {
            if seen.contains(&f.column.as_str()) {
                return Err(DbError::DuplicateColumn(f.column.as_str().to_owned()));
            }
            seen.push(f.column.as_str());
        }
        Ok(Self {
            name: name.to_owned(),
            table,
            fields,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn table(&self) -> &Ident {
        &self.table
    }

    pub fn fields(&self) -> &[FieldDef] {
        &self.fields
    }

    pub fn field(&self, name: &str) -> Option<&FieldDef> {
        self.fields.iter().find(|f| f.name == name)
    }

    pub(crate) fn unknown(&self, field: &str) -> DbError {
        DbError::UnknownField {
            collection: self.name.clone(),
            field: field.to_owned(),
        }
    }
}

/// Which `admin_bypass` policy a collection table gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BypassPolicy {
    /// Exactly the reference: `USING (current_setting('app.current_tenant_id', true) = '')`.
    ///
    /// Caveat the suite demonstrates: once a session has run any transaction-scoped binding,
    /// Postgres resets the setting to `''`, not NULL, when the transaction ends. An unbound
    /// statement on a recycled connection therefore matches this policy and sees every tenant.
    /// The typed API never issues an unbound statement, but the policy itself fails open.
    ReferenceEmptySetting,
    /// Hardened: `USING (current_setting('app.platform_scope', true) = 'on')`. Only
    /// `begin_platform` sets the marker; an unbound statement matches no policy (fails closed).
    PlatformMarker,
    /// Role split: no bypass policy at all. Platform transactions `SET LOCAL ROLE` to a
    /// NOLOGIN `BYPASSRLS` role (`DbOptions::platform_role`); the table is owned by that role
    /// and the app role (`SESSION_USER`) gets DML grants. The tenant policy is the only one on
    /// the table, so the planner can use the `tenant_id` index (an OR'ed bypass policy forces a
    /// sequential scan), and an unbound statement matches nothing.
    PlatformRole,
}

impl BypassPolicy {
    fn using_clause(self) -> Option<&'static str> {
        match self {
            Self::ReferenceEmptySetting => {
                Some("(current_setting('app.current_tenant_id'::text, true) = ''::text)")
            }
            Self::PlatformMarker => {
                Some("(current_setting('app.platform_scope'::text, true) = 'on'::text)")
            }
            Self::PlatformRole => None,
        }
    }
}

/// Creates the physical table for a runtime collection, with RLS enabled **and forced** and the
/// reference's policy pair (V1 baseline + V200: `tenant_isolation` FOR ALL with an explicit
/// WITH CHECK, plus `admin_bypass`).
///
/// DDL is platform work, so it takes a `PlatformTx`. It is transactional: a failure leaves no
/// half-created table.
pub async fn create_collection(
    tx: &mut PlatformTx,
    def: &CollectionDef,
    bypass: BypassPolicy,
) -> Result<()> {
    let table = def.table.alias();
    let mut create = Table::create();
    create
        .table(table.clone())
        .col(
            ColumnDef::new(Ident::column("id")?.alias())
                .string_len(36)
                .not_null()
                .primary_key(),
        )
        .col(
            ColumnDef::new(Ident::column("tenant_id")?.alias())
                .string_len(36)
                .not_null(),
        )
        .col(ColumnDef::new(Ident::column("created_by")?.alias()).string_len(36))
        .col(ColumnDef::new(Ident::column("updated_by")?.alias()).string_len(36))
        .col(
            ColumnDef::new(Ident::column("created_at")?.alias())
                .timestamp()
                .not_null(),
        )
        .col(
            ColumnDef::new(Ident::column("updated_at")?.alias())
                .timestamp()
                .not_null(),
        );
    for f in &def.fields {
        let mut col = ColumnDef::new(f.column.alias());
        match f.ty {
            FieldType::String => col.text(),
            FieldType::Integer => col.integer(),
            FieldType::Long => col.big_integer(),
            FieldType::Double => col.double(),
            FieldType::Boolean => col.boolean(),
        };
        if !f.nullable {
            col.not_null();
        }
        if f.unique {
            col.unique_key();
        }
        create.col(col);
    }
    let create_sql = create.to_string(PostgresQueryBuilder);

    // The tenant column leads the index every RLS-filtered, default-ordered read uses.
    let index_sql = Index::create()
        .table(table)
        .col(Ident::column("tenant_id")?.alias())
        .col(Ident::column("created_at")?.alias())
        .col(Ident::column("id")?.alias())
        .to_string(PostgresQueryBuilder);

    let t = def.table.quoted();
    let mut rls = vec![
        format!("ALTER TABLE {t} ENABLE ROW LEVEL SECURITY"),
        format!("ALTER TABLE ONLY {t} FORCE ROW LEVEL SECURITY"),
        format!(
            "CREATE POLICY tenant_isolation ON {t} FOR ALL \
             USING (((tenant_id)::text = current_setting('app.current_tenant_id'::text, true))) \
             WITH CHECK (((tenant_id)::text = current_setting('app.current_tenant_id'::text, true)))"
        ),
    ];
    match bypass.using_clause() {
        Some(using) => rls.push(format!("CREATE POLICY admin_bypass ON {t} USING {using}")),
        None => rls.push(format!(
            "GRANT SELECT, INSERT, UPDATE, DELETE ON {t} TO SESSION_USER"
        )),
    }

    let conn = tx.conn();
    // Audited: every identifier above is a validated `Ident` rendered quoted; no values.
    sqlx::query(AssertSqlSafe(create_sql))
        .execute(&mut *conn)
        .await?;
    sqlx::query(AssertSqlSafe(index_sql))
        .execute(&mut *conn)
        .await?;
    for stmt in rls {
        sqlx::query(AssertSqlSafe(stmt)).execute(&mut *conn).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_and_duplicate_columns_are_refused() {
        for reserved in [
            "tenantId",
            "tenant_id",
            "id",
            "createdAt",
            "updated_at",
            "recordTypeId",
        ] {
            assert!(
                matches!(
                    FieldDef::new(reserved, FieldType::String),
                    Err(DbError::ReservedColumn { .. })
                ),
                "{reserved} must be refused"
            );
        }
        let dup = CollectionDef::new(
            "things",
            vec![
                FieldDef::new("firstName", FieldType::String).unwrap(),
                FieldDef::new("first_name", FieldType::String).unwrap(),
            ],
        );
        assert!(matches!(dup, Err(DbError::DuplicateColumn(_))));
    }

    #[test]
    fn injection_shaped_collection_and_field_names_are_refused() {
        assert!(CollectionDef::new("orders\"; DROP TABLE x; --", vec![]).is_err());
        assert!(CollectionDef::new("orders; DROP TABLE x", vec![]).is_err());
        assert!(FieldDef::new("a\" text); DROP TABLE x; --", FieldType::String).is_err());
        assert!(FieldDef::new("a-b", FieldType::String).is_err());
        assert!(FieldDef::new(&"f".repeat(64), FieldType::String).is_err());
        // A 63-char camelCase name whose snake_case form grows past 63 bytes is refused too.
        let grows = "aB".repeat(31) + "a"; // 63 chars, snake_case adds 31 underscores
        assert!(FieldDef::new(&grows, FieldType::String).is_err());
    }
}

/// Drops a collection's table (spike (j) resets between scenarios).
pub async fn drop_collection(tx: &mut PlatformTx, def: &CollectionDef) -> Result<()> {
    let sql = format!("DROP TABLE IF EXISTS {}", def.table.quoted());
    // Audited: validated, quoted identifier.
    sqlx::query(AssertSqlSafe(sql)).execute(tx.conn()).await?;
    Ok(())
}
