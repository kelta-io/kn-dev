//! Standard Webhooks v1 (spec p3/14 C8): the three headers' grammar and the HMAC-SHA256
//! comparison. Pure: the caller hands it the header values as received, the clock and the key.
//!
//! The key is only ever borrowed here: [`verify`] takes it from the vault's capability
//! (`core_vault::capabilities`), which owns and zeroizes it, and returns only whether some `v1`
//! entry matched. Every `v1` entry is compared in full and in constant time, and the loop over
//! the entries never stops early.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hmac::{KeyInit, Mac};
use subtle::{Choice, ConstantTimeEq};

/// `webhook-id`.
pub const ID: &str = "webhook-id";
/// `webhook-timestamp`.
pub const TIMESTAMP: &str = "webhook-timestamp";
/// `webhook-signature`.
pub const SIGNATURE: &str = "webhook-signature";

/// The most entries `webhook-signature` may list.
pub const MAX_ENTRIES: usize = 16;
/// The longest `webhook-id`.
pub const MAX_ID: usize = 256;
/// The most digits of `webhook-timestamp`.
pub const MAX_TIMESTAMP_DIGITS: usize = 12;
/// The length of a `v1` signature: an HMAC-SHA256 tag.
pub const TAG: usize = 32;

type HmacSha256 = hmac::Hmac<sha2::Sha256>;

/// The headers of a delivery that passed C8 (a): its id, its timestamp (Unix seconds) and its
/// `v1` entries, each 32 bytes. None of it is secret, so it may be printed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivery {
    /// `webhook-id`, as received.
    pub id: String,
    /// `webhook-timestamp`, as received.
    pub timestamp: String,
    /// Its value.
    pub seconds: i64,
    /// The decoded `v1` entries; entries of other versions are left out.
    pub v1: Vec<[u8; TAG]>,
}

/// Why the headers fail C8 (a): for the receiver's counter and tests only. Every reason answers
/// the same `401`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Malformed {
    /// A header missing or present more than once.
    Count(&'static str),
    /// A header that is not visible ASCII.
    NotText(&'static str),
    /// `webhook-id` outside `^[A-Za-z0-9_-]{1,256}$`.
    Id,
    /// `webhook-timestamp` outside `^[0-9]{1,12}$`.
    Timestamp,
    /// The timestamp is further from now than the tolerance.
    Stale,
    /// `webhook-signature` empty, over 16 entries, or an entry outside `<version>,<base64>`.
    List,
    /// A `v1` entry that is not strict standard base64 of exactly 32 bytes.
    V1,
}

/// The values of one header, as the request carried them.
pub type Values<'a> = &'a [&'a [u8]];

fn one<'a>(name: &'static str, values: Values<'a>) -> Result<&'a str, Malformed> {
    let [value] = values else {
        return Err(Malformed::Count(name));
    };
    let text = std::str::from_utf8(value).map_err(|_| Malformed::NotText(name))?;
    if !text.bytes().all(|b| (0x20..0x7f).contains(&b) || b == b'\t') {
        return Err(Malformed::NotText(name));
    }
    Ok(text.trim_matches([' ', '\t']))
}

fn id_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn version_char(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

fn base64_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'='
}

/// C8 (a): parses the three headers, each present exactly once, and checks the timestamp against
/// `now` (Unix seconds) and `tolerance` (seconds) with checked arithmetic. A repeated header and
/// a comma-joined one fail alike: a joined id or timestamp leaves its grammar, and a joined
/// signature list holds an entry with a second comma.
pub fn parse(
    ids: Values<'_>,
    timestamps: Values<'_>,
    signatures: Values<'_>,
    now: i64,
    tolerance: u64,
) -> Result<Delivery, Malformed> {
    let id = one(ID, ids)?;
    if id.is_empty() || id.len() > MAX_ID || !id.bytes().all(id_char) {
        return Err(Malformed::Id);
    }
    let timestamp = one(TIMESTAMP, timestamps)?;
    if timestamp.is_empty() || timestamp.len() > MAX_TIMESTAMP_DIGITS || !timestamp.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(Malformed::Timestamp);
    }
    let seconds: i64 = timestamp.parse().map_err(|_| Malformed::Timestamp)?;
    let tolerance = i64::try_from(tolerance).map_err(|_| Malformed::Stale)?;
    let skew = now
        .checked_sub(seconds)
        .and_then(i64::checked_abs)
        .ok_or(Malformed::Stale)?;
    if skew > tolerance {
        return Err(Malformed::Stale);
    }
    let list = one(SIGNATURE, signatures)?;
    let entries: Vec<&str> = list.split(' ').collect();
    if list.is_empty() || entries.len() > MAX_ENTRIES {
        return Err(Malformed::List);
    }
    let mut v1 = Vec::new();
    for entry in entries {
        let Some((version, value)) = entry.split_once(',') else {
            return Err(Malformed::List);
        };
        if version.is_empty()
            || value.is_empty()
            || !version.bytes().all(version_char)
            || !value.bytes().all(base64_char)
        {
            return Err(Malformed::List);
        }
        if version != "v1" {
            continue;
        }
        let decoded = STANDARD.decode(value).map_err(|_| Malformed::V1)?;
        let tag: [u8; TAG] = decoded.try_into().map_err(|_| Malformed::V1)?;
        v1.push(tag);
    }
    Ok(Delivery {
        id: id.to_owned(),
        timestamp: timestamp.to_owned(),
        seconds,
        v1,
    })
}

/// The HMAC-SHA256 tag under `key` of `<webhook-id>.<webhook-timestamp>.<body>`, the octets as
/// received. The MAC state is zeroized when dropped (`hmac`'s `zeroize` feature).
fn tag(key: &[u8], delivery: &Delivery, body: &[u8]) -> Option<[u8; TAG]> {
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(key).ok()?;
    mac.update(delivery.id.as_bytes());
    mac.update(b".");
    mac.update(delivery.timestamp.as_bytes());
    mac.update(b".");
    mac.update(body);
    Some(mac.finalize().into_bytes().into())
}

/// Whether one of `candidates` equals `expected`: every candidate compared in full, in constant
/// time, with no early exit.
fn matches(expected: &[u8; TAG], candidates: &[[u8; TAG]]) -> bool {
    let mut found = Choice::from(0);
    for candidate in candidates {
        found |= expected.ct_eq(candidate);
    }
    bool::from(found)
}

/// C8 (d): whether some `v1` entry of `delivery` is the tag of the delivery under `key`. The
/// caller owns the key and zeroizes it; nothing of it is kept or returned.
pub fn verify(key: &[u8], delivery: &Delivery, body: &[u8]) -> bool {
    match tag(key, delivery, body) {
        Some(expected) => matches(&expected, &delivery.v1),
        None => false,
    }
}

/// The `webhook-signature` value a sender with `key` sends for `delivery` and `body` (one `v1`
/// entry): for tests and the docs' examples.
#[cfg(any(test, feature = "testing"))]
pub fn sign(key: &[u8], id: &str, timestamp: &str, body: &[u8]) -> String {
    let delivery = Delivery {
        id: id.to_owned(),
        timestamp: timestamp.to_owned(),
        seconds: 0,
        v1: Vec::new(),
    };
    match tag(key, &delivery, body) {
        Some(tag) => format!("v1,{}", STANDARD.encode(tag)),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    /// The Standard Webhooks specification's published example.
    const SECRET: &str = "MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
    const MSG_ID: &str = "msg_p5jXN8AQM9LWM0D4loKWxJek";
    const MSG_TS: &str = "1614265330";
    const PAYLOAD: &[u8] = br#"{"test": 2432232314}"#;
    const EXPECTED: &str = "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE=";
    const NOW: i64 = 1_614_265_330;

    fn key() -> Vec<u8> {
        STANDARD.decode(SECRET).unwrap()
    }

    fn parsed(signature: &str) -> Result<Delivery, Malformed> {
        parse(
            &[MSG_ID.as_bytes()],
            &[MSG_TS.as_bytes()],
            &[signature.as_bytes()],
            NOW,
            300,
        )
    }

    #[test]
    fn standard_webhooks_vectors() {
        assert_eq!(sign(&key(), MSG_ID, MSG_TS, PAYLOAD), EXPECTED);
        let delivery = parsed(EXPECTED).unwrap();
        assert!(verify(&key(), &delivery, PAYLOAD));
        // One octet of the body, the id or the timestamp changed: refused.
        assert!(!verify(&key(), &delivery, br#"{"test": 2432232315}"#));
        let mut other = delivery.clone();
        other.id = "msg_p5jXN8AQM9LWM0D4loKWxJel".into();
        assert!(!verify(&key(), &other, PAYLOAD));
        let mut other = delivery.clone();
        other.timestamp = "1614265331".into();
        assert!(!verify(&key(), &other, PAYLOAD));
        // Another key: refused.
        let mut wrong = key();
        wrong[0] ^= 1;
        assert!(!verify(&wrong, &delivery, PAYLOAD));
        // Several entries (a sender rotating its secret): any one matching verifies.
        let rotated = format!("v1,{} {EXPECTED}", STANDARD.encode([7u8; 32]));
        assert!(verify(&key(), &parsed(&rotated).unwrap(), PAYLOAD));
    }

    #[test]
    fn compares_in_constant_time() {
        let expected = [9u8; TAG];
        let mut last = expected;
        last[TAG - 1] ^= 0x80;
        let mut first = expected;
        first[0] ^= 1;
        assert!(!matches(&expected, &[first]));
        assert!(!matches(&expected, &[last]));
        assert!(matches(&expected, &[first, last, expected]));
        assert!(matches(&expected, &[expected, first]));
        assert!(!matches(&expected, &[]));
        // The comparison is subtle's, over every candidate, without a branch that ends the loop
        // or a variable-time equality on the tags.
        let source = include_str!("signature.rs");
        let body = source
            .split("fn matches(")
            .nth(1)
            .and_then(|rest| rest.split("\n}\n").next())
            .unwrap();
        assert!(body.contains(".ct_eq(candidate)"), "{body}");
        for early in ["return", "break", "==", ".any(", ".find(", ".position("] {
            assert!(!body.contains(early), "`{early}` in matches: {body}");
        }
        let verify_body = source
            .split("pub fn verify(")
            .nth(1)
            .and_then(|rest| rest.split("\n}\n").next())
            .unwrap();
        assert!(!verify_body.contains("=="), "{verify_body}");
    }

    #[test]
    fn ignores_other_versions() {
        let other = format!("v1a,{} v2,{}", STANDARD.encode([1u8; 64]), STANDARD.encode([2u8; 5]));
        let delivery = parsed(&other).unwrap();
        assert!(delivery.v1.is_empty());
        assert!(!verify(&key(), &delivery, PAYLOAD));
        let mixed = format!("{other} {EXPECTED}");
        let delivery = parsed(&mixed).unwrap();
        assert_eq!(delivery.v1.len(), 1);
        assert!(verify(&key(), &delivery, PAYLOAD));
    }

    #[test]
    fn refuses_malformed_headers() {
        let id = MSG_ID.as_bytes();
        let ts = MSG_TS.as_bytes();
        let sig = EXPECTED.as_bytes();
        let at = |ids: &[&[u8]], tss: &[&[u8]], sigs: &[&[u8]]| parse(ids, tss, sigs, NOW, 300).unwrap_err();
        // A missing or repeated header.
        assert_eq!(at(&[], &[ts], &[sig]), Malformed::Count(ID));
        assert_eq!(at(&[id, id], &[ts], &[sig]), Malformed::Count(ID));
        assert_eq!(at(&[id], &[ts, ts], &[sig]), Malformed::Count(TIMESTAMP));
        assert_eq!(at(&[id], &[ts], &[sig, sig]), Malformed::Count(SIGNATURE));
        // A comma-joined header.
        let joined_id = format!("{MSG_ID}, {MSG_ID}");
        assert_eq!(at(&[joined_id.as_bytes()], &[ts], &[sig]), Malformed::Id);
        let joined_ts = format!("{MSG_TS}, {MSG_TS}");
        assert_eq!(at(&[id], &[joined_ts.as_bytes()], &[sig]), Malformed::Timestamp);
        let joined_sig = format!("{EXPECTED}, {EXPECTED}");
        assert_eq!(at(&[id], &[ts], &[joined_sig.as_bytes()]), Malformed::List);
        // An id outside its grammar.
        for bad in ["", "msg.1", "msg 1", "msg/1", &"a".repeat(257)] {
            assert_eq!(at(&[bad.as_bytes()], &[ts], &[sig]), Malformed::Id, "{bad:?}");
        }
        assert!(parse(&["a".repeat(256).as_bytes()], &[ts], &[sig], NOW, 300).is_ok());
        assert_eq!(at(&[b"msg\xff"], &[ts], &[sig]), Malformed::NotText(ID));
        // A timestamp with a sign, a leading `+`, 13 digits, or past i64.
        for bad in [
            "-1614265330",
            "+1614265330",
            "1614265330000",
            "",
            "16142653.0",
            "9223372036854775808",
        ] {
            assert_eq!(at(&[id], &[bad.as_bytes()], &[sig]), Malformed::Timestamp, "{bad:?}");
        }
        // Outside the tolerance either way, and the edges inside it.
        let stale = |seconds: i64| parse(&[id], &[seconds.to_string().as_bytes()], &[sig], NOW, 300).err();
        assert_eq!(stale(NOW - 301), Some(Malformed::Stale));
        assert_eq!(stale(NOW + 301), Some(Malformed::Stale));
        assert_eq!(stale(NOW - 300), None);
        assert_eq!(stale(NOW + 300), None);
        assert_eq!(
            parse(&[id], &[b"999999999999"], &[sig], i64::MIN, 300).unwrap_err(),
            Malformed::Stale
        );
        // A v1 entry that is not 32 bytes, or not strict base64.
        for bad in [
            format!("v1,{}", STANDARD.encode([1u8; 31])),
            format!("v1,{}", STANDARD.encode([1u8; 33])),
            "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE".to_owned(),
            "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OF=".to_owned(),
        ] {
            assert_eq!(at(&[id], &[ts], &[bad.as_bytes()]), Malformed::V1, "{bad}");
        }
        // 17 entries, an empty list, an empty entry, an entry without its version.
        let seventeen = vec![EXPECTED; 17].join(" ");
        assert_eq!(at(&[id], &[ts], &[seventeen.as_bytes()]), Malformed::List);
        let sixteen = vec![EXPECTED; 16].join(" ");
        assert!(parse(&[id], &[ts], &[sixteen.as_bytes()], NOW, 300).is_ok());
        for bad in ["", "v1", ",abc=", "v1,", &format!("{EXPECTED}  {EXPECTED}"), "v-1,abc="] {
            assert_eq!(at(&[id], &[ts], &[bad.as_bytes()]), Malformed::List, "{bad:?}");
        }
    }
}
