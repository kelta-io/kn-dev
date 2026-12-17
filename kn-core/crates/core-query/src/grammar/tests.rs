#![allow(clippy::unwrap_used)]

use core_catalogs::StorageType;
use serde_json::json;

use super::*;
use crate::operator::Operator;
use crate::testing::{gadgets, params};

fn parse_with(pairs: &[(&str, &str)]) -> Result<ListQuery, QueryError> {
    parse(&params(pairs), &gadgets(), 200)
}

fn only_filter(pairs: &[(&str, &str)]) -> Condition {
    let mut query = parse_with(pairs).unwrap();
    assert_eq!(query.filters.len(), 1, "{pairs:?}");
    query.filters.remove(0)
}

/// R14a (finding 2): every cell of the operator and storage-type matrix.
#[test]
fn operator_type_matrix() {
    let mut lines = Vec::new();
    for storage in StorageType::ALL {
        let applies: Vec<&str> = Operator::ALL
            .iter()
            .filter(|op| op.applies_to(storage))
            .map(|op| op.as_str())
            .collect();
        lines.push(format!("{}: {}", storage.as_str(), applies.join(" ")));
    }
    insta::assert_snapshot!(lines.join("\n"));
    // Through the grammar: a text operator on a number, an ordering one on a boolean and `id`.
    for (key, detail) in [
        (
            "filter[size][contains]",
            "operator 'contains' does not apply to field 'size' of type INTEGER",
        ),
        (
            "filter[active][gt]",
            "operator 'gt' does not apply to field 'active' of type BOOLEAN",
        ),
        (
            "filter[id][lt]",
            "operator 'lt' does not apply to field 'id' of type ID",
        ),
        (
            "filter[owner][starts_with]",
            "operator 'starts' does not apply to field 'owner' of type LOOKUP",
        ),
    ] {
        let error = parse_with(&[(key, "1")]).unwrap_err();
        assert_eq!(error.detail, detail);
        assert_eq!(error.parameter, key);
        assert!(error.field.is_some());
    }
}

/// R15: `in` values are split on commas and repeats, trimmed, blanks dropped, deduplicated.
#[test]
fn in_values_trimmed_deduplicated() {
    let condition = only_filter(&[("filter[name][in]", " a, b ,,a"), ("filter[name][in]", "c,b")]);
    let Condition::In { values, .. } = condition else {
        panic!("{condition:?}");
    };
    assert_eq!(
        values,
        vec![
            Typed::Text("a".into()),
            Typed::Text("b".into()),
            Typed::Text("c".into())
        ]
    );
    let aliased = only_filter(&[("filter[size][ANY]", "1, 2")]);
    assert!(matches!(aliased, Condition::In { ref values, .. } if values.len() == 2));
}

/// R15: `eq` takes commas literally.
#[test]
fn eq_keeps_commas() {
    let condition = only_filter(&[("filter[name]", "a,b")]);
    assert!(matches!(
        condition,
        Condition::Compare { op: Operator::Eq, value: Typed::Text(ref v), .. } if v == "a,b"
    ));
    // Text is taken as sent: no trimming.
    let condition = only_filter(&[("filter[name][eq]", " padded ")]);
    assert!(matches!(condition, Condition::Compare { value: Typed::Text(ref v), .. } if v == " padded "));
}

/// R15: every operator but `in` keeps the last value of a repeated parameter; so do `sort`,
/// `fields` and the page parameters.
#[test]
fn last_value_wins() {
    let condition = only_filter(&[("filter[size][gt]", "1"), ("filter[size][gt]", "5")]);
    assert!(matches!(
        condition,
        Condition::Compare {
            value: Typed::Integer(5),
            ..
        }
    ));
    let query = parse_with(&[
        ("sort", "name"),
        ("sort", "-size"),
        ("page[size]", "5"),
        ("page[size]", "7"),
        ("fields[gadgets]", "name"),
        ("fields[gadgets]", "size"),
    ])
    .unwrap();
    assert_eq!(query.sort.len(), 1);
    assert_eq!(
        (query.sort[0].field.name.as_str(), query.sort[0].descending),
        ("size", true)
    );
    assert_eq!(query.page_size.as_deref(), Some("7"));
    assert_eq!(query.fields, Some(["size".to_owned()].into()));
    // `filter[f]` and `filter[f][eq]` are the same filter.
    let condition = only_filter(&[("filter[size]", "1"), ("filter[size][eq]", "2")]);
    assert!(matches!(
        condition,
        Condition::Compare {
            value: Typed::Integer(2),
            ..
        }
    ));
}

/// R16, R18, C33; spec p2/40 C15: the details, the parameter as sent and the field.
#[test]
fn messages_match_reference() {
    let cases: &[&[(&str, &str)]] = &[
        &[("filter[nope][eq]", "1")],
        &[("filter[name][like]", "a")],
        &[("filter[name][]", "a")],
        &[("filter[name][eq][x]", "a")],
        &[("filter", "a")],
        &[("filter[]", "a")],
        &[("filter[name]x", "a")],
        &[("filter[name][in]", "")],
        &[("filter[name][in]", " , ")],
        &[("sort", "name,-nope")],
        &[("fields[gadgets]", "name,nope")],
        &[("fields[gadgets]", "token")],
        &[("filter[size][eq]", "ten")],
        &[("filter[ratio][gt]", "x")],
        &[("filter[active]", "yes")],
        &[("filter[born][lt]", "01/02/2026")],
        &[("filter[seen][gte]", "yesterday")],
        &[("filter[name][isnull]", "yes")],
        &[("filter[data][gt]", "1")],
    ];
    let mut lines = Vec::new();
    for pairs in cases {
        let error = parse_with(pairs).unwrap_err();
        lines.push(format!(
            "{pairs:?}\n  detail: {}\n  parameter: {}\n  field: {}",
            error.detail,
            error.parameter,
            error.field.as_deref().unwrap_or("-")
        ));
    }
    let many: Vec<String> = (0..201).map(|i| i.to_string()).collect();
    let error = parse(&params(&[("filter[size][in]", &many.join(","))]), &gadgets(), 200).unwrap_err();
    lines.push(format!("201 in values\n  detail: {}", error.detail));
    insta::assert_snapshot!(lines.join("\n"));
}

/// R17 (finding 1): each value form, trimmed; an integral decimal; a date from an instant.
#[test]
fn filter_value_forms() {
    let value = |key: &str, raw: &str| match only_filter(&[(key, raw)]) {
        Condition::Compare { value, .. } => value,
        other => panic!("{other:?}"),
    };
    assert_eq!(value("filter[size][eq]", " 10.0 "), Typed::Integer(10));
    assert_eq!(
        value("filter[big][gt]", "9007199254740993"),
        Typed::Integer(9_007_199_254_740_993)
    );
    assert_eq!(value("filter[ratio][lt]", " 1.5"), Typed::Float(1.5));
    assert_eq!(value("filter[active]", " TRUE "), Typed::Boolean(true));
    assert_eq!(
        value("filter[born][eq]", "2026-03-01"),
        Typed::Date("2026-03-01".into())
    );
    assert_eq!(
        value("filter[born][eq]", "2026-03-01T23:30:00Z"),
        Typed::Date("2026-03-01".into())
    );
    assert_eq!(
        value("filter[seen][gte]", " 2026-03-01T10:00:00+02:00 "),
        Typed::Instant("2026-03-01T08:00:00Z".into())
    );
    assert_eq!(
        value("filter[seen][gte]", "2026-03-01T10:00"),
        Typed::Instant("2026-03-01T10:00:00Z".into())
    );
    assert_eq!(
        value("filter[seen][gte]", "2026-03-01"),
        Typed::Instant("2026-03-01T00:00:00Z".into())
    );
    assert_eq!(value("filter[data][contains]", "{\"a\""), Typed::Json("{\"a\"".into()));
    let owner = "usr_02y92jMBzpuyVNAm2mKVwk";
    let id = Uuid::parse_str("0192f1a2-b3c4-7d5e-8f70-8192a3b4c5d6").unwrap();
    assert_eq!(value("filter[owner]", owner), Typed::Uuid(id));
    // Out of range and fractional integers are wrong values.
    assert!(parse_with(&[("filter[size][eq]", "3000000000")]).is_err());
    assert!(parse_with(&[("filter[size][eq]", "1.5")]).is_err());
    // `isnull` takes true, false, 1 or 0, in any case, trimmed (C13).
    for (raw, null) in [("true", true), (" 1 ", true), ("FALSE", false), ("0", false)] {
        assert_eq!(
            only_filter(&[("filter[name][isnull]", raw)]),
            Condition::IsNull {
                field: query_field(&gadgets(), "name").unwrap(),
                null
            }
        );
    }
    let _ = json!(null);
}

/// R17 (finding 5): a value that is no UUID on `id` or a reference matches nothing in `eq`, is
/// dropped from `in`, and `neq` matches every row with a value.
#[test]
fn non_uuid_values_match_nothing() {
    assert_eq!(only_filter(&[("filter[id]", "42")]), Condition::Nothing);
    let id = "0192f1a2-b3c4-7d5e-8f70-8192a3b4c5d6";
    let condition = only_filter(&[("filter[id][in]", &format!("x,{id},y"))]);
    assert!(
        matches!(condition, Condition::In { ref values, .. } if values == &[Typed::Uuid(Uuid::parse_str(id).unwrap())])
    );
    for (filter, value) in [
        ("filter[owner][eq]", "nobody"),
        ("filter[owner][in]", "x,y"),
        ("filter[owner][neq]", "x"),
    ] {
        let error = parse_with(&[(filter, value)]).unwrap_err();
        assert_eq!(
            error.id.as_deref().map(|(reason, prefix)| (*reason, prefix.as_deref())),
            Some(("malformed", Some("usr")))
        );
    }
}

/// C15: a server-only field is unknown to filters and sorts, with the same detail as a field
/// that does not exist.
#[test]
fn server_only_is_unknown() {
    let unknown = parse_with(&[("filter[nope]", "a")]).unwrap_err();
    let server_only = parse_with(&[("filter[token]", "a")]).unwrap_err();
    assert_eq!(unknown.detail, server_only.detail);
    let unknown = parse_with(&[("sort", "nope")]).unwrap_err();
    let server_only = parse_with(&[("sort", "-token")]).unwrap_err();
    assert_eq!(unknown.detail, server_only.detail);
    assert_eq!(server_only.field.as_deref(), Some("token"));
    assert!(query_field(&gadgets(), "token").is_none());
}

/// C15 (finding 7), C16: a sparse fieldset naming a server-only field is `400`, on a list and a
/// `GET` by id; a bracket for another type is ignored; `fields[<collection>]` wins.
#[test]
fn server_only_in_sparse_fieldset_is_400() {
    let collection = gadgets();
    for pairs in [
        &[("fields[gadgets]", "name,token")][..],
        &[("fields[gadgets]", "token")][..],
    ] {
        let error = get_params(&params(pairs), &collection).unwrap_err();
        assert_eq!(error.detail, "Requested field does not exist in collection 'gadgets'");
        assert_eq!(error.field.as_deref(), Some("token"));
        assert!(parse(&params(pairs), &collection, 200).is_err());
    }
    let chosen = get_params(
        &params(&[("fields[gadgets]", "name"), ("fields[users]", "nope")]),
        &collection,
    )
    .unwrap();
    assert_eq!(chosen, Some(["name".to_owned()].into()));
    assert_eq!(
        get_params(&params(&[("fields[users]", "x")]), &collection).unwrap(),
        None
    );
    assert_eq!(get_params(&params(&[("include", "")]), &collection).unwrap(), None);
}

#[test]
fn many_strings_use_json_array_operands_and_refuse_sort_or_text_operators() {
    let mut collection = gadgets();
    let field = collection.fields.iter_mut().find(|f| f.name() == "name").unwrap();
    field.entry.storage_config.get_or_insert_default().many = true;
    for (op, operand, expected) in [
        ("contains", "a,b", vec!["a,b"]),
        ("containsAny", "[]", vec![]),
        ("containsAll", "[\"b\",\"a,b\"]", vec!["b", "a,b"]),
        ("eq", "[\"b\",\"a\"]", vec!["b", "a"]),
        ("neq", "[]", vec![]),
    ] {
        let query = parse(&params(&[(&format!("filter[name][{op}]"), operand)]), &collection, 200).unwrap();
        let Condition::Array { values, .. } = &query.filters[0] else {
            panic!("array condition");
        };
        assert_eq!(values, &expected);
    }
    for (parameter, operand) in [
        ("filter[name][eq]", "a,b"),
        ("filter[name][eq]", "[1]"),
        ("filter[name][containsAny]", "null"),
        ("filter[name][starts]", "x"),
        ("filter[name][gt]", "x"),
        ("sort", "name"),
    ] {
        let error = parse(&params(&[(parameter, operand)]), &collection, 200).unwrap_err();
        assert_eq!(error.parameter, parameter);
    }
}

/// Spec p2/21 R8: an encrypted field has no query field, so a row condition an access rule or a
/// caller builds on it cannot compile; the refusal says so, a secret's reads as an unknown field.
#[test]
fn a_row_condition_on_a_protected_field_is_refused() {
    let mut collection = gadgets();
    for field in &mut collection.fields {
        if field.spec.name == "name" {
            field.spec.encrypted = true;
        }
    }
    assert!(query_field(&collection, "name").is_none());
    let refused = parse(&params(&[("filter[name]", "a")]), &collection, 200).unwrap_err();
    assert_eq!(refused.detail, "Field 'name' is encrypted and cannot be queried");
    let refused = parse(&params(&[("sort", "name")]), &collection, 200).unwrap_err();
    assert_eq!(refused.detail, "Field 'name' is encrypted and cannot be queried");
    for field in &mut collection.fields {
        if field.spec.name == "name" {
            field.spec.server_only = true;
        }
    }
    let secret = parse(&params(&[("filter[name]", "a")]), &collection, 200).unwrap_err();
    let unknown = parse(&params(&[("filter[nope]", "a")]), &collection, 200).unwrap_err();
    assert_eq!(secret.detail.replace("name", "nope"), unknown.detail);
}

/// `nodes`: a hierarchical self lookup, a plain one and a lookup on another collection.
fn nodes() -> Collection {
    const NODES: &str = r#"{
      "name": "nodes", "displayName": "Nodes", "table": "node",
      "fields": [
        {"name": "name", "type": "STRING", "required": true},
        {"name": "parent", "type": "LOOKUP", "reference": {"collection": "nodes"}, "hierarchical": true},
        {"name": "sibling", "type": "LOOKUP", "reference": {"collection": "nodes"}},
        {"name": "owner", "type": "LOOKUP", "reference": {"collection": "users"}}
      ]
    }"#;
    let mut files: Vec<(&str, &str)> = core_model::package::CORE_FILES
        .iter()
        .filter(|(path, _)| !path.starts_with("platform/"))
        .copied()
        .collect();
    files.push(("collections/nodes.json", NODES));
    let package = core_model::Package::parse(
        &files,
        &core_model::kernel::collections(),
        core_model::package::CORE_VERSION,
    )
    .unwrap();
    core_model::SystemCollectionRegistry::build(
        package,
        Vec::new(),
        &[],
        core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap()
    .get("nodes")
    .unwrap()
    .clone()
}

/// Kn-dev spec p2/42 R11, R13: `ancestorsOf` and `descendantOf` parse on a hierarchical self
/// lookup, unbound; a value that is no id matches no row.
#[test]
fn hierarchy_operators_on_a_self_lookup() {
    use crate::hierarchy::Direction;
    let collection = nodes();
    let start = "0195a1b2-0000-7000-8000-000000000001";
    for (op, direction) in [
        ("ancestorsOf", Direction::Ancestors),
        ("descendantOf", Direction::Descendants),
    ] {
        let key = format!("filter[parent][{op}]");
        let query = parse(&params(&[(key.as_str(), start)]), &collection, 200).unwrap();
        match &query.filters[..] {
            [Condition::Hierarchy(walk)] => {
                assert_eq!(walk.direction, direction);
                assert_eq!(walk.start.to_string(), start);
                assert_eq!(walk.field.name, "parent");
                assert!(walk.bound.is_none());
            }
            other => panic!("{op}: {other:?}"),
        }
        let query = parse(&params(&[(key.as_str(), "not-an-id")]), &collection, 200).unwrap();
        assert_eq!(query.filters, vec![Condition::Nothing]);
    }
}

/// Kn-dev spec p2/42 R12: on any other field the operators answer the matrix's refusal.
#[test]
fn hierarchy_operators_refused_elsewhere() {
    let collection = nodes();
    for (field, type_name) in [
        ("sibling", "LOOKUP"),
        ("owner", "LOOKUP"),
        ("name", "STRING"),
        ("id", "ID"),
    ] {
        for op in ["ancestorsOf", "descendantOf"] {
            let key = format!("filter[{field}][{op}]");
            let error = parse(
                &params(&[(key.as_str(), "0195a1b2-0000-7000-8000-000000000001")]),
                &collection,
                200,
            )
            .unwrap_err();
            assert_eq!(
                error.detail,
                format!("operator '{op}' does not apply to field '{field}' of type {type_name}"),
                "{key}"
            );
        }
    }
    let error = parse_with(&[("filter[owner][descendantOf]", "0195a1b2-0000-7000-8000-000000000001")]).unwrap_err();
    assert!(error.detail.contains("does not apply"), "{}", error.detail);
}

/// Kn-dev spec p9/03 R16: `filter[orgNode]` takes `eq`, `neq` and `in` only, and `orgNode` is
/// never a sort key. A system collection serves no `orgNode` at all.
#[test]
fn org_node_operators() {
    let collection = crate::testing::user_gadgets();
    let node = "org_02y92jMBzpuyVNAm2mKVwk";
    for op in ["eq", "neq", "in"] {
        let key = format!("filter[orgNode][{op}]");
        let query =
            parse(&params(&[(key.as_str(), node)]), &collection, 200).unwrap_or_else(|e| panic!("{key}: {}", e.detail));
        assert_eq!(query.filters.len(), 1, "{key}");
    }
    for (op, value) in [
        ("gt", node),
        ("gte", node),
        ("lt", node),
        ("lte", node),
        ("contains", "a"),
        ("starts", "a"),
        ("ends", "a"),
        ("icontains", "a"),
        ("istarts", "a"),
        ("iends", "a"),
        ("ieq", "a"),
        ("isnull", "true"),
    ] {
        let key = format!("filter[orgNode][{op}]");
        let error = parse(&params(&[(key.as_str(), value)]), &collection, 200).unwrap_err();
        assert_eq!(error.parameter, key);
        assert!(
            error.detail.contains("does not apply to orgNode"),
            "{key}: {}",
            error.detail
        );
        assert_eq!(error.field.as_deref(), Some("orgNode"), "{key}");
    }
    for sort in ["orgNode", "-orgNode", "name,orgNode"] {
        let error = parse(&params(&[("sort", sort)]), &collection, 200).unwrap_err();
        assert_eq!(error.parameter, "sort", "{sort}");
        assert_eq!(error.detail, "orgNode cannot be sorted", "{sort}");
    }
    // The other fields of the same collection keep their operators and their sort.
    assert!(
        parse(
            &params(&[("filter[name][contains]", "a"), ("sort", "name")]),
            &collection,
            200
        )
        .is_ok()
    );
    // A system collection has no `orgNode` relationship to filter on.
    assert!(parse_with(&[("filter[orgNode][eq]", node)]).is_err());
}

/// Kn-dev spec p9/03 R16: `orgNode`, `orgNodeId` and `org_node_id` are reserved: a field
/// definition that takes one is `400 reserved`, whoever writes it (API or package), and a
/// user collection serves exactly one `orgNode`, the system relationship to `org-nodes`.
#[test]
fn org_node_is_reserved() {
    assert_eq!(
        core_model::tree::RESERVED_NAMES[..3],
        ["orgNode", "org_node_id", "orgNodeId"]
    );
    for name in core_model::tree::RESERVED_NAMES {
        for api in [true, false] {
            let error = core_metadata::fields::name_error(Some(&json!(name)), "name", api)
                .unwrap_or_else(|| panic!("{name} is reserved (api: {api})"));
            assert_eq!(error.code.as_deref(), Some("reserved"), "{name}");
            assert_eq!(error.field.as_deref(), Some("name"), "{name}");
        }
    }
    // Names that only look alike stay free.
    for name in ["orgNodes", "org_node", "myOrgNode"] {
        assert!(
            core_metadata::fields::name_error(Some(&json!(name)), "name", true).is_none(),
            "{name}"
        );
    }
    let collection = crate::testing::user_gadgets();
    let org_node: Vec<&core_model::Field> = collection
        .fields
        .iter()
        .filter(|f| f.name() == core_model::tree::ORG_NODE_FIELD)
        .collect();
    assert_eq!(org_node.len(), 1, "one orgNode");
    // Kn-dev spec p10/08 R36: `erasedAt` is the other reserved name every user collection has.
    assert!(
        collection
            .fields
            .iter()
            .any(|f| f.name() == core_model::tree::ERASED_AT_FIELD)
    );
    assert_eq!(org_node[0].name(), core_model::tree::ORG_NODE_FIELD);
    assert_eq!(org_node[0].column.as_str(), core_model::tree::ORG_NODE_COLUMN);
    // The registry refuses a second declaration of the name on a user collection.
    let mut spec = gadgets().spec;
    spec.fields.push(core_model::FieldSpec::new("orgNode", "STRING"));
    let problems = crate::testing::registry().resolve_user(&spec).unwrap_err();
    assert!(problems.iter().any(|p| p.contains("orgNode")), "{problems:?}");
}
