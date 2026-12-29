//! Unit tests of paths through relationships (kn-dev spec p8/40 §2 H).

#![allow(clippy::unwrap_used)]

use super::*;
use crate::formulas::FormulaProblem;

const ACCOUNTS: &str = r#"{
  "name": "accounts", "displayName": "Accounts", "table": "account", "kind": "data",
  "fields": [
    {"name": "name", "type": "STRING"},
    {"name": "region", "type": "STRING"},
    {"name": "seats", "type": "INTEGER"},
    {"name": "score", "type": "FORMULA", "formula": {"expression": "seats * 2", "returnType": "NUMBER"}},
    {"name": "taxId", "type": "STRING", "encrypted": true},
    {"name": "parent", "type": "LOOKUP", "reference": {"collection": "accounts"}}
  ]
}"#;

const DEALS: &str = r#"{
  "name": "deals", "displayName": "Deals", "table": "deal", "kind": "data",
  "fields": [
    {"name": "name", "type": "STRING"},
    {"name": "stage", "type": "STRING"},
    {"name": "amount", "type": "DOUBLE"},
    {"name": "account", "type": "LOOKUP", "reference": {"collection": "accounts"}}
  ]
}"#;

fn registry() -> SystemCollectionRegistry {
    crate::testing::registry_with(
        &[
            ("collections/accounts.json", ACCOUNTS),
            ("collections/deals.json", DEALS),
        ],
        Vec::new(),
    )
}

/// `deals` whose field `region` is the formula `expression`, over the targets of `registry`.
pub(crate) fn deals(expression: Option<&str>, strict: bool) -> Collection {
    let registry = registry();
    let mut deals = registry.get("deals").unwrap().clone();
    if let Some(expression) = expression {
        let mut field = registry.get("accounts").unwrap().field("score").unwrap().clone();
        field.spec.name = "region".to_owned();
        field.spec.formula = Some(core_model::FormulaSpec {
            expression: expression.to_owned(),
            return_type: core_model::FormulaReturnType::Text,
        });
        deals.fields.push(field);
    }
    let source = Arc::new(Definitions::new(Vec::new(), Arc::new(registry)));
    let host = HostData {
        related: Some(if strict {
            Related::strict(source)
        } else {
            Related::stored(source)
        }),
        ..HostData::default()
    };
    deals.host_data = host.slot();
    deals
}

fn code(expression: &str) -> String {
    match CollectionFormulas::compile(&deals(Some(expression), true), crate::rules::stored_limits()) {
        Ok(_) => "OK".to_owned(),
        Err(problems) => first(problems),
    }
}

fn first(problems: Vec<FormulaProblem>) -> String {
    problems.into_iter().next().unwrap().diagnostic.code
}

/// R40, R43: what a path may name, and the diagnostic of each that does not stand.
#[test]
fn a_save_says_why_a_path_does_not_stand() {
    for (expression, expected) in [
        ("account.region", "OK"),
        ("account.parent.region", "OK"),
        ("UPPER(account.region)", "OK"),
        // It ends on a reference: the id as text.
        ("account.parent", "OK"),
        ("account.seats", "RETURN_TYPE"),
        ("account.nothing", "UNKNOWN_FIELD"),
        ("nothing.region", "UNKNOWN_FIELD"),
        ("stage.region", "RELATED_REFERENCE"),
        ("account.region.name", "RELATED_REFERENCE"),
        ("account.score", "RELATED_FIELD"),
        ("account.taxId", "PROTECTED_FIELD"),
        ("account.parent.parent.region", "OK"),
        ("account.parent.parent.parent.region", "RELATED_LIMIT"),
    ] {
        assert_eq!(code(expression), expected, "{expression}");
    }
}

/// A stored formula compiles whatever its targets are: an unresolved path is an untyped null.
#[test]
fn a_stored_path_that_does_not_resolve_still_compiles() {
    let collection = deals(Some("gone.region"), false);
    assert!(CollectionFormulas::compile(&collection, crate::rules::stored_limits()).is_ok());
}

/// R43, R44: a name the author cannot read is unknown, a path over the setting is a limit, each
/// at its position.
#[test]
fn a_draft_is_judged_as_its_author() {
    let collection = deals(None, true);
    let schema = Arc::new(CollectionFormulas::logical_schema(&collection));
    let related = HostData::of(&collection).unwrap().related.clone();
    let paths = Paths::of(&collection, schema, related);
    let limits = crate::rules::stored_limits();
    let draft = |expression: &str, depth: usize, hidden: Option<(&str, &str)>| {
        paths
            .draft_problem(expression, depth, limits, &|collection, field| {
                hidden != Some((collection, field))
            })
            .map(|found| (found.code, found.position))
    };
    let expression = "LEN(name) + LEN(account.region)";
    assert_eq!(draft(expression, 2, None), None);
    assert_eq!(
        draft(expression, 2, Some(("accounts", "region"))),
        Some(("UNKNOWN_FIELD".to_owned(), Some(16)))
    );
    assert_eq!(
        draft("account.parent.region", 1, None),
        Some((LIMIT.to_owned(), Some(0)))
    );
}

/// R46, R51: a path reads its own reference, every reference on the way and its end.
#[test]
fn a_path_names_every_field_it_reads() {
    let collection = deals(Some("account.parent.region"), false);
    let related = HostData::of(&collection).unwrap().related.clone();
    let found = collection_paths(&collection, related);
    let step = |collection: &str, field: &str| (collection.to_owned(), field.to_owned());
    assert_eq!(
        found,
        BTreeMap::from([(
            "account.parent.region".to_owned(),
            Some(vec![
                step("deals", "account"),
                step("accounts", "parent"),
                step("accounts", "region")
            ])
        )])
    );
    assert_eq!(
        count(&["account.parent.region".to_owned(), "account.region".to_owned()]),
        2
    );
    // Unresolvable: read by nobody.
    assert_eq!(
        collection_paths(&collection, None),
        BTreeMap::from([("account.parent.region".to_owned(), None)])
    );
}
