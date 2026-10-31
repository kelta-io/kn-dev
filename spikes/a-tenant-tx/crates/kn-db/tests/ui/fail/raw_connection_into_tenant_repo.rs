// A tenant repository function must not accept a raw connection or a plain sqlx transaction.
use kn_db::{CollectionDef, QueryRequest, Value, insert, query};
use sqlx::{Connection, PgConnection};

async fn run(def: &CollectionDef) {
    let mut conn = PgConnection::connect("postgres://localhost/x").await.unwrap();
    query(&mut conn, def, &QueryRequest::default()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    insert(&mut tx, def, &[("title", Value::Null)]).await.unwrap();
}

fn main() {}
