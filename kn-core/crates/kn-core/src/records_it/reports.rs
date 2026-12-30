//! The report engine over a migrated database (kn-dev spec p11/01).

use core_query::report::{Extent, Group, Groups, Pick, Records, Row, Top};
use core_query::{EngineError, Fresh};
use core_reporting::run::Answer;
use core_reporting::testing::{self, World, property};
use core_reporting::{Labels, Reads, Stopped};

use super::defined_fields::{field_id, publish, workers};
use super::*;

/// R44: `_aggregate` groups by a declared key of a `DEFINED_VALUES` field, not by the whole stored
/// object: two records that share the key and differ elsewhere are one group.
#[sqlx::test(migrations = false)]
async fn group_by_a_defined_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    workers(
        &h,
        json!({"filterKeys": [{"key": "age", "type": "INTEGER"}, {"key": "taxId", "type": "STRING"}]}),
    )
    .await;
    let field = field_id(&h, "workers", "details").await;
    publish(
        &h,
        field,
        json!({}),
        "2020-01-01",
        &[("taxId", "STRING", false), ("age", "INTEGER", false)],
    )
    .await;
    for (name, tax, age) in [("a", "X", 20), ("b", "X", 41), ("c", "Y", 35)] {
        h.create(
            "workers",
            json!({"name": name, "country": "DE", "details": {"values": {"taxId": tax, "age": age}}}),
        )
        .await;
    }
    let (status, body) = h
        .call(
            Method::GET,
            "workers/_aggregate?groupBy=details.taxId&sumOf=details.age",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let groups = body["data"]["attributes"]["groups"].as_array().unwrap();
    let found: Vec<(Value, Value, Value)> = groups
        .iter()
        .map(|g| {
            (
                g["key"]["details.taxId"].clone(),
                g["count"].clone(),
                g["sum"]["details.age"].clone(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [(json!("X"), json!(2), json!(61)), (json!("Y"), json!(1), json!(35))],
        "{body}"
    );
    h.stop().await;
}

/// The statements of a run in `tx`, as the routes run them; the labels are the evaluator's, so a
/// result differs only where a number or a key does.
struct Stored<'a, 't> {
    tx: &'a mut TenantTx<'t>,
}

fn stopped(error: EngineError) -> Stopped<EngineError> {
    match error {
        EngineError::Timeout => Stopped::TimedOut,
        other => Stopped::Failed(other),
    }
}

impl Reads for Stored<'_, '_> {
    type Error = EngineError;

    fn extent<'a>(&'a mut self, extent: &'a Extent) -> Answer<'a, Vec<Option<(String, String)>>, EngineError> {
        Box::pin(async move { extent.run(self.tx).await.map_err(stopped) })
    }

    fn top<'a>(&'a mut self, top: &'a Top) -> Answer<'a, Vec<Pick>, EngineError> {
        Box::pin(async move { top.run(self.tx).await.map_err(stopped) })
    }

    fn groups<'a>(&'a mut self, groups: &'a Groups) -> Answer<'a, Vec<Group>, EngineError> {
        Box::pin(async move { groups.run(self.tx).await.map_err(stopped) })
    }

    fn records<'a>(&'a mut self, records: &'a Records) -> Answer<'a, Vec<Row>, EngineError> {
        Box::pin(async move { records.run(self.tx).await.map_err(stopped) })
    }

    fn labels<'a>(&'a mut self, labels: &'a [Labels]) -> Answer<'a, Vec<Vec<String>>, EngineError> {
        Box::pin(async move { Ok(testing::labels(labels)) })
    }
}

/// Defines the collections of `world` (its JSON form), and answers them as the engine resolves them.
async fn define_world(h: &Harness, world: &Value) -> Vec<Collection> {
    let mut names = Vec::new();
    for spec in world["collections"].as_array().unwrap() {
        let mut attributes = spec.clone();
        attributes.as_object_mut().unwrap().remove("table");
        names.push(spec["name"].as_str().unwrap().to_owned());
        h.define_as(attributes, true).await;
    }
    names.extend(testing::SYSTEM.map(str::to_owned));
    let mut tx =
        h.db.begin_tenant_read(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let mut out = Vec::new();
    for name in names {
        out.push(
            h.engine
                .resolve(&mut tx, &name, Fresh::Registry)
                .await
                .unwrap()
                .collection,
        );
    }
    out
}

/// The table of `collection`, named in full.
fn stored_table(h: &Harness, collection: &Collection) -> String {
    match collection.origin {
        core_model::Origin::User => format!(r#""{}"."{}""#, h.scope.data_schema().as_str(), collection.table()),
        _ => format!(r#"public."{}""#, collection.table()),
    }
}

/// Writes the records of `world` in place of the ones there.
async fn load_world(h: &Harness, world: &World) {
    let tenant = h.scope.id().as_uuid();
    let mut sql = String::from("SET session_replication_role = replica;");
    for (name, rows) in &world.rows {
        let collection = &world.all[name];
        let table = stored_table(h, collection);
        let rows: Vec<Value> = rows
            .iter()
            .map(|row| {
                let mut out = json!({
                    "tenant_id": tenant, "org_node_id": tenant,
                    "created_at": "2026-06-01T00:00:00Z", "updated_at": "2026-06-01T00:00:00Z",
                });
                if name == "users" {
                    out.as_object_mut().unwrap().remove("org_node_id");
                    out["status_changed_at"] = json!("2026-06-01T00:00:00Z");
                }
                for (name, value) in row.iter().filter(|(_, value)| !value.is_null()) {
                    match collection.field(name) {
                        Some(field) if value.get("currency").is_some() => {
                            // Every currency of the fixtures has two decimals.
                            let minor: i64 = value["amount"].as_str().unwrap().replace('.', "").parse().unwrap();
                            out[&field.column] = json!(minor);
                            out[core_metadata::store::currency_column(field)] = value["currency"].clone();
                        }
                        Some(field) => out[&field.column] = value.clone(),
                        None => out[name] = value.clone(),
                    }
                }
                out
            })
            .collect();
        let system = collection.origin != core_model::Origin::User;
        let columns: BTreeSet<&String> = rows.iter().flat_map(|row| row.as_object().unwrap().keys()).collect();
        let columns: Vec<String> = columns.into_iter().map(|column| format!(r#""{column}""#)).collect();
        let columns = columns.join(", ");
        let rows = Value::Array(rows.clone()).to_string().replace('\'', "''");
        if !system {
            sql.push_str(&format!("DELETE FROM {table};"));
        }
        sql.push_str(&format!(
            "INSERT INTO {table} ({columns}) SELECT {columns} \
             FROM jsonb_populate_recordset(NULL::{table}, '{rows}') ON CONFLICT DO NOTHING;"
        ));
    }
    h.tdb.try_as_superuser(&sql).await.unwrap();
}

/// Runs `definition` on Postgres as the reader of `world`.
async fn run_stored(h: &Harness, world: &World, definition: &Value, parameters: &Value) -> Result<Value, Value> {
    let mut tx =
        h.db.begin_tenant_read(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    world
        .run_with(definition, parameters, &mut Stored { tx: &mut tx })
        .await
}

/// The first difference of two results, as a pointer and both sides.
fn difference(at: &str, a: &Value, b: &Value) -> Option<String> {
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => {
            let names: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
            names.into_iter().find_map(|name| {
                difference(
                    &format!("{at}/{name}"),
                    a.get(name).unwrap_or(&json!("<absent>")),
                    b.get(name).unwrap_or(&json!("<absent>")),
                )
            })
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => a
            .iter()
            .zip(b)
            .enumerate()
            .find_map(|(i, (a, b))| difference(&format!("{at}/{i}"), a, b)),
        _ => (a != b).then(|| format!("{at}: {a} against {b}")),
    }
}

/// R43, R48, R52: random reports over random rows, each as a random reader, are the same table
/// from Postgres and from the evaluator.
#[sqlx::test(migrations = false)]
async fn postgres_equals_evaluator(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut base: Value = serde_json::from_str(testing::SALES).unwrap();
    let collections = define_world(&h, &base).await;
    let seed: u64 = std::env::var("KN_REPORT_SEED").map_or(1, |seed| seed.parse().unwrap());
    let (mut ran, mut full, mut wrong) = (0, 0, Vec::new());
    for round in 0..3 {
        let mut random = property::Random::new(seed * 1000 + round);
        testing::merge(&mut base, &property::rows(&mut random));
        load_world(&h, &World::over(&base, collections.clone())).await;
        for case in 0..150 {
            let mut json = base.clone();
            testing::merge(&mut json, &property::reader(&mut random));
            let definition = property::definition(&mut random);
            let world = World::over(&json, collections.clone());
            let Ok(expected) = world.run(&definition, &json!({})) else {
                continue;
            };
            ran += 1;
            let dataset = &expected["datasets"][0];
            full += u32::from(dataset["status"] == "ok" && dataset["rows"].as_array().is_some_and(|r| r.len() > 2));
            let found = run_stored(&h, &world, &definition, &json!({})).await;
            let found = found.unwrap_or_else(|error| json!({ "error": error }));
            if let Some(difference) = difference("", &found, &expected) {
                wrong.push(format!(
                    "round {round} case {case}: {difference}\n  {}\n  {} {}",
                    definition["datasets"][0], json["scopes"], json["clock"]["timeZone"]
                ));
            }
        }
    }
    let count = wrong.len();
    wrong.truncate(6);
    assert!(
        count == 0,
        "{count} of {ran} differ (Postgres against the evaluator):\n{}",
        wrong.join("\n")
    );
    assert!(
        ran > 250 && full > 150,
        "only {ran} random reports ran, {full} with rows"
    );

    // The comparison sees one record that only one side has.
    let world = World::over(&base, collections);
    let count = testing::one(&json!({}));
    let expected = world.run(&count, &json!({})).unwrap();
    let last = "DELETE FROM {} WHERE id = '00000000-0000-4000-8000-0000000d0007'"
        .replace("{}", &stored_table(&h, &world.all["deals"]));
    h.tdb.run_as_platform(&last).await;
    let found = run_stored(&h, &world, &count, &json!({})).await.unwrap();
    assert_eq!(
        difference("", &found, &expected).as_deref(),
        Some(r#"/datasets/0/cells/0/0/0/value: "119" against "120""#)
    );
    h.stop().await;
}

/// The sales world of the conformance set, in the database.
async fn stored_sales(h: &Harness, changes: &Value) -> World {
    let mut json: Value = serde_json::from_str(testing::SALES).unwrap();
    testing::merge(&mut json, changes);
    let world = World::over(&json, define_world(h, &json).await);
    load_world(h, &world).await;
    world
}

/// R51: the conformance set, run by Postgres.
#[sqlx::test(migrations = false)]
async fn conformance(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let stored = stored_sales(&h, &json!({})).await;
    let collections: Vec<Collection> = stored.all.values().map(|c| Collection::clone(c)).collect();
    let mut wrong = Vec::new();
    for case in testing::conformance() {
        let world = World::over(&case.world, collections.clone());
        assert_eq!(
            world.rows, stored.rows,
            "{}: a case keeps the world's records",
            case.name
        );
        let found = run_stored(&h, &world, &case.definition, &case.parameters).await;
        let found = found.unwrap_or_else(|error| json!({ "error": error }));
        if let Some(difference) = difference("", &found, &case.expected) {
            wrong.push(format!("{}: {difference}", case.name));
        }
    }
    assert!(wrong.is_empty(), "Postgres against the set:\n{}", wrong.join("\n"));
    h.stop().await;
}

/// The table of a report of one dataset, as Postgres answers it.
async fn shown(h: &Harness, world: &World, dataset: &Value) -> Vec<String> {
    let result = run_stored(h, world, &testing::one(dataset), &json!({})).await.unwrap();
    testing::table(&result["datasets"][0])
}

/// R7: the median is the mean of the two middle values in exact decimals, a percentile is the
/// value of the nearest rank, and both pass over empty values.
#[sqlx::test(migrations = false)]
async fn median_and_percentile_are_exact(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let deal = |n: u32, discount: Value, amount: &str| {
        json!({
            "id": format!("00000000-0000-4000-8000-0000000d{n:04}"), "name": format!("Deal {n}"),
            "discount": discount, "amount": {"amount": amount, "currency": "USD"},
            "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-01T00:00:00Z",
        })
    };
    let deals = [
        deal(1, json!("0.1"), "0.10"),
        deal(2, json!("0.2"), "0.25"),
        deal(3, json!("0.0001"), "0.00"),
        deal(4, json!("9.9999"), "90000000000000.01"),
        deal(5, Value::Null, "90000000000000.03"),
    ];
    let world = stored_sales(&h, &json!({"records": {"deals": deals}})).await;
    let percentile = |key: &str, p: u8| json!({"key": key, "fn": "percentile", "p": p, "field": "discount"});
    assert_eq!(
        shown(
            &h,
            &world,
            &json!({"values": [
                {"key": "median", "fn": "median", "field": "discount"},
                percentile("p1", 1), percentile("p25", 25), percentile("p26", 26), percentile("p50", 50),
                percentile("p75", 75), percentile("p76", 76), percentile("p99", 99),
            ]})
        )
        .await,
        ["total", "total: 0.15 0.0001 0.0001 0.1 0.1 0.2 9.9999 9.9999"]
    );
    // An odd count has one middle value; two large amounts keep their cents.
    let large = json!([{"field": "amount.amount", "op": "gt", "value": "1"}]);
    assert_eq!(
        shown(
            &h,
            &world,
            &json!({"values": [
                {"key": "all", "fn": "median", "field": "amount.amount"},
                {"key": "large", "fn": "median", "field": "amount.amount", "filter": {"all": large}},
            ]})
        )
        .await,
        ["total", "total: 0.25 USD 90000000000000.02 USD"]
    );
    h.stop().await;
}

/// R17: a total is computed from the records, never from the numbers of the rows.
#[sqlx::test(migrations = false)]
async fn totals_come_from_records(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let world = stored_sales(&h, &json!({})).await;
    assert_eq!(
        shown(
            &h,
            &world,
            &json!({
                "rows": [{"key": "region", "field": "account.region"}],
                "values": [
                    {"key": "avg", "fn": "avg", "field": "score"},
                    {"key": "median", "fn": "median", "field": "score"},
                    {"key": "different", "fn": "countDistinct", "field": "score"},
                ],
                "totals": ["rows"],
            })
        )
        .await,
        [
            "total",
            "north: 18.333333 20 3",
            "south: 22.5 22.5 2",
            "east: 1.666667 0 3",
            "-: 45 45 2",
            // Not 21.875, 21.375 and 10: the mean, the median and the sum of the rows.
            "total: 19.5 17.5 9",
        ]
    );
    h.stop().await;
}

/// [`Stored`], and a write another connection commits before the second dataset's statement.
struct Interrupted<'a, 't> {
    stored: Stored<'a, 't>,
    h: &'a Harness,
    write: String,
    groups: usize,
}

impl Reads for Interrupted<'_, '_> {
    type Error = EngineError;

    fn extent<'a>(&'a mut self, extent: &'a Extent) -> Answer<'a, Vec<Option<(String, String)>>, EngineError> {
        self.stored.extent(extent)
    }

    fn top<'a>(&'a mut self, top: &'a Top) -> Answer<'a, Vec<Pick>, EngineError> {
        self.stored.top(top)
    }

    fn groups<'a>(&'a mut self, groups: &'a Groups) -> Answer<'a, Vec<Group>, EngineError> {
        Box::pin(async move {
            self.groups += 1;
            if self.groups == 2 {
                self.h.tdb.run_as_platform(&self.write).await;
            }
            self.stored.groups(groups).await
        })
    }

    fn records<'a>(&'a mut self, records: &'a Records) -> Answer<'a, Vec<Row>, EngineError> {
        self.stored.records(records)
    }

    fn labels<'a>(&'a mut self, labels: &'a [Labels]) -> Answer<'a, Vec<Vec<String>>, EngineError> {
        self.stored.labels(labels)
    }
}

/// `POST report-previews` of `datasets`; the answer's attributes.
pub(super) async fn preview(h: &Harness, datasets: &Value) -> Value {
    let definition = json!({"schemaVersion": 1, "datasets": datasets});
    let body = json!({"data": {"type": "report-previews", "attributes": {"definition": definition}}});
    let (status, body) = h.call(Method::POST, "report-previews", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["data"]["attributes"].clone()
}

/// R25: every dataset of a run reads one snapshot, though a write commits between two of them;
/// and a preview's checks read the snapshot its datasets do.
#[sqlx::test(migrations = false)]
async fn one_snapshot(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let world = stored_sales(&h, &json!({})).await;
    let deals = stored_table(&h, &world.all["deals"]);
    // Two deals of the world, by their amounts.
    let remove = |minor: u32| format!("DELETE FROM {deals} WHERE amount = {minor}");
    let count = |key: &str, collection: &str| json!({"key": key, "collection": collection, "values": [{"key": "n", "fn": "count"}]});
    let both = json!([count("one", "deals"), count("two", "deals")]);
    let counts = |result: &Value| {
        let datasets = result["datasets"].as_array().unwrap();
        datasets
            .iter()
            .map(|d| d["cells"][0][0][0]["value"].clone())
            .collect::<Vec<_>>()
    };
    let definition = json!({"schemaVersion": 1, "datasets": both});
    let mut tx =
        h.db.begin_tenant_read(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let mut reads = Interrupted {
        stored: Stored { tx: &mut tx },
        h: &h,
        write: remove(1000),
        groups: 0,
    };
    let result = world.run_with(&definition, &json!({}), &mut reads).await.unwrap();
    assert_eq!(reads.groups, 2);
    assert_eq!(counts(&result), [json!("11"), json!("11")]);
    drop(tx);
    let result = run_stored(&h, &world, &definition, &json!({})).await.unwrap();
    assert_eq!(counts(&result), [json!("10"), json!("10")], "the write did commit");

    // The route: the write commits while the second collection's access is decided.
    h.rules
        .lock()
        .unwrap()
        .delay_on
        .insert("budgets".to_owned(), Duration::from_millis(1500));
    let datasets = json!([count("one", "deals"), count("plan", "budgets"), count("two", "deals")]);
    let (result, ()) = tokio::join!(preview(&h, &datasets), async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        h.tdb.run_as_platform(&remove(2000)).await;
    });
    let found = counts(&result);
    assert_eq!((&found[0], &found[2]), (&json!("10"), &json!("10")), "{result}");
    h.rules.lock().unwrap().delay_on.clear();
    assert_eq!(counts(&preview(&h, &datasets).await)[0], json!("9"));
    h.stop().await;
}

/// R40: a run past `reports.max-live-seconds` ends the statement that runs, keeps the datasets
/// that finished, labels included, and says which did not.
#[sqlx::test(migrations = false)]
async fn finished_datasets_survive_a_timeout(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("reports.max-live-seconds", "2")]).await;
    let world = stored_sales(&h, &json!({})).await;
    let view = h.settings.tenant(h.scope.id()).await.unwrap();
    assert_eq!(view.u64_or("reports.max-live-seconds", 7), 2);
    let datasets = json!([
        {"key": "won", "collection": "deals", "rows": [{"key": "account", "field": "account"}],
         "values": [{"key": "n", "fn": "count"}], "totals": ["rows"]},
        {"key": "plan", "collection": "budgets", "values": [{"key": "n", "fn": "count"}]},
        {"key": "late", "collection": "deals", "values": [{"key": "n", "fn": "count"}]},
    ]);
    // Another transaction holds the second dataset's table: its statement waits until the run ends.
    let mut holder = h.tdb.admin().await;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "BEGIN; LOCK TABLE {} IN ACCESS EXCLUSIVE MODE",
        stored_table(&h, &world.all["budgets"])
    )))
    .execute(&mut holder)
    .await
    .unwrap();
    let started = std::time::Instant::now();
    let result = preview(&h, &datasets).await;
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(1500) && took < Duration::from_secs(6),
        "{took:?}"
    );
    let datasets = result["datasets"].as_array().unwrap();
    let statuses: Vec<&str> = datasets.iter().map(|d| d["status"].as_str().unwrap()).collect();
    assert_eq!(statuses, ["ok", "timedOut", "timedOut"], "{result}");
    assert_eq!(testing::table(&datasets[0]).last().unwrap(), "total: 11");
    assert_eq!(datasets[0]["rows"][0]["keys"][0]["label"], "Acme", "{result}");
    assert!(
        datasets[1]["hint"].is_string() && datasets[1].get("cells").is_none(),
        "{result}"
    );
    h.stop().await;
}
