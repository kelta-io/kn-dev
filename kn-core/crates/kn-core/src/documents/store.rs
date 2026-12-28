//! The only Rust that names the `document*` tables (kn-dev spec p6/12 C22–C24, C27, Generate
//! steps 8 and 9): plain statements in the caller's `TenantTx`, no pipeline, history or record
//! event. Every statement carries the tenant predicate.

use std::time::Duration;

use kn_db::TenantTx;
use serde_json::Value;
use sqlx::Row as _;
use uuid::Uuid;

/// Bytes a record used adds to a document's stored size (C23).
pub(crate) const BYTES_PER_RECORD: i64 = 64;

/// One `document` row.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row {
    pub(crate) id: Uuid,
    pub(crate) name: String,
    pub(crate) template: String,
    pub(crate) template_version: i32,
    pub(crate) collection: String,
    pub(crate) record: Uuid,
    pub(crate) locale: String,
    pub(crate) time_zone: String,
    pub(crate) page_count: i32,
    pub(crate) byte_size: i64,
    /// `None` for a form's: its digest is only in the sealed evidence (kn-dev spec p6/17 R31).
    pub(crate) sha256: Option<String>,
    /// The form document it was signed from (kn-dev spec p6/17 R26).
    pub(crate) form: Option<Uuid>,
    /// Microseconds since the epoch: nothing deletes it before (kn-dev spec p6/17 R33).
    pub(crate) keep_until_micros: Option<i64>,
    pub(crate) viewer_pages: i32,
    pub(crate) warnings: Value,
    pub(crate) generated_by: Uuid,
    pub(crate) actor_via: Option<Uuid>,
    pub(crate) generated_via: String,
    pub(crate) flow_run: Option<Uuid>,
    pub(crate) stored_bytes: i64,
    /// The snapshot the document names and its digest (kn-dev spec p10/07 R25).
    pub(crate) snapshot: Option<(Uuid, String)>,
    /// `created_at`, in microseconds since the epoch.
    pub(crate) created_micros: i64,
}

/// The columns of [`Row`], as a literal for `concat!`.
macro_rules! columns {
    () => {
        "SELECT id, name, template, template_version, collection, record, locale, time_zone, page_count, \
         byte_size, sha256, viewer_pages, warnings, generated_by, actor_via, generated_via, flow_run, stored_bytes, snapshot_id, snapshot_digest, \
         (SELECT f.id FROM form_document f WHERE f.tenant_id = document.tenant_id AND f.document_id = document.id) AS form, \
         (EXTRACT(EPOCH FROM keep_until) * 1000000)::bigint AS keep_until_micros, \
         (EXTRACT(EPOCH FROM created_at) * 1000000)::bigint AS created_micros FROM document "
    };
}

fn row_of(row: &sqlx::postgres::PgRow) -> Result<Row, sqlx::Error> {
    Ok(Row {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        template: row.try_get("template")?,
        template_version: row.try_get("template_version")?,
        collection: row.try_get("collection")?,
        record: row.try_get("record")?,
        locale: row.try_get("locale")?,
        time_zone: row.try_get("time_zone")?,
        page_count: row.try_get("page_count")?,
        byte_size: row.try_get("byte_size")?,
        sha256: row.try_get("sha256")?,
        form: row.try_get("form")?,
        keep_until_micros: row.try_get("keep_until_micros")?,
        viewer_pages: row.try_get("viewer_pages")?,
        warnings: row.try_get("warnings")?,
        generated_by: row.try_get("generated_by")?,
        actor_via: row.try_get("actor_via")?,
        generated_via: row.try_get("generated_via")?,
        flow_run: row.try_get("flow_run")?,
        stored_bytes: row.try_get("stored_bytes")?,
        snapshot: row
            .try_get::<Option<Uuid>, _>("snapshot_id")?
            .zip(row.try_get::<Option<String>, _>("snapshot_digest")?),
        created_micros: row.try_get("created_micros")?,
    })
}

/// The document `id`.
pub(crate) async fn by_id(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Row>, sqlx::Error> {
    let row = sqlx::query(concat!(columns!(), "WHERE tenant_id = $1 AND id = $2"))
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    row.as_ref().map(row_of).transpose()
}

/// The document of `generator` with idempotency key `key` (C16).
pub(crate) async fn by_key(tx: &mut TenantTx<'_>, generator: Uuid, key: &str) -> Result<Option<Row>, sqlx::Error> {
    let row = sqlx::query(concat!(
        columns!(),
        "WHERE tenant_id = $1 AND generated_by = $2 AND idempotency_key = $3"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(generator)
    .bind(key)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(row_of).transpose()
}

/// The record's documents, newest first, after `after` (`created_at` microseconds and id), at
/// most `limit`.
pub(crate) async fn of_record(
    tx: &mut TenantTx<'_>,
    collection: &str,
    record: Uuid,
    after: Option<(i64, Uuid)>,
    limit: i64,
) -> Result<Vec<Row>, sqlx::Error> {
    let rows = sqlx::query(concat!(
        columns!(),
        "WHERE tenant_id = $1 AND collection = $2 AND record = $3 \
         AND ($4::bigint IS NULL OR ((EXTRACT(EPOCH FROM created_at) * 1000000)::bigint, id) < ($4, $5)) \
         ORDER BY created_at DESC, id DESC LIMIT $6"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(collection)
    .bind(record)
    .bind(after.map(|(micros, _)| micros))
    .bind(after.map_or(Uuid::nil(), |(_, id)| id))
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(row_of).collect()
}

/// One field a document used: its collection, its name at generation, and its `field` row.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub(crate) struct FieldUsed {
    pub(crate) collection: String,
    pub(crate) field: String,
    pub(crate) field_id: Option<Uuid>,
}

/// The fields `documents` used, by document.
pub(crate) async fn fields_of(
    tx: &mut TenantTx<'_>,
    documents: &[Uuid],
) -> Result<Vec<(Uuid, FieldUsed)>, sqlx::Error> {
    let rows: Vec<(Uuid, String, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT document_id, collection, field, field_id FROM document_field \
         WHERE tenant_id = $1 AND document_id = ANY($2) ORDER BY document_id, collection, field",
    )
    .bind(tx.tenant().as_uuid())
    .bind(documents)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(document, collection, field, field_id)| {
            (
                document,
                FieldUsed {
                    collection,
                    field,
                    field_id,
                },
            )
        })
        .collect())
}

/// The records `documents` used, by document.
pub(crate) async fn records_of(
    tx: &mut TenantTx<'_>,
    documents: &[Uuid],
) -> Result<Vec<(Uuid, String, Uuid)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT document_id, collection, record FROM document_record \
         WHERE tenant_id = $1 AND document_id = ANY($2) ORDER BY document_id, collection, record",
    )
    .bind(tx.tenant().as_uuid())
    .bind(documents)
    .fetch_all(tx.conn())
    .await
}

/// The sealed PDF of the form document's document `id`, and the row it is sealed for (kn-dev spec
/// p6/17 R31).
pub(crate) async fn sealed(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<(Uuid, Vec<u8>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, sealed FROM document_content WHERE tenant_id = $1 AND document_id = $2 AND sealed IS NOT NULL",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(tx.conn())
    .await
}

/// The PDF of `id`.
pub(crate) async fn content(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Vec<u8>>, sqlx::Error> {
    sqlx::query_scalar("SELECT pdf FROM document_content WHERE tenant_id = $1 AND document_id = $2 AND pdf IS NOT NULL")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
}

/// Viewer page `number` of `id`: width, height and PNG.
pub(crate) async fn page(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    number: i32,
) -> Result<Option<(i32, i32, Vec<u8>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT width, height, png FROM document_page WHERE tenant_id = $1 AND document_id = $2 AND number = $3",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(number)
    .fetch_optional(tx.conn())
    .await
}

/// `generated_via` of an attempt: `api` or `flow`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Via {
    Api,
    /// The flow tool `document.generate` (C29).
    Flow,
}

impl Via {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::Flow => "flow",
        }
    }
}

/// The hourly limits of Generate step 8.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rates {
    pub(crate) per_user: i64,
    pub(crate) per_tenant: i64,
    pub(crate) flow_per_tenant: i64,
}

/// Generate step 8's rates, in `tx` (its own short transaction): the user's lock, then the
/// tenant's, then one statement that prunes the hour's older rows and inserts this attempt only
/// when every count is under its limit. `Ok(Ok(id))` is the attempt; `Ok(Err(seconds))` a
/// refusal with its `Retry-After`.
pub(crate) async fn spend(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    via: Via,
    rates: Rates,
) -> Result<Result<Uuid, u64>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('kn-documents-rate:' || $1::text, 0))")
        .bind(user)
        .execute(tx.conn())
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('kn-documents-rate-tenant:' || $1::text, 0))")
        .bind(tenant)
        .execute(tx.conn())
        .await?;
    let id = Uuid::now_v7();
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "WITH pruned AS (DELETE FROM document_attempt WHERE tenant_id = $1 AND created_at < now() - interval '1 hour'), \
              counts AS (SELECT \
                 count(*) FILTER (WHERE user_id = $2 AND via = 'api') AS mine, \
                 count(*) FILTER (WHERE via = 'api') AS api, \
                 count(*) FILTER (WHERE via = 'flow') AS flow \
                 FROM document_attempt WHERE tenant_id = $1 AND created_at >= now() - interval '1 hour') \
         INSERT INTO document_attempt (id, tenant_id, user_id, via) \
         SELECT $3, $1, $2, $4 FROM counts \
         WHERE CASE WHEN $4 = 'api' THEN mine < $5 AND api < $6 ELSE flow < $7 END \
         RETURNING id",
    )
    .bind(tenant)
    .bind(user)
    .bind(id)
    .bind(via.as_str())
    .bind(rates.per_user)
    .bind(rates.per_tenant)
    .bind(rates.flow_per_tenant)
    .fetch_optional(tx.conn())
    .await?;
    if let Some(id) = inserted {
        return Ok(Ok(id));
    }
    // C35: the seconds until the (count − limit + 1)-th oldest counted row leaves the hour.
    let (scope_user, filter_via, limit) = match via {
        Via::Api => {
            let mine: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM document_attempt WHERE tenant_id = $1 AND user_id = $2 AND via = 'api' \
                 AND created_at >= now() - interval '1 hour'",
            )
            .bind(tenant)
            .bind(user)
            .fetch_one(tx.conn())
            .await?;
            if mine >= rates.per_user {
                (Some(user), "api", rates.per_user)
            } else {
                (None, "api", rates.per_tenant)
            }
        }
        Via::Flow => (None, "flow", rates.flow_per_tenant),
    };
    let wait: Option<f64> = sqlx::query_scalar(
        "SELECT EXTRACT(EPOCH FROM (created_at + interval '1 hour' - now()))::float8 FROM document_attempt \
         WHERE tenant_id = $1 AND via = $2 AND ($3::uuid IS NULL OR user_id = $3) \
         AND created_at >= now() - interval '1 hour' ORDER BY created_at OFFSET \
         GREATEST((SELECT count(*) FROM document_attempt WHERE tenant_id = $1 AND via = $2 \
                   AND ($3::uuid IS NULL OR user_id = $3) AND created_at >= now() - interval '1 hour') - $4, 0) LIMIT 1",
    )
    .bind(tenant)
    .bind(filter_via)
    .bind(scope_user)
    .bind(limit)
    .fetch_optional(tx.conn())
    .await?
    .flatten();
    Ok(Err(wait.map_or(1, |w| w.ceil().max(1.0) as u64)))
}

/// Takes back attempt `id` (a render that was refused admission spends nothing).
pub(crate) async fn refund(tx: &mut TenantTx<'_>, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM document_attempt WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// Takes the tenant's document lock (step 9, C23).
pub(crate) async fn lock_tenant(tx: &mut TenantTx<'_>) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('kn-documents:' || $1::text, 0))")
        .bind(tx.tenant().as_uuid())
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// The tenant's stored bytes (C23), under its lock.
pub(crate) async fn usage(tx: &mut TenantTx<'_>) -> Result<i64, sqlx::Error> {
    let bytes: Option<i64> = sqlx::query_scalar("SELECT bytes FROM document_usage WHERE tenant_id = $1")
        .bind(tx.tenant().as_uuid())
        .fetch_optional(tx.conn())
        .await?;
    Ok(bytes.unwrap_or(0))
}

/// Moves the tenant's stored bytes by `delta`, never below zero.
pub(crate) async fn add_usage(tx: &mut TenantTx<'_>, delta: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO document_usage (id, tenant_id, bytes) VALUES ($1, $2, GREATEST($3, 0)) \
         ON CONFLICT (tenant_id) DO UPDATE SET bytes = GREATEST(document_usage.bytes + $3, 0), updated_at = now()",
    )
    .bind(Uuid::now_v7())
    .bind(tx.tenant().as_uuid())
    .bind(delta)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// The node record `record` of user collection `collection` sits at, read through `tx`'s binding
/// (kn-dev spec p9/06 R32); `None` when the binding does not read it.
pub(crate) async fn record_node(
    tx: &mut TenantTx<'_>,
    collection: &str,
    record: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    let table = tx
        .user_table(collection)
        .map_err(|e| sqlx::Error::Protocol(e.to_string()))?
        .quoted();
    let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
        "SELECT t.{} FROM {table} AS t WHERE t.tenant_id = ",
        core_model::tree::ORG_NODE_COLUMN
    ));
    qb.push_bind(tx.tenant().as_uuid())
        .push(" AND t.id = ")
        .push_bind(record);
    qb.build_query_scalar().fetch_optional(tx.conn()).await
}

/// A document's bytes: in the clear, or a form's, sealed for the content row it names.
#[derive(Clone, Copy)]
pub(crate) enum Bytes<'a> {
    Plain(&'a [u8]),
    Sealed(Uuid, &'a [u8]),
}

/// A document to insert with its bytes, pages, fields and records (step 9).
pub(crate) struct NewDocument<'a> {
    pub(crate) row: &'a Row,
    /// The source record's node at generation (kn-dev spec p9/06 R32).
    pub(crate) org_node: Uuid,
    pub(crate) idempotency_key: Option<&'a str>,
    pub(crate) pdf: Bytes<'a>,
    pub(crate) pages: &'a [(i32, i32, i32, Vec<u8>)],
    pub(crate) fields: &'a [FieldUsed],
    pub(crate) records: &'a [(String, Uuid)],
}

/// Inserts `new`; `false` when a concurrent repeat of its idempotency key won (C16).
pub(crate) async fn insert(tx: &mut TenantTx<'_>, new: &NewDocument<'_>) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row = new.row;
    let inserted = sqlx::query(
        "INSERT INTO document (id, tenant_id, name, template, template_version, collection, record, locale, time_zone, \
         page_count, byte_size, sha256, viewer_pages, warnings, generated_by, actor_via, generated_via, flow_run, \
         idempotency_key, stored_bytes, created_by, updated_by, org_node_id, snapshot_id, snapshot_digest, kind, keep_until) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $15, $15, $21, $22, $23, $24, \
         timestamptz 'epoch' + $25::bigint * interval '1 microsecond') \
         ON CONFLICT (tenant_id, generated_by, idempotency_key) WHERE idempotency_key IS NOT NULL DO NOTHING",
    )
    .bind(row.id)
    .bind(tenant)
    .bind(&row.name)
    .bind(&row.template)
    .bind(row.template_version)
    .bind(&row.collection)
    .bind(row.record)
    .bind(&row.locale)
    .bind(&row.time_zone)
    .bind(row.page_count)
    .bind(row.byte_size)
    .bind(&row.sha256)
    .bind(row.viewer_pages)
    .bind(&row.warnings)
    .bind(row.generated_by)
    .bind(row.actor_via)
    .bind(&row.generated_via)
    .bind(row.flow_run)
    .bind(new.idempotency_key)
    .bind(row.stored_bytes)
    .bind(new.org_node)
    .bind(row.snapshot.as_ref().map(|(id, _)| *id))
    .bind(row.snapshot.as_ref().map(|(_, digest)| digest.as_str()))
    .bind(match new.pdf {
        Bytes::Plain(_) => "generated",
        Bytes::Sealed(..) => "form",
    })
    .bind(row.keep_until_micros)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if inserted == 0 {
        return Ok(false);
    }
    let (content, plain, sealed) = match new.pdf {
        Bytes::Plain(pdf) => (Uuid::now_v7(), Some(pdf), None),
        Bytes::Sealed(id, envelope) => (id, None, Some(envelope)),
    };
    sqlx::query("INSERT INTO document_content (id, tenant_id, document_id, pdf, sealed) VALUES ($1, $2, $3, $4, $5)")
        .bind(content)
        .bind(tenant)
        .bind(row.id)
        .bind(plain)
        .bind(sealed)
        .execute(tx.conn())
        .await?;
    for (number, width, height, png) in new.pages {
        sqlx::query(
            "INSERT INTO document_page (id, tenant_id, document_id, number, width, height, png) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(Uuid::now_v7())
        .bind(tenant)
        .bind(row.id)
        .bind(number)
        .bind(width)
        .bind(height)
        .bind(png)
        .execute(tx.conn())
        .await?;
    }
    let ids = |n: usize| -> Vec<Uuid> { (0..n).map(|_| Uuid::now_v7()).collect() };
    let collections: Vec<&str> = new.fields.iter().map(|f| f.collection.as_str()).collect();
    let names: Vec<&str> = new.fields.iter().map(|f| f.field.as_str()).collect();
    let field_ids: Vec<Option<Uuid>> = new.fields.iter().map(|f| f.field_id).collect();
    sqlx::query(
        "INSERT INTO document_field (id, tenant_id, document_id, collection, field, field_id) \
         SELECT f.id, $1, $2, f.c, f.n, f.fid FROM unnest($3::uuid[], $4::text[], $5::text[], $6::uuid[]) AS f(id, c, n, fid)",
    )
    .bind(tenant)
    .bind(row.id)
    .bind(ids(new.fields.len()))
    .bind(&collections)
    .bind(&names)
    .bind(&field_ids)
    .execute(tx.conn())
    .await?;
    let record_collections: Vec<&str> = new.records.iter().map(|(c, _)| c.as_str()).collect();
    let record_ids: Vec<Uuid> = new.records.iter().map(|(_, id)| *id).collect();
    sqlx::query(
        "INSERT INTO document_record (id, tenant_id, document_id, collection, record) \
         SELECT r.id, $1, $2, r.c, r.r FROM unnest($3::uuid[], $4::text[], $5::uuid[]) AS r(id, c, r)",
    )
    .bind(tenant)
    .bind(row.id)
    .bind(ids(new.records.len()))
    .bind(&record_collections)
    .bind(&record_ids)
    .execute(tx.conn())
    .await?;
    Ok(true)
}

/// Deletes document `id` with its content, pages, fields, records and view windows (the
/// foreign keys cascade); its stored bytes, or `None` when it was gone.
pub(crate) async fn delete(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("DELETE FROM document WHERE tenant_id = $1 AND id = $2 RETURNING stored_bytes")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
}

/// Records a view of `document` by `reader` (C27): `true` when the window was open or had
/// passed, so the read writes `document.viewed`.
pub(crate) async fn viewed(
    tx: &mut TenantTx<'_>,
    document: Uuid,
    reader: Uuid,
    window: Duration,
) -> Result<bool, sqlx::Error> {
    let written: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO document_view (id, tenant_id, document_id, reader, viewed_at, created_by, updated_by) \
         VALUES ($1, $2, $3, $4, now(), $4, $4) \
         ON CONFLICT (tenant_id, document_id, reader) DO UPDATE SET viewed_at = now(), updated_at = now() \
         WHERE document_view.viewed_at <= now() - make_interval(secs => $5) \
         RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(tx.tenant().as_uuid())
    .bind(document)
    .bind(reader)
    .bind(window.as_secs_f64())
    .fetch_optional(tx.conn())
    .await?;
    Ok(written.is_some())
}

/// The current history version of `document-templates` row `id` (C7): `collection_id` is the
/// template collection's row.
pub(crate) async fn template_version(tx: &mut TenantTx<'_>, collection_id: Uuid, id: Uuid) -> Result<i32, sqlx::Error> {
    let version: Option<i32> = sqlx::query_scalar(
        "SELECT max(version_number) FROM record_version WHERE tenant_id = $1 AND collection_id = $2 AND record_id = $3",
    )
    .bind(tx.tenant().as_uuid())
    .bind(collection_id)
    .bind(id)
    .fetch_one(tx.conn())
    .await?;
    Ok(version.unwrap_or(1).max(1))
}

/// The generator's own `locale` and `timezone` (C14).
pub(crate) async fn user_locale(
    tx: &mut TenantTx<'_>,
    user: Uuid,
) -> Result<(Option<String>, Option<String>), sqlx::Error> {
    let row: Option<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT locale, timezone FROM platform_user WHERE tenant_id = $1 AND id = $2")
            .bind(tx.tenant().as_uuid())
            .bind(user)
            .fetch_optional(tx.conn())
            .await?;
    Ok(row.unwrap_or_default())
}

/// Deletes the documents of record `record` of `collection` (C28: a record's own documents,
/// never the ones that only used it); each one's id, template and freed bytes.
pub(crate) async fn delete_of_record(
    tx: &mut TenantTx<'_>,
    collection: &str,
    record: Uuid,
) -> Result<Vec<(Uuid, String, i64)>, sqlx::Error> {
    sqlx::query_as(
        "DELETE FROM document WHERE tenant_id = $1 AND collection = $2 AND record = $3 \
         RETURNING id, template, stored_bytes",
    )
    .bind(tx.tenant().as_uuid())
    .bind(collection)
    .bind(record)
    .fetch_all(tx.conn())
    .await
}

/// Deletes every document of `collection` (C28: the collection's delete); each one's id,
/// template, record and freed bytes.
pub(crate) async fn delete_of_collection(
    tx: &mut TenantTx<'_>,
    collection: &str,
) -> Result<Vec<(Uuid, String, Uuid, i64)>, sqlx::Error> {
    sqlx::query_as(
        "DELETE FROM document WHERE tenant_id = $1 AND collection = $2 \
         RETURNING id, template, record, stored_bytes",
    )
    .bind(tx.tenant().as_uuid())
    .bind(collection)
    .fetch_all(tx.conn())
    .await
}

/// Deletes at most `limit` `document_attempt` rows older than an hour (C28); how many.
pub(crate) async fn prune_attempts(tx: &mut TenantTx<'_>, limit: i64) -> Result<u64, sqlx::Error> {
    let done = sqlx::query(
        "DELETE FROM document_attempt WHERE tenant_id = $1 AND id IN ( \
           SELECT id FROM document_attempt WHERE tenant_id = $1 AND created_at < now() - interval '1 hour' \
           ORDER BY created_at LIMIT $2 FOR UPDATE SKIP LOCKED)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(limit)
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected())
}

/// The latest `keepUntil` still ahead among the documents of `collection`, or of its `record`
/// only, with that document's time zone (kn-dev spec p6/17 R33).
pub(crate) async fn kept(
    tx: &mut TenantTx<'_>,
    collection: &str,
    record: Option<Uuid>,
) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT (EXTRACT(EPOCH FROM keep_until) * 1000000)::bigint, time_zone FROM document \
         WHERE tenant_id = $1 AND collection = $2 AND ($3::uuid IS NULL OR record = $3) AND keep_until > now() \
         ORDER BY keep_until DESC LIMIT 1",
    )
    .bind(tx.tenant().as_uuid())
    .bind(collection)
    .bind(record)
    .fetch_optional(tx.conn())
    .await
}

/// The kept documents of the records erasure request `request` names, soonest to go first, at
/// most `limit` (kn-dev spec p6/17 R33): id, `keepUntil` in microseconds and time zone.
pub(crate) async fn kept_of_erasure(
    tx: &mut TenantTx<'_>,
    request: Uuid,
    limit: i64,
) -> Result<Vec<(Uuid, i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT d.id, (EXTRACT(EPOCH FROM d.keep_until) * 1000000)::bigint, d.time_zone FROM document d \
         WHERE d.tenant_id = $1 AND d.keep_until > now() AND EXISTS (SELECT 1 FROM erasure_request_item i \
           WHERE i.tenant_id = d.tenant_id AND i.request_id = $2 AND i.collection = d.collection AND i.record_id = d.record) \
         ORDER BY d.keep_until, d.id LIMIT $3",
    )
    .bind(tx.tenant().as_uuid())
    .bind(request)
    .bind(limit)
    .fetch_all(tx.conn())
    .await
}

/// What a legal hold keeps (kn-dev spec p6/17 R33): the held collections and records.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Held<'a> {
    pub(crate) collections: &'a [String],
    pub(crate) records: &'a [Uuid],
}

/// The condition of a document retention may delete: older than `$2`, past its `keepUntil`, and
/// no signed form of a held record (`$3`, `$4`).
macro_rules! older {
    ($select:literal, $rest:literal) => {
        concat!(
            "SELECT ",
            $select,
            " FROM document WHERE tenant_id = $1 \
             AND created_at < timestamptz 'epoch' + $2::bigint * interval '1 microsecond' \
             AND (keep_until IS NULL OR keep_until <= now()) \
             AND NOT (kind = 'form' AND (collection = ANY($3) OR record = ANY($4)))",
            $rest
        )
    };
}

/// How many documents generated before `cutoff` (microseconds since the epoch) may go.
pub(crate) async fn count_older(tx: &mut TenantTx<'_>, cutoff: i64, held: Held<'_>) -> Result<u64, sqlx::Error> {
    let count: i64 = sqlx::query_scalar(older!("count(*)", ""))
        .bind(tx.tenant().as_uuid())
        .bind(cutoff)
        .bind(held.collections)
        .bind(held.records)
        .fetch_one(tx.conn())
        .await?;
    Ok(u64::try_from(count).unwrap_or(0))
}

/// At most `limit` documents generated before `cutoff` that may go, oldest first, locked.
pub(crate) async fn older(
    tx: &mut TenantTx<'_>,
    cutoff: i64,
    held: Held<'_>,
    limit: i64,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(older!("id", " ORDER BY created_at, id LIMIT $5 FOR UPDATE SKIP LOCKED"))
        .bind(tx.tenant().as_uuid())
        .bind(cutoff)
        .bind(held.collections)
        .bind(held.records)
        .bind(limit)
        .fetch_all(tx.conn())
        .await
}

/// Deletes the documents `ids`; each one's id, template, collection, record and freed bytes.
pub(crate) async fn delete_all(
    tx: &mut TenantTx<'_>,
    ids: &[Uuid],
) -> Result<Vec<(Uuid, String, String, Uuid, i64)>, sqlx::Error> {
    sqlx::query_as(
        "DELETE FROM document WHERE tenant_id = $1 AND id = ANY($2) \
         RETURNING id, template, collection, record, stored_bytes",
    )
    .bind(tx.tenant().as_uuid())
    .bind(ids)
    .fetch_all(tx.conn())
    .await
}
