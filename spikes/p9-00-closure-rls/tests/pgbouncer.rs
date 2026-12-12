//! Spec §2.5 R13: the node binding ends with the transaction, through PgBouncer in transaction
//! mode, on a reused server connection.

use std::collections::HashMap;

use anyhow::{Result, ensure};
use p9_closure_rls::data::Dataset;
use p9_closure_rls::db::{self, NodeBinding};
use p9_closure_rls::harness::{DB, form, set_policy};
use p9_closure_rls::queries::{self, Pred};

#[tokio::test]
async fn binding_ends_with_the_transaction() -> Result<()> {
    let ds = Dataset::read(DB)?;
    set_policy(&ds, Some(form()), false).await?;
    let t = ds.tenant("T-bal").id;
    let pool = db::app_pool(DB, true, 1).await?;
    let mut conn = pool.acquire().await?;
    let mut by_pid: HashMap<i32, usize> = HashMap::new();
    let mut after_bound = 0;
    let mut last_bound_pid = None;
    for i in 0..400 {
        if i % 2 == 0 {
            db::begin(&mut conn, t, NodeBinding::Node(t), false).await?;
            let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
                .fetch_one(&mut *conn)
                .await?;
            let n: i64 = queries::count("", t, &None, &Pred::None)
                .build_query_scalar()
                .fetch_one(&mut *conn)
                .await?;
            ensure!(n > 0, "the bound transaction sees the tenant");
            db::commit(&mut conn).await?;
            last_bound_pid = Some(pid);
        } else {
            let binding = if i % 4 == 1 {
                NodeBinding::Unset
            } else {
                NodeBinding::Empty
            };
            db::begin(&mut conn, t, binding, false).await?;
            let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
                .fetch_one(&mut *conn)
                .await?;
            let node: String = sqlx::query_scalar(
                "SELECT coalesce(current_setting('app.current_org_node', true), '')",
            )
            .fetch_one(&mut *conn)
            .await?;
            ensure!(node.is_empty(), "the previous node leaked: {node}");
            let n: i64 = queries::count("", t, &None, &Pred::None)
                .build_query_scalar()
                .fetch_one(&mut *conn)
                .await?;
            ensure!(n == 0, "{binding:?}: {n} rows after a bound transaction");
            db::commit(&mut conn).await?;
            if last_bound_pid == Some(pid) {
                after_bound += 1;
            }
            *by_pid.entry(pid).or_default() += 1;
        }
    }
    eprintln!(
        "R13: {after_bound} unbound transactions on the server connection a bound one had just used; pids {by_pid:?}"
    );
    ensure!(
        after_bound >= 50,
        "PgBouncer did not reuse the server connection often enough to prove it"
    );
    Ok(())
}
