//! The Phase 1 catalog against today's behavior (spec p1/03 R12, R13, R24), read from the core
//! package's own `field-types` records.

#![allow(clippy::unwrap_used)]

use proptest::prelude::*;
use serde_json::{Value, json};

use crate::{FieldTypeCatalog, FieldTypeEntry};

/// The core package's record file, as `migrate` installs it.
fn catalog() -> FieldTypeCatalog {
    #[derive(serde::Deserialize)]
    struct File {
        records: Vec<FieldTypeEntry>,
    }
    let file: File =
        serde_json::from_str(include_str!("../../../../metadata/system/records/field-types.json")).unwrap();
    FieldTypeCatalog::new(file.records).unwrap()
}

/// Coerce, then check, as the validator does.
fn accepted(key: &str, value: Value) -> bool {
    let catalog = catalog();
    let entry = catalog.get(key).unwrap();
    let config = entry.config();
    let value = entry.storage_type.coerce(&config, value);
    entry.storage_type.accepts(&config, &value)
}

fn coerced(key: &str, value: Value) -> Value {
    let catalog = catalog();
    let entry = catalog.get(key).unwrap();
    entry.storage_type.coerce(&entry.config(), value)
}

/// Q5: the basic types, exactly.
#[test]
fn phase_one_entries_are_the_basic_types() {
    let catalog = catalog();
    let keys: Vec<&str> = catalog.entries().map(|e| e.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "BOOLEAN",
            "DATE",
            "DATETIME",
            "DOUBLE",
            "INTEGER",
            "JSON",
            "LONG",
            "LOOKUP",
            "MASTER_DETAIL",
            "STRING",
            "TEXT"
        ]
    );
}

/// R24: aliases resolve as today's field API does; no lowercase `integer`, `long` or `double`.
#[test]
fn aliases_resolve_like_reference() {
    let catalog = catalog();
    let resolve = |input: &str| catalog.resolve(input).map(|e| e.key.as_str());
    for (input, key) in [
        ("number", "DOUBLE"),
        ("object", "JSON"),
        ("array", "JSON"),
        ("json", "JSON"),
        ("reference", "MASTER_DETAIL"),
        ("master_detail", "MASTER_DETAIL"),
        ("lookup", "LOOKUP"),
        ("string", "STRING"),
        ("text", "TEXT"),
        ("boolean", "BOOLEAN"),
        ("date", "DATE"),
        ("datetime", "DATETIME"),
        ("INTEGER", "INTEGER"),
        ("LONG", "LONG"),
        ("DOUBLE", "DOUBLE"),
    ] {
        assert_eq!(resolve(input), Some(key), "{input}");
    }
    for input in ["integer", "long", "double", "REFERENCE", "picklist", "EMAIL", ""] {
        assert_eq!(resolve(input), None, "{input} is not accepted in Phase 1");
    }
}

/// R13: coercions as `TypeCoercionService` does them.
#[test]
fn coercions_match_reference() {
    assert_eq!(coerced("INTEGER", json!("42")), json!(42));
    assert_eq!(coerced("INTEGER", json!("10.0")), json!(10));
    assert_eq!(coerced("INTEGER", json!(7.0)), json!(7));
    assert_eq!(coerced("INTEGER", json!("7.5")), json!("7.5"));
    assert_eq!(
        coerced("LONG", json!("9007199254740993")),
        json!(9_007_199_254_740_993_i64)
    );
    assert_eq!(coerced("DOUBLE", json!("2.5")), json!(2.5));
    assert_eq!(coerced("DOUBLE", json!(" 1e3 ")), json!(1000.0));
    assert_eq!(coerced("DOUBLE", json!("x")), json!("x"));
    assert_eq!(coerced("BOOLEAN", json!(" TRUE ")), json!(true));
    assert_eq!(coerced("BOOLEAN", json!("False")), json!(false));
    assert_eq!(coerced("BOOLEAN", json!("yes")), json!("yes"));
    assert_eq!(coerced("DATE", json!("2026-07-12")), json!("2026-07-12"));
    assert_eq!(coerced("DATE", json!("2026-07-12T00:00:00.000Z")), json!("2026-07-12"));
    assert_eq!(
        coerced("DATETIME", json!("2026-07-12T10:15:00Z")),
        json!("2026-07-12T10:15:00Z")
    );
    assert_eq!(
        coerced("DATETIME", json!("2026-07-12T10:15:00")),
        json!("2026-07-12T10:15:00Z")
    );
    assert_eq!(
        coerced("DATETIME", json!("2026-07-12T12:15:00+02:00")),
        json!("2026-07-12T10:15:00Z")
    );
    assert_eq!(coerced("DATETIME", json!("2026-07-12")), json!("2026-07-12T00:00:00Z"));
    assert_eq!(coerced("DATETIME", json!("soon")), json!("soon"));
    assert_eq!(coerced("STRING", json!(12)), json!(12), "STRING is never coerced");
}

/// R12: accepted values per basic type, fixed cases.
#[test]
fn accepted_values_fixed_cases() {
    for (key, good, bad) in [
        ("STRING", json!("a"), json!(1)),
        ("TEXT", json!("long"), json!(true)),
        ("INTEGER", json!(2_147_483_647), json!(2_147_483_648_i64)),
        ("LONG", json!(2_147_483_648_i64), json!(1.5)),
        ("DOUBLE", json!(1.5), json!("x")),
        ("BOOLEAN", json!(false), json!(0)),
        ("DATE", json!("2026-02-28"), json!("2026-02-30")),
        ("DATETIME", json!("2026-02-28T10:00:00Z"), json!("noon")),
        ("JSON", json!({"a": [1]}), Value::Null),
        ("LOOKUP", json!("0190b4f0-0000-7000-8000-000000000001"), json!(5)),
        ("MASTER_DETAIL", json!("any string id"), json!({"id": "x"})),
    ] {
        assert!(accepted(key, good.clone()), "{key} accepts {good}");
        assert!(!accepted(key, bad.clone()), "{key} refuses {bad}");
    }
    for value in [json!([1, 2]), json!("s"), json!(3), json!(true)] {
        assert!(accepted("JSON", value.clone()), "JSON accepts {value}");
    }
}

proptest! {
    /// R12: every 32-bit integer is an INTEGER and a LONG; anything wider is only a LONG.
    #[test]
    fn accepted_values_per_basic_type(i in any::<i64>(), s in ".*", b in any::<bool>(), f in -1.0e12_f64..1.0e12) {
        let fits = i32::try_from(i).is_ok();
        prop_assert_eq!(accepted("INTEGER", json!(i)), fits);
        prop_assert!(accepted("LONG", json!(i)));
        prop_assert!(accepted("DOUBLE", json!(f)));
        prop_assert!(accepted("STRING", json!(s.clone())));
        prop_assert!(accepted("TEXT", json!(s.clone())));
        prop_assert!(accepted("JSON", json!(s.clone())));
        prop_assert!(accepted("BOOLEAN", json!(b)));
        prop_assert!(!accepted("BOOLEAN", json!(i)));
        prop_assert!(!accepted("STRING", json!(i)));
        prop_assert_eq!(accepted("INTEGER", json!(i.to_string())), fits, "numeric strings coerce");
    }
}
