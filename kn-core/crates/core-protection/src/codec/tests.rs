#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

/// The codec column of Annex A, each value both ways.
#[test]
fn vectors() {
    let cases = [
        (StorageTag::String, json!("+31 6"), b"+31 6".to_vec()),
        (StorageTag::String, json!(""), Vec::new()),
        (StorageTag::Text, json!("Zoë"), "Zoë".as_bytes().to_vec()),
        (
            StorageTag::Integer,
            json!(-42),
            vec![255, 255, 255, 255, 255, 255, 255, 214],
        ),
        (StorageTag::Integer, json!(i64::MAX), i64::MAX.to_be_bytes().to_vec()),
        (StorageTag::Float, json!(1.5), 1.5_f64.to_be_bytes().to_vec()),
        (StorageTag::Boolean, json!(true), vec![1]),
        (StorageTag::Boolean, json!(false), vec![0]),
        (
            StorageTag::Decimal,
            json!("12345678901234567890.12"),
            b"12345678901234567890.12".to_vec(),
        ),
        (StorageTag::Date, json!("2026-11-06"), b"2026-11-06".to_vec()),
        (
            StorageTag::Datetime,
            json!("2026-11-06T12:34:56.789Z"),
            b"2026-11-06T12:34:56.789Z".to_vec(),
        ),
        (StorageTag::Json, json!({"a": 1}), br#"{"a":1}"#.to_vec()),
        (StorageTag::Json, json!(null), b"null".to_vec()),
    ];
    for (tag, value, bytes) in cases {
        assert_eq!(encode(tag, &value).unwrap(), bytes, "{tag:?}");
        assert_eq!(decode(tag, &bytes).unwrap(), value, "{tag:?}");
    }
}

/// R2: a datetime keeps microseconds, as `timestamptz` does.
#[test]
fn a_datetime_is_rounded_to_microseconds() {
    let bytes = encode(StorageTag::Datetime, &json!("2026-11-06T12:34:56.1234567Z")).unwrap();
    assert_eq!(bytes, b"2026-11-06T12:34:56.123457Z");
}

/// Annex A: a decode that does not consume exactly the payload is a failure.
#[test]
fn refuses_wrong_length_and_trailing_bytes() {
    for (tag, bytes) in [
        (StorageTag::Integer, vec![0_u8; 7]),
        (StorageTag::Integer, vec![0_u8; 9]),
        (StorageTag::Float, vec![0_u8; 4]),
        (StorageTag::Float, f64::NAN.to_be_bytes().to_vec()),
        (StorageTag::Float, f64::INFINITY.to_be_bytes().to_vec()),
        (StorageTag::Boolean, vec![]),
        (StorageTag::Boolean, vec![2]),
        (StorageTag::Boolean, vec![1, 0]),
        (StorageTag::String, vec![0xff]),
        (StorageTag::Decimal, vec![]),
        (StorageTag::Date, vec![0xc3, 0xa9]),
        (StorageTag::Json, b"{} x".to_vec()),
        (StorageTag::Json, vec![]),
    ] {
        assert_eq!(decode(tag, &bytes), None, "{tag:?} {bytes:?}");
    }
}

#[test]
fn a_value_of_the_wrong_form_does_not_encode() {
    for (tag, value) in [
        (StorageTag::String, json!(1)),
        (StorageTag::Integer, json!("1")),
        (StorageTag::Float, json!("1.5")),
        (StorageTag::Boolean, json!(1)),
        (StorageTag::Decimal, json!(true)),
        (StorageTag::Datetime, json!(1)),
    ] {
        assert_eq!(encode(tag, &value), Err(SealFailure::Value), "{tag:?}");
    }
}

#[test]
fn refused_storages_have_no_tag() {
    for storage in [
        StorageType::Uuid,
        StorageType::Reference,
        StorageType::Vector,
        StorageType::Bytes,
    ] {
        assert_eq!(StorageTag::of(storage), None);
    }
}

/// Spec p10/03 R38: a money value is one envelope's plaintext: the wire object, no more.
#[test]
fn a_money_value_is_one_sealed_object() {
    assert_eq!(StorageTag::of(StorageType::Money), Some(StorageTag::Money));
    let value = json!({"amount": "12.50", "currency": "USD"});
    let bytes = encode(StorageTag::Money, &value).unwrap();
    assert_eq!(decode(StorageTag::Money, &bytes), Some(value));
    for bad in [
        json!({"amount": "12.50"}),
        json!({"amount": 12.5, "currency": "USD"}),
        json!({"amount": "1", "currency": "USD", "extra": 1}),
        json!("12.50 USD"),
    ] {
        assert_eq!(encode(StorageTag::Money, &bad), Err(SealFailure::Value), "{bad}");
    }
    assert_eq!(decode(StorageTag::Money, b"[1]"), None);
}
