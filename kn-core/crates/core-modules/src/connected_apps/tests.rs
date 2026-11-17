use serde_json::json;

use super::*;

#[test]
fn prune_removes_only_entries_naming_the_deleted_row() {
    let permissions = json!({
        "system": ["VIEW_SETUP"],
        "objects": [{"collection": "orders", "actions": ["read"]}, {"collection": "items", "actions": ["read"]}],
        "fields": [{"collection": "orders", "field": "total", "visibility": "HIDDEN"},
                   {"collection": "orders", "field": "note", "visibility": "READ_ONLY"}],
    });
    let field = pruned(&permissions, "orders", Some("total")).expect("a field entry goes");
    assert_eq!(field["objects"].as_array().map(Vec::len), Some(2));
    assert_eq!(
        field["fields"],
        json!([{"collection": "orders", "field": "note", "visibility": "READ_ONLY"}])
    );

    let collection = pruned(&permissions, "orders", None).expect("the collection's entries go");
    assert_eq!(
        collection["objects"],
        json!([{"collection": "items", "actions": ["read"]}])
    );
    assert!(collection.get("fields").is_none(), "an emptied list is dropped");
    assert_eq!(collection["system"], json!(["VIEW_SETUP"]));

    assert_eq!(
        pruned(&permissions, "elsewhere", None),
        None,
        "nothing named, nothing written"
    );
}

#[test]
fn grants_of_reads_the_manifest_shape() {
    let mut record = Record::new();
    record.insert(
        "permissions".into(),
        json!({"system": ["VIEW_SETUP"], "objects": [{"collection": "orders", "actions": ["read", "edit"]}]}),
    );
    let grants = grants_of(&record);
    assert_eq!(grants.system, vec!["VIEW_SETUP".to_owned()]);
    assert_eq!(grants.objects.len(), 1);
    assert_eq!(grants_of(&Record::new()), principals::Grants::default());
}
