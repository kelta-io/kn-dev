//! Crate-level rule tests.

use serde_json::json;

use crate::store::Record;
use crate::writable_by::{WRITABLE_BY_IMMUTABLE, check};

fn record(writable_by: Option<&str>) -> Record {
    let mut record = Record::new();
    record.insert("name".into(), json!("mirror"));
    if let Some(value) = writable_by {
        record.insert("writableBy".into(), json!(value));
    }
    record
}

/// Kn-dev spec p4/12 C32: only a module's package apply sets, changes or clears `writableBy`.
#[test]
fn writable_by_is_package_only() {
    let code = |errors: Vec<crate::error::FieldError>| errors.first().and_then(|error| error.code.clone());
    let refused = Some(WRITABLE_BY_IMMUTABLE.to_owned());
    // A tenant cannot set it, on a create or an edit.
    assert_eq!(code(check(false, None, &record(Some("module")))), refused);
    assert_eq!(
        code(check(false, Some(&record(None)), &record(Some("module")))),
        refused
    );
    // A tenant edit cannot clear it, by null or by leaving it out.
    assert_eq!(
        code(check(false, Some(&record(Some("module"))), &record(None))),
        refused
    );
    let mut null = record(None);
    null.insert("writableBy".into(), serde_json::Value::Null);
    assert_eq!(code(check(false, Some(&record(Some("module"))), &null)), refused);
    // A tenant edit of another attribute keeps it, and a plain collection is untouched.
    assert!(check(false, Some(&record(Some("module"))), &record(Some("module"))).is_empty());
    assert!(check(false, None, &record(None)).is_empty());
    assert!(check(false, Some(&record(None)), &null).is_empty());
    // A module's package apply sets and clears it.
    assert!(check(true, None, &record(Some("module"))).is_empty());
    assert!(check(true, Some(&record(Some("module"))), &record(None)).is_empty());
}

/// Kn-dev spec p4/13 C2: `writableBy: modules` is core's own package's, on a system collection's
/// definition. A `collections` row never holds it, whoever writes: a tenant, or a module's package
/// apply.
#[test]
fn writable_by_modules_is_package_only() {
    let code = |errors: Vec<crate::error::FieldError>| errors.first().and_then(|error| error.code.clone());
    let refused = Some(WRITABLE_BY_IMMUTABLE.to_owned());
    for module_apply in [false, true] {
        assert_eq!(code(check(module_apply, None, &record(Some("modules")))), refused);
        assert_eq!(
            code(check(module_apply, Some(&record(None)), &record(Some("modules")))),
            refused
        );
        assert_eq!(
            code(check(
                module_apply,
                Some(&record(Some("module"))),
                &record(Some("modules"))
            )),
            refused
        );
    }
    // The module value still follows spec p4/12 C32's rule.
    assert!(check(true, None, &record(Some("module"))).is_empty());
}
