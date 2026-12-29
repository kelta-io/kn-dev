//! Kn-dev spec p5/04 C5, C6: the history check's internal rules that need no database.

#![allow(clippy::unwrap_used)]

use kn_config::Secret;

use super::verifiable;
use crate::password::Hasher;
use crate::password::verify::{self, Scheme};
use crate::settings::Argon2Params;
use crate::store::sql::history::Entry;

const OLD: &str = "orbit lantern meadow cobalt 42";
const OLDER: &str = "harbor violet copper summit 19";
const NEW: &str = "granite willow ember falcon 77";

fn params() -> Argon2Params {
    Argon2Params::default()
}

fn argon2(password: &str) -> Secret<String> {
    Secret::new(verify::argon2_hash(password.as_bytes(), params()).unwrap())
}

/// A bcrypt hash of `cost` (spec p1/09a's migrated hashes).
fn bcrypt(password: &str, cost: u32) -> Secret<String> {
    Secret::new(bcrypt::hash(password, cost).unwrap())
}

/// Fails to compile when `$t` implements `serde::Serialize` (as `store::tests`).
macro_rules! assert_not_serialize {
    ($t:ty) => {
        const _: fn() = || {
            trait AmbiguousIfSerialize<A> {
                fn some_item() {}
            }
            impl<T: ?Sized> AmbiguousIfSerialize<()> for T {}
            #[allow(dead_code)]
            struct Invalid;
            impl<T: ?Sized + serde::Serialize> AmbiguousIfSerialize<Invalid> for T {}
            let _ = <$t as AmbiguousIfSerialize<_>>::some_item;
        };
    };
}

assert_not_serialize!(Entry);
assert_not_serialize!(super::Snapshot);
assert_not_serialize!(super::Prepared);

/// C5, rule 5: an entry's hash is a `Secret` (no `Serialize`, checked at compile time above), and
/// no `Debug` of an entry, a snapshot or a prepared set shows a hash.
#[test]
fn the_hash_is_a_secret() {
    let hash = argon2(OLD);
    let entry = Entry {
        id: uuid::Uuid::now_v7(),
        hash: hash.clone(),
    };
    let snapshot = super::Snapshot {
        current: Some(hash.clone()),
        newest: Some(entry.id),
    };
    let prepared = super::Prepared {
        hash: hash.clone(),
        snapshot: super::Snapshot {
            current: Some(hash.clone()),
            newest: None,
        },
    };
    let phc = hash.expose().strip_prefix(verify::ARGON2_PREFIX).unwrap();
    let digest = phc.rsplit('$').next().unwrap();
    for shown in [format!("{entry:?}"), format!("{snapshot:?}"), format!("{prepared:?}")] {
        assert!(!shown.contains(digest), "{shown}");
        assert!(!shown.contains("argon2id"), "{shown}");
    }
}

/// R6, C6: the check verifies every entry, whatever matched and wherever the match is, so its
/// work does not tell which entry matched; a match answers no hash, no match a new hash.
#[tokio::test]
async fn every_entry_is_verified_whatever_matched() {
    let hasher = Hasher::new(1);
    let used = vec![argon2(OLD), argon2(OLDER), argon2("tundra pepper basalt orchid 3")];
    let mut work = Vec::new();
    for password in [OLD, OLDER, NEW] {
        let before = hasher.counts().argon2();
        let answer = hasher
            .hash_unless_used(Secret::new(password.to_owned()), used.clone(), params(), 8)
            .await
            .unwrap();
        work.push(hasher.counts().argon2() - before);
        match password {
            NEW => {
                let hash = answer.unwrap().unwrap();
                let phc = hash.expose().strip_prefix(verify::ARGON2_PREFIX).unwrap();
                assert!(verify::argon2_verify(NEW.as_bytes(), phc, phc));
            }
            _ => assert!(answer.is_none(), "{password} matched"),
        }
    }
    assert_eq!(work, [3, 3, 3], "every entry is verified each time");
}

/// C6: a migrated bcrypt entry matches as an argon2 one does, each verified once.
#[tokio::test]
async fn argon2_and_bcrypt_entries_both_match() {
    let hasher = Hasher::new(1);
    let used = vec![
        argon2(OLD),
        bcrypt(OLDER, 4),
        Secret::new(format!("{{bcrypt}}{}", bcrypt(NEW, 4).expose())),
    ];
    for password in [OLD, OLDER, NEW] {
        let (a, b) = (hasher.counts().argon2(), hasher.counts().bcrypt());
        let answer = hasher
            .hash_unless_used(Secret::new(password.to_owned()), used.clone(), params(), 8)
            .await
            .unwrap();
        assert!(answer.is_none(), "{password} matched");
        assert_eq!((hasher.counts().argon2() - a, hasher.counts().bcrypt() - b), (1, 2));
    }
}

/// C6 (review finding 1): an entry outside `identity.password.argon2`'s schema bounds, above the
/// current parameters, a bcrypt cost outside 4–14 or another scheme is never computed and never
/// matches; it costs no queue unit's work.
#[tokio::test]
async fn out_of_bounds_parameters_never_compute() {
    let current = params();
    let salt = "c29tZXNhbHRzb21lc2FsdA";
    let digest = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let phc = |m: u32, t: u32, p: u32| format!("{{argon2}}$argon2id$v=19$m={m},t={t},p={p}${salt}${digest}");
    let refused = [
        phc(4_000_000, 2, 1),
        phc(8, 1, 1),
        phc(19_456, 11, 1),
        phc(19_456, 2, 9),
        phc(65_536, 2, 1),
        phc(19_456, 3, 1),
        "$2b$15$abcdefghijklmnopqrstuuabcdefghijklmnopqrstuvwxyz01234".to_owned(),
        "$2b$03$abcdefghijklmnopqrstuuabcdefghijklmnopqrstuvwxyz01234".to_owned(),
        "{sha256}abc".to_owned(),
        String::new(),
    ];
    for stored in &refused {
        assert_eq!(verifiable(stored, current), None, "{stored}");
    }
    assert!(matches!(
        verifiable(&phc(19_456, 2, 1), current),
        Some(Scheme::Argon2(_))
    ));
    let hasher = Hasher::new(1);
    let used: Vec<_> = refused.iter().cloned().map(Secret::new).collect();
    let answer = hasher
        .hash_unless_used(Secret::new(NEW.to_owned()), used, current, 64)
        .await
        .unwrap();
    assert!(answer.unwrap().is_some(), "nothing matched: a new hash");
    assert_eq!((hasher.counts().argon2(), hasher.counts().bcrypt()), (0, 0));
}

/// C6: the check is one job of `entries + 1` queue units; a queue without them is `Busy` and
/// computes nothing.
#[tokio::test]
async fn too_few_queue_units_compute_nothing() {
    let hasher = Hasher::new(1);
    let used = vec![argon2(OLD), argon2(OLDER)];
    let before = hasher.counts().argon2();
    assert!(
        hasher
            .hash_unless_used(Secret::new(NEW.to_owned()), used.clone(), params(), 2)
            .await
            .is_err(),
        "three units, a queue of two"
    );
    assert_eq!(hasher.counts().argon2(), before);
    assert!(
        hasher
            .hash_unless_used(Secret::new(NEW.to_owned()), used, params(), 3)
            .await
            .is_ok()
    );
}

/// C6: the depth is the policy's at the set, not the rows' count: a lowered depth checks only the
/// newest `depth - 1` entries at once, before any prune deletes the rest.
#[sqlx::test(migrations = false)]
async fn a_lower_depth_applies_before_the_prune(
    pool: sqlx::postgres::PgPoolOptions,
    connect: sqlx::postgres::PgConnectOptions,
) {
    use super::it::{FOURTH, SECOND, THIRD};
    use crate::it::{NEW_PASSWORD, PASSWORD};
    // Seven attempts from one address, each holding its admission permit until the failure floor: the
    // seeded limit of 4 refuses the fifth when the first four end within it.
    let values = vec![(crate::settings::ADMISSION_ADDRESS, serde_json::json!(8))];
    let s = crate::it::stack_with(pool, connect, values, false).await;
    s.h.core
        .password_policy_value(crate::settings::HISTORY_DEPTH, serde_json::json!(5));
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let access = s.access("ada@example.test").await;
    let mut current = PASSWORD;
    for next in [NEW_PASSWORD, SECOND, THIRD, FOURTH] {
        let changed = s.change(Some(&access), current, next).await;
        assert_eq!(changed.status, 201, "{next}: {}", changed.body);
        current = next;
    }
    assert_eq!(s.history(ada.user_id).await.len(), 4);
    s.h.core
        .password_policy_value(crate::settings::HISTORY_DEPTH, serde_json::json!(2));
    let refused = s.change(Some(&access), FOURTH, THIRD).await;
    assert_eq!(refused.status, 400, "the newest entry: {}", refused.body);
    let allowed = s.change(Some(&access), FOURTH, PASSWORD).await;
    assert_eq!(allowed.status, 201, "beyond the new depth: {}", allowed.body);
}

/// C6: a password that fails the rules is refused before the history is read: the set computes
/// only the current-password check (one argon2id, one bcrypt), whatever the history holds.
#[sqlx::test(migrations = false)]
async fn rule_failures_read_no_history(pool: sqlx::postgres::PgPoolOptions, connect: sqlx::postgres::PgConnectOptions) {
    use super::it::SECOND;
    use crate::it::{NEW_PASSWORD, PASSWORD};
    let s = crate::it::stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let access = s.access("ada@example.test").await;
    assert_eq!(s.change(Some(&access), PASSWORD, NEW_PASSWORD).await.status, 201);
    assert_eq!(s.change(Some(&access), NEW_PASSWORD, SECOND).await.status, 201);
    let counts = s.h.state.hasher.counts();
    let before = (counts.argon2(), counts.bcrypt());
    let short = s.change(Some(&access), SECOND, "short").await;
    assert_eq!(short.status, 400, "{}", short.body);
    assert_eq!((counts.argon2() - before.0, counts.bcrypt() - before.1), (1, 1));
}

/// Kn-dev spec p9/09 R29: the tenant's prune keeps, per user, the deeper of the tenant's depth
/// and the node depth the user's last set recorded; a user with none keeps the tenant's.
#[test]
fn prune_keeps_the_deepest_depth() {
    use super::kept;
    assert_eq!(kept(3, None), 3);
    assert_eq!(kept(3, Some(10)), 10);
    assert_eq!(kept(12, Some(10)), 12, "a node never lowers the tenant's depth");
    assert_eq!(kept(1, Some(1)), 1);
}
