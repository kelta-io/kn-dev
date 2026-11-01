// A TenantTx is not a sqlx Executor and does not deref to a connection, so raw SQL cannot be
// run on it from outside kn-db (e.g. `SELECT set_config('app.current_tenant_id', '', true)`).
use kn_db::{Db, TenantId, begin_tenant};

async fn run(db: &Db, t: TenantId) {
    let mut tx = begin_tenant(db, t).await.unwrap();
    sqlx::query("SELECT set_config('app.current_tenant_id', '', true)")
        .execute(&mut tx)
        .await
        .unwrap();
    sqlx::query("SELECT 1").execute(&mut *tx).await.unwrap();
}

fn main() {}
