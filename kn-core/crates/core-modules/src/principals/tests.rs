//! The grant names an audit entry lists (kn-dev spec p4/02 C25).

#![allow(clippy::unwrap_used)]

use super::*;

#[test]
fn grant_names_list_each_grant_once_without_api_access() {
    let grants = Grants {
        system: vec!["VIEW_ALL_DATA".into(), API_ACCESS.into()],
        objects: vec![ObjectGrant {
            collection: "orders".into(),
            actions: vec![RecordAction::Edit, RecordAction::Read, RecordAction::Edit],
        }],
        fields: vec![FieldGrant {
            collection: "orders".into(),
            field: "total".into(),
            visibility: Visibility::ReadOnly,
        }],
        ..Grants::default()
    };
    let names: Vec<String> = grants.names().into_iter().collect();
    assert_eq!(
        names,
        [
            "field:orders.total:READ_ONLY",
            "object:orders:read,edit",
            "system:VIEW_ALL_DATA"
        ]
    );
    assert!(Grants::default().names().is_empty());
}
