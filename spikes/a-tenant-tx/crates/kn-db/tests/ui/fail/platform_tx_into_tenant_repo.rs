// A tenant repository function must not accept a PlatformTx.
use kn_db::{CollectionDef, Db, QueryRequest, begin_platform, query};

async fn run(db: &Db, def: &CollectionDef) {
    let mut p = begin_platform(db).await.unwrap();
    query(&mut p, def, &QueryRequest::default()).await.unwrap();
}

fn main() {}
