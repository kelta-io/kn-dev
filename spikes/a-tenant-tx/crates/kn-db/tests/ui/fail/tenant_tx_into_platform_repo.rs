// The reverse: platform functions (DDL, cross-tenant reads) must not accept a TenantTx.
use kn_db::{BypassPolicy, CollectionDef, Db, TenantId, begin_tenant, create_collection};

async fn run(db: &Db, def: &CollectionDef, t: TenantId) {
    let mut tx = begin_tenant(db, t).await.unwrap();
    create_collection(&mut tx, def, BypassPolicy::PlatformMarker).await.unwrap();
}

fn main() {}
