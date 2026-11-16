#![allow(clippy::unwrap_used)]

use super::*;

const A: [u8; 32] = [1; 32];
const B: [u8; 32] = [2; 32];

/// R17: every refusal names a position, never a value.
#[test]
fn a_ring_refuses_what_annex_c_refuses() {
    assert!(FieldKeys::new(A, vec![B]).is_ok());
    assert_eq!(FieldKeys::new(A, vec![A]).unwrap_err(), KeyRingError::EqualsCurrent(1));
    assert_eq!(FieldKeys::new(A, vec![B, B]).unwrap_err(), KeyRingError::Duplicate(2));
    let many = (3..8).map(|n| [n; 32]).collect();
    assert_eq!(FieldKeys::new(A, many).unwrap_err(), KeyRingError::TooMany);
}

#[test]
fn previous_keys_parse_comma_separated_base64() {
    use base64::Engine as _;
    let encode = |key: &[u8]| base64::engine::general_purpose::STANDARD.encode(key);
    assert_eq!(parse_previous("").unwrap(), Vec::<[u8; 32]>::new());
    assert_eq!(parse_previous("  ").unwrap(), Vec::<[u8; 32]>::new());
    let two = format!("{},{}", encode(&A), encode(&B));
    assert_eq!(parse_previous(&two).unwrap(), vec![A, B]);
    let short = format!("{},{}", encode(&A), encode(&[1; 31]));
    assert_eq!(parse_previous(&short).unwrap_err(), KeyRingError::Malformed(2));
    assert_eq!(parse_previous("not base64").unwrap_err(), KeyRingError::Malformed(1));
}

/// R5, R17.
#[test]
fn debug_and_errors_hold_no_sentinel() {
    let ring = FieldKeys::new([0x5a; 32], vec![[0xa5; 32]]).unwrap();
    let text = format!("{ring:?}");
    assert!(
        !text.contains("5a, 5a") && !text.contains("90, 90") && !text.contains("5a5a5a5a5a5a5a5a5a"),
        "{text}"
    );
    assert!(text.contains(&ring.current().to_string()));
    for error in [
        KeyRingError::Malformed(1),
        KeyRingError::Duplicate(2),
        KeyRingError::EqualsCurrent(3),
    ] {
        assert!(error.to_string().starts_with("KELTA_ENCRYPTION_KEY_PREVIOUS entry"));
    }
}

#[test]
fn a_key_id_reads_back_from_its_text() {
    let id = KeyId::of(&A);
    assert_eq!(KeyId::parse(&id.to_string()), Some(id));
    assert_eq!(KeyId::parse("xyz"), None);
    assert_eq!(KeyId::parse("ABCDEFABCDEFABCD"), None);
}
