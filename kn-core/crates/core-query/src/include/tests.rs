#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use core_metadata::store::Record;
use core_model::package::{CORE_FILES, CORE_VERSION};
use core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;
use core_model::{Collection, Package, SystemCollectionRegistry};
use futures::future::BoxFuture;
use serde_json::{Value, json};
use uuid::Uuid;

use super::*;
use crate::grammar::{Condition, Typed};
use crate::operator::Operator;
use crate::sql::{self, Source};

const ACCOUNTS: &str = r#"{"name": "accounts", "displayName": "Accounts", "table": "account",
  "fields": [{"name": "name", "type": "STRING"},
             {"name": "region", "type": "LOOKUP", "reference": {"collection": "regions"}}]}"#;
const REGIONS: &str = r#"{"name": "regions", "displayName": "Regions", "table": "region",
  "fields": [{"name": "name", "type": "STRING"}]}"#;
const CONTACTS: &str = r#"{"name": "contacts", "displayName": "Contacts", "table": "contact",
  "fields": [{"name": "name", "type": "STRING"}, {"name": "firstName", "type": "STRING"},
             {"name": "account", "type": "MASTER_DETAIL",
              "reference": {"collection": "accounts", "inverseName": "contacts"}}]}"#;
const NOTES: &str = r#"{"name": "notes", "displayName": "Notes", "table": "note",
  "fields": [{"name": "name", "type": "STRING"}, {"name": "body", "type": "STRING"},
             {"name": "contact", "type": "MASTER_DETAIL",
              "reference": {"collection": "contacts", "inverseName": "notes"}}]}"#;

fn registry() -> SystemCollectionRegistry {
    let mut files: Vec<(&str, &str)> = CORE_FILES
        .iter()
        .filter(|(path, _)| !path.starts_with("platform/"))
        .copied()
        .collect();
    files.extend([
        ("collections/accounts.json", ACCOUNTS),
        ("collections/regions.json", REGIONS),
        ("collections/contacts.json", CONTACTS),
        ("collections/notes.json", NOTES),
    ]);
    let package = Package::parse(&files, &core_model::kernel::collections(), CORE_VERSION).unwrap();
    SystemCollectionRegistry::build(package, Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap()
}

fn collection(name: &str) -> Collection {
    registry().get(name).unwrap().clone()
}

/// The fixture's targets: every collection readable, but those in `denied`, with `scopes`.
struct Fixture {
    denied: Vec<&'static str>,
    scopes: BTreeMap<&'static str, ReadScope>,
}

impl Fixture {
    fn open() -> Self {
        Self {
            denied: Vec::new(),
            scopes: BTreeMap::new(),
        }
    }
}

impl Targets for Fixture {
    type Error = QueryError;

    fn target<'a>(&'a mut self, name: &'a str) -> BoxFuture<'a, Result<Option<Target>, QueryError>> {
        Box::pin(async move {
            let Some(collection) = registry().get(name).cloned() else {
                return Ok(None);
            };
            let scope = if self.denied.contains(&name) {
                None
            } else {
                Some(self.scopes.get(name).cloned().unwrap_or_else(ReadScope::testing_all))
            };
            Ok(Some(Target { collection, scope }))
        })
    }
}

fn id(n: u128) -> String {
    Uuid::from_u128(n).to_string()
}

fn record(value: Value) -> Record {
    match value {
        Value::Object(map) => map,
        _ => unreachable!(),
    }
}

/// The stored rows, by collection; each query answers the rows whose column holds an id asked
/// for, as the database would, and counts itself.
struct Rows {
    rows: BTreeMap<&'static str, Vec<Record>>,
    queries: Vec<(String, String, usize, Option<u64>)>,
}

impl Rows {
    fn seeded() -> Self {
        let mut rows = BTreeMap::new();
        rows.insert(
            "regions",
            vec![
                record(json!({"id": id(1), "name": "North"})),
                record(json!({"id": id(2), "name": "South"})),
            ],
        );
        rows.insert(
            "contacts",
            vec![
                record(json!({"id": id(21), "firstName": "Ann", "account": id(11)})),
                record(json!({"id": id(22), "firstName": "Bob", "account": id(11)})),
                record(json!({"id": id(23), "firstName": "Cid", "account": id(12)})),
            ],
        );
        rows.insert(
            "notes",
            vec![
                record(json!({"id": id(31), "body": "a", "contact": id(21)})),
                record(json!({"id": id(32), "body": "b", "contact": id(21)})),
            ],
        );
        rows.insert(
            "accounts",
            vec![
                record(json!({"id": id(11), "name": "Acme", "region": id(1)})),
                record(json!({"id": id(12), "name": "Beta", "region": Value::Null})),
            ],
        );
        Self {
            rows,
            queries: Vec::new(),
        }
    }
}

impl Fetch for Rows {
    fn fetch<'a>(&'a mut self, query: Query<'a>) -> BoxFuture<'a, Result<Vec<Record>, EngineError>> {
        Box::pin(async move {
            let target = query.level.target.name().to_owned();
            self.queries.push((
                query.level.path.clone(),
                query.column.to_owned(),
                query.ids.len(),
                query.limit,
            ));
            let field = match &query.level.relation {
                Relation::ToOne { .. } => "id".to_owned(),
                Relation::ToMany(to_many) => to_many.field.clone(),
            };
            let ids: Vec<String> = query.ids.iter().map(Uuid::to_string).collect();
            let mut found: Vec<Record> = self
                .rows
                .get(target.as_str())
                .map(|rows| {
                    rows.iter()
                        .filter(|r| {
                            r.get(&field)
                                .and_then(Value::as_str)
                                .is_some_and(|v| ids.iter().any(|i| i == v))
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            if let Some(limit) = query.limit {
                found.truncate(usize::try_from(limit).unwrap());
            }
            Ok(found)
        })
    }
}

fn accounts_data() -> Vec<Record> {
    Rows::seeded().rows["accounts"].clone()
}

async fn planned(include: &str, targets: &mut Fixture, scope: &ReadScope) -> Result<Plan, QueryError> {
    let paths = parse(include)?;
    plan(&collection("accounts"), scope, &paths, targets).await
}

fn keys(included: &Included) -> Vec<String> {
    let mut keys: Vec<String> = included
        .resources
        .iter()
        .map(|(_, r)| r.get("id").and_then(Value::as_str).unwrap_or_default().to_owned())
        .collect();
    keys.sort();
    keys
}

/// Step 1: prefixes first, duplicates once, empty segments refused.
#[test]
fn paths_and_prefixes() {
    assert_eq!(
        parse("contacts.notes, region,contacts").unwrap(),
        vec![
            vec!["contacts".to_owned()],
            vec!["contacts".to_owned(), "notes".to_owned()],
            vec!["region".to_owned()],
        ]
    );
    assert!(parse("").unwrap().is_empty());
    for bad in ["a..b", "a,,b", ".a", "a."] {
        let error = parse(bad).unwrap_err();
        assert_eq!(error.parameter, "include");
        assert!(
            error.detail.starts_with("Empty relationship name in include path"),
            "{bad}"
        );
    }
    let deep = parse("a.b.c.d").unwrap();
    assert_eq!(
        limits(&deep, 10, 3).unwrap_err().detail,
        "Include path 'a.b.c.d' is deeper than 3"
    );
    assert_eq!(
        limits(&deep, 3, 5).unwrap_err().detail,
        "include names more than 3 paths"
    );
    assert!(limits(&deep, 4, 4).is_ok());
}

/// Steps 3 and 6, C1: relationship names only; the collection's name is not one.
#[tokio::test]
async fn names_resolve_to_relationships() {
    let all = ReadScope::testing_all();
    let plan = planned("region,contacts.notes,createdBy", &mut Fixture::open(), &all)
        .await
        .unwrap();
    let paths: Vec<&str> = plan.levels.iter().map(|l| l.path.as_str()).collect();
    assert_eq!(paths, ["region", "contacts", "contacts.notes", "createdBy"]);
    assert_eq!(plan.levels[2].parent, Some(1));
    assert_eq!(plan.levels[3].target.name(), "users");
    for bad in ["regions", "name", "bogus", "contacts.bogus"] {
        let error = planned(bad, &mut Fixture::open(), &all).await.unwrap_err();
        assert_eq!(error.parameter, "include", "{bad}");
    }
    let error = planned("contacts.bogus", &mut Fixture::open(), &all).await.unwrap_err();
    assert_eq!(
        error.detail,
        "Unknown relationship 'bogus' on 'contacts' in include path 'contacts.bogus'"
    );
}

/// Spec p2/24 §7 read step 3, superseding p2/03 item 4: a relationship outside the read scope's
/// field set is refused, naming the parameter and no field.
#[tokio::test]
async fn relationship_outside_field_set_is_forbidden() {
    let narrow = ReadScope::testing_all().testing_fields(&["name"]);
    let error = planned("region", &mut Fixture::open(), &narrow).await.unwrap_err();
    assert_eq!(error.detail, "Insufficient permissions for read on accounts");
    // A to-many whose child field the caller may not see.
    let mut targets = Fixture::open();
    targets
        .scopes
        .insert("contacts", ReadScope::testing_all().testing_fields(&["firstName"]));
    let all = ReadScope::testing_all();
    assert!(planned("contacts", &mut targets, &all).await.is_err());
    // Inside the field set, both resolve.
    let wide = ReadScope::testing_all().testing_fields(&["name", "region", "contacts"]);
    assert!(planned("region,contacts", &mut Fixture::open(), &wide).await.is_ok());
}

/// Access contract, item 3; D4: a denied segment, and every segment under it, runs no query;
/// the to-many relationship to it gets no linkage; the request does not fail.
#[tokio::test]
async fn denied_segment_runs_no_query() {
    let mut targets = Fixture::open();
    targets.denied.push("contacts");
    let all = ReadScope::testing_all();
    let plan = planned("contacts.notes,region", &mut targets, &all).await.unwrap();
    let mut rows = Rows::seeded();
    let included = run(&plan, &collection("accounts"), &accounts_data(), 100, &mut rows)
        .await
        .unwrap();
    let asked: Vec<&str> = rows.queries.iter().map(|(path, ..)| path.as_str()).collect();
    assert_eq!(asked, ["region"]);
    assert_eq!(keys(&included), [id(1)]);
    assert!(included.to_many.is_empty());
}

/// Step 5, C8: one statement per level, the ids one bound array, ordered as the child list.
#[tokio::test]
async fn one_query_per_level_with_bound_ids() {
    let all = ReadScope::testing_all();
    let plan = planned("contacts.notes,region", &mut Fixture::open(), &all)
        .await
        .unwrap();
    let mut rows = Rows::seeded();
    run(&plan, &collection("accounts"), &accounts_data(), 100, &mut rows)
        .await
        .unwrap();
    let asked: Vec<(&str, &str, usize)> = rows
        .queries
        .iter()
        .map(|(path, column, ids, _)| (path.as_str(), column.as_str(), *ids))
        .collect();
    // Beta has no region: one id; Bob and Cid have no notes, but their ids are asked.
    assert_eq!(
        asked,
        [
            ("contacts", "account", 2),
            ("contacts.notes", "contact", 3),
            ("region", "id", 1)
        ]
    );
    let source = Source::for_test("contact", Uuid::nil());
    let contacts = collection("contacts");
    let ids = [Uuid::from_u128(11), Uuid::from_u128(12)];
    let (text, values) = sql::build(&sql::related(&source, &contacts, "account", &ids, &all, Some(7)));
    assert!(text.contains(r#""t"."account" = ANY($10)"#), "{text}");
    assert!(
        text.ends_with(r#"ORDER BY "t"."account" ASC, "t"."created_at" ASC, "t"."id" ASC LIMIT $11"#),
        "{text}"
    );
    assert_eq!(
        values.0.0.len(),
        11,
        "eight member names, the tenant, the id array, the limit"
    );
    let (text, _) = sql::build(&sql::related(&source, &collection("regions"), "id", &ids, &all, None));
    assert!(text.ends_with(r#""t"."id" = ANY($8) ORDER BY "t"."id" ASC"#), "{text}");
}

/// Access contract, item 3: each level's statement carries its collection's read-scope predicate.
#[test]
fn predicate_is_in_every_level() {
    let contacts = collection("contacts");
    let field = crate::grammar::query_field(&contacts, "firstName").unwrap();
    let scope = ReadScope::testing_rows(vec![Condition::Compare {
        field,
        op: Operator::Eq,
        value: Typed::Text("Ann".into()),
    }]);
    let source = Source::for_test("contact", Uuid::nil());
    let (text, _) = sql::build(&sql::related(
        &source,
        &contacts,
        "account",
        &[Uuid::from_u128(11)],
        &scope,
        None,
    ));
    assert!(
        text.contains(r#"AND "t"."account" = ANY($10) AND "t"."first_name" = $11"#),
        "{text}"
    );
}

/// Step 7, C6: each `(type, id)` once across `data` and `included`; the path back to the primary
/// adds nothing; the to-many linkage is the children of each parent.
#[tokio::test]
async fn each_resource_once() {
    let all = ReadScope::testing_all();
    let plan = planned("contacts.account,contacts.notes.contact", &mut Fixture::open(), &all)
        .await
        .unwrap();
    let mut rows = Rows::seeded();
    let included = run(&plan, &collection("accounts"), &accounts_data(), 100, &mut rows)
        .await
        .unwrap();
    assert_eq!(keys(&included), [id(21), id(22), id(23), id(31), id(32)]);
    let acme = included.to_many[&("accounts".to_owned(), id(11))]["contacts"].clone();
    assert_eq!(acme, [("contacts".to_owned(), id(21)), ("contacts".to_owned(), id(22))]);
    let bob = included.to_many[&("contacts".to_owned(), id(22))]["notes"].clone();
    assert!(bob.is_empty());
}

/// Step 8, C7: the limit counts readable resources new to the document, and a to-many query
/// fetches at most the remaining room plus the rows of its type the document holds, plus one.
#[tokio::test]
async fn limit_counts_readable_rows() {
    let all = ReadScope::testing_all();
    let plan = planned("contacts", &mut Fixture::open(), &all).await.unwrap();
    let mut rows = Rows::seeded();
    let refused = run(&plan, &collection("accounts"), &accounts_data(), 2, &mut rows)
        .await
        .unwrap_err();
    assert!(matches!(refused, EngineError::IncludeTooLarge { limit: 2 }));
    assert_eq!(rows.queries[0].3, Some(3));
    let mut rows = Rows::seeded();
    assert_eq!(
        keys(
            &run(&plan, &collection("accounts"), &accounts_data(), 3, &mut rows)
                .await
                .unwrap()
        )
        .len(),
        3
    );
    // Rows the caller may not read never reach the count: the predicate ran in the query.
    let mut rows = Rows::seeded();
    rows.rows.get_mut("contacts").unwrap().truncate(1);
    assert!(
        run(&plan, &collection("accounts"), &accounts_data(), 1, &mut rows)
            .await
            .is_ok()
    );
}

/// Step 4, D11: `fields[<type>]` of an included type applies; a type outside the document is 400.
#[tokio::test]
async fn fieldsets_of_included_types() {
    let all = ReadScope::testing_all();
    let plan = planned("contacts", &mut Fixture::open(), &all).await.unwrap();
    let params = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    };
    let sets = fieldsets(
        &params(&[("fields[contacts]", "firstName")]),
        &collection("accounts"),
        &plan,
    )
    .unwrap();
    assert_eq!(sets["contacts"], ["firstName".to_owned()].into());
    let stray = fieldsets(&params(&[("fields[notes]", "body")]), &collection("accounts"), &plan).unwrap_err();
    assert_eq!(stray.parameter, "fields[notes]");
    assert_eq!(stray.detail, "fields[notes] names a type that is not in the document");
    assert!(fieldsets(&params(&[("fields[contacts]", "nope")]), &collection("accounts"), &plan).is_err());
}

/// Kn-dev spec p9/03 R16: a user collection's `orgNode` names a node of `org-nodes`, a `root`
/// collection, so `include=orgNode` is the parameter's `400` at every binding, before any level
/// is read; the collection's other relationships still include.
#[tokio::test]
async fn include_org_node_is_refused() {
    let accounts = registry().resolve_user(&collection("accounts").spec).unwrap();
    assert!(
        accounts.own_field(core_model::tree::ORG_NODE_FIELD).is_some(),
        "a user collection serves orgNode"
    );
    let all = ReadScope::testing_all();
    for include in ["orgNode", "region,orgNode", "orgNode.parent"] {
        let paths = parse(include).unwrap();
        let error = plan(&accounts, &all, &paths, &mut Fixture::open()).await.unwrap_err();
        assert_eq!(error.parameter, "include", "{include}");
        assert_eq!(error.detail, "Relationship 'orgNode' cannot be included", "{include}");
        assert!(!error.forbidden, "{include}: a 400, not a 403");
    }
    let paths = parse("region").unwrap();
    let plan = plan(&accounts, &all, &paths, &mut Fixture::open()).await.unwrap();
    assert_eq!(plan.levels.len(), 1);
}
