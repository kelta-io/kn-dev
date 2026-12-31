#![allow(clippy::unwrap_used)]

use uuid::Uuid;

use super::*;
use crate::grammar::{self, query_field};
use crate::testing::{gadgets, params, registry};

const TENANT: Uuid = Uuid::from_u128(0x0192_f1a2_b3c4_7d5e_8f70_8192_a3b4_c5d6);

fn users() -> Collection {
    registry().get("users").unwrap().clone()
}

fn scoped(collection: Collection, rows: &[(&str, &str)]) -> Scoped {
    let conditions = grammar::filters(&params(rows), &collection, 10).unwrap();
    Scoped {
        collection: Arc::new(collection),
        scope: ReadScope::testing_rows(conditions),
    }
}

fn is(collection: &Collection, part: usize, pair: (&str, &str)) -> Filter {
    let condition = grammar::filters(&params(&[pair]), collection, 10)
        .unwrap()
        .pop()
        .unwrap();
    Filter::Is { part, condition }
}

/// Gadgets named "mine", their owner among the users of one address, the owner's manager under the
/// same scope, and a reference to a collection the caller may not read.
fn relation(filter: Option<Filter>) -> Relation {
    let (gadgets, users) = (gadgets(), users());
    let owner = query_field(&gadgets, "owner").unwrap();
    let manager = query_field(&users, "managerId").unwrap();
    let target = scoped(users, &[("filter[email][ends]", "@one.example")]);
    Relation {
        root: scoped(gadgets, &[("filter[name][eq]", "mine")]),
        joins: vec![
            Join {
                from: 0,
                reference: owner.clone(),
                target: Some(target.clone()),
            },
            Join {
                from: 1,
                reference: manager,
                target: Some(target),
            },
            Join {
                from: 0,
                reference: owner,
                target: None,
            },
        ],
        filter,
        max_walk: 32,
    }
}

fn sources() -> Sources {
    let of = |table: &str| Some(Source::for_test(table, TENANT));
    Sources::for_test(vec![of("gadget"), of("platform_user"), of("platform_user"), None])
}

fn column(collection: &Collection, part: usize, name: &str) -> Column {
    Column {
        part,
        field: query_field(collection, name).unwrap(),
    }
}

fn key(column: Column, follows: Option<usize>) -> Key {
    Key {
        column,
        follows,
        bins: None,
        options: Vec::new(),
    }
}

fn measure(function: Function, column: Option<Column>) -> Measure {
    Measure {
        function,
        column,
        follows: None,
        filter: None,
        currency: None,
    }
}

/// Each statement a run can make, over [`relation`].
fn statements(filter: Option<&Filter>) -> Vec<(&'static str, SelectStatement)> {
    let (gadgets, users) = (gadgets(), users());
    let relation = relation(filter.cloned());
    let sum = measure(Function::Sum, Some(column(&gadgets, 0, "size")));
    let closed = key(column(&gadgets, 0, "owner"), Some(2));
    let groups = |outer: Outer| Groups {
        relation: relation.clone(),
        keys: vec![
            key(column(&gadgets, 0, "colour"), None),
            key(column(&users, 2, "email"), None),
            closed.clone(),
        ],
        measures: vec![measure(Function::Count, None), sum.clone()],
        sets: vec![vec![0, 1, 2], vec![0], vec![]],
        outer,
        limit: 11,
    };
    let records = |within: Vec<(Key, Outer)>| Records {
        relation: relation.clone(),
        within,
        fields: vec![Listed {
            column: column(&gadgets, 0, "owner"),
            follows: Some(0),
            currency: None,
            options: Vec::new(),
        }],
        order: vec![(0, false)],
        limit: 21,
    };
    let sources = sources();
    vec![
        (
            "extent",
            Extent {
                relation: relation.clone(),
                columns: vec![column(&gadgets, 0, "born"), column(&users, 1, "createdAt")],
            }
            .select(&sources),
        ),
        (
            "top",
            Top {
                relation: relation.clone(),
                key: closed.clone(),
                measures: vec![sum.clone()],
                order: vec![TopOrder {
                    measure: Some(0),
                    descending: true,
                }],
                limit: 10,
            }
            .select(&sources),
        ),
        ("groups", groups(Outer::All).select(&sources)),
        (
            "groups, some",
            groups(Outer::Only(vec![Pick::Raw("RED".to_owned()), Pick::Empty])).select(&sources),
        ),
        (
            "groups, the rest",
            groups(Outer::Except(vec![Pick::Raw("RED".to_owned()), Pick::NoAccess])).select(&sources),
        ),
        ("records", records(Vec::new()).select(&sources)),
        (
            "records of some cells",
            records(vec![
                (closed.clone(), Outer::Except(vec![Pick::NoAccess])),
                (
                    key(column(&gadgets, 0, "colour"), None),
                    Outer::Only(vec![Pick::Raw("RED".to_owned()), Pick::Empty]),
                ),
            ])
            .select(&sources),
        ),
        (
            "groups of some cells",
            Groups {
                relation: self::relation(Some(Filter::Grouped(
                    Box::new(closed.clone()),
                    Outer::Only(vec![Pick::NoAccess, Pick::Empty]),
                ))),
                keys: vec![key(column(&gadgets, 0, "colour"), None)],
                measures: vec![sum.clone()],
                sets: vec![vec![0], vec![]],
                outer: Outer::All,
                limit: 11,
            }
            .select(&sources),
        ),
    ]
}

/// The text of the parenthesis that holds the place `at`.
fn enclosing(text: &str, at: usize) -> &str {
    let ends = |chars: &mut dyn Iterator<Item = (usize, char)>, open: char, close: char| {
        let mut depth = 0_i32;
        for (place, letter) in chars {
            if letter == close {
                depth += 1;
            } else if letter == open {
                if depth == 0 {
                    return Some(place);
                }
                depth -= 1;
            }
        }
        None
    };
    let start = ends(&mut text[..at].char_indices().rev(), '(', ')').unwrap();
    let end = ends(&mut text[at..].char_indices(), ')', '(').unwrap();
    &text[start + 1..at + end]
}

/// K2, R26, R27: whatever the statement, a table is named only inside its own subselect, with the
/// tenant and the caller's row conditions beside it, and a collection the caller may not read is
/// never named.
#[test]
fn every_source_carries_its_scope() {
    let mut lines = Vec::new();
    for (name, select) in statements(None) {
        let text = select.to_string(sea_query::PostgresQueryBuilder);
        for (table, scope, times) in [
            (r#""gadget""#, r#""t"."name" = 'mine'"#, 1),
            (r#""platform_user""#, r#""t"."email""#, 2),
        ] {
            let places: Vec<usize> = text.match_indices(table).map(|(at, _)| at).collect();
            // A statement joins only what it reads.
            assert!(
                places.len() <= times && (table == r#""platform_user""# || places.len() == 1),
                "{name}: {text}"
            );
            for at in places {
                let within = enclosing(&text, at);
                assert!(
                    within.contains(&format!(r#""t"."tenant_id" = '{TENANT}'"#)),
                    "{name}: {within}"
                );
                assert!(within.contains(scope), "{name}: {within}");
                assert!(!within.contains(" OR "), "{name}: {within}");
            }
        }
        let (text, _) = sql::build(&select);
        lines.push(format!("-- {name}\n{text}"));
    }
    insta::assert_snapshot!(lines.join("\n\n"));
}

/// R9, R29: `any` and `all` nest, stand outside the scopes, and a condition on a record the caller
/// cannot open does not hold.
#[test]
fn any_groups() {
    let (gadgets, users) = (gadgets(), users());
    let filter = Filter::Any(vec![
        is(&gadgets, 0, ("filter[size][gte]", "3")),
        Filter::All(vec![
            is(&users, 1, ("filter[email][neq]", "a@one.example")),
            is(&users, 2, ("filter[email][isnull]", "true")),
        ]),
        Filter::All(Vec::new()),
        Filter::Any(Vec::new()),
    ]);
    let (_, select) = statements(Some(&filter)).swap_remove(2);
    let (text, _) = sql::build(&select);
    insta::assert_snapshot!(text);
}
