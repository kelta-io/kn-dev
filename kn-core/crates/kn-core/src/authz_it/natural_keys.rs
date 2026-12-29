//! A duplicate of a system collection's one-field natural key is refused at the key (kn-dev spec
//! p1/08 C23): the field is `unique` in the package, so the pipeline answers `400` `unique` and a
//! race that passes it answers `409 UNIQUE_VIOLATION`, never a `500` for an unmapped constraint.

use core_query::constraint::unique_field;

use super::*;

/// An index: its table, its name, its columns.
type Index = (String, String, Option<Vec<Option<String>>>);

/// Every unique index of `public` that a natural key could be: not partial, not the primary key.
/// Its key columns without `tenant_id`; an expression has no column, so it reads as null.
const INDEXES: &str = "SELECT t.relname::text, i.relname::text, \
        array_agg(a.attname::text ORDER BY k.n) FILTER (WHERE a.attname IS DISTINCT FROM 'tenant_id') \
     FROM pg_index x JOIN pg_class t ON t.oid = x.indrelid JOIN pg_class i ON i.oid = x.indexrelid \
     JOIN pg_namespace s ON s.oid = t.relnamespace AND s.nspname = 'public' \
     CROSS JOIN LATERAL unnest(x.indkey::int2[]) WITH ORDINALITY AS k (attnum, n) \
     LEFT JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = k.attnum AND k.attnum <> 0 \
     WHERE x.indisunique AND NOT x.indisprimary AND x.indpred IS NULL \
     GROUP BY t.relname, i.relname ORDER BY i.relname";

/// The guard: the unique constraint on a system collection's one-field natural key maps to the
/// field. A read-only collection is out of it: its own routes write it and word their refusals.
#[sqlx::test(migrations = false)]
async fn every_one_field_natural_key_maps_its_constraint(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut admin = h.tdb.admin().await;
    let indexes: Vec<Index> = sqlx::query_as(INDEXES).fetch_all(&mut admin).await.unwrap();
    let mut wrong = Vec::new();
    let mut checked = 0;
    for collection in h.registry.collections().iter().filter(|c| !c.spec.read_only) {
        let [key] = collection.natural_key().try_into().unwrap_or_else(|_| [String::new()]);
        let Some(field) = collection.field(&key) else { continue };
        for (_, name, _) in indexes.iter().filter(|(table, _, columns)| {
            table == collection.table() && *columns == Some(vec![Some(field.column.clone())])
        }) {
            checked += 1;
            if unique_field(collection, name) != Some(key.as_str()) {
                wrong.push(format!("{}: {name} is not mapped to {key}", collection.name()));
            }
        }
    }
    assert!(checked > 40, "only {checked} constraints checked");
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A second record by a taken key is told so at its key.
#[sqlx::test(migrations = false)]
async fn a_taken_natural_key_is_refused_at_the_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    use base64::Engine as _;

    let h = Harness::new(pool, connect).await;
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13];
    png.extend_from_slice(b"IHDR\0\0\0\x10\0\0\0\x10\x08\x06\0\0\0\0\0\0\0");
    let content = base64::engine::general_purpose::STANDARD.encode(png);
    let fields = json!([{"name": "title", "type": "STRING"}]);
    let path = definitions_path(&h.b, None);
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.b,
            Some(h.b.admin),
            Some(definition("invoices", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let levels = json!([{"key": "node", "collection": "org-nodes", "label": "name"}]);
    // In order: a template names the node type made before it.
    let items = [
        (
            "document-assets",
            "key",
            json!({"key": "twice", "label": "Twice", "mediaType": "image/png", "content": content}),
        ),
        (
            "erasure-reasons",
            "key",
            json!({"key": "twice", "displayName": "Twice"}),
        ),
        (
            "metrics",
            "name",
            json!({"name": "twice", "displayName": "Twice", "collection": "invoices", "measure": {"kind": "count"}}),
        ),
        (
            "org-node-types",
            "name",
            json!({"name": "twice", "displayName": "Twice", "allowedParents": ["root"]}),
        ),
        (
            "org-node-templates",
            "name",
            json!({"name": "twice", "displayName": "Twice", "nodeType": "twice"}),
        ),
        (
            "ui-hierarchies",
            "name",
            json!({"name": "twice", "displayName": "Twice", "levels": levels}),
        ),
        (
            "ui-themes",
            "name",
            json!({"name": "twice", "displayName": "Twice", "tokens": node_settings::tokens()}),
        ),
        (
            "currencies",
            "code",
            json!({"code": "ZZZ", "name": "Twice", "exponent": 2}),
        ),
        (
            "auth-methods",
            "name",
            json!({"name": "twice", "kind": "magic-link", "userTypes": ["PORTAL"], "enabled": false}),
        ),
    ];
    let mut wrong = Vec::new();
    for (collection, key, item) in items {
        let (status, body) = h.post(&h.b, h.b.admin, collection, item.clone()).await;
        if status != StatusCode::CREATED {
            wrong.push(format!("{collection}: the first is {status} {body}"));
            continue;
        }
        let (status, body) = h.post(&h.b, h.b.admin, collection, item).await;
        let error = &body["errors"][0];
        let pointer = json!(format!("/data/attributes/{key}"));
        if (status, code(&body)) != (StatusCode::BAD_REQUEST, "unique") || error["source"]["pointer"] != pointer {
            wrong.push(format!("{collection}: the second is {status} {error}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
