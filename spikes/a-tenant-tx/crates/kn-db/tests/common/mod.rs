//! Shared helpers for the black-box RLS suite. Everything here uses the public API only.
#![allow(dead_code)]

use kn_db::{
    Binding, BypassPolicy, CollectionDef, Db, DbOptions, FieldDef, FieldType, TenantId, Value,
    begin_platform, begin_tenant, create_collection, insert,
};

/// The suite must never silently skip: no database means a hard failure.
pub fn database_url() -> String {
    std::env::var("KN_TEST_DATABASE_URL")
        .expect("KN_TEST_DATABASE_URL is not set; run ./run-suite.sh from the spike root")
}

pub async fn db(max_connections: u32, binding: Binding) -> Db {
    db_for(
        max_connections,
        binding,
        BypassPolicy::ReferenceEmptySetting,
    )
    .await
}

/// The role name bootstrap.sql creates for `BypassPolicy::PlatformRole`.
pub const PLATFORM_ROLE: &str = "kn_platform";

/// A `Db` matching the bypass policy under test: only `PlatformRole` switches roles, so the
/// other policies' platform reads are admitted by their `admin_bypass` policy, not by BYPASSRLS.
pub async fn db_for(max_connections: u32, binding: Binding, bypass: BypassPolicy) -> Db {
    Db::connect(
        &database_url(),
        DbOptions {
            max_connections,
            binding,
            statement_cache_capacity: std::env::var("KN_STATEMENT_CACHE")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(100),
            platform_role: (bypass == BypassPolicy::PlatformRole).then(|| PLATFORM_ROLE.to_owned()),
            ..DbOptions::default()
        },
    )
    .await
    .expect("connect")
}

/// A collection name unique to this test run (tables are shared by every test in the database).
pub fn unique(prefix: &str) -> String {
    format!("{prefix}_{}", uuid::Uuid::new_v4().simple())
}

/// `orders`-shaped collection; `user` and `order` are reserved words on purpose.
pub fn orders(name: &str) -> CollectionDef {
    CollectionDef::new(
        name,
        vec![
            FieldDef::new("title", FieldType::String)
                .unwrap()
                .required(),
            FieldDef::new("qty", FieldType::Integer).unwrap(),
            FieldDef::new("note", FieldType::String).unwrap(),
            FieldDef::new("active", FieldType::Boolean).unwrap(),
            FieldDef::new("amount", FieldType::Double).unwrap(),
            FieldDef::new("orderNo", FieldType::Long).unwrap(),
            FieldDef::new("user", FieldType::String).unwrap(),
            FieldDef::new("order", FieldType::String).unwrap(),
        ],
    )
    .unwrap()
}

pub async fn create(db: &Db, def: &CollectionDef, bypass: BypassPolicy) {
    let mut tx = begin_platform(db).await.unwrap();
    create_collection(&mut tx, def, bypass).await.unwrap();
    tx.commit().await.unwrap();
}

/// Inserts `n` rows for `tenant` in one committed tenant transaction; titles are
/// `<label>-<i>`, qty = i, note NULL on odd rows.
pub async fn seed(db: &Db, def: &CollectionDef, tenant: TenantId, label: &str, n: i64) {
    let mut tx = begin_tenant(db, tenant).await.unwrap();
    for i in 0..n {
        let note = if i % 2 == 0 {
            Value::Text(format!("even {i}"))
        } else {
            Value::Null
        };
        insert(
            &mut tx,
            def,
            &[
                ("title", Value::Text(format!("{label}-{i}"))),
                ("qty", Value::Int(i)),
                ("note", note),
                ("active", Value::Bool(i % 3 == 0)),
                ("amount", Value::Float(i as f64 * 1.5)),
                ("orderNo", Value::Int(1_000 + i)),
                ("user", Value::Text(format!("u{}", i % 4))),
            ],
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
}
