use serde_json::json;

use super::*;

fn collection(name: &str, fields: &[&str], unique: &[&[&str]]) -> Shape {
    Shape {
        name: name.to_owned(),
        fields: fields.iter().map(|f| (*f).to_owned()).collect(),
        unique: unique
            .iter()
            .map(|u| u.iter().map(|f| (*f).to_owned()).collect())
            .collect(),
    }
}

fn kind(output: serde_json::Value) -> Record {
    json!({"subjectCollection": "people", "outputs": [output]})
        .as_object()
        .cloned()
        .unwrap_or_default()
}

fn output() -> serde_json::Value {
    json!({"key": "score", "collection": "scores", "runField": "run", "subjectField": "person"})
}

#[test]
fn a_kind_with_its_unique_key_passes() {
    let all = [
        collection("people", &["title"], &[]),
        collection("scores", &["run", "person"], &[&["person", "run"]]),
    ];
    assert!(problems(&kind(output()), &all).is_empty());
}

#[test]
fn an_output_without_the_unique_key_is_refused() {
    let all = [
        collection("people", &[], &[]),
        collection("scores", &["run", "person"], &[]),
    ];
    let found = problems(&kind(output()), &all);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].code.as_deref(), Some(OUTPUT_NOT_UNIQUE));
}

#[test]
fn a_line_field_widens_the_key() {
    let mut out = output();
    out["lineField"] = json!("line");
    let all = [
        collection("people", &[], &[]),
        collection("scores", &["run", "person", "line"], &[&["run", "person"]]),
    ];
    assert_eq!(
        problems(&kind(out.clone()), &all)[0].code.as_deref(),
        Some(OUTPUT_NOT_UNIQUE)
    );
    let all = [
        collection("people", &[], &[]),
        collection("scores", &["run", "person", "line"], &[&["run", "person", "line"]]),
    ];
    assert!(problems(&kind(out), &all).is_empty());
}

#[test]
fn unknown_collections_and_fields_are_refused() {
    let all = [collection("scores", &["run"], &[])];
    let found = problems(&kind(output()), &all);
    let codes: Vec<_> = found.iter().filter_map(|e| e.field.as_deref()).collect();
    assert!(codes.contains(&"subjectCollection"), "{found:?}");
    assert!(codes.contains(&"outputs/0/subjectField"), "{found:?}");
}
