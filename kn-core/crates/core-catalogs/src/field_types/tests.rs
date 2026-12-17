//! The Phase 1 catalog against today's behavior (spec p1/03 R12, R13, R24), read from the core
//! package's own `field-types` records.

#![allow(clippy::unwrap_used)]

use proptest::prelude::*;
use serde_json::{Value, json};

use crate::{FieldTypeCatalog, FieldTypeEntry, StorageType};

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
    let value = entry.storage_type.unwrap().coerce(&config, value);
    entry.storage_type.unwrap().accepts(&config, &value)
}

fn coerced(key: &str, value: Value) -> Value {
    let catalog = catalog();
    let entry = catalog.get(key).unwrap();
    entry.storage_type.unwrap().coerce(&entry.config(), value)
}

/// Q5 and spec p2/05 §1: the basic types and the plain Phase 2 entries, exactly (no
/// `ENCRYPTED`, no `VECTOR`: Q1).
#[test]
fn phase_2_entries_build_a_catalog() {
    let catalog = catalog();
    let keys: Vec<&str> = catalog.entries().map(|e| e.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "ARRAY",
            "AUTO_NUMBER",
            "BOOLEAN",
            "DATE",
            "DATETIME",
            "DEFINED_VALUES",
            "DOUBLE",
            "EMAIL",
            "ENTITLEMENTS",
            "EXTERNAL_ID",
            "FORMULA",
            "GEOLOCATION",
            "INTEGER",
            "JSON",
            "LONG",
            "LOOKUP",
            "MASTER_DETAIL",
            "MONEY",
            "MULTI_PICKLIST",
            "PERCENT",
            "PHONE",
            "PICKLIST",
            "RATE",
            "RICH_TEXT",
            "ROLLUP_SUMMARY",
            "ROLLUP_SUMMARY_DATE",
            "ROLLUP_SUMMARY_DATETIME",
            "ROLLUP_SUMMARY_MONEY",
            "STRING",
            "TEXT",
            "URL",
        ]
    );
    let money = catalog.get("MONEY").unwrap();
    assert_eq!(money.column_type().as_deref(), Some("bigint"));
    assert!(
        money.companions().is_empty(),
        "the currency column is the storage type's, not a companion"
    );
    assert_eq!(
        catalog.get("PERCENT").unwrap().column_type().as_deref(),
        Some("numeric(8,4)")
    );
    assert!(catalog.get("EXTERNAL_ID").unwrap().is_unique());
    assert!(catalog.get("AUTO_NUMBER").unwrap().is_unique());
    assert!(
        catalog
            .entries()
            .filter(|e| e.key != "EXTERNAL_ID" && e.key != "AUTO_NUMBER")
            .all(|e| !e.is_unique())
    );
    assert_eq!(
        catalog.resolve("array").unwrap().key,
        "JSON",
        "lowercase array stays JSON (R9)"
    );
    for (alias, key) in [
        ("rate", "RATE"),
        ("percent", "PERCENT"),
        ("phone", "PHONE"),
        ("email", "EMAIL"),
        ("url", "URL"),
        ("rich_text", "RICH_TEXT"),
        ("external_id", "EXTERNAL_ID"),
        ("geolocation", "GEOLOCATION"),
    ] {
        assert_eq!(catalog.resolve(alias).unwrap().key, key, "{alias}");
    }
}

/// D13, C14: every entry says how search treats it.
#[test]
fn every_entry_has_search() {
    use crate::SearchMode;
    for entry in catalog().entries() {
        let expected = match entry.key.as_str() {
            "STRING" | "TEXT" | "RICH_TEXT" => SearchMode::Fulltext,
            "PHONE" | "EMAIL" | "URL" | "EXTERNAL_ID" | "PICKLIST" | "MULTI_PICKLIST" | "AUTO_NUMBER" => {
                SearchMode::Exact
            }
            _ => SearchMode::None,
        };
        assert_eq!(entry.search, Some(expected), "{}", entry.key);
    }
}

/// C1, D1: an entry's rules are its own, never merged under a field's; they hold as written.
#[test]
fn type_rules_are_not_overridden() {
    let catalog = catalog();
    let phone = catalog.get("PHONE").unwrap().type_rules();
    assert_eq!(phone.max_length, Some(40));
    let pattern = crate::field_types::compile_pattern(phone.pattern.as_deref().unwrap(), 1_000_000).unwrap();
    for ok in ["", "+1 (555) 010-0000", "555.0100 ext 12"] {
        assert!(pattern.is_match(ok).unwrap(), "{ok}");
    }
    for bad in ["call me", "555-0100!"] {
        assert!(!pattern.is_match(bad).unwrap(), "{bad}");
    }
    let email = crate::field_types::compile_pattern(
        catalog.get("EMAIL").unwrap().type_rules().pattern.as_deref().unwrap(),
        1_000_000,
    )
    .unwrap();
    assert!(email.is_match("a@b.co").unwrap());
    assert!(email.is_match("").unwrap());
    assert!(!email.is_match("not-an-email").unwrap());
    let url = crate::field_types::compile_pattern(
        catalog.get("URL").unwrap().type_rules().pattern.as_deref().unwrap(),
        1_000_000,
    )
    .unwrap();
    assert!(url.is_match("https://example.test/a").unwrap());
    assert!(!url.is_match("mailto:x").unwrap());
}

/// D16: an entry's `schema` uses spec p1/04's subset and its validator.
#[test]
fn schema_rules_use_the_settings_subset() {
    let catalog = catalog();
    let geo = catalog.get("GEOLOCATION").unwrap().schema.clone().unwrap();
    assert!(crate::json_schema::validate(&geo, &json!({"latitude": 52.1, "longitude": 4.3}), 1_000_000).is_empty());
    for bad in [
        json!({"latitude": 91, "longitude": 0}),
        json!({"latitude": 0, "longitude": -180.5}),
        json!({"lat": 1, "lng": 2}),
        json!({"latitude": 1}),
        json!({"latitude": 1, "longitude": 2, "altitude": 3}),
        json!([1, 2]),
    ] {
        assert!(!crate::json_schema::validate(&geo, &bad, 1_000_000).is_empty(), "{bad}");
    }
    let array = catalog.get("ARRAY").unwrap().schema.clone().unwrap();
    assert!(crate::json_schema::validate(&array, &json!([1, "a", {"b": null}]), 1_000_000).is_empty());
    assert!(!crate::json_schema::validate(&array, &json!({"a": 1}), 1_000_000).is_empty());
    // A keyword outside the subset, or a schema on a non-json entry, is a catalog problem.
    let mut entry = catalog.get("ARRAY").unwrap().clone();
    entry.schema = Some(json!({"type": "array", "contains": {"type": "string"}}));
    assert!(!entry.problems().is_empty());
    let mut entry = catalog.get("STRING").unwrap().clone();
    entry.schema = Some(json!({"type": "string"}));
    assert!(entry.problems().iter().any(|p| p.contains("only a json entry")));
}

/// Spec p2/05 → Catalog entry contract: storage parameters, rules and companions fit.
#[test]
fn entry_rules_fit_the_storage_type() {
    let entry = |value: Value| serde_json::from_value::<FieldTypeEntry>(value).unwrap().problems();
    assert!(
        entry(json!({"key": "CUSTOM_A", "displayName": "A", "storageType": "integer", "storageConfig": {"bits": 16}}))
            .iter()
            .any(|p| p.contains("bits"))
    );
    assert!(
        entry(
            json!({"key": "CUSTOM_A", "displayName": "A", "storageType": "integer", "storageConfig": {"maxLength": 3}})
        )
        .iter()
        .any(|p| p.contains("maxLength"))
    );
    assert!(entry(json!({"key": "CUSTOM_A", "displayName": "A", "storageType": "decimal", "storageConfig": {"precision": 4, "scale": 5}})).iter().any(|p| p.contains("scale")));
    assert!(
        entry(
            json!({"key": "CUSTOM_A", "displayName": "A", "storageType": "decimal", "storageConfig": {"precision": 39}})
        )
        .iter()
        .any(|p| p.contains("precision"))
    );
    assert!(
        entry(json!({"key": "CUSTOM_A", "displayName": "A", "storageType": "boolean", "validation": {"maxLength": 3}}))
            .iter()
            .any(|p| p.contains("validation"))
    );
    assert!(
        entry(json!({"key": "CUSTOM_A", "displayName": "A", "storageType": "string", "validation": {"pattern": "("}}))
            .iter()
            .any(|p| p.contains("compile"))
    );
    let five: Vec<Value> = (0..5)
        .map(|i| json!({"suffix": format!("c{i}"), "displayName": "C", "storageType": "string"}))
        .collect();
    assert!(
        entry(json!({"key": "CUSTOM_A", "displayName": "A", "storageType": "string", "companions": five}))
            .iter()
            .any(|p| p.contains("at most 4"))
    );
    assert!(
        entry(
            json!({"key": "CUSTOM_A", "displayName": "A", "storageType": "string", "companions": [
                {"suffix": "Bad", "displayName": "C", "storageType": "string"},
                {"suffix": "unit", "displayName": "C", "storageType": "json"},
                {"suffix": "unit", "displayName": "C", "storageType": "string"}
            ]})
        )
        .len()
            >= 3
    );
    assert!(entry(json!({"key": "CUSTOM_A", "displayName": "A", "storageType": "decimal", "storageConfig": {"precision": 10, "scale": 3},
        "companions": [{"suffix": "unit", "displayName": "Unit", "storageType": "string", "validation": {"maxLength": 10}}]})).is_empty());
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
        ("picklist", "PICKLIST"),
        ("multi_picklist", "MULTI_PICKLIST"),
        ("INTEGER", "INTEGER"),
        ("LONG", "LONG"),
        ("DOUBLE", "DOUBLE"),
    ] {
        assert_eq!(resolve(input), Some(key), "{input}");
    }
    for input in [
        "integer",
        "long",
        "double",
        "REFERENCE",
        "ENCRYPTED",
        "encrypted",
        "VECTOR",
        "",
    ] {
        assert_eq!(resolve(input), None, "{input} is not accepted");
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

#[test]
fn computed_entries_have_no_physical_storage_or_search() {
    let valid = json!({"key":"FORMULA","displayName":"Formula","computed":true,"renderer":"formula","search":"none"});
    let entry: FieldTypeEntry = serde_json::from_value(valid.clone()).unwrap();
    assert!(entry.storage_type.is_none());
    assert!(entry.column_type().is_none());
    assert!(entry.problems().is_empty());
    assert!(FieldTypeCatalog::new([entry]).is_ok());
    for (key, value) in [
        ("storageType", json!("string")),
        ("storageConfig", json!({})),
        ("unique", json!(true)),
        ("search", json!("exact")),
        ("relationship", json!("LOOKUP")),
        ("validation", json!({})),
        ("schema", json!({})),
        (
            "companions",
            json!([{"suffix":"code","displayName":"Code","storageType":"string"}]),
        ),
    ] {
        let mut invalid = valid.clone();
        invalid[key] = value;
        let entry: FieldTypeEntry = serde_json::from_value(invalid).unwrap();
        assert!(!entry.problems().is_empty(), "computed entry accepted {key}");
    }
    let stored: FieldTypeEntry = serde_json::from_value(json!({"key":"BROKEN","displayName":"Broken"})).unwrap();
    assert_eq!(stored.problems(), ["stored entries require storageType"]);
}

/// Spec p10/03 R1, C2: `MONEY` replaces `CURRENCY`.
#[test]
fn money_replaces_currency() {
    let catalog = catalog();
    assert!(catalog.get("CURRENCY").is_none());
    assert!(catalog.resolve("currency").is_none(), "the alias is dropped (C2)");
    let money = catalog.get("MONEY").unwrap();
    assert_eq!(money.storage_type, Some(StorageType::Money));
    assert_eq!(money.renderer.as_deref(), Some("money"));
    assert!(!money.is_unique());
    assert!(money.aliases.as_ref().is_none_or(Vec::is_empty));
}

/// Spec p10/03 R14: `RATE` is a plain number with 12 decimals, not money.
#[test]
fn rate_entry() {
    let catalog = catalog();
    let rate = catalog.get("RATE").unwrap();
    assert_eq!(rate.column_type().as_deref(), Some("numeric(28,12)"));
    assert_eq!(rate.storage_type, Some(StorageType::Decimal));
    assert!(rate.companions().is_empty());
}
