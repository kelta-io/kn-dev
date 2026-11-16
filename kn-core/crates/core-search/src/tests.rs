//! Unit tests of spec p2/32's internal rules (§6 test map: `core_search::tests::…`).

use core_catalogs::{FieldTypeCatalog, FieldTypeEntry};
use core_model::search::{Mode, labelable_storage};
use core_model::{Classification, Field, FieldSpec};
use serde_json::json;

use crate::api::label_text;
use crate::tokenize::{Shape, cut, index_text, query, tokens};

fn catalog() -> FieldTypeCatalog {
    #[derive(serde::Deserialize)]
    struct File {
        records: Vec<FieldTypeEntry>,
    }
    let file: File = serde_json::from_str(include_str!("../../../metadata/system/records/field-types.json")).unwrap();
    FieldTypeCatalog::new(file.records).unwrap()
}

fn field(type_key: &str) -> Field {
    Field {
        id: None,
        spec: FieldSpec::new("label", type_key),
        entry: catalog().get(type_key).unwrap().clone(),
        required: false,
        rules: Default::default(),
        pattern: None,
        type_rules: Default::default(),
        type_pattern: None,
        type_schema: None,
        companion_of: None,
        column: "label".to_owned(),
        audit: false,
    }
}

/// R18: a label is cut at `search.label.max-length` characters, never inside a character.
#[test]
fn label_is_cut_at_the_setting() {
    assert_eq!(label_text(&json!("Crème brûlée"), 5).unwrap(), "Crème");
    assert_eq!(label_text(&json!(42), 500).unwrap(), "42");
    assert_eq!(label_text(&json!(true), 500).unwrap(), "true");
    assert_eq!(label_text(&json!(null), 500), None);
    assert_eq!(label_text(&json!("   "), 500), None);
    let long = "x".repeat(800);
    assert_eq!(label_text(&json!(long), 500).unwrap().chars().count(), 500);
}

/// §9.1: a display field labels a hit only on scalar storage, single-valued, unprotected.
#[test]
fn labelable_is_false_for_each_excluded_kind() {
    for labelable in [
        "STRING", "TEXT", "INTEGER", "CURRENCY", "DOUBLE", "BOOLEAN", "DATE", "DATETIME", "EMAIL",
    ] {
        assert!(labelable_storage(&field(labelable)), "{labelable}");
    }
    for excluded in [
        "LOOKUP",
        "MASTER_DETAIL",
        "JSON",
        "ARRAY",
        "GEOLOCATION",
        "MULTI_PICKLIST",
        "FORMULA",
    ] {
        assert!(!labelable_storage(&field(excluded)), "{excluded}");
    }
    let mut encrypted = field("STRING");
    encrypted.spec.encrypted = true;
    assert!(!labelable_storage(&encrypted));
    let mut server_only = field("STRING");
    server_only.spec.server_only = true;
    assert!(!labelable_storage(&server_only));
    for classification in [Classification::Sensitive, Classification::Secret] {
        let mut classified = field("STRING");
        classified.spec.classification = Some(classification);
        assert!(!labelable_storage(&classified), "{classification:?}");
    }
    let mut pii = field("STRING");
    pii.spec.classification = Some(Classification::Pii);
    assert!(labelable_storage(&pii));
}

/// §9.1: a type's storage, not its name, decides: a custom type on `uuid` storage is never
/// indexed, whatever its `search`.
#[test]
fn a_custom_type_on_uuid_storage_is_not_indexable() {
    let mut entry = catalog().get("STRING").unwrap().clone();
    entry.key = "CUSTOM_CODE".to_owned();
    entry.storage_type = Some(core_catalogs::StorageType::Uuid);
    let facts = core_model::search::FieldFacts::of_entry(&entry, true, true, false, false, false, None);
    assert_eq!(core_model::search::indexable(&facts), None);
    let facts = core_model::search::FieldFacts::of_entry(
        catalog().get("STRING").unwrap(),
        true,
        true,
        false,
        false,
        false,
        None,
    );
    assert_eq!(core_model::search::indexable(&facts), Some(Mode::Fulltext));
}

const FULL: Shape = Shape {
    mode: Mode::Fulltext,
    markup: false,
};

#[test]
fn tokens_are_normalized_and_keep_marks() {
    assert_eq!(tokens("Crème Brûlée"), ["crème", "brûlée"]);
    // Decomposed input composes first.
    assert_eq!(tokens("E\u{301}cole"), tokens("École"));
    assert_eq!(tokens("École"), ["école"]);
    // An Indic vowel sign stays in its word.
    assert_eq!(tokens("हिन्दी भाषा"), ["हिन्दी", "भाषा"]);
    assert_eq!(tokens("ACME-42/x"), ["acme", "42", "x"]);
}

#[test]
fn punctuation_alone_gives_no_tokens() {
    assert!(tokens(" -- ... !? ").is_empty());
    assert_eq!(query("--- ???", 16, 3), None);
    assert_eq!(index_text(&json!("—…—"), FULL, 1024), None);
}

#[test]
fn a_short_last_term_is_not_a_prefix() {
    assert_eq!(query("foo b", 16, 3).unwrap(), "'foo' | 'b' | 'foob'");
    assert_eq!(query("foo bar", 16, 3).unwrap(), "'foo' | 'bar':* | 'foobar'");
    assert_eq!(query("quarterly", 16, 3).unwrap(), "'quarterly':*");
    assert_eq!(query("a b c d", 2, 3).unwrap(), "'a' | 'b' | 'ab'");
}

#[test]
fn query_terms_hold_only_token_characters() {
    let q = query("o'brien & (x | !y) <-> z:*", 16, 3).unwrap();
    assert_eq!(q, "'o' | 'brien' | 'x' | 'y' | 'z' | 'obrienxyz'");
}

#[test]
fn an_exact_value_also_keeps_its_alphanumerics_as_one_lexeme() {
    let exact = Shape {
        mode: Mode::Exact,
        markup: false,
    };
    let text = index_text(&json!("+1 (555) 010-9999"), exact, 1024).unwrap();
    assert_eq!(text.text, "1 555 010 9999 15550109999");
    let one = index_text(&json!("abc"), exact, 1024).unwrap();
    assert_eq!(one.text, "abc");
}

#[test]
fn a_multi_valued_field_indexes_each_element() {
    let exact = Shape {
        mode: Mode::Exact,
        markup: false,
    };
    let text = index_text(&json!(["Red Wine", "Blue-Cheese", "--"]), exact, 1024).unwrap();
    assert_eq!(text.text, "red wine blue cheese redwine bluecheese");
    assert_eq!(index_text(&json!(["--", ""]), exact, 1024), None);
}

#[test]
fn rich_text_indexes_text_nodes_only() {
    let markup = Shape {
        mode: Mode::Fulltext,
        markup: true,
    };
    let html = r#"<p class="lead">Hello <a href="https://evil.example/secret">world</a> &amp; more</p>
            <script>var hidden = "token";</script><style>.x{}</style><!-- note -->tail"#;
    let text = index_text(&json!(html), markup, 4096).unwrap();
    assert_eq!(text.text, "hello world more tail");
}

#[test]
fn an_over_long_value_is_cut_on_a_character_boundary() {
    let (cut_value, was_cut) = cut("ééé", 3);
    assert_eq!(cut_value, "é");
    assert!(was_cut);
    let text = index_text(&json!("alpha beta gamma"), FULL, 10).unwrap();
    assert_eq!(text.text, "alpha beta");
    assert!(text.truncated);
}
