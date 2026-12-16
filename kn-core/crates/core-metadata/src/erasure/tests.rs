use core_model::{Classification, ErasureAction};
use serde_json::json;

use super::*;

fn tools() -> Collection {
    crate::testing::registry_with(crate::testing::TEST_FILES, Vec::new())
        .get("tools")
        .unwrap()
        .clone()
}

fn set(collection: &mut Collection, name: &str, f: impl FnOnce(&mut core_model::Field)) {
    let field = collection.fields.iter_mut().find(|f| f.name() == name).unwrap();
    f(field);
}

/// R1: a null `erasureAction` is `clear` for a classified field and `keep` for any other; an
/// explicit one wins; a secret is always cleared.
#[test]
fn effective_behavior_comes_from_classification_and_overrides() {
    let mut c = tools();
    assert_eq!(effective_action(c.field("name").unwrap()), ErasureAction::Keep);
    set(&mut c, "name", |f| f.spec.classification = Some(Classification::Pii));
    assert_eq!(effective_action(c.field("name").unwrap()), ErasureAction::Clear);
    set(&mut c, "name", |f| f.spec.erasure_action = Some(ErasureAction::Keep));
    assert_eq!(effective_action(c.field("name").unwrap()), ErasureAction::Keep);
    set(&mut c, "name", |f| f.spec.classification = Some(Classification::Secret));
    assert_eq!(
        effective_action(c.field("name").unwrap()),
        ErasureAction::Clear,
        "a secret is always cleared"
    );
}

/// R2, R3, R12: the anonymizing body clears, replaces with `{id}`, leaves `keep` and system fields
/// alone and stamps `erasedAt`.
#[test]
fn anonymize_body_clears_replaces_and_keeps_system_fields() {
    let mut c = tools();
    set(&mut c, "name", |f| {
        f.spec.classification = Some(Classification::Pii);
        f.spec.erasure_action = Some(ErasureAction::Replace);
        f.spec.erasure_replacement = Some("erased-{id}".to_owned());
    });
    let id = Uuid::now_v7();
    let body = anonymize_body(&c, id, "2026-12-16T00:00:00Z");
    assert_eq!(body["name"], json!(format!("erased-{id}")));
    assert_eq!(body["erasedAt"], json!("2026-12-16T00:00:00Z"));
    for system in ["id", "createdAt", "createdBy", "updatedAt", "updatedBy", "orgNode"] {
        assert!(!body.contains_key(system), "{system} is never touched");
    }
    assert!(!body.contains_key("size"), "an unclassified field is kept");
}

/// R37: an update that sets an erased field to anything but its current value is refused; the
/// resend of the current value and a record never erased are not.
#[test]
fn writes_of_an_erased_field_are_refused() {
    let mut c = tools();
    set(&mut c, "name", |f| f.spec.classification = Some(Classification::Pii));
    let mut before = Record::new();
    before.insert("name".into(), Value::Null);
    let mut body = Record::new();
    body.insert("name".into(), json!("Ada"));
    assert!(refused_on_erased(&c, &before, &body).is_empty(), "never erased");
    before.insert("erasedAt".into(), json!("2026-12-16T00:00:00Z"));
    assert_eq!(refused_on_erased(&c, &before, &body), vec!["name".to_owned()]);
    body.insert("name".into(), Value::Null);
    assert!(refused_on_erased(&c, &before, &body).is_empty(), "the current value");
}

fn edge(child: &str, field: &str, parent: &str, master_detail: bool) -> Edge {
    Edge {
        child: child.into(),
        column: field.into(),
        field: field.into(),
        parent: parent.into(),
        master_detail,
    }
}

/// R20, R24: a master-detail child follows by default, a lookup referencer does not; an `include`
/// rule pulls a lookup in and an `exclude` rule keeps a child out.
#[test]
fn follows_master_detail_and_rules() {
    let child = edge("lines", "order", "orders", true);
    let note = edge("notes", "customer", "customers", false);
    let mut rules = BTreeMap::new();
    assert!(follows(&child, &rules));
    assert!(!follows(&note, &rules));
    rules.insert(("notes".to_owned(), "customer".to_owned()), Rule::Include);
    rules.insert(("lines".to_owned(), "order".to_owned()), Rule::Exclude);
    assert!(follows(&note, &rules));
    assert!(!follows(&child, &rules));
}
