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
