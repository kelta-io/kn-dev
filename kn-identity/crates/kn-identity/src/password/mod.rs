//! Passwords (spec p1/09a → Passwords): the stored-hash schemes ([`verify`]), the new-password
//! rules ([`policy`]), the hashing pool and the sign-in check with lockout; the password change
//! of spec p1/09b, self-service ([`change`]) and forced at sign-in ([`forced`]).
//!
//! **Equal work and equal timing** (R11, C7, finding 8). Every check runs exactly one argon2id
//! and one bcrypt verification, whatever the outcome: an unknown login, a user without a
//! credential and a locked user verify against dummies of the current parameters. Every
//! attempt reads one credential row (an unknown login reads [`crate::store::sql::NO_USER`]), and
//! every failure answers no sooner than `identity.sign-in.min-failure-ms` plus 0–50 ms.
//!
//! **The pool** (finding 6). Hashes run on blocking threads, at most half the CPUs at once,
//! with at most `identity.password.hash-queue` checks waiting. A full queue answers [`Busy`]
//! (`503` with `Retry-After: 1`) at once, and nothing is counted.

pub mod change;
pub mod expiry;
pub mod forced;
pub mod history;
pub mod policy;
pub mod verify;

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use kn_config::Secret;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

use crate::settings::Argon2Params;
use verify::Scheme;

/// The jitter added to the minimum failure time, at most.
pub const FAILURE_JITTER_MS: u64 = 50;

/// The pool is full: answer `503` with `Retry-After: 1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the password hashing pool is full")]
pub struct Busy;

/// The result of one check.
pub struct Checked {
    /// The password matched the stored hash.
    pub matched: bool,
    /// On a match against a bcrypt hash or argon2 of other parameters: the new `{argon2}` hash
    /// to store (the rehash guard writes it only if the stored hash is unchanged).
    pub rehash: Option<Secret<String>>,
    /// How long the check waited for a hashing slot.
    pub queue_wait: Duration,
}

impl std::fmt::Debug for Checked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Checked")
            .field("matched", &self.matched)
            .field("rehash", &self.rehash.is_some())
            .finish()
    }
}

/// How many verifications ran, for the equal-work tests.
#[derive(Debug, Default)]
pub struct Counts {
    argon2: AtomicU64,
    bcrypt: AtomicU64,
}

impl Counts {
    /// argon2id verifications so far.
    pub fn argon2(&self) -> u64 {
        self.argon2.load(Ordering::SeqCst)
    }

    /// bcrypt verifications so far.
    pub fn bcrypt(&self) -> u64 {
        self.bcrypt.load(Ordering::SeqCst)
    }
}

struct Dummies {
    params: Argon2Params,
    argon2: Arc<str>,
}

#[derive(Debug)]
struct Workers {
    limit: usize,
    debt: usize,
}

struct HashPermit {
    permit: Option<OwnedSemaphorePermit>,
    workers: Arc<Mutex<Workers>>,
}

impl Drop for HashPermit {
    fn drop(&mut self) {
        let mut state = self.workers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(permit) = self.permit.take() {
            if state.debt > 0 {
                state.debt -= 1;
                permit.forget();
            } else {
                drop(permit);
            }
        }
    }
}

#[cfg(test)]
type HashPause = (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);

/// The hashing pool.
#[derive(Clone)]
pub struct Hasher {
    permits: Arc<Semaphore>,
    workers: Arc<Mutex<Workers>>,
    waiting: Arc<AtomicUsize>,
    dummies: Arc<Mutex<Option<Dummies>>>,
    bcrypt_dummy: Arc<str>,
    counts: Arc<Counts>,
    #[cfg(test)]
    hash_pause: Arc<Mutex<Option<HashPause>>>,
}

impl std::fmt::Debug for Hasher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hasher")
            .field(
                "workers",
                &self.workers.lock().unwrap_or_else(PoisonError::into_inner).limit,
            )
            .field("waiting", &self.waiting.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

/// Half the CPUs, at least one.
pub fn default_workers() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).max(1))
}

impl Hasher {
    /// A pool of `workers` hashing threads; zero uses half the CPUs, at least one.
    pub fn new(workers: usize) -> Self {
        let workers = if workers == 0 { default_workers() } else { workers };
        let dummy = crate::util::b64url(&crate::util::random_bytes::<18>());
        let bcrypt_dummy = verify::bcrypt_hash(dummy.as_bytes()).unwrap_or_default();
        Self {
            permits: Arc::new(Semaphore::new(workers)),
            workers: Arc::new(Mutex::new(Workers {
                limit: workers,
                debt: 0,
            })),
            waiting: Arc::new(AtomicUsize::new(0)),
            dummies: Arc::new(Mutex::new(None)),
            bcrypt_dummy: Arc::from(bcrypt_dummy),
            counts: Arc::new(Counts::default()),
            #[cfg(test)]
            hash_pause: Arc::new(Mutex::new(None)),
        }
    }

    #[cfg(test)]
    pub(crate) fn pause_next_hash(&self) -> HashPause {
        let pair = (
            Arc::new(tokio::sync::Notify::new()),
            Arc::new(tokio::sync::Notify::new()),
        );
        *self.hash_pause.lock().unwrap_or_else(PoisonError::into_inner) = Some(pair.clone());
        pair
    }

    /// Resizes the pool after a settings load/change. Running hashes finish; when shrinking,
    /// their excess permits are retired before a queued hash can start.
    pub fn set_workers(&self, workers: usize) {
        let limit = if workers == 0 { default_workers() } else { workers };
        let mut state = self.workers.lock().unwrap_or_else(PoisonError::into_inner);
        if limit > state.limit {
            let increase = limit - state.limit;
            let cancel_debt = state.debt.min(increase);
            state.debt -= cancel_debt;
            self.permits.add_permits(increase - cancel_debt);
        } else {
            let decrease = state.limit - limit;
            let removed = self.permits.forget_permits(decrease);
            state.debt += decrease - removed;
        }
        state.limit = limit;
    }

    /// The verification counters.
    pub fn counts(&self) -> &Counts {
        &self.counts
    }

    /// The argon2 dummy of `params`, rebuilt when the parameters change.
    fn argon2_dummy(&self, params: Argon2Params) -> Arc<str> {
        let mut slot = self.dummies.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(d) = slot.as_ref()
            && d.params == params
        {
            return d.argon2.clone();
        }
        let password = crate::util::b64url(&crate::util::random_bytes::<18>());
        let hash = verify::argon2_hash(password.as_bytes(), params).unwrap_or_default();
        let phc: Arc<str> = Arc::from(hash.strip_prefix(verify::ARGON2_PREFIX).unwrap_or_default());
        *slot = Some(Dummies {
            params,
            argon2: phc.clone(),
        });
        phc
    }

    /// Runs `work` on a blocking thread once a worker is free; [`Busy`] when more than `queue`
    /// checks wait already.
    async fn run<T, F>(&self, queue: usize, work: F) -> Result<T, Busy>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        self.run_units(1, queue, work).await
    }

    /// [`Hasher::run`] for a job of `units` hashes, which takes `units` places of the queue at
    /// once: [`Busy`] when they are not free (kn-dev spec p5/04 C6, review finding 2).
    async fn run_units<T, F>(&self, units: usize, queue: usize, work: F) -> Result<T, Busy>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        let units = units.max(1);
        let waiting = self.waiting.fetch_add(units, Ordering::SeqCst);
        let _left = Left(self.waiting.clone(), units);
        if waiting + units > queue {
            return Err(Busy);
        }
        let permit = self.permits.clone().acquire_owned().await.map_err(|_| Busy)?;
        let permit = HashPermit {
            permit: Some(permit),
            workers: self.workers.clone(),
        };
        let joined = tokio::task::spawn_blocking(move || {
            let out = work();
            drop(permit);
            out
        })
        .await;
        joined.map_err(|_| Busy)
    }

    /// One check of `password` against `stored` (`None`: no credential, a locked one or an
    /// unknown login) with one argon2id and one bcrypt verification. `params` are the current
    /// `identity.password.argon2` values; `queue` is `identity.password.hash-queue`.
    pub async fn check(
        &self,
        password: Secret<String>,
        stored: Option<Secret<String>>,
        params: Argon2Params,
        queue: usize,
    ) -> Result<Checked, Busy> {
        let argon_dummy = self.argon2_dummy(params);
        let bcrypt_dummy = self.bcrypt_dummy.clone();
        let counts = self.counts.clone();
        let queued = Instant::now();
        self.run(queue, move || {
            let queue_wait = queued.elapsed();
            let pw = password.expose().as_bytes();
            let stored = stored.as_ref().map(|s| s.expose().as_str()).unwrap_or_default();
            let (matched, needs_rehash) = match verify::scheme(stored) {
                Scheme::Argon2(phc) => {
                    let matched = verify::argon2_verify(pw, phc, &argon_dummy);
                    let _ = verify::bcrypt_verify(pw, &bcrypt_dummy);
                    let current = verify::argon2_params_of(phc) == Some(params);
                    (matched, !current)
                }
                Scheme::Bcrypt(hash) => {
                    let _ = verify::argon2_verify(pw, &argon_dummy, &argon_dummy);
                    (verify::bcrypt_verify(pw, hash), true)
                }
                Scheme::Never => {
                    let _ = verify::argon2_verify(pw, &argon_dummy, &argon_dummy);
                    let _ = verify::bcrypt_verify(pw, &bcrypt_dummy);
                    (false, false)
                }
            };
            counts.argon2.fetch_add(1, Ordering::SeqCst);
            counts.bcrypt.fetch_add(1, Ordering::SeqCst);
            let rehash = if matched && needs_rehash {
                verify::argon2_hash(pw, params).map(Secret::new)
            } else {
                None
            };
            Checked {
                matched,
                rehash,
                queue_wait,
            }
        })
        .await
    }

    /// One bcrypt check of a connected app's migrated secret against its stored hash (kn-dev spec
    /// p5/08 C8), on the hashing pool and its bounded queue: [`Busy`] when the queue is full.
    pub async fn bcrypt_check(&self, secret: Secret<String>, hash: Secret<String>, queue: usize) -> Result<bool, Busy> {
        let counts = self.counts.clone();
        self.run(queue, move || {
            counts.bcrypt.fetch_add(1, Ordering::SeqCst);
            verify::bcrypt_verify(secret.expose().as_bytes(), hash.expose())
        })
        .await
    }

    /// kn-dev spec p5/04 C6, steps 2 and 3: verifies `password` against every one of `used` (the
    /// current hash where it is checked by hash, then the history entries), whatever matched, and
    /// on no match hashes it with `params`. One job of `used.len() + 1` queue units. An entry a
    /// [`history::verifiable`] refuses is never computed and never matches. `Ok(None)` is a match.
    pub async fn hash_unless_used(
        &self,
        password: Secret<String>,
        used: Vec<Secret<String>>,
        params: Argon2Params,
        queue: usize,
    ) -> Result<Option<Option<Secret<String>>>, Busy> {
        #[cfg(test)]
        {
            let pause = self.hash_pause.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some((entered, release)) = pause {
                entered.notify_one();
                release.notified().await;
            }
        }
        let counts = self.counts.clone();
        self.run_units(used.len() + 1, queue, move || {
            let pw = password.expose().as_bytes();
            let mut matched = false;
            for stored in &used {
                match history::verifiable(stored.expose(), params) {
                    Some(Scheme::Argon2(phc)) => {
                        counts.argon2.fetch_add(1, Ordering::SeqCst);
                        matched |= verify::argon2_verify(pw, phc, phc);
                    }
                    Some(Scheme::Bcrypt(hash)) => {
                        counts.bcrypt.fetch_add(1, Ordering::SeqCst);
                        matched |= verify::bcrypt_verify(pw, hash);
                    }
                    Some(Scheme::Never) | None => {}
                }
            }
            if matched {
                None
            } else {
                Some(verify::argon2_hash(pw, params).map(Secret::new))
            }
        })
        .await
    }

    /// A new `{argon2}` hash of `password` (claim, bootstrap).
    pub async fn hash(
        &self,
        password: Secret<String>,
        params: Argon2Params,
        queue: usize,
    ) -> Result<Option<Secret<String>>, Busy> {
        #[cfg(test)]
        {
            let pause = self.hash_pause.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some((entered, release)) = pause {
                entered.notify_one();
                release.notified().await;
            }
        }
        self.run(queue, move || {
            verify::argon2_hash(password.expose().as_bytes(), params).map(Secret::new)
        })
        .await
    }
}

struct Left(Arc<AtomicUsize>, usize);

impl Drop for Left {
    fn drop(&mut self) {
        self.0.fetch_sub(self.1, Ordering::SeqCst);
    }
}

/// A failure's 0–[`FAILURE_JITTER_MS`] ms, drawn once per attempt.
pub fn failure_jitter() -> Duration {
    Duration::from_millis(crate::util::random_below(FAILURE_JITTER_MS + 1))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    pub(crate) fn cheap() -> Argon2Params {
        Argon2Params {
            memory_kib: 8,
            iterations: 1,
            parallelism: 1,
        }
    }

    fn s(v: &str) -> Secret<String> {
        Secret::new(v.to_owned())
    }

    #[test]
    fn zero_workers_uses_half_the_cpus() {
        let hasher = Hasher::new(0);
        assert_eq!(hasher.permits.available_permits(), default_workers());
        hasher.set_workers(1);
        assert_eq!(hasher.permits.available_permits(), 1);
        hasher.set_workers(0);
        assert_eq!(hasher.permits.available_permits(), default_workers());
    }

    #[tokio::test]
    async fn lowering_workers_retires_running_permits_before_queued_work() {
        let hasher = Hasher::new(3);
        let first = HashPermit {
            permit: Some(hasher.permits.clone().acquire_owned().await.unwrap()),
            workers: hasher.workers.clone(),
        };
        let second = HashPermit {
            permit: Some(hasher.permits.clone().acquire_owned().await.unwrap()),
            workers: hasher.workers.clone(),
        };
        hasher.set_workers(1);
        assert_eq!(hasher.permits.available_permits(), 0);
        assert!(hasher.permits.try_acquire().is_err());
        drop(first);
        assert_eq!(hasher.permits.available_permits(), 0);
        drop(second);
        assert_eq!(hasher.permits.available_permits(), 1);
        hasher.set_workers(3);
        assert_eq!(hasher.permits.available_permits(), 3);
    }

    #[tokio::test]
    async fn increasing_workers_cancels_retirement_debt() {
        let hasher = Hasher::new(2);
        let held = HashPermit {
            permit: Some(hasher.permits.clone().acquire_owned().await.unwrap()),
            workers: hasher.workers.clone(),
        };
        let held_again = HashPermit {
            permit: Some(hasher.permits.clone().acquire_owned().await.unwrap()),
            workers: hasher.workers.clone(),
        };
        hasher.set_workers(1);
        hasher.set_workers(3);
        assert_eq!(hasher.permits.available_permits(), 1);
        drop(held);
        drop(held_again);
        assert_eq!(hasher.permits.available_permits(), 3);
    }

    /// R11, C7: unknown, no credential, locked, wrong, right, bcrypt and argon2 users each run
    /// one argon2id and one bcrypt verification.
    #[tokio::test]
    async fn every_outcome_runs_one_argon2_and_one_bcrypt() {
        let hasher = Hasher::new(2);
        let argon = verify::argon2_hash(b"right password", cheap()).unwrap();
        let bcrypt = bcrypt::hash("right password", 4).unwrap();
        let cases: Vec<(Option<String>, &str, bool)> = vec![
            (None, "anything", false),
            (Some(argon.clone()), "wrong password", false),
            (Some(argon.clone()), "right password", true),
            (Some(bcrypt.clone()), "right password", true),
            (Some(format!("{{bcrypt}}{bcrypt}")), "wrong password", false),
            (Some("{noop}right password".to_owned()), "right password", false),
            (Some(String::new()), "x", false),
        ];
        for (i, (stored, pw, expect)) in cases.into_iter().enumerate() {
            let before = (hasher.counts().argon2(), hasher.counts().bcrypt());
            let checked = hasher.check(s(pw), stored.map(Secret::new), cheap(), 8).await.unwrap();
            assert_eq!(checked.matched, expect, "case {i}");
            assert_eq!(hasher.counts().argon2() - before.0, 1, "case {i}");
            assert_eq!(hasher.counts().bcrypt() - before.1, 1, "case {i}");
        }
    }

    /// R13: a matched bcrypt hash, or argon2 of other parameters, is rehashed.
    #[tokio::test]
    async fn bcrypt_and_old_parameters_are_rehashed() {
        let hasher = Hasher::new(1);
        let bcrypt = bcrypt::hash("right password", 4).unwrap();
        let checked = hasher
            .check(s("right password"), Some(s(&bcrypt)), cheap(), 8)
            .await
            .unwrap();
        let new = checked.rehash.unwrap();
        assert!(new.expose().starts_with("{argon2}$argon2id$"));
        let current = verify::argon2_hash(b"right password", cheap()).unwrap();
        let checked = hasher
            .check(s("right password"), Some(s(&current)), cheap(), 8)
            .await
            .unwrap();
        assert!(checked.matched && checked.rehash.is_none());
        let stronger = Argon2Params {
            iterations: 2,
            ..cheap()
        };
        let checked = hasher
            .check(s("right password"), Some(s(&current)), stronger, 8)
            .await
            .unwrap();
        assert!(checked.rehash.is_some());
    }

    /// Finding 6: a full queue answers Busy at once and counts nothing.
    #[tokio::test]
    async fn saturated_pool_answers_503_and_counts_nothing() {
        let hasher = Hasher::new(1);
        let slow = Argon2Params {
            memory_kib: 8192,
            iterations: 3,
            parallelism: 1,
        };
        let mut running = Vec::new();
        for _ in 0..2 {
            let h = hasher.clone();
            running.push(tokio::spawn(async move { h.check(s("x"), None, slow, 2).await }));
        }
        tokio::task::yield_now().await;
        while hasher.waiting.load(Ordering::SeqCst) < 2 {
            tokio::task::yield_now().await;
        }
        let before = hasher.counts().argon2();
        assert!(matches!(hasher.check(s("x"), None, slow, 2).await, Err(Busy)));
        assert_eq!(hasher.counts().argon2(), before);
        for task in running {
            assert!(task.await.unwrap().is_ok());
        }
    }

    /// Finding 8: a failure answers at most 50 ms past the minimum.
    #[test]
    fn jitter_is_at_most_fifty_ms() {
        for _ in 0..200 {
            assert!(failure_jitter() <= Duration::from_millis(FAILURE_JITTER_MS));
        }
    }
}
