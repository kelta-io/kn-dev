#![allow(clippy::unwrap_used, clippy::expect_used)]

use core_catalogs::{StorageConfig, StorageType};
use kn_db::testing::TestDatabase;
use sea_query::{Alias, Expr, Order};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{PgConnection, Postgres, QueryBuilder};
use uuid::Uuid;

use super::*;
use crate::grammar::{Condition, ListQuery, QueryField, Typed};
use crate::operator::Operator;
use crate::sql::{self, Source};

const TABLE: &str = "CREATE TABLE node (tenant_id uuid NOT NULL, id uuid PRIMARY KEY, parent uuid, readable boolean NOT NULL DEFAULT true)";

fn field(name: &str, storage: StorageType) -> QueryField {
    QueryField {
        name: name.to_owned(),
        column: name.to_owned(),
        storage,
        config: StorageConfig::default(),
        type_name: storage.as_str().to_owned(),
        codec: None,
        money: None,
        defined: None,
    }
}

fn walk(direction: Direction, start: Uuid, max_depth: u32, step: Vec<Condition>) -> Walk {
    Walk {
        field: field("parent", StorageType::Reference),
        direction,
        start,
        bound: Some(Bound { step, max_depth }),
    }
}

/// The read scope of the tests: `readable = true`.
fn readable() -> Condition {
    Condition::Compare {
        field: field("readable", StorageType::Boolean),
        op: Operator::Eq,
        value: Typed::Boolean(true),
    }
}

struct Tree {
    conn: PgConnection,
    source: Source,
    tenant: Uuid,
    _db: TestDatabase,
}

impl Tree {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        let db = TestDatabase::provision(pool, connect).await;
        let mut conn = db.admin().await;
        sqlx::query(TABLE).execute(&mut conn).await.unwrap();
        let tenant = Uuid::now_v7();
        Self {
            conn,
            source: Source::for_test("node", tenant),
            tenant,
            _db: db,
        }
    }

    async fn node(&mut self, parent: Option<Uuid>) -> Uuid {
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO node (tenant_id, id, parent) VALUES ($1, $2, $3)")
            .bind(self.tenant)
            .bind(id)
            .bind(parent)
            .execute(&mut self.conn)
            .await
            .unwrap();
        id
    }

    /// A chain of `n` nodes, the root first.
    async fn chain(&mut self, n: usize) -> Vec<Uuid> {
        let mut ids: Vec<Uuid> = Vec::new();
        for _ in 0..n {
            let parent = ids.last().copied();
            ids.push(self.node(parent).await);
        }
        ids
    }

    async fn set_parent(&mut self, id: Uuid, parent: Uuid) {
        sqlx::query("UPDATE node SET parent = $1 WHERE id = $2")
            .bind(parent)
            .bind(id)
            .execute(&mut self.conn)
            .await
            .unwrap();
    }

    /// The walk's members, in its root-first depth order (deepest first, then id).
    async fn members(&mut self, walk: &Walk) -> Vec<Uuid> {
        let query = ListQuery {
            filters: vec![Condition::Hierarchy(walk.clone())],
            ..ListQuery::default()
        };
        let mut select = sql::filtered_by(&self.source, &query.filters);
        select.expr(Expr::col((Alias::new(sql::T), Alias::new("id"))));
        if let Some(bound) = &walk.bound {
            select.order_by_expr(depth(&self.source, walk, bound), Order::Desc);
        }
        select.order_by_expr(Expr::col((Alias::new(sql::T), Alias::new("id"))), Order::Asc);
        let (text, values) = sql::build(&select);
        QueryBuilder::<Postgres>::with_arguments(text, values)
            .build_query_scalar::<Uuid>()
            .fetch_all(&mut self.conn)
            .await
            .unwrap_or_else(|e| panic!("{walk:?}: {e}"))
    }

    async fn truncated(&mut self, walk: &Walk) -> bool {
        let (text, values) = build(&truncated(&self.source, walk, walk.bound.as_ref().unwrap()));
        QueryBuilder::<Postgres>::with_arguments(text, values)
            .build_query_scalar::<bool>()
            .fetch_one(&mut self.conn)
            .await
            .unwrap()
    }
}

/// R11: `ancestorsOf` answers the path from the root to the start's parent, root first; the start
/// is never in it. R13: `descendantOf` answers every record below the start.
#[sqlx::test(migrations = false)]
async fn ancestors_root_first_and_descendants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let mut tree = Tree::new(pool, connect).await;
    let chain = tree.chain(4).await;
    let sibling = tree.node(Some(chain[1])).await;
    let path = walk(Direction::Ancestors, chain[3], 32, Vec::new());
    assert_eq!(tree.members(&path).await, chain[..3].to_vec());
    assert!(!tree.truncated(&path).await);
    let root = walk(Direction::Ancestors, chain[0], 32, Vec::new());
    assert!(tree.members(&root).await.is_empty(), "a root has no ancestors");
    let below = walk(Direction::Descendants, chain[1], 32, Vec::new());
    let mut found = tree.members(&below).await;
    found.sort();
    let mut expected = vec![chain[2], chain[3], sibling];
    expected.sort();
    assert_eq!(found, expected);
    let unbound = Walk {
        bound: None,
        ..below.clone()
    };
    assert!(
        tree.members(&unbound).await.is_empty(),
        "an unbound walk matches no row"
    );
}

/// R14: recursion stops at `query.hierarchy.max-depth`; deeper rows are left out, without an
/// error, and the walk says it was truncated.
#[sqlx::test(migrations = false)]
async fn depth_cap_truncates(pool: PgPoolOptions, connect: PgConnectOptions) {
    let mut tree = Tree::new(pool, connect).await;
    let chain = tree.chain(10).await;
    let capped = walk(Direction::Descendants, chain[0], 3, Vec::new());
    let mut found = tree.members(&capped).await;
    found.sort();
    assert_eq!(found, chain[1..4].to_vec());
    assert!(tree.truncated(&capped).await);
    let whole = walk(Direction::Descendants, chain[0], 9, Vec::new());
    assert_eq!(tree.members(&whole).await.len(), 9);
    assert!(!tree.truncated(&whole).await, "nothing lies beyond the deepest row");
    let up = walk(Direction::Ancestors, chain[9], 3, Vec::new());
    assert_eq!(tree.members(&up).await, chain[6..9].to_vec());
    assert!(tree.truncated(&up).await);
    let all_up = walk(Direction::Ancestors, chain[9], 9, Vec::new());
    assert_eq!(tree.members(&all_up).await, chain[..9].to_vec());
    assert!(!tree.truncated(&all_up).await);
}

/// R14: a cycle already in the data ends the walk; the start is never its own relative.
#[sqlx::test(migrations = false)]
async fn cycle_in_data_terminates(pool: PgPoolOptions, connect: PgConnectOptions) {
    let mut tree = Tree::new(pool, connect).await;
    let chain = tree.chain(3).await;
    // a → b → c → a.
    tree.set_parent(chain[0], chain[2]).await;
    let mut down = tree
        .members(&walk(Direction::Descendants, chain[0], 1000, Vec::new()))
        .await;
    down.sort();
    let mut expected = vec![chain[1], chain[2]];
    expected.sort();
    assert_eq!(down, expected);
    let up = walk(Direction::Ancestors, chain[0], 1000, Vec::new());
    let mut found = tree.members(&up).await;
    found.sort();
    assert_eq!(found, expected);
    assert!(!tree.truncated(&up).await);
    // A cycle that does not pass the start: d → e → d, below c.
    let d = tree.node(Some(chain[2])).await;
    let e = tree.node(Some(d)).await;
    tree.set_parent(d, e).await;
    let from_e = tree.members(&walk(Direction::Ancestors, e, 1000, Vec::new())).await;
    assert_eq!(from_e, vec![d], "the walk stops where it would revisit a row");
}

/// R11: the read scope applies to every step: an unreadable step ends the walk, and an unreadable
/// start answers nothing.
#[sqlx::test(migrations = false)]
async fn scope_ends_the_walk(pool: PgPoolOptions, connect: PgConnectOptions) {
    let mut tree = Tree::new(pool, connect).await;
    let chain = tree.chain(5).await;
    sqlx::query("UPDATE node SET readable = false WHERE id = $1")
        .bind(chain[1])
        .execute(&mut tree.conn)
        .await
        .unwrap();
    let up = walk(Direction::Ancestors, chain[4], 32, vec![readable()]);
    assert_eq!(tree.members(&up).await, vec![chain[2], chain[3]]);
    let down = walk(Direction::Descendants, chain[0], 32, vec![readable()]);
    assert!(
        tree.members(&down).await.is_empty(),
        "the walk stops at the unreadable child"
    );
    let hidden_start = walk(Direction::Descendants, chain[1], 32, vec![readable()]);
    assert!(tree.members(&hidden_start).await.is_empty());
    let hidden_up = walk(Direction::Ancestors, chain[1], 32, vec![readable()]);
    assert!(tree.members(&hidden_up).await.is_empty());
}

/// Another tenant's rows are never walked: the tenant predicate is on every step.
#[sqlx::test(migrations = false)]
async fn never_crosses_tenants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let mut tree = Tree::new(pool, connect).await;
    let root = tree.node(None).await;
    let other = Uuid::now_v7();
    let foreign = Uuid::now_v7();
    sqlx::query("INSERT INTO node (tenant_id, id, parent) VALUES ($1, $2, $3)")
        .bind(other)
        .bind(foreign)
        .bind(root)
        .execute(&mut tree.conn)
        .await
        .unwrap();
    let down = walk(Direction::Descendants, root, 32, Vec::new());
    assert!(tree.members(&down).await.is_empty());
}
