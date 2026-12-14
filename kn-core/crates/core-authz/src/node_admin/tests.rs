#![allow(clippy::unwrap_used)]

use super::*;

fn profile(name: &str, permissions: &[&str], assignable: &[&str]) -> ProfileFacts {
    ProfileFacts {
        id: Uuid::now_v7(),
        name: name.to_owned(),
        permissions: permissions.iter().map(|p| (*p).to_owned()).collect(),
        assignable: assignable.iter().map(|p| (*p).to_owned()).collect(),
        service: false,
    }
}

/// Kn-dev spec p9/07 R6: (a) listed, (b) no permission the granter lacks, (c) no wider ceiling;
/// a service or delegation profile is never granted.
#[test]
fn ceiling_table() {
    let admin = profile("admin", &["API_ACCESS", "MANAGE_USERS"], &["member", "over", "wide"]);
    let member = profile("member", &["API_ACCESS"], &[]);
    assert_eq!(judge(&admin, &member), None);
    assert_eq!(judge(&admin, &profile("other", &[], &[])), Some(Ceiling::NotListed));
    let over = profile("over", &["API_ACCESS", "MODIFY_ALL_DATA"], &[]);
    assert_eq!(
        judge(&admin, &over),
        Some(Ceiling::ExceedsPermissions(vec!["MODIFY_ALL_DATA".into()]))
    );
    let wide = profile("wide", &["API_ACCESS"], &["member", "secret"]);
    assert_eq!(
        judge(&admin, &wide),
        Some(Ceiling::ExceedsCeiling(vec!["secret".into()]))
    );
    let mut service = member.clone();
    service.service = true;
    assert_eq!(judge(&admin, &service), Some(Ceiling::NotListed));
    assert_eq!(Ceiling::NotListed.reason(), "not-listed");
    assert_eq!(Ceiling::ExceedsPermissions(vec![]).reason(), "exceeds-permissions");
    assert_eq!(Ceiling::ExceedsCeiling(vec![]).reason(), "exceeds-ceiling");
    let refused = refusal(&Ceiling::ExceedsPermissions(vec!["MODIFY_ALL_DATA".into()]), "profile");
    assert_eq!(refused.status(), 403);
    assert_eq!(refused.code(), PROFILE_NOT_ASSIGNABLE);
}

/// R1: `MODIFY_ALL_DATA` does not administer people, assignments or nodes below the root.
#[test]
fn modify_all_data_does_not_administer_below_the_root() {
    let only = |held: &'static [&'static str]| move |p: &str| held.contains(&p);
    for collection in [USERS, ORG_ASSIGNMENTS] {
        assert!(!holds(collection, false, only(&["MODIFY_ALL_DATA", "VIEW_ALL_DATA"])));
        assert!(!holds(collection, true, only(&["MODIFY_ALL_DATA"])));
        assert!(holds(collection, true, only(&["MANAGE_USERS"])));
    }
    assert!(!holds(ORG_NODES, true, only(&["MODIFY_ALL_DATA", "VIEW_SETUP"])));
    assert!(holds(ORG_NODES, false, only(&["VIEW_SETUP"])));
    assert!(holds(ORG_NODES, true, only(&["MANAGE_ORG_TREE"])));
    assert!(holds(ORG_NODE_TYPES, false, only(&["MANAGE_ORG_TREE"])));
    assert!(!holds(ORG_NODE_TYPES, false, only(&["VIEW_SETUP"])));
    // Kn-dev spec p9/12 R6: a node admin reads templates with MANAGE_ORG_TREE, as node types.
    assert!(holds(ORG_NODE_TEMPLATES, false, only(&["MANAGE_ORG_TREE"])));
    assert!(!holds(ORG_NODE_TEMPLATES, false, only(&["VIEW_SETUP"])));
    assert!(holds("accounts", true, only(&[])), "not a node admin's collection");
}

/// R17: the directory is an allow-list; a member `users` gains is hidden until listed here.
#[test]
fn user_members_are_an_allow_list() {
    let users = core_model::kernel::collections()
        .into_iter()
        .find(|c| c.name == USERS)
        .unwrap();
    let fields: Vec<&str> = users.fields.iter().map(|f| f.name.as_str()).collect();
    for member in [
        "profileId",
        "managerId",
        "lastLoginAt",
        "loginCount",
        "signupPendingUntil",
    ] {
        assert!(fields.contains(&member), "{member} is a member of users");
        assert!(!DIRECTORY_FIELDS.contains(&member), "{member} is shown");
    }
    for member in USER_WRITABLE {
        assert!(DIRECTORY_FIELDS.contains(&member), "{member} is written but not read");
    }
}

/// R18: owned when every assignment is below, at least one, and the user is no principal or
/// platform admin.
#[test]
fn ownership_rules() {
    let owned = Ownership {
        assignments: 2,
        below: 2,
        service: false,
        platform_admin: false,
    };
    assert!(owned.owned());
    assert!(!Ownership { below: 1, ..owned }.owned());
    assert!(
        !Ownership {
            assignments: 0,
            below: 0,
            ..owned
        }
        .owned()
    );
    assert!(!Ownership { service: true, ..owned }.owned());
    assert!(
        !Ownership {
            platform_admin: true,
            ..owned
        }
        .owned()
    );
}

/// R33: outside the tree gate's `subtree-admin` admission nothing opens.
#[test]
fn only_literal_operations_admit() {
    for collection in COLLECTIONS {
        assert!(!admits(collection), "{collection} outside the gate");
    }
    assert!(!admits("profiles"));
}

/// Kn-dev spec p9/13 R7 (G5): a node admin's `_aggregate` of `org-nodes` is a count, grouped by
/// and filtered on the tree's own fields; every other parameter is `400 INVALID_QUERY` at
/// itself. Outside the gate's `subtree-admin` admission (the root) nothing is narrowed.
#[test]
fn org_node_aggregate_is_count_only() {
    let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
        list.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    };
    for admitted in [
        vec![],
        vec![("groupBy", "parent")],
        vec![("groupBy", "parent,status")],
        vec![("groupBy", "nodeType"), ("filter[parent][eq]", "x")],
        vec![("filter[id][in]", "a,b"), ("groupBy", "parent")],
        vec![("filter[status]", "ACTIVE")],
        vec![("filter[nodeType][neq]", "customer")],
    ] {
        assert!(aggregate_count_only(&pairs(&admitted)).is_ok(), "{admitted:?}");
    }
    for (parameter, value) in [
        ("groupBy", "name"),
        ("groupBy", "parent,externalKey"),
        ("minOf", "name"),
        ("maxOf", "name"),
        ("sumOf", "depth"),
        ("avgOf", "depth"),
        ("timeBucket", "day"),
        ("timeZone", "UTC"),
        ("filter[parent][descendantOf]", "x"),
        ("filter[parent][ancestorsOf]", "x"),
        ("filter[name][eq]", "A"),
        ("filter[parent][gt]", "x"),
        ("filter[parent][eq][x]", "x"),
        ("page[size]", "10"),
    ] {
        let refused = aggregate_count_only(&pairs(&[("groupBy", "parent"), (parameter, value)])).unwrap_err();
        assert_eq!(refused.status(), axum::http::StatusCode::BAD_REQUEST, "{parameter}");
        assert_eq!(refused.code(), "INVALID_QUERY", "{parameter}");
        assert_eq!(
            refused.errors()[0]["source"]["parameter"],
            serde_json::json!(parameter),
            "{parameter}"
        );
    }
    // Outside the gate's admission (a root binding) the generic `_aggregate` is unchanged.
    assert!(!admits(ORG_NODES));
}

/// Kn-dev spec p9/07 R33, p9/13 R13: a kept `profile` linkage gets the profile's name as
/// `meta.label`; a withheld linkage, another type or an unknown profile gets none.
#[test]
fn profile_labels_follow_the_kept_linkage() {
    let known = Uuid::now_v7();
    let unknown = Uuid::now_v7();
    let names = std::collections::HashMap::from([(known, "Member".to_owned())]);
    let mut resources = vec![
        json!({"relationships": {"profile": {"data": {"type": "profiles", "id": known.to_string()}}}}),
        json!({"relationships": {"profile": {"data": {"type": "profiles", "id": unknown.to_string()}}}}),
        json!({"relationships": {"profile": {"data": {"type": "users", "id": known.to_string()}}}}),
        json!({"relationships": {"profile": {"data": null}}}),
        json!({"attributes": {}}),
    ];
    put_profile_labels(&mut resources, &names);
    assert_eq!(
        resources[0].pointer("/relationships/profile/meta/label"),
        Some(&json!("Member"))
    );
    for resource in &resources[1..] {
        assert_eq!(resource.pointer("/relationships/profile/meta"), None);
    }
}
