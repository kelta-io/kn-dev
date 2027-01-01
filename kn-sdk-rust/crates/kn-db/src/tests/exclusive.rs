//! [`Db::exclusively`] (kn-dev spec p4/07 C27).

use super::*;

const KEY: i64 = 42;
const LABEL: &str = "test: exclusive work";

/// Runs of the same key never overlap, each on a pool of one connection of its own, directly and
/// through PgBouncer, whose two server connections per database hold the lock's transaction and
/// the work's: the waiting runs hold none. Each run's output is answered.
#[sqlx::test(migrations = false)]
async fn exclusive_runs_never_overlap(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fixture(pool, connect).await;
    let (inside, seen) = (AtomicUsize::new(0), AtomicUsize::new(0));
    for pooled in [false, true] {
        let runs = (0..4).map(|n| {
            let db = if pooled { f.single_via_pgbouncer() } else { f.single() };
            let (inside, seen) = (&inside, &seen);
            async move {
                db.exclusively(LABEL, KEY, async {
                    seen.fetch_max(inside.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    for _ in 0..3 {
                        let mut tx = db.begin_platform("test: a part of the work").await.unwrap();
                        sqlx::query("SELECT pg_sleep(0.01)").execute(tx.conn()).await.unwrap();
                        tx.commit().await.unwrap();
                    }
                    inside.fetch_sub(1, Ordering::SeqCst);
                    n
                })
                .await
                .unwrap()
            }
        });
        assert_eq!(futures::future::join_all(runs).await, [0, 1, 2, 3]);
        assert_eq!(seen.load(Ordering::SeqCst), 1, "through PgBouncer: {pooled}");
    }
    // PgBouncer keeps its server connections, and the test database could not be dropped.
    f.tdb.disconnect_others().await;
}

/// Another key's holder is not waited for, and a dropped run gives its lock up.
#[sqlx::test(migrations = false)]
async fn an_exclusive_run_waits_for_its_key_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fixture(pool, connect).await;
    let (held, holding) = tokio::sync::oneshot::channel();
    let db = f.single();
    let holder = tokio::spawn(async move {
        db.exclusively(LABEL, KEY, async {
            held.send(()).unwrap();
            std::future::pending::<()>().await;
        })
        .await
    });
    holding.await.unwrap();
    let db = f.single();
    db.exclusively(LABEL, KEY + 1, async {}).await.unwrap();
    let blocked = tokio::time::timeout(Duration::from_millis(600), db.exclusively(LABEL, KEY, async {})).await;
    assert!(blocked.is_err(), "the key was held");
    holder.abort();
    tokio::time::timeout(Duration::from_secs(10), db.exclusively(LABEL, KEY, async {}))
        .await
        .expect("the dropped run's lock")
        .unwrap();
}

/// The heartbeat keeps the lock's transaction within the server's idle limit. A transaction that
/// ends anyway fails the run, since the lock was not held to the work's end.
#[sqlx::test(migrations = false)]
async fn a_lost_exclusive_lock_fails_the_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fixture(pool, connect).await;
    let limit = format!(
        "ALTER ROLE {} SET idle_in_transaction_session_timeout = '400ms'",
        quote_identifier(f.tdb.app_role())
    );
    f.tdb.admin().await.execute(AssertSqlSafe(limit)).await.unwrap();
    let work = || Box::pin(tokio::time::sleep(Duration::from_millis(1200)));
    let db = f.single();
    db.exclusively_with(LABEL, KEY, Duration::from_millis(100), work())
        .await
        .unwrap();
    db.exclusively_with(LABEL, KEY, Duration::from_secs(60), work())
        .await
        .unwrap_err();
}

/// The work is on the heap: its size adds nothing to the caller's future, and so to its stack.
#[sqlx::test(migrations = false)]
async fn an_exclusive_run_is_small_whatever_its_work(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fixture(pool, connect).await;
    let db = f.single();
    let work = async {
        let held = [1_u8; 64 * 1024];
        tokio::task::yield_now().await;
        held.iter().map(|n| usize::from(*n)).sum::<usize>()
    };
    assert!(size_of_val(&work) >= 64 * 1024);
    let run = db.exclusively(LABEL, KEY, work);
    assert!(size_of_val(&run) < 8 * 1024, "{} bytes", size_of_val(&run));
    assert_eq!(run.await.unwrap(), 64 * 1024);
}
