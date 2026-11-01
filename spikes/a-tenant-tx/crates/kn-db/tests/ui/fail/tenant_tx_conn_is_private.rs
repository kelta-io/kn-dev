// The connection accessor is crate-private.
use kn_db::{Db, TenantId, begin_tenant};

async fn run(db: &Db, t: TenantId) {
    let mut tx = begin_tenant(db, t).await.unwrap();
    let _conn = tx.conn();
}

fn main() {}
