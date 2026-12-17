//! A provider's own pace (kn-dev spec p10/13 R8): a token bucket per provider and tenant over
//! `maxPerMinute`. A claimed delivery over it is released back to the work queue with a delay
//! and **no attempt is spent** (as spec p6/10 C13 re-queues over the call budget). The bucket is
//! per process: with N pods the provider sees at most N times the configured pace, which the
//! vendor's own limit (a connector's `perMinute`, spec p10/16 R31) still bounds exactly.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The answer to one take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Take {
    /// One token was taken; send.
    Go,
    /// Over the pace: release the delivery with this delay and spend no attempt.
    Wait(Duration),
}

#[derive(Clone, Copy, Debug)]
struct Bucket {
    tokens: f64,
    at: Instant,
}

/// The buckets of one process.
#[derive(Debug, Default)]
pub struct Pace {
    buckets: Mutex<HashMap<(uuid::Uuid, String), Bucket>>,
}

impl Pace {
    /// Takes one token of the provider's bucket at `now`; the bucket holds at most
    /// `per_minute` tokens and refills at `per_minute / 60` per second. `None` pace is unlimited.
    pub fn take(
        &self,
        tenant: uuid::Uuid,
        provider: &str,
        per_minute: Option<u32>,
        now: Instant,
    ) -> Take {
        let Some(per_minute) = per_minute.filter(|n| *n > 0) else {
            return Take::Go;
        };
        let capacity = f64::from(per_minute);
        let rate = capacity / 60.0;
        let mut buckets = self
            .buckets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let bucket = buckets
            .entry((tenant, provider.to_owned()))
            .or_insert(Bucket {
                tokens: capacity,
                at: now,
            });
        let elapsed = now.saturating_duration_since(bucket.at).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * rate).min(capacity);
        bucket.at = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            Take::Go
        } else {
            let wait = (1.0 - bucket.tokens) / rate;
            Take::Wait(Duration::from_secs_f64(wait.max(0.001)))
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// R8: over the bucket the delivery waits and nothing is spent; the bucket refills.
    #[test]
    fn over_the_bucket_releases_without_spending_an_attempt() {
        let pace = Pace::default();
        let tenant = uuid::Uuid::nil();
        let start = Instant::now();
        for _ in 0..60 {
            assert_eq!(pace.take(tenant, "sms", Some(60), start), Take::Go);
        }
        let Take::Wait(wait) = pace.take(tenant, "sms", Some(60), start) else {
            panic!("the 61st take in a second is over the pace");
        };
        assert!(
            wait > Duration::ZERO && wait <= Duration::from_secs(2),
            "{wait:?}"
        );
        assert_eq!(
            pace.take(tenant, "sms", Some(60), start + Duration::from_secs(2)),
            Take::Go
        );
        // Another provider, another tenant and an unset pace are not held back.
        assert_eq!(pace.take(tenant, "other", Some(60), start), Take::Go);
        assert_eq!(
            pace.take(uuid::Uuid::from_u128(7), "sms", Some(60), start),
            Take::Go
        );
        assert_eq!(pace.take(tenant, "sms", None, start), Take::Go);
    }
}
