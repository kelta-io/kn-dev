//! The schema under test (spec §2.1): the `public` tree tables, the record table rendered by
//! kn-db's `ddl::render` as core creates it today, the tree's additions, and the policy forms.

use kn_db::ddl::{ColumnType, DdlOp, render};
use kn_db::{SchemaName, TenantId, TenantScope};
use uuid::Uuid;

pub const RECORDS: &str = "orders";
pub const TENANT: &str = "NULLIF(current_setting('app.current_tenant_id', true), '')::uuid";
pub const NODE: &str = "NULLIF(current_setting('app.current_org_node', true), '')::uuid";

/// The collection and field ids `search_document` rows carry.
pub const COLLECTION_ID: Uuid = Uuid::from_u128(0x0193_0000_0000_7000_8000_0000_0000_0001);
pub const NAME_FIELD_ID: Uuid = Uuid::from_u128(0x0193_0000_0000_7000_8000_0000_0000_0002);

pub fn scope(tenant: Uuid) -> TenantScope {
    let id = TenantId::from_uuid(tenant).expect("tenant id");
    let schema = SchemaName::parse(&format!("t_{}", tenant.simple())).expect("schema");
    TenantScope::new(id, schema)
}

pub fn records_table(tenant: Uuid) -> String {
    format!("\"t_{}\".\"{RECORDS}\"", tenant.simple())
}

/// The `public` and `kn_data` objects, as kn-core's 0001 and 0043 have them, plus the tree.
/// Run as `kn_platform`.
pub const PUBLIC_SQL: &str = include_str!("../sql/public.sql");

/// The record table of `tenant` as kn-db renders it today, then the tree's additions (§2.1).
pub fn records_ddl(tenant: Uuid) -> Vec<String> {
    let s = scope(tenant);
    let mut out = Vec::new();
    let ops = [
        DdlOp::CreateSchema,
        DdlOp::CreateTable {
            table: RECORDS.into(),
        },
        DdlOp::AddColumn {
            table: RECORDS.into(),
            column: "name".into(),
            column_type: ColumnType::Text,
        },
        DdlOp::AddColumn {
            table: RECORDS.into(),
            column: "status".into(),
            column_type: ColumnType::Text,
        },
        DdlOp::AddColumn {
            table: RECORDS.into(),
            column: "amount".into(),
            column_type: ColumnType::Numeric {
                precision: 12,
                scale: 2,
            },
        },
        DdlOp::CreateIndex {
            table: RECORDS.into(),
            column: "amount".into(),
            unique: false,
        },
        DdlOp::CreateIndex {
            table: RECORDS.into(),
            column: "status".into(),
            unique: false,
        },
        DdlOp::EnableRls {
            table: RECORDS.into(),
        },
        DdlOp::CreatePolicy {
            table: RECORDS.into(),
        },
    ];
    for op in &ops {
        out.extend(render(&s, op).expect("render"));
    }
    let t = records_table(tenant);
    out.push(format!(
        "ALTER TABLE {t} ADD COLUMN org_node_id uuid NOT NULL"
    ));
    out.push(format!(
        "CREATE INDEX \"no_{RECORDS}\" ON {t} (tenant_id, org_node_id, created_at, id)"
    ));
    out
}

/// `<reach>` forms (§2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Reach {
    E1,
    E2,
    E3,
    /// E3 with the array in a scalar subquery: one init plan, no sublink in the row filter.
    /// Found in round 1 (RESULT.md): it keeps `tenant_isolation` a one-time filter.
    E4,
}

/// `<fast path>` forms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Fast {
    F0,
    F1,
    /// No fast path in the text: the policy is `TO` the app role only, and a root transaction
    /// takes [`ROOT_ROLE`] in the binding message, so at root the planner sees no reach policy at
    /// all (RESULT.md → Round 3).
    F2,
}

/// F2's root role: the app role's grants, no `BYPASSRLS`, not a member of the app role, so the
/// reach policy (`TO` the app role) never applies to it; `tenant_isolation` (`TO PUBLIC`) does.
pub const ROOT_ROLE: &str = "p9_root";

impl Reach {
    pub const ALL: [Reach; 4] = [Reach::E1, Reach::E2, Reach::E3, Reach::E4];

    /// The reach condition on `column`, with `tenant` and `node` the SQL of the bound values
    /// (the settings in the policy, parameters in the app predicate).
    pub fn sql(self, column: &str, tenant: &str, node: &str) -> String {
        match self {
            Reach::E1 => format!(
                "EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = {tenant} \
                 AND c.ancestor_id = {node} AND c.descendant_id = {column})"
            ),
            Reach::E2 => format!(
                "{column} IN (SELECT c.descendant_id FROM public.org_node_closure c \
                 WHERE c.tenant_id = {tenant} AND c.ancestor_id = {node})"
            ),
            Reach::E3 => format!(
                "{column} = ANY (ARRAY(SELECT c.descendant_id FROM public.org_node_closure c \
                 WHERE c.tenant_id = {tenant} AND c.ancestor_id = {node}))"
            ),
            Reach::E4 => format!(
                "{column} = ANY ((SELECT ARRAY(SELECT c.descendant_id FROM public.org_node_closure c \
                 WHERE c.tenant_id = {tenant} AND c.ancestor_id = {node}))::uuid[])"
            ),
        }
    }
}

/// The `org_node_reach` policy on `table` (a qualified name).
///
/// `WITH CHECK` is always E1, one probe of the closure's primary key per written row (C7): the
/// other forms build the whole reach (10,000 rows at root) for every statement.
pub fn policy(table: &str, reach: Reach, fast: Fast, permissive: bool) -> String {
    let r = reach.sql("org_node_id", TENANT, NODE);
    let check = Reach::E1.sql("org_node_id", TENANT, NODE);
    let using = match fast {
        Fast::F0 | Fast::F2 => format!("({r})"),
        Fast::F1 => format!("((SELECT {NODE} = {TENANT}) OR {r})"),
    };
    let to = if fast == Fast::F2 {
        format!(" TO {}", crate::db::APP_ROLE)
    } else {
        String::new()
    };
    let kind = if permissive {
        "PERMISSIVE"
    } else {
        "RESTRICTIVE"
    };
    let reach = format!(
        "CREATE POLICY org_node_reach ON {table} AS {kind} FOR ALL{to} USING {using} WITH CHECK ({check})"
    );
    if fast != Fast::F2 {
        return reach;
    }
    // F2: the root role reads under `tenant_isolation` alone, but its writes keep C7's probe
    // (R5, R9). Write-only policies never reach a SELECT's plan.
    format!(
        "{reach}; \
         CREATE POLICY org_node_root_insert ON {table} AS RESTRICTIVE FOR INSERT TO {ROOT_ROLE} \
           WITH CHECK ({check}); \
         CREATE POLICY org_node_root_update ON {table} AS RESTRICTIVE FOR UPDATE TO {ROOT_ROLE} \
           USING (true) WITH CHECK ({check})"
    )
}

/// `tenant_isolation` on `table`: today's contract form (kn-db `policy_expression`), or C6's
/// init-plan form, the whole expression one init plan, so that beside a second policy every row
/// compares with a parameter (RESULT.md → C6).
pub fn tenant_policy(table: &str, initplan: bool) -> Vec<String> {
    let e = if initplan {
        format!("(tenant_id = (SELECT COALESCE(kn_pinned_tenant(), {TENANT})))")
    } else {
        format!("(tenant_id = COALESCE((SELECT kn_pinned_tenant()), {TENANT}))")
    };
    vec![
        format!("DROP POLICY tenant_isolation ON {table}"),
        format!("CREATE POLICY tenant_isolation ON {table} FOR ALL USING {e} WITH CHECK {e}"),
    ]
}

pub fn drop_policy(table: &str) -> String {
    format!(
        "DROP POLICY IF EXISTS org_node_reach ON {table}; \
         DROP POLICY IF EXISTS org_node_root_insert ON {table}; \
         DROP POLICY IF EXISTS org_node_root_update ON {table}"
    )
}

pub const SEARCH_NODE: &str = "kn_data.search_document_node";
