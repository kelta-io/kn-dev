//! Black-box RLS suite: public API only, real Postgres 15, application role = table owner
//! without SUPERUSER / BYPASSRLS (so FORCE ROW LEVEL SECURITY is what applies the policies).

mod common;

use std::collections::BTreeSet;
use std::time::Duration;

use common::{create, db, db_for, orders, seed, unique};
use kn_db::{
    Binding, BypassPolicy, CollectionDef, DbError, FieldDef, FieldType, Filter, FilterOp,
    Pagination, QueryRequest, Sort, TenantId, Value, begin_platform, begin_tenant, insert,
    platform_query, query,
};

const BINDINGS: [Binding; 2] = [Binding::Pipelined, Binding::Parameterized];
const POLICIES: [BypassPolicy; 3] = [
    BypassPolicy::ReferenceEmptySetting,
    BypassPolicy::PlatformMarker,
    BypassPolicy::PlatformRole,
];

fn all() -> QueryRequest {
    QueryRequest {
        page: Pagination::internal(1, 1000).unwrap(),
        ..Default::default()
    }
}

async fn tenant_titles(
    db: &kn_db::Db,
    def: &CollectionDef,
    t: TenantId,
) -> (BTreeSet<String>, i64) {
    let mut tx = begin_tenant(db, t).await.unwrap();
    let page = query(&mut tx, def, &all()).await.unwrap();
    tx.commit().await.unwrap();
    for r in &page.records {
        assert_eq!(
            r.tenant_id,
            t.to_string(),
            "row of another tenant leaked: {r:?}"
        );
    }
    let titles = page
        .records
        .iter()
        .map(|r| match &r.values["title"] {
            Value::Text(s) => s.clone(),
            other => panic!("title {other:?}"),
        })
        .collect();
    (titles, page.total)
}

#[tokio::test]
async fn tenant_a_sees_only_a_rows_and_b_only_b_rows() {
    for binding in BINDINGS {
        for bypass in POLICIES {
            let db = db_for(4, binding, bypass).await;
            let def = orders(&unique("iso"));
            create(&db, &def, bypass).await;
            let (a, b) = (TenantId::new_random(), TenantId::new_random());
            seed(&db, &def, a, "a", 3).await;
            seed(&db, &def, b, "b", 2).await;

            let (ta, na) = tenant_titles(&db, &def, a).await;
            let (tb, nb) = tenant_titles(&db, &def, b).await;
            assert_eq!(na, 3, "{binding:?}/{bypass:?}");
            assert_eq!(nb, 2, "{binding:?}/{bypass:?}");
            assert!(ta.iter().all(|t| t.starts_with("a-")));
            assert!(tb.iter().all(|t| t.starts_with("b-")));

            // A tenant with no rows sees nothing (not everything).
            let (tc, nc) = tenant_titles(&db, &def, TenantId::new_random()).await;
            assert!(tc.is_empty());
            assert_eq!(nc, 0);
            db.close().await;
        }
    }
}

#[tokio::test]
async fn platform_tx_sees_every_tenant_via_admin_bypass() {
    for bypass in POLICIES {
        let db = db_for(4, Binding::Pipelined, bypass).await;
        let def = orders(&unique("plat"));
        create(&db, &def, bypass).await;
        let tenants: Vec<TenantId> = (0..3).map(|_| TenantId::new_random()).collect();
        for (i, t) in tenants.iter().enumerate() {
            seed(&db, &def, *t, &format!("t{i}"), 2 + i as i64).await;
        }
        let mut tx = begin_platform(&db).await.unwrap();
        let page = platform_query(&mut tx, &def, &all()).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(page.total, 2 + 3 + 4, "{bypass:?}");
        let seen: BTreeSet<String> = page.records.iter().map(|r| r.tenant_id.clone()).collect();
        let expected: BTreeSet<String> = tenants.iter().map(|t| t.to_string()).collect();
        assert_eq!(seen, expected);
        db.close().await;
    }
}

#[tokio::test]
async fn cross_tenant_work_loops_tenants_explicitly() {
    // Rule 4: no "run as platform" helper for tenant work; loop begin_tenant per tenant.
    let db = db(4, Binding::Pipelined).await;
    let def = orders(&unique("loop"));
    create(&db, &def, BypassPolicy::PlatformMarker).await;
    let tenants: Vec<TenantId> = (0..4).map(|_| TenantId::new_random()).collect();
    for (i, t) in tenants.iter().enumerate() {
        seed(&db, &def, *t, &format!("t{i}"), i as i64 + 1).await;
    }
    let mut totals = Vec::new();
    for t in &tenants {
        let (_, n) = tenant_titles(&db, &def, *t).await;
        totals.push(n);
    }
    assert_eq!(totals, vec![1, 2, 3, 4]);
    db.close().await;
}

#[tokio::test]
async fn filters_sort_and_pagination() {
    let db = db(4, Binding::Pipelined).await;
    let def = orders(&unique("flt"));
    create(&db, &def, BypassPolicy::ReferenceEmptySetting).await;
    let (a, b) = (TenantId::new_random(), TenantId::new_random());
    seed(&db, &def, a, "alpha", 30).await;
    seed(&db, &def, b, "alpha", 30).await; // same titles in B: every filter must still stay in A

    let mut tx = begin_tenant(&db, a).await.unwrap();
    let run = |filters: Vec<Filter>, sort: Vec<Sort>, page: Pagination| QueryRequest {
        filters,
        sort,
        page,
    };
    let big = Pagination::internal(1, 1000).unwrap();

    // EQ
    let p = query(
        &mut tx,
        &def,
        &run(
            vec![Filter::new("qty", FilterOp::Eq(Value::Int(7)))],
            vec![],
            big,
        ),
    )
    .await
    .unwrap();
    assert_eq!(p.total, 1);
    assert_eq!(p.records[0].values["title"], Value::Text("alpha-7".into()));

    // EQ on a reserved-word column
    let p = query(
        &mut tx,
        &def,
        &run(
            vec![Filter::new("user", FilterOp::Eq("u1".into()))],
            vec![],
            big,
        ),
    )
    .await
    .unwrap();
    assert_eq!(p.total, 8); // i % 4 == 1 for i in 0..30

    // CONTAINS (case-sensitive LIKE)
    let p = query(
        &mut tx,
        &def,
        &run(
            vec![Filter::new("title", FilterOp::Contains("pha-2".into()))],
            vec![],
            big,
        ),
    )
    .await
    .unwrap();
    assert_eq!(p.total, 11); // alpha-2, alpha-20..29
    let p = query(
        &mut tx,
        &def,
        &run(
            vec![Filter::new("title", FilterOp::Contains("PHA".into()))],
            vec![],
            big,
        ),
    )
    .await
    .unwrap();
    assert_eq!(p.total, 0);

    // IN, and empty IN
    let p = query(
        &mut tx,
        &def,
        &run(
            vec![Filter::new(
                "qty",
                FilterOp::In(vec![Value::Int(1), Value::Int(2), Value::Int(99)]),
            )],
            vec![],
            big,
        ),
    )
    .await
    .unwrap();
    assert_eq!(p.total, 2);
    let p = query(
        &mut tx,
        &def,
        &run(vec![Filter::new("qty", FilterOp::In(vec![]))], vec![], big),
    )
    .await
    .unwrap();
    assert_eq!(p.total, 0);

    // ISNULL true / false (note is NULL on odd rows; `order` never set)
    let p = query(
        &mut tx,
        &def,
        &run(
            vec![Filter::new("note", FilterOp::IsNull(true))],
            vec![],
            big,
        ),
    )
    .await
    .unwrap();
    assert_eq!(p.total, 15);
    let p = query(
        &mut tx,
        &def,
        &run(
            vec![Filter::new("note", FilterOp::IsNull(false))],
            vec![],
            big,
        ),
    )
    .await
    .unwrap();
    assert_eq!(p.total, 15);
    let p = query(
        &mut tx,
        &def,
        &run(
            vec![Filter::new("order", FilterOp::IsNull(true))],
            vec![],
            big,
        ),
    )
    .await
    .unwrap();
    assert_eq!(p.total, 30);

    // Filters AND together
    let p = query(
        &mut tx,
        &def,
        &run(
            vec![
                Filter::new("note", FilterOp::IsNull(false)),
                Filter::new("active", FilterOp::Eq(Value::Bool(true))),
            ],
            vec![],
            big,
        ),
    )
    .await
    .unwrap();
    assert_eq!(p.total, 5); // even and divisible by 3: 0, 6, 12, 18, 24

    // Sort descending on a BIGINT, then paginate: HTTP size 500 clamps to 200; size 7 page 2.
    let p = query(
        &mut tx,
        &def,
        &run(
            vec![],
            vec![Sort::desc("orderNo")],
            Pagination::from_http(Some(1), Some(500)),
        ),
    )
    .await
    .unwrap();
    assert_eq!(p.records.len(), 30);
    assert_eq!(p.records[0].values["orderNo"], Value::Int(1029));
    let p = query(
        &mut tx,
        &def,
        &run(
            vec![],
            vec![Sort::asc("qty")],
            Pagination::from_http(Some(2), Some(7)),
        ),
    )
    .await
    .unwrap();
    assert_eq!(p.total, 30);
    let qtys: Vec<Value> = p.records.iter().map(|r| r.values["qty"].clone()).collect();
    assert_eq!(qtys, (7..14).map(Value::Int).collect::<Vec<_>>());
    // Last partial page.
    let p = query(
        &mut tx,
        &def,
        &run(
            vec![],
            vec![Sort::asc("qty")],
            Pagination::from_http(Some(5), Some(7)),
        ),
    )
    .await
    .unwrap();
    assert_eq!(p.records.len(), 2);
    // Beyond the end: empty page, total unchanged.
    let p = query(
        &mut tx,
        &def,
        &run(
            vec![],
            vec![],
            Pagination::from_http(Some(i64::MAX), Some(200)),
        ),
    )
    .await
    .unwrap();
    assert!(p.records.is_empty());
    assert_eq!(p.total, 30);
    // Sort by a system field.
    let p = query(
        &mut tx,
        &def,
        &run(vec![], vec![Sort::desc("createdAt")], big),
    )
    .await
    .unwrap();
    assert_eq!(p.records.len(), 30);
    tx.commit().await.unwrap();
    db.close().await;
}

#[tokio::test]
async fn contains_keeps_the_reference_wildcard_quirk() {
    // Reference CONTAINS binds '%' + value + '%' without escaping, so '%' and '_' in the value
    // are wildcards. Kept here for parity; RESULT.md flags it for the slice spec.
    let db = db(2, Binding::Pipelined).await;
    let def = orders(&unique("wild"));
    create(&db, &def, BypassPolicy::ReferenceEmptySetting).await;
    let t = TenantId::new_random();
    seed(&db, &def, t, "x", 3).await;
    let mut tx = begin_tenant(&db, t).await.unwrap();
    let req = QueryRequest {
        filters: vec![Filter::new("title", FilterOp::Contains("%".into()))],
        ..Default::default()
    };
    assert_eq!(query(&mut tx, &def, &req).await.unwrap().total, 3);
    tx.commit().await.unwrap();
    db.close().await;
}

#[tokio::test]
async fn value_injection_is_bound_not_executed() {
    let db = db(2, Binding::Pipelined).await;
    let def = orders(&unique("inj"));
    create(&db, &def, BypassPolicy::ReferenceEmptySetting).await;
    let (a, b) = (TenantId::new_random(), TenantId::new_random());
    seed(&db, &def, b, "b", 3).await;
    let evil = format!(
        "x'); DELETE FROM \"{}\"; SELECT set_config('app.current_tenant_id', '', true); --",
        def.name()
    );

    let mut tx = begin_tenant(&db, a).await.unwrap();
    let rec = insert(&mut tx, &def, &[("title", Value::Text(evil.clone()))])
        .await
        .unwrap();
    assert_eq!(rec.values["title"], Value::Text(evil.clone()));
    for payload in ["' OR '1'='1", "x' OR tenant_id <> '' --", &evil] {
        let req = QueryRequest {
            filters: vec![Filter::new("title", FilterOp::Eq(payload.into()))],
            ..Default::default()
        };
        let p = query(&mut tx, &def, &req).await.unwrap();
        assert!(p.records.iter().all(|r| r.tenant_id == a.to_string()));
        assert_eq!(p.total, i64::from(payload == evil));
    }
    tx.commit().await.unwrap();
    // B's rows are untouched and the binding was not widened.
    let (_, nb) = tenant_titles(&db, &def, b).await;
    assert_eq!(nb, 3);
    db.close().await;
}

#[tokio::test]
async fn collection_and_field_name_injection_is_rejected_before_any_sql() {
    for name in [
        "orders\"; DROP TABLE x; --",
        "orders; DROP TABLE x",
        "orders\" USING (true) --",
        "",
        "1orders",
    ] {
        assert!(
            matches!(
                CollectionDef::new(name, vec![]),
                Err(DbError::InvalidIdentifier { .. })
            ),
            "{name:?}"
        );
    }
    for field in [
        "a\" text); DROP TABLE x; --",
        "a b",
        "a;b",
        "tenant id",
        "naïve",
    ] {
        assert!(
            matches!(
                FieldDef::new(field, FieldType::String),
                Err(DbError::InvalidIdentifier { .. })
            ),
            "{field:?}"
        );
    }
    // A field may not map onto a system column (the reference silently skips it in DDL).
    for field in ["tenantId", "tenant_id", "id", "createdAt"] {
        assert!(matches!(
            FieldDef::new(field, FieldType::String),
            Err(DbError::ReservedColumn { .. })
        ));
    }

    // Filter / sort field names are resolved against metadata, never interpolated.
    let db = db(2, Binding::Pipelined).await;
    let def = orders(&unique("inj2"));
    create(&db, &def, BypassPolicy::ReferenceEmptySetting).await;
    let mut tx = begin_tenant(&db, TenantId::new_random()).await.unwrap();
    for bad in [
        "title\" = '' OR 1=1 --",
        "tenant_id",
        "tenantId",
        "1; DROP TABLE x",
    ] {
        let req = QueryRequest {
            filters: vec![Filter::new(bad, FilterOp::Eq("x".into()))],
            ..Default::default()
        };
        assert!(
            matches!(
                query(&mut tx, &def, &req).await,
                Err(DbError::UnknownField { .. })
            ),
            "{bad:?}"
        );
        let req = QueryRequest {
            sort: vec![Sort::asc(bad)],
            ..Default::default()
        };
        assert!(
            matches!(
                query(&mut tx, &def, &req).await,
                Err(DbError::UnknownField { .. })
            ),
            "{bad:?}"
        );
    }
    tx.commit().await.unwrap();
    db.close().await;
}

#[tokio::test]
async fn an_insert_cannot_choose_its_tenant() {
    let db = db(2, Binding::Pipelined).await;
    let def = orders(&unique("own"));
    create(&db, &def, BypassPolicy::ReferenceEmptySetting).await;
    let (a, b) = (TenantId::new_random(), TenantId::new_random());
    let mut tx = begin_tenant(&db, a).await.unwrap();
    for key in ["tenantId", "tenant_id", "id"] {
        let err = insert(
            &mut tx,
            &def,
            &[("title", "t".into()), (key, Value::Text(b.to_string()))],
        )
        .await
        .unwrap_err();
        assert!(matches!(err, DbError::UnknownField { .. }), "{key}: {err}");
    }
    let rec = insert(&mut tx, &def, &[("title", "t".into())])
        .await
        .unwrap();
    assert_eq!(rec.tenant_id, a.to_string());
    tx.commit().await.unwrap();
    db.close().await;
}

#[tokio::test]
async fn rollback_and_drop_discard_writes() {
    let db = db(2, Binding::Pipelined).await;
    let def = orders(&unique("rb"));
    create(&db, &def, BypassPolicy::ReferenceEmptySetting).await;
    let a = TenantId::new_random();
    let mut tx = begin_tenant(&db, a).await.unwrap();
    insert(&mut tx, &def, &[("title", "rolled-back".into())])
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    {
        let mut tx = begin_tenant(&db, a).await.unwrap();
        insert(&mut tx, &def, &[("title", "dropped".into())])
            .await
            .unwrap();
        // dropped without commit
    }
    let (titles, n) = tenant_titles(&db, &def, a).await;
    assert_eq!(n, 0, "{titles:?}");
    db.close().await;
}

/// With one pooled connection, every transaction reuses the same backend. Whatever the previous
/// transaction did (commit, rollback, drop), the next one sees exactly its own tenant.
#[tokio::test]
async fn single_connection_pool_reuse_carries_no_tenant() {
    for binding in BINDINGS {
        let db = db(1, binding).await;
        let def = orders(&unique("reuse"));
        create(&db, &def, BypassPolicy::ReferenceEmptySetting).await;
        let (a, b) = (TenantId::new_random(), TenantId::new_random());
        seed(&db, &def, a, "a", 2).await;
        seed(&db, &def, b, "b", 3).await;

        // commit A -> B
        assert_eq!(tenant_titles(&db, &def, a).await.1, 2);
        assert_eq!(tenant_titles(&db, &def, b).await.1, 3);
        // rollback A -> B
        let mut tx = begin_tenant(&db, a).await.unwrap();
        assert_eq!(query(&mut tx, &def, &all()).await.unwrap().total, 2);
        tx.rollback().await.unwrap();
        assert_eq!(tenant_titles(&db, &def, b).await.1, 3);
        // drop A -> B
        {
            let mut tx = begin_tenant(&db, a).await.unwrap();
            assert_eq!(query(&mut tx, &def, &all()).await.unwrap().total, 2);
        }
        assert_eq!(tenant_titles(&db, &def, b).await.1, 3);
        // tenant -> platform -> tenant
        let mut ptx = begin_platform(&db).await.unwrap();
        assert_eq!(
            platform_query(&mut ptx, &def, &all()).await.unwrap().total,
            5
        );
        ptx.commit().await.unwrap();
        assert_eq!(tenant_titles(&db, &def, a).await.1, 2);
        db.close().await;
    }
}

async fn insert_then_fail(db: &kn_db::Db, def: &CollectionDef, t: TenantId) -> Result<(), DbError> {
    let mut tx = begin_tenant(db, t).await?;
    insert(&mut tx, def, &[("title", "early-return".into())]).await?;
    // A later step fails; `?` returns early and the TenantTx is dropped uncommitted.
    insert(&mut tx, def, &[("qty", Value::Text("not a number".into()))]).await?;
    tx.commit().await
}

#[tokio::test]
async fn early_return_mid_tx_leaves_no_binding_and_no_rows() {
    let db = db(1, Binding::Pipelined).await;
    let def = orders(&unique("early"));
    create(&db, &def, BypassPolicy::ReferenceEmptySetting).await;
    let (a, b) = (TenantId::new_random(), TenantId::new_random());
    seed(&db, &def, b, "b", 2).await;
    assert!(insert_then_fail(&db, &def, a).await.is_err());
    // Database-side failure mid-transaction (NOT NULL violation) then early return.
    let res: Result<(), DbError> = async {
        let mut tx = begin_tenant(&db, a).await?;
        insert(&mut tx, &def, &[("title", "ok".into())]).await?;
        insert(&mut tx, &def, &[("title", Value::Null)]).await?; // 23502
        tx.commit().await
    }
    .await;
    assert!(matches!(res, Err(DbError::Sqlx(_))));
    assert_eq!(tenant_titles(&db, &def, a).await.1, 0);
    assert_eq!(tenant_titles(&db, &def, b).await.1, 2);
    db.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn panic_mid_tx_leaves_no_binding_and_no_rows() {
    let db = db(1, Binding::Pipelined).await;
    let def = orders(&unique("panic"));
    create(&db, &def, BypassPolicy::ReferenceEmptySetting).await;
    let (a, b) = (TenantId::new_random(), TenantId::new_random());
    seed(&db, &def, b, "b", 2).await;
    let (db2, def2) = (db.clone(), def.clone());
    let joined = tokio::spawn(async move {
        let mut tx = begin_tenant(&db2, a).await.unwrap();
        insert(&mut tx, &def2, &[("title", "before-panic".into())])
            .await
            .unwrap();
        panic!("handler bug while holding a TenantTx");
    })
    .await;
    assert!(joined.unwrap_err().is_panic());
    assert_eq!(tenant_titles(&db, &def, a).await.1, 0);
    assert_eq!(tenant_titles(&db, &def, b).await.1, 2);
    db.close().await;
}

#[tokio::test]
async fn cancelled_future_holding_a_tx_leaves_no_binding() {
    let db = db(1, Binding::Pipelined).await;
    let def = orders(&unique("cancel"));
    create(&db, &def, BypassPolicy::ReferenceEmptySetting).await;
    let (a, b) = (TenantId::new_random(), TenantId::new_random());
    seed(&db, &def, b, "b", 2).await;
    let res = tokio::time::timeout(Duration::from_millis(100), async {
        let mut tx = begin_tenant(&db, a).await.unwrap();
        insert(&mut tx, &def, &[("title", "cancelled".into())])
            .await
            .unwrap();
        std::future::pending::<()>().await; // e.g. a request timeout fires here
        tx.commit().await.unwrap();
    })
    .await;
    assert!(res.is_err(), "the future must have been cancelled");
    assert_eq!(tenant_titles(&db, &def, a).await.1, 0);
    assert_eq!(tenant_titles(&db, &def, b).await.1, 2);
    db.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_tenants_never_cross() {
    let db = db(8, Binding::Pipelined).await;
    let def = orders(&unique("conc"));
    create(&db, &def, BypassPolicy::ReferenceEmptySetting).await;
    let tenants: Vec<TenantId> = (0..8).map(|_| TenantId::new_random()).collect();
    let mut set = tokio::task::JoinSet::new();
    for round in 0..25 {
        for (i, t) in tenants.iter().enumerate() {
            let (db, def, t) = (db.clone(), def.clone(), *t);
            set.spawn(async move {
                let mut tx = begin_tenant(&db, t).await.unwrap();
                insert(&mut tx, &def, &[("title", format!("t{i}-r{round}").into())])
                    .await
                    .unwrap();
                let page = query(&mut tx, &def, &all()).await.unwrap();
                assert!(page.records.iter().all(|r| r.tenant_id == t.to_string()));
                assert!(page.records.iter().all(|r| match &r.values["title"] {
                    Value::Text(s) => s.starts_with(&format!("t{i}-")),
                    _ => false,
                }));
                tx.commit().await.unwrap();
            });
        }
    }
    while let Some(r) = set.join_next().await {
        r.unwrap();
    }
    for t in &tenants {
        assert_eq!(tenant_titles(&db, &def, *t).await.1, 25);
    }
    db.close().await;
}

#[tokio::test]
async fn platform_role_policy_fails_closed_without_the_role_switch() {
    // A PlatformRole table has no bypass policy. A platform transaction that did not switch to
    // the BYPASSRLS role (misconfigured Db) reads nothing rather than everything.
    let with_role = db_for(2, Binding::Pipelined, BypassPolicy::PlatformRole).await;
    let without_role = db(2, Binding::Pipelined).await;
    let def = orders(&unique("prole"));
    create(&with_role, &def, BypassPolicy::PlatformRole).await;
    let t = TenantId::new_random();
    seed(&with_role, &def, t, "x", 3).await;
    let mut p = begin_platform(&without_role).await.unwrap();
    assert_eq!(platform_query(&mut p, &def, &all()).await.unwrap().total, 0);
    p.commit().await.unwrap();
    let mut p = begin_platform(&with_role).await.unwrap();
    assert_eq!(platform_query(&mut p, &def, &all()).await.unwrap().total, 3);
    p.commit().await.unwrap();
    assert_eq!(tenant_titles(&without_role, &def, t).await.1, 3);
    with_role.close().await;
    without_role.close().await;
}
