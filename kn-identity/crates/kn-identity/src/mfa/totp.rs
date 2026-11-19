//! TOTP (RFC 6238 over RFC 4226): SHA-1, 6 digits, 30-second steps (kn-dev spec p5/05 C10: not
//! settings, every authenticator app supports only these reliably), the skew window and the
//! replay rule of C7, and the seed's base32 text (RFC 4648, no padding).

use aws_lc_rs::hmac;
use kn_config::Secret;

/// The step length, seconds.
pub const PERIOD: i64 = 30;
/// The code's digits.
pub const DIGITS: u32 = 6;
/// The seed's length: 160 bits (RFC 4226 §4).
pub const SEED_BYTES: usize = 20;

/// The step of Unix time `unix` (seconds).
pub fn step_of(unix: i64) -> i64 {
    unix.div_euclid(PERIOD)
}

/// HOTP of `seed` at counter `step` (RFC 4226 §5.3), as its 6 digits.
fn hotp(seed: &[u8], step: i64) -> [u8; DIGITS as usize] {
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, seed);
    let counter = u64::try_from(step).unwrap_or(0).to_be_bytes();
    let tag = hmac::sign(&key, &counter);
    let mac = tag.as_ref();
    let offset = usize::from(mac[mac.len() - 1] & 0x0f);
    let binary = (u32::from(mac[offset] & 0x7f) << 24)
        | (u32::from(mac[offset + 1]) << 16)
        | (u32::from(mac[offset + 2]) << 8)
        | u32::from(mac[offset + 3]);
    let mut value = binary % 10_u32.pow(DIGITS);
    let mut out = [b'0'; DIGITS as usize];
    for slot in out.iter_mut().rev() {
        // The remainder is below 10: the cast is exact.
        *slot = b'0' + u8::try_from(value % 10).unwrap_or(0);
        value /= 10;
    }
    out
}

/// The outcome of one code check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Accepted at this step: the factor's new `last_step`.
    Accepted(i64),
    /// The code matched only steps at or before `last_step` (C7: replayed).
    Replayed,
    /// No step of the window matched, or the code is not 6 ASCII digits.
    Wrong,
}

/// Checks `code` against `seed` at Unix time `unix` with `skew` steps either side (C7 step 2).
/// Every step of the window is compared in constant time, whatever matched first. Of the steps
/// that match, the greatest `t > last_step` is accepted; when every match is `<= last_step` the
/// code is replayed. `last_step` is `None` for an enrolment (no step spent yet).
pub fn check(seed: &Secret<Vec<u8>>, code: &str, unix: i64, skew: i64, last_step: Option<i64>) -> Verdict {
    let bytes = code.as_bytes();
    if bytes.len() != DIGITS as usize || !bytes.iter().all(u8::is_ascii_digit) {
        return Verdict::Wrong;
    }
    let now = step_of(unix);
    let mut accepted: Option<i64> = None;
    let mut matched = false;
    for step in (now - skew)..=(now + skew) {
        let expected = hotp(seed.expose(), step);
        if crate::util::ct_eq(&expected, bytes) {
            matched = true;
            if last_step.is_none_or(|last| step > last) {
                accepted = Some(accepted.map_or(step, |a| a.max(step)));
            }
        }
    }
    match (accepted, matched) {
        (Some(step), _) => Verdict::Accepted(step),
        (None, true) => Verdict::Replayed,
        (None, false) => Verdict::Wrong,
    }
}

/// The current code of `seed` at `unix` (tests and the acceptance harness's authenticator only).
#[cfg(test)]
pub fn code_at(seed: &[u8], unix: i64) -> String {
    String::from_utf8_lossy(&hotp(seed, step_of(unix))).into_owned()
}

/// The code of `seed` at `step` (tests).
#[cfg(test)]
pub fn code_of_step(seed: &[u8], step: i64) -> String {
    String::from_utf8_lossy(&hotp(seed, step)).into_owned()
}

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// RFC 4648 base32 without padding: the seed's text in `#mfa-secret` and the `otpauth` URI.
pub fn base32(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(5) * 8);
    let mut buffer: u32 = 0;
    let mut bits = 0_u32;
    for &byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(BASE32[((buffer >> bits) & 0x1f) as usize]));
        }
    }
    if bits > 0 {
        out.push(char::from(BASE32[((buffer << (5 - bits)) & 0x1f) as usize]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const RFC_SEED: &[u8] = b"12345678901234567890";

    /// RFC 6238 Appendix B, the SHA-1 rows, cut to 6 digits (the RFC prints 8).
    #[test]
    fn rfc6238_vectors() {
        for (unix, eight) in [
            (59, "94287082"),
            (1_111_111_109, "07081804"),
            (1_111_111_111, "14050471"),
            (1_234_567_890, "89005924"),
            (2_000_000_000, "69279037"),
            (20_000_000_000, "65353130"),
        ] {
            assert_eq!(code_at(RFC_SEED, unix), eight[2..], "at {unix}");
        }
        // RFC 4226 Appendix D: HOTP counters 0 and 9.
        assert_eq!(code_of_step(RFC_SEED, 0), "755224");
        assert_eq!(code_of_step(RFC_SEED, 9), "520489");
    }

    #[test]
    fn skew_is_the_setting() {
        let seed = Secret::new(RFC_SEED.to_vec());
        let unix = 1_234_567_890;
        let now = step_of(unix);
        let previous = code_of_step(RFC_SEED, now - 1);
        let next = code_of_step(RFC_SEED, now + 1);
        assert_eq!(check(&seed, &previous, unix, 1, None), Verdict::Accepted(now - 1));
        assert_eq!(check(&seed, &next, unix, 1, None), Verdict::Accepted(now + 1));
        assert_eq!(check(&seed, &previous, unix, 0, None), Verdict::Wrong);
        assert_eq!(
            check(&seed, &code_of_step(RFC_SEED, now - 2), unix, 1, None),
            Verdict::Wrong
        );
        assert_eq!(check(&seed, "12345", unix, 1, None), Verdict::Wrong);
        assert_eq!(check(&seed, "12345a", unix, 1, None), Verdict::Wrong);
        assert_eq!(check(&seed, "１２３４５６", unix, 1, None), Verdict::Wrong);
    }

    #[test]
    fn an_older_step_after_a_newer_one_is_replayed() {
        let seed = Secret::new(RFC_SEED.to_vec());
        let unix = 1_234_567_890;
        let now = step_of(unix);
        let current = code_of_step(RFC_SEED, now);
        assert_eq!(check(&seed, &current, unix, 1, Some(now - 5)), Verdict::Accepted(now));
        // The same code again, and the previous step's code after the current one.
        assert_eq!(check(&seed, &current, unix, 1, Some(now)), Verdict::Replayed);
        assert_eq!(
            check(&seed, &code_of_step(RFC_SEED, now - 1), unix, 1, Some(now)),
            Verdict::Replayed
        );
    }

    #[test]
    fn the_greatest_unspent_step_is_accepted() {
        // A seed and time where two steps of the window share a code would be a fixture search;
        // the rule is the same with distinct codes: the step accepted is the one that matched,
        // and only when it is after `last_step`.
        let seed = Secret::new(RFC_SEED.to_vec());
        let unix = 2_000_000_000;
        let now = step_of(unix);
        let next = code_of_step(RFC_SEED, now + 1);
        assert_eq!(check(&seed, &next, unix, 1, Some(now)), Verdict::Accepted(now + 1));
        assert_eq!(check(&seed, &next, unix, 1, Some(now + 1)), Verdict::Replayed);
        // Every step of the window is compared: a match at `now - 1` and `now + 1` with the same
        // digits accepts `now + 1`, the greater.
        let mut found = None;
        for offset in 0..200_000_i64 {
            let base = 1_000 + offset;
            if code_of_step(RFC_SEED, base - 1) == code_of_step(RFC_SEED, base + 1) {
                found = Some(base);
                break;
            }
        }
        if let Some(base) = found {
            let code = code_of_step(RFC_SEED, base - 1);
            assert_eq!(check(&seed, &code, base * PERIOD, 1, None), Verdict::Accepted(base + 1));
            assert_eq!(
                check(&seed, &code, base * PERIOD, 1, Some(base)),
                Verdict::Accepted(base + 1)
            );
        }
    }

    #[test]
    fn base32_is_rfc4648_without_padding() {
        assert_eq!(base32(b""), "");
        assert_eq!(base32(b"f"), "MY");
        assert_eq!(base32(b"foobar"), "MZXW6YTBOI");
        assert_eq!(base32(&[0_u8; SEED_BYTES]).len(), 32);
    }
}
