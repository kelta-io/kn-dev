//! A user's destinations and their verification by code (kn-dev spec p10/13 R14, R16, R17, R54).
//!
//! A destination (`notification-destinations`, core's collection) is a phone number a user adds
//! and verifies; nothing is ever sent to an unverified one. A verification is a six-digit code sent
//! over the channel, stored only as a SHA-256 hash salted with the verification's id and checked in
//! constant time. A code lives `notify.destinations.code-ttl-seconds`, allows [`MAX_ATTEMPTS`] wrong
//! attempts and a user starts at most `notify.destinations.verify-max-per-hour` verifications. The
//! code is a `Secret`: it is never in a log, a subject or a delivery row (it exists in a rendered
//! text only until that row's terminal status clears it, R45).
//!
//! The pending state is kn-notify's own table `notify.destination_verification`; the destination row
//! is core's, written here in a root-bound `TenantTx` and only its `verified_at` after the user's
//! own creation of it (spec p10/13 D4, D5).

use kn_config::Secret;
use kn_db::TenantTx;
use sqlx::Row as _;
use uuid::Uuid;

/// Wrong codes a verification allows before it is `FAILED` (R16).
pub const MAX_ATTEMPTS: i32 = 5;
/// The six digits.
pub const CODE_DIGITS: usize = 6;

/// A static storage error; database diagnostics may contain data and are dropped.
pub type Error = crate::store::Error;

/// A fresh six-digit code, uniform over `000000`-`999999` from the system's random source; `None`
/// if that source failed.
pub fn generate_code() -> Option<Secret<String>> {
    // Rejection sampling over a u32 keeps every code equally likely.
    const LIMIT: u32 = u32::MAX - (u32::MAX % 1_000_000);
    loop {
        let mut bytes = [0_u8; 4];
        aws_lc_rs::rand::fill(&mut bytes).ok()?;
        let n = u32::from_be_bytes(bytes);
        if n < LIMIT {
            return Some(Secret::new(format!("{:06}", n % 1_000_000)));
        }
    }
}

/// The stored form of a code: SHA-256 over the verification id and the code.
pub fn hash(verification: Uuid, code: &str) -> [u8; 32] {
    let mut context = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
    context.update(verification.as_bytes());
    context.update(code.as_bytes());
    let mut out = [0_u8; 32];
    out.copy_from_slice(context.finish().as_ref());
    out
}

fn equal(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0_u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A verification's stored state.
#[derive(Clone, Debug)]
pub struct Pending {
    /// The verification id.
    pub id: Uuid,
    /// The stored hash.
    pub code_hash: [u8; 32],
    /// Wrong attempts so far.
    pub attempts: i32,
    /// `PENDING` is the only status that can be confirmed.
    pub status: String,
    /// When the code stops working.
    pub expires_at: jiff::Timestamp,
}

/// The result of one confirmation attempt (R16).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The code matched: set `verifiedAt`.
    Verified,
    /// Wrong; this many attempts remain.
    Wrong(i32),
    /// The fifth wrong code: the resource is `FAILED` (`409 CODE_ATTEMPTS_EXHAUSTED`).
    Exhausted,
    /// The code's time is past.
    Expired,
    /// Already verified or failed; nothing to confirm.
    Closed,
}

/// Judges `code` against `pending` at `now`. The caller stores the new attempt count and status.
pub fn check(pending: &Pending, code: &str, now: jiff::Timestamp) -> Verdict {
    if pending.status != "PENDING" || pending.attempts >= MAX_ATTEMPTS {
        return Verdict::Closed;
    }
    if now >= pending.expires_at {
        return Verdict::Expired;
    }
    if equal(&hash(pending.id, code), &pending.code_hash) {
        return Verdict::Verified;
    }
    let used = pending.attempts + 1;
    if used >= MAX_ATTEMPTS {
        Verdict::Exhausted
    } else {
        Verdict::Wrong(MAX_ATTEMPTS - used)
    }
}

/// Verifications `user` started in the last hour (the `verify-max-per-hour` count, R16).
pub async fn started_last_hour(tx: &mut TenantTx<'_>, user: Uuid) -> Result<i64, Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(
        "SELECT count(*) AS n FROM notify.destination_verification WHERE tenant_id=$1 AND user_id=$2 AND created_at > clock_timestamp() - interval '1 hour'",
    )
    .bind(tenant)
    .bind(user)
    .fetch_one(tx.conn())
    .await?;
    Ok(row.try_get("n")?)
}

/// What starting a verification produced: the pending row's id and the code to send.
pub struct Started {
    /// The `destination-verifications` id.
    pub id: Uuid,
    /// The destination's id.
    pub destination: Uuid,
    /// The code, to be rendered into the `notify.destination_code` template once.
    pub code: Secret<String>,
    /// When it stops working.
    pub expires_at: jiff::Timestamp,
}

/// Starts a verification of `user`'s own `address` on `sms`: creates the unverified destination if
/// the user has none, supersedes the pending verifications of it, and stores the new code's hash.
/// The caller has checked the user's hourly cap ([`started_last_hour`]) and sends the code.
pub async fn start(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    address: &str,
    ttl_seconds: i64,
) -> Result<Option<Started>, Error> {
    let Some(code) = generate_code() else {
        return Ok(None);
    };
    let tenant = tx.tenant().as_uuid();
    let destination: Uuid = sqlx::query(
        "INSERT INTO public.notification_destination (id, tenant_id, user_id, channel, address, \"primary\", updated_at, updated_by, created_by) \
         VALUES ($1, $2, $3, 'sms', $4, false, now(), $3, $3) \
         ON CONFLICT (tenant_id, user_id, channel, address) DO UPDATE SET address = EXCLUDED.address \
         RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(user)
    .bind(address)
    .fetch_one(tx.conn())
    .await?
    .try_get("id")?;
    sqlx::query(
        "UPDATE notify.destination_verification SET status='EXPIRED' WHERE tenant_id=$1 AND destination_id=$2 AND status='PENDING'",
    )
    .bind(tenant)
    .bind(destination)
    .execute(tx.conn())
    .await?;
    let id = Uuid::now_v7();
    let stored = hash(id, code.expose());
    let expires: jiff::Timestamp = sqlx::query(
        "INSERT INTO notify.destination_verification (id, tenant_id, user_id, destination_id, code_hash, expires_at) \
         VALUES ($1, $2, $3, $4, $5, clock_timestamp() + make_interval(secs => $6::double precision)) RETURNING extract(epoch from expires_at)::bigint AS expires",
    )
    .bind(id)
    .bind(tenant)
    .bind(user)
    .bind(destination)
    .bind(&stored[..])
    .bind(ttl_seconds as f64)
    .fetch_one(tx.conn())
    .await?
    .try_get::<i64, _>("expires")
    .ok()
    .and_then(|at| jiff::Timestamp::from_second(at).ok())
    .unwrap_or_else(jiff::Timestamp::now);
    Ok(Some(Started {
        id,
        destination,
        code,
        expires_at: expires,
    }))
}

/// Loads the caller's own verification (another user's is absent: `404`).
pub async fn load(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    id: Uuid,
) -> Result<Option<(Pending, Uuid)>, Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(
        "SELECT code_hash, attempts, status, destination_id, extract(epoch from expires_at)::bigint AS expires FROM notify.destination_verification WHERE tenant_id=$1 AND id=$2 AND user_id=$3 FOR UPDATE",
    )
    .bind(tenant)
    .bind(id)
    .bind(user)
    .fetch_optional(tx.conn())
    .await?;
    let Some(row) = row else { return Ok(None) };
    let stored: Vec<u8> = row.try_get("code_hash")?;
    let Ok(code_hash) = <[u8; 32]>::try_from(stored.as_slice()) else {
        return Ok(None);
    };
    Ok(Some((
        Pending {
            id,
            code_hash,
            attempts: row.try_get("attempts")?,
            status: row.try_get("status")?,
            expires_at: jiff::Timestamp::from_second(row.try_get("expires")?)
                .unwrap_or(jiff::Timestamp::MIN),
        },
        row.try_get("destination_id")?,
    )))
}

/// Applies a verdict: the new attempt count and status, and `verified_at` of the destination on
/// success. A wrong code's attempt is stored even though the answer is an error, so the caller
/// commits the transaction before answering.
pub async fn apply(
    tx: &mut TenantTx<'_>,
    pending: &Pending,
    destination: Uuid,
    verdict: Verdict,
) -> Result<(), Error> {
    let tenant = tx.tenant().as_uuid();
    let (attempts, status) = match verdict {
        Verdict::Verified => (pending.attempts, "VERIFIED"),
        Verdict::Wrong(_) => (pending.attempts + 1, "PENDING"),
        Verdict::Exhausted => (pending.attempts + 1, "FAILED"),
        Verdict::Expired => (pending.attempts, "EXPIRED"),
        Verdict::Closed => return Ok(()),
    };
    sqlx::query("UPDATE notify.destination_verification SET attempts=$3, status=$4 WHERE tenant_id=$1 AND id=$2")
        .bind(tenant)
        .bind(pending.id)
        .bind(attempts)
        .bind(status)
        .execute(tx.conn())
        .await?;
    if verdict == Verdict::Verified {
        sqlx::query(
            "UPDATE public.notification_destination SET verified_at=now(), updated_at=now() WHERE tenant_id=$1 AND id=$2",
        )
        .bind(tenant)
        .bind(destination)
        .execute(tx.conn())
        .await?;
    }
    Ok(())
}

/// R17: the address `sms` goes to, as a user's destinations in the order the caller loaded them
/// (verified only): the `primary` one, else the newest verified.
pub fn pick(verified: &[(String, bool, jiff::Timestamp)]) -> Option<&str> {
    verified
        .iter()
        .find(|(_, primary, _)| *primary)
        .or_else(|| verified.iter().max_by_key(|(_, _, at)| *at))
        .map(|(address, _, _)| address.as_str())
}

/// The destinations of `user` on `sms` that are verified: address, primary, verified at (R17).
pub async fn verified(
    tx: &mut TenantTx<'_>,
    user: Uuid,
) -> Result<Vec<(String, bool, jiff::Timestamp)>, Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(
        "SELECT address, \"primary\", extract(epoch from verified_at)::bigint AS at FROM public.notification_destination WHERE tenant_id=$1 AND user_id=$2 AND channel='sms' AND verified_at IS NOT NULL",
    )
    .bind(tenant)
    .bind(user)
    .fetch_all(tx.conn())
    .await?;
    rows.iter()
        .map(|row| {
            Ok((
                row.try_get("address")?,
                row.try_get("primary")?,
                jiff::Timestamp::from_second(row.try_get("at")?).unwrap_or(jiff::Timestamp::MIN),
            ))
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(Error::from)
}

/// The mask a delivery stores instead of the number: `+1•••••1234` (R45).
pub fn mask(address: &str) -> String {
    let digits: Vec<char> = address.chars().filter(char::is_ascii_digit).collect();
    let tail: String = digits.iter().rev().take(4).rev().collect();
    let head: String = address.chars().take(2).collect();
    format!("{head}•••••{tail}")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn pending(code: &str, attempts: i32, ttl: i64) -> Pending {
        let id = Uuid::now_v7();
        Pending {
            id,
            code_hash: hash(id, code),
            attempts,
            status: "PENDING".into(),
            expires_at: jiff::Timestamp::now() + std::time::Duration::from_secs(ttl.unsigned_abs()),
        }
    }

    /// R16: the code is six digits, only its hash is stored, and the answer never shows it.
    #[test]
    fn code_is_hashed_and_never_logged() {
        let code = generate_code().unwrap();
        assert_eq!(code.expose().len(), CODE_DIGITS);
        assert!(code.expose().bytes().all(|b| b.is_ascii_digit()));
        assert!(
            !format!("{code:?}").contains(code.expose()),
            "a Secret has no readable Debug"
        );
        let id = Uuid::now_v7();
        assert_ne!(
            hash(id, "123456"),
            hash(Uuid::now_v7(), "123456"),
            "the id salts the hash"
        );
        assert_ne!(&hash(id, "123456")[..], "123456".as_bytes());
    }

    /// R16: five wrong codes end it, a right one verifies, an old one expires.
    #[test]
    fn five_wrong_codes_end_the_verification() {
        let now = jiff::Timestamp::now();
        let mut p = pending("123456", 0, 600);
        assert_eq!(check(&p, "123456", now), Verdict::Verified);
        for expected in [4, 3, 2, 1] {
            assert_eq!(check(&p, "000000", now), Verdict::Wrong(expected));
            p.attempts += 1;
        }
        assert_eq!(check(&p, "000000", now), Verdict::Exhausted);
        p.attempts += 1;
        assert_eq!(
            check(&p, "123456", now),
            Verdict::Closed,
            "a fifth wrong code closes it for the right one too"
        );
        let old = pending("123456", 0, 600);
        assert_eq!(
            check(&old, "123456", now + std::time::Duration::from_secs(601)),
            Verdict::Expired
        );
        let mut done = pending("123456", 0, 600);
        done.status = "VERIFIED".into();
        assert_eq!(check(&done, "123456", now), Verdict::Closed);
    }

    /// R17: the primary verified number, else the newest verified.
    #[test]
    fn the_primary_then_the_newest_is_picked() {
        let at = |s| jiff::Timestamp::from_second(s).unwrap();
        let a = ("+15550000001".to_owned(), false, at(10));
        let b = ("+15550000002".to_owned(), false, at(20));
        let c = ("+15550000003".to_owned(), true, at(5));
        assert_eq!(pick(&[a.clone(), b.clone()]), Some("+15550000002"));
        assert_eq!(pick(&[a, b, c]), Some("+15550000003"));
        assert_eq!(pick(&[]), None);
    }

    /// R45: the log keeps the last four digits only.
    #[test]
    fn the_mask_keeps_four_digits() {
        let masked = mask("+15551234567");
        assert_eq!(masked, "+1•••••4567");
        assert!(!masked.contains("555123"));
    }
}
