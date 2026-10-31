use kn_db::{
    BypassPolicy, CollectionDef, Db, QueryRequest, TenantId, Value, begin_platform, begin_tenant,
    create_collection, insert, platform_query, query,
};

#[allow(dead_code)]
async fn run(db: &Db, def: &CollectionDef, tenant: TenantId) -> kn_db::Result<()> {
    let mut p = begin_platform(db).await?;
    create_collection(&mut p, def, BypassPolicy::PlatformMarker).await?;
    platform_query(&mut p, def, &QueryRequest::default()).await?;
    p.commit().await?;

    let mut tx = begin_tenant(db, tenant).await?;
    insert(&mut tx, def, &[("title", Value::Text("x".into()))]).await?;
    query(&mut tx, def, &QueryRequest::default()).await?;
    tx.commit().await
}

fn main() {}
