//! Kn-dev spec p9/03 R33: the pipeline's own reads, which every hook, rule and extension uses,
//! run under the write's binding.

use core_metadata::store;

use super::tree::set;
use super::*;

/// R33: in a node's transaction the pipeline's reads (by id, existence, a whole list) see only
/// the reach, under row-level security and under the statements alone.
#[sqlx::test(migrations = false)]
async fn hook_reads_see_only_reach(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let t = h.tree().await;
    let on_a = crate::testing::parse_any(&h.at("gadgets", t.a, json!({"name": "a"})).await).unwrap();
    let on_b = crate::testing::parse_any(&h.at("gadgets", t.b, json!({"name": "b"})).await).unwrap();
    for predicate_only in [false, true] {
        let binding = kn_db::NodeBinding::node(t.a);
        let mut tx = if predicate_only {
            kn_db::testing::predicate_only_tx(&h.db, &h.scope, binding)
                .await
                .unwrap()
        } else {
            h.db.begin_tenant(&h.scope, binding).await.unwrap()
        };
        let gadgets = h
            .engine
            .resolve(&mut tx, "gadgets", Fresh::Registry)
            .await
            .unwrap()
            .collection;
        let mut tx = Tx::Tenant(&mut tx);
        assert!(store::find(&mut tx, &gadgets, on_a, false).await.unwrap().is_some());
        assert!(
            store::find(&mut tx, &gadgets, on_b, false).await.unwrap().is_none(),
            "find"
        );
        assert!(!store::exists(&mut tx, &gadgets, on_b).await.unwrap(), "exists");
        assert!(
            store::lock_no_key(&mut tx, &gadgets, on_b).await.unwrap().is_none(),
            "lock"
        );
        if !predicate_only {
            let names: BTreeSet<String> = store::list(&mut tx, &gadgets)
                .await
                .unwrap()
                .iter()
                .map(|r| r["name"].as_str().unwrap().to_owned())
                .collect();
            assert_eq!(names, set(["a"]));
        }
    }
    h.stop().await;
}
