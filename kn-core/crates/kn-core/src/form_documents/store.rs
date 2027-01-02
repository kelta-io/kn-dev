//! The only Rust that names `form_document`, `form_review`, `form_evidence` and
//! `form_template_revision`, besides the re-wrap of their sealed columns
//! ([`crate::protection::documents`]) (kn-dev spec p6/17 R7, R10, R16, R24). Plain statements in
//! the caller's `TenantTx`; every statement carries the tenant predicate. Sealed columns come and
//! go as envelopes: [`super::seal`] is the only place that opens one.

use std::time::Duration;

use core_documents::forms::layout::Drawing;
use kn_db::{PlatformTx, TenantId, TenantTx};
use serde_json::{Map, Value};
use sqlx::Row as _;
use uuid::Uuid;

/// A form document's status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Draft,
    InReview,
    Signed,
}

impl Status {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::InReview => "in-review",
            Self::Signed => "signed",
        }
    }

    pub(crate) fn of(text: &str) -> Option<Self> {
        [Self::Draft, Self::InReview, Self::Signed]
            .into_iter()
            .find(|status| status.as_str() == text)
    }
}

/// One `form_document` row with its revision's two permissions; never its answers.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FormRow {
    pub(crate) id: Uuid,
    pub(crate) org_node: Uuid,
    pub(crate) revision_id: Uuid,
    pub(crate) template_id: Uuid,
    pub(crate) template: String,
    pub(crate) template_version: i32,
    pub(crate) label: String,
    pub(crate) collection: String,
    pub(crate) record: Uuid,
    pub(crate) signer: Uuid,
    pub(crate) status: Status,
    /// The `ETag`'s counter.
    pub(crate) revision: i32,
    pub(crate) document: Option<Uuid>,
    /// `permission` of the revision; `None` is `START_FORM_DOCUMENTS`.
    pub(crate) permission: Option<String>,
    /// Microseconds since the epoch.
    pub(crate) created_micros: i64,
    pub(crate) updated_micros: i64,
    pub(crate) signed_micros: Option<i64>,
}

macro_rules! form_columns {
    () => {
        "SELECT f.id, f.org_node_id, f.revision_id, f.template_id, f.template, f.template_version, f.label, \
         f.collection, f.record, f.signer, f.status, f.revision, f.document_id, r.definition->>'permission' AS permission, \
         (EXTRACT(EPOCH FROM f.created_at) * 1000000)::bigint AS created_micros, \
         (EXTRACT(EPOCH FROM f.updated_at) * 1000000)::bigint AS updated_micros, \
         (EXTRACT(EPOCH FROM f.signed_at) * 1000000)::bigint AS signed_micros \
         FROM form_document f JOIN form_template_revision r ON r.tenant_id = f.tenant_id AND r.id = f.revision_id "
    };
}

fn form_of(row: &sqlx::postgres::PgRow) -> Result<FormRow, sqlx::Error> {
    let status: String = row.try_get("status")?;
    Ok(FormRow {
        id: row.try_get("id")?,
        org_node: row.try_get("org_node_id")?,
        revision_id: row.try_get("revision_id")?,
        template_id: row.try_get("template_id")?,
        template: row.try_get("template")?,
        template_version: row.try_get("template_version")?,
        label: row.try_get("label")?,
        collection: row.try_get("collection")?,
        record: row.try_get("record")?,
        signer: row.try_get("signer")?,
        status: Status::of(&status).ok_or_else(|| sqlx::Error::Protocol(format!("form status {status}")))?,
        revision: row.try_get("revision")?,
        document: row.try_get("document_id")?,
        permission: row.try_get("permission")?,
        created_micros: row.try_get("created_micros")?,
        updated_micros: row.try_get("updated_micros")?,
        signed_micros: row.try_get("signed_micros")?,
    })
}

/// The form document `id`; with `lock`, its row locked until the transaction ends (R21).
pub(crate) async fn form(tx: &mut TenantTx<'_>, id: Uuid, lock: bool) -> Result<Option<FormRow>, sqlx::Error> {
    let text = if lock {
        concat!(form_columns!(), "WHERE f.tenant_id = $1 AND f.id = $2 FOR UPDATE OF f")
    } else {
        concat!(form_columns!(), "WHERE f.tenant_id = $1 AND f.id = $2")
    };
    let row = sqlx::query(text)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    row.as_ref().map(form_of).transpose()
}

/// The forms of a page (R28), before the read check.
#[derive(Clone, Debug, Default)]
pub(crate) struct Filter<'a> {
    pub(crate) signer: Option<Uuid>,
    pub(crate) record: Option<(&'a str, Uuid)>,
    pub(crate) status: Option<Status>,
    pub(crate) template: Option<&'a str>,
}

/// Newest first, after `after` (`created_at` microseconds and id), at most `limit`.
pub(crate) async fn forms(
    tx: &mut TenantTx<'_>,
    filter: &Filter<'_>,
    after: Option<(i64, Uuid)>,
    limit: i64,
) -> Result<Vec<FormRow>, sqlx::Error> {
    let rows = sqlx::query(concat!(
        form_columns!(),
        "WHERE f.tenant_id = $1 AND ($2::uuid IS NULL OR f.signer = $2) \
         AND ($3::text IS NULL OR (f.collection = $3 AND f.record = $4)) \
         AND ($5::text IS NULL OR f.status = $5) AND ($6::text IS NULL OR f.template = $6) \
         AND ($7::bigint IS NULL OR ((EXTRACT(EPOCH FROM f.created_at) * 1000000)::bigint, f.id) < ($7, $8)) \
         ORDER BY f.created_at DESC, f.id DESC LIMIT $9"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(filter.signer)
    .bind(filter.record.map(|(collection, _)| collection))
    .bind(filter.record.map(|(_, record)| record))
    .bind(filter.status.map(Status::as_str))
    .bind(filter.template)
    .bind(after.map(|(micros, _)| micros))
    .bind(after.map_or(Uuid::nil(), |(_, id)| id))
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(form_of).collect()
}

/// The sealed answers of form `id`.
pub(crate) async fn answers(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Vec<u8>>, sqlx::Error> {
    sqlx::query_scalar("SELECT answers FROM form_document WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
}

/// The open form of `template`, record and signer (R10).
pub(crate) async fn open_form(
    tx: &mut TenantTx<'_>,
    template: &str,
    collection: &str,
    record: Uuid,
    signer: Uuid,
) -> Result<Option<FormRow>, sqlx::Error> {
    let row = sqlx::query(concat!(
        form_columns!(),
        "WHERE f.tenant_id = $1 AND f.template = $2 AND f.collection = $3 AND f.record = $4 AND f.signer = $5 \
         AND f.status <> 'signed'"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(template)
    .bind(collection)
    .bind(record)
    .bind(signer)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(form_of).transpose()
}

/// A form to insert.
#[derive(Debug)]
pub(crate) struct NewForm<'a> {
    pub(crate) id: Uuid,
    pub(crate) org_node: Uuid,
    pub(crate) revision_id: Uuid,
    pub(crate) template_id: Uuid,
    pub(crate) template: &'a str,
    pub(crate) template_version: i32,
    pub(crate) label: &'a str,
    pub(crate) collection: &'a str,
    pub(crate) record: Uuid,
    pub(crate) signer: Uuid,
    pub(crate) answers: &'a [u8],
    pub(crate) started_by: Uuid,
    pub(crate) actor_via: Option<Uuid>,
    pub(crate) flow_run: Option<Uuid>,
}

/// Inserts `new`; `false` when an open form of the same template, record and signer is there
/// (R10).
pub(crate) async fn insert(tx: &mut TenantTx<'_>, new: &NewForm<'_>) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "INSERT INTO form_document (id, tenant_id, org_node_id, revision_id, template_id, template, template_version, \
         label, collection, record, signer, status, answers, started_by, actor_via, started_via, flow_run, \
         created_by, updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, 'draft', $12, $13, $14, $15, $16, $13, $13) \
         ON CONFLICT (tenant_id, template, collection, record, signer) WHERE status <> 'signed' DO NOTHING",
    )
    .bind(new.id)
    .bind(tx.tenant().as_uuid())
    .bind(new.org_node)
    .bind(new.revision_id)
    .bind(new.template_id)
    .bind(new.template)
    .bind(new.template_version)
    .bind(new.label)
    .bind(new.collection)
    .bind(new.record)
    .bind(new.signer)
    .bind(new.answers)
    .bind(new.started_by)
    .bind(new.actor_via)
    .bind(if new.flow_run.is_some() { "flow" } else { "api" })
    .bind(new.flow_run)
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Stores the sealed `answers` of form `id`: the form is a draft again (R14).
pub(crate) async fn set_answers(tx: &mut TenantTx<'_>, id: Uuid, answers: &[u8], by: Uuid) -> Result<(), sqlx::Error> {
    end_review(tx, id).await?;
    sqlx::query(
        "UPDATE form_document SET answers = $3, status = 'draft', revision = revision + 1, updated_at = now(), \
         updated_by = $4 WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(answers)
    .bind(by)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Records the signer's open of form `id` (R30): `true` when the window was over.
pub(crate) async fn opened(tx: &mut TenantTx<'_>, id: Uuid, window: Duration) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE form_document SET opened_at = now() WHERE tenant_id = $1 AND id = $2 \
         AND (opened_at IS NULL OR opened_at <= now() - make_interval(secs => $3))",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(window.as_secs_f64())
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Deletes the unsigned form `id`; `false` when it was gone or signed.
pub(crate) async fn delete(tx: &mut TenantTx<'_>, id: Uuid) -> Result<bool, sqlx::Error> {
    let done = sqlx::query("DELETE FROM form_document WHERE tenant_id = $1 AND id = $2 AND status <> 'signed'")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected() == 1)
}

/// A form that went: its id, template, collection and record.
pub(crate) type Gone = (Uuid, String, String, Uuid);

/// Deletes the unsigned forms of `record` of `collection`, or every one of the collection (R34).
pub(crate) async fn delete_unsigned(
    tx: &mut TenantTx<'_>,
    collection: &str,
    record: Option<Uuid>,
) -> Result<Vec<Gone>, sqlx::Error> {
    sqlx::query_as(
        "DELETE FROM form_document WHERE tenant_id = $1 AND collection = $2 AND ($3::uuid IS NULL OR record = $3) \
         AND status <> 'signed' RETURNING id, template, collection, record",
    )
    .bind(tx.tenant().as_uuid())
    .bind(collection)
    .bind(record)
    .fetch_all(tx.conn())
    .await
}

/// The signed forms of `documents`, which go with them (R34).
pub(crate) async fn of_documents(tx: &mut TenantTx<'_>, documents: &[Uuid]) -> Result<Vec<Gone>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, template, collection, record FROM form_document WHERE tenant_id = $1 AND document_id = ANY($2)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(documents)
    .fetch_all(tx.conn())
    .await
}

/// How many unsigned forms were untouched since `cutoff` (microseconds since the epoch).
pub(crate) async fn count_untouched(tx: &mut TenantTx<'_>, cutoff: i64) -> Result<u64, sqlx::Error> {
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM form_document WHERE tenant_id = $1 AND status <> 'signed' \
         AND updated_at < timestamptz 'epoch' + $2::bigint * interval '1 microsecond'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(cutoff)
    .fetch_one(tx.conn())
    .await?;
    Ok(u64::try_from(count).unwrap_or(0))
}

/// Deletes at most `limit` unsigned forms untouched since `cutoff` (R34).
pub(crate) async fn delete_untouched(tx: &mut TenantTx<'_>, cutoff: i64, limit: i64) -> Result<Vec<Gone>, sqlx::Error> {
    sqlx::query_as(
        "DELETE FROM form_document WHERE tenant_id = $1 AND id IN ( \
           SELECT id FROM form_document WHERE tenant_id = $1 AND status <> 'signed' \
           AND updated_at < timestamptz 'epoch' + $2::bigint * interval '1 microsecond' \
           ORDER BY updated_at, id LIMIT $3 FOR UPDATE SKIP LOCKED) \
         RETURNING id, template, collection, record",
    )
    .bind(tx.tenant().as_uuid())
    .bind(cutoff)
    .bind(limit)
    .fetch_all(tx.conn())
    .await
}

/// Who may read a signed form's document (R28): its signer, and the `readPermission` of its
/// revision and of its template as it is now.
#[derive(Clone, Debug)]
pub(crate) struct ReadFacts {
    pub(crate) document: Uuid,
    pub(crate) signer: Uuid,
    pub(crate) permissions: Vec<String>,
}

/// [`ReadFacts`] of each form document among `documents`.
pub(crate) async fn read_facts(tx: &mut TenantTx<'_>, documents: &[Uuid]) -> Result<Vec<ReadFacts>, sqlx::Error> {
    let rows: Vec<(Uuid, Uuid, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT f.document_id, f.signer, r.definition->>'readPermission', t.read_permission \
         FROM form_document f \
         JOIN form_template_revision r ON r.tenant_id = f.tenant_id AND r.id = f.revision_id \
         LEFT JOIN form_template t ON t.tenant_id = f.tenant_id AND t.id = f.template_id \
         WHERE f.tenant_id = $1 AND f.document_id = ANY($2)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(documents)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(document, signer, pinned, current)| ReadFacts {
            document,
            signer,
            permissions: pinned.into_iter().chain(current).collect(),
        })
        .collect())
}

// ---- Revisions (R7) --------------------------------------------------------------------------

/// A pinned template version.
#[derive(Clone, Debug)]
pub(crate) struct Revision {
    /// The template's attributes without `source`, with each field's pinned `protected`.
    pub(crate) definition: Map<String, Value>,
    pub(crate) source_sha256: String,
    /// Every page's `[width, height]` in points.
    pub(crate) pages: Value,
}

/// The revision `id`, without its files.
pub(crate) async fn revision(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Revision>, sqlx::Error> {
    let row: Option<(Value, String, Value)> = sqlx::query_as(
        "SELECT definition, source_sha256, pages FROM form_template_revision WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(|(definition, source_sha256, pages)| Revision {
        definition: match definition {
            Value::Object(map) => map,
            _ => Map::new(),
        },
        source_sha256,
        pages,
    }))
}

/// The revision's source PDF.
pub(crate) async fn revision_source(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Vec<u8>>, sqlx::Error> {
    sqlx::query_scalar("SELECT source FROM form_template_revision WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
}

/// The revision's blank form (R25).
pub(crate) async fn revision_blank(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Vec<u8>>, sqlx::Error> {
    sqlx::query_scalar("SELECT blank FROM form_template_revision WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
}

/// Locks and answers the revision of `version` of template `id`, when a form was started with it.
/// The lock keeps the delete of its last form from taking it (migration 0442).
pub(crate) async fn reuse_revision(
    tx: &mut TenantTx<'_>,
    template: Uuid,
    version: i32,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM form_template_revision WHERE tenant_id = $1 AND template_id = $2 AND version = $3 FOR SHARE",
    )
    .bind(tx.tenant().as_uuid())
    .bind(template)
    .bind(version)
    .fetch_optional(tx.conn())
    .await
}

/// A revision to insert.
#[derive(Clone, Debug)]
pub(crate) struct NewRevision {
    pub(crate) template_id: Uuid,
    pub(crate) template: String,
    pub(crate) version: i32,
    pub(crate) definition: Value,
    pub(crate) source: Vec<u8>,
    pub(crate) blank: Vec<u8>,
    pub(crate) pages: Value,
}

/// Inserts `new`, or takes the row a concurrent start made; its id, locked either way.
pub(crate) async fn insert_revision(tx: &mut TenantTx<'_>, new: &NewRevision) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO form_template_revision (id, tenant_id, template_id, template, version, definition, source, \
         source_sha256, blank, pages) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
         ON CONFLICT (tenant_id, template_id, version) DO UPDATE SET updated_at = now() RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(tx.tenant().as_uuid())
    .bind(new.template_id)
    .bind(&new.template)
    .bind(new.version)
    .bind(&new.definition)
    .bind(&new.source)
    .bind(core_documents::sha256_hex(&new.source))
    .bind(&new.blank)
    .bind(&new.pages)
    .fetch_one(tx.conn())
    .await
}

// ---- What a layout's save keeps (kn-dev spec p6/18 R17) ----------------------------------------

/// Replaces the drawing of template `id`.
pub(crate) async fn put_drawing(tx: &mut TenantTx<'_>, id: Uuid, drawing: &Drawing) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO form_template_drawing (template_id, tenant_id, source, places, pages, request_sha256) \
         VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (template_id) DO UPDATE SET source = EXCLUDED.source, \
         places = EXCLUDED.places, pages = EXCLUDED.pages, request_sha256 = EXCLUDED.request_sha256, created_at = now()",
    )
    .bind(id)
    .bind(tx.tenant().as_uuid())
    .bind(&drawing.source)
    .bind(serde_json::json!(drawing.places))
    .bind(serde_json::json!(drawing.pages))
    .bind(&drawing.request_sha256)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// The drawing of template `id`; one that does not read as this version writes it is none.
pub(crate) async fn drawing(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Drawing>, sqlx::Error> {
    let row: Option<(Vec<u8>, Value, Value, String)> = sqlx::query_as(
        "SELECT source, places, pages, request_sha256 FROM form_template_drawing \
         WHERE tenant_id = $1 AND template_id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.and_then(|(source, places, pages, request_sha256)| {
        Some(Drawing {
            source,
            places: serde_json::from_value(places).ok()?,
            pages: serde_json::from_value(pages).ok()?,
            request_sha256,
        })
    }))
}

/// Drops the drawing of a template that is an uploaded PDF now.
pub(crate) async fn delete_drawing(tx: &mut TenantTx<'_>, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM form_template_drawing WHERE tenant_id = $1 AND template_id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// Whether the template a form was started from is there and active, with its window (R7, R15).
pub(crate) async fn template_now(
    tx: &mut TenantTx<'_>,
    template: Uuid,
) -> Result<Option<(bool, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT active, available_from::text, available_until::text FROM form_template WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(template)
    .fetch_optional(tx.conn())
    .await
}

// ---- Reviews (R16) ---------------------------------------------------------------------------

/// One `form_review` row without its sealed parts.
#[derive(Clone, Debug)]
pub(crate) struct ReviewRow {
    pub(crate) id: Uuid,
    pub(crate) form: Uuid,
    pub(crate) challenge_hash: Vec<u8>,
    pub(crate) content_digest: String,
    pub(crate) page_count: i32,
    pub(crate) expires_micros: i64,
}

/// The review `id` while it is live: not ended, not expired.
pub(crate) async fn review(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<ReviewRow>, sqlx::Error> {
    let row: Option<(Uuid, Uuid, Vec<u8>, String, i32, i64)> = sqlx::query_as(
        "SELECT id, form_document_id, challenge_hash, content_digest, page_count, \
         (EXTRACT(EPOCH FROM expires_at) * 1000000)::bigint \
         FROM form_review WHERE tenant_id = $1 AND id = $2 AND expires_at > clock_timestamp()",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(
        |(id, form, challenge_hash, content_digest, page_count, expires_micros)| ReviewRow {
            id,
            form,
            challenge_hash,
            content_digest,
            page_count,
            expires_micros,
        },
    ))
}

/// The review's sealed content.
pub(crate) async fn review_content(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Vec<u8>>, sqlx::Error> {
    sqlx::query_scalar("SELECT content FROM form_review WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
}

/// The review's sealed PDF.
pub(crate) async fn review_pdf(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Vec<u8>>, sqlx::Error> {
    sqlx::query_scalar("SELECT pdf FROM form_review WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
}

/// A review to insert.
#[derive(Debug)]
pub(crate) struct NewReview<'a> {
    pub(crate) id: Uuid,
    pub(crate) form: Uuid,
    pub(crate) challenge_hash: &'a [u8],
    pub(crate) content_digest: &'a str,
    pub(crate) content: &'a [u8],
    pub(crate) pdf: &'a [u8],
    pub(crate) page_count: i32,
    pub(crate) ttl: Duration,
    pub(crate) by: Uuid,
}

/// Ends the form's review, if it has one.
async fn end_review(tx: &mut TenantTx<'_>, form: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM form_review WHERE tenant_id = $1 AND form_document_id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(form)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// Ends the older review, stores `new` and puts the form `in-review`; when it expires, in
/// microseconds since the epoch.
pub(crate) async fn insert_review(tx: &mut TenantTx<'_>, new: &NewReview<'_>) -> Result<i64, sqlx::Error> {
    end_review(tx, new.form).await?;
    let expires: i64 = sqlx::query_scalar(
        "INSERT INTO form_review (id, tenant_id, form_document_id, challenge_hash, content_digest, content, pdf, \
         page_count, expires_at, created_by, updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, now() + make_interval(secs => $9), $10, $10) \
         RETURNING (EXTRACT(EPOCH FROM expires_at) * 1000000)::bigint",
    )
    .bind(new.id)
    .bind(tx.tenant().as_uuid())
    .bind(new.form)
    .bind(new.challenge_hash)
    .bind(new.content_digest)
    .bind(new.content)
    .bind(new.pdf)
    .bind(new.page_count)
    .bind(new.ttl.as_secs_f64())
    .bind(new.by)
    .fetch_one(tx.conn())
    .await?;
    sqlx::query(
        "UPDATE form_document SET status = 'in-review', revision = revision + 1, updated_at = now(), updated_by = $3 \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(new.form)
    .bind(new.by)
    .execute(tx.conn())
    .await?;
    Ok(expires)
}

// ---- Evidence (R24) --------------------------------------------------------------------------

/// One `form_evidence` row without its sealed part.
#[derive(Clone, Debug)]
pub(crate) struct EvidenceRow {
    pub(crate) id: Uuid,
    pub(crate) form: Uuid,
    pub(crate) signer: Uuid,
    pub(crate) method: String,
    pub(crate) challenge_hash: Vec<u8>,
    pub(crate) content_digest: String,
    pub(crate) signed_micros: i64,
}

macro_rules! evidence_columns {
    () => {
        "SELECT id, form_document_id, signer, method, challenge_hash, content_digest, \
         (EXTRACT(EPOCH FROM signed_at) * 1000000)::bigint FROM form_evidence "
    };
}

type EvidenceTuple = (Uuid, Uuid, Uuid, String, Vec<u8>, String, i64);

fn evidence_of(row: EvidenceTuple) -> EvidenceRow {
    let (id, form, signer, method, challenge_hash, content_digest, signed_micros) = row;
    EvidenceRow {
        id,
        form,
        signer,
        method,
        challenge_hash,
        content_digest,
        signed_micros,
    }
}

/// The evidence review `id` became.
pub(crate) async fn evidence_of_review(
    tx: &mut TenantTx<'_>,
    review: Uuid,
) -> Result<Option<EvidenceRow>, sqlx::Error> {
    let row: Option<EvidenceTuple> =
        sqlx::query_as(concat!(evidence_columns!(), "WHERE tenant_id = $1 AND review_id = $2"))
            .bind(tx.tenant().as_uuid())
            .bind(review)
            .fetch_optional(tx.conn())
            .await?;
    Ok(row.map(evidence_of))
}

/// The evidence of the signed form `id`, and its sealed part.
pub(crate) async fn evidence_of_form(
    tx: &mut TenantTx<'_>,
    form: Uuid,
) -> Result<Option<(EvidenceRow, Vec<u8>)>, sqlx::Error> {
    let row: Option<EvidenceTuple> = sqlx::query_as(concat!(
        evidence_columns!(),
        "WHERE tenant_id = $1 AND form_document_id = $2"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(form)
    .fetch_optional(tx.conn())
    .await?;
    let Some(row) = row.map(evidence_of) else {
        return Ok(None);
    };
    let sealed: Vec<u8> = sqlx::query_scalar("SELECT evidence FROM form_evidence WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(row.id)
        .fetch_one(tx.conn())
        .await?;
    Ok(Some((row, sealed)))
}

/// What a signature stores beside its document.
#[derive(Debug)]
pub(crate) struct NewEvidence<'a> {
    pub(crate) id: Uuid,
    pub(crate) form: Uuid,
    pub(crate) review: Uuid,
    pub(crate) challenge_hash: &'a [u8],
    pub(crate) signer: Uuid,
    pub(crate) method: &'a str,
    pub(crate) app: Option<&'a str>,
    pub(crate) content_digest: &'a str,
    pub(crate) signed_micros: i64,
    pub(crate) evidence: &'a [u8],
    pub(crate) document: Uuid,
}

/// Stores `new`, marks the form `signed` and ends its review (R21).
pub(crate) async fn sign(tx: &mut TenantTx<'_>, new: &NewEvidence<'_>) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "INSERT INTO form_evidence (id, tenant_id, form_document_id, review_id, challenge_hash, signer, method, app, \
         content_digest, signed_at, evidence, created_by, updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, timestamptz 'epoch' + $10::bigint * interval '1 microsecond', \
         $11, $6, $6)",
    )
    .bind(new.id)
    .bind(tenant)
    .bind(new.form)
    .bind(new.review)
    .bind(new.challenge_hash)
    .bind(new.signer)
    .bind(new.method)
    .bind(new.app)
    .bind(new.content_digest)
    .bind(new.signed_micros)
    .bind(new.evidence)
    .execute(tx.conn())
    .await?;
    sqlx::query(
        "UPDATE form_document SET status = 'signed', document_id = $3, \
         signed_at = timestamptz 'epoch' + $4::bigint * interval '1 microsecond', revision = revision + 1, \
         updated_at = now(), updated_by = $5 WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant)
    .bind(new.form)
    .bind(new.document)
    .bind(new.signed_micros)
    .bind(new.signer)
    .execute(tx.conn())
    .await?;
    end_review(tx, new.form).await
}

// ---- People ----------------------------------------------------------------------------------

/// `user` when it is an active person of the tenant (R9).
pub(crate) async fn active_person(tx: &mut TenantTx<'_>, user: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM platform_user WHERE tenant_id = $1 AND id = $2 AND status = 'ACTIVE' \
         AND user_type IN ('INTERNAL', 'PORTAL'))",
    )
    .bind(tx.tenant().as_uuid())
    .bind(user)
    .fetch_one(tx.conn())
    .await
}

/// The active user `email` names: a template's `runAs`.
pub(crate) async fn active_user(tx: &mut TenantTx<'_>, email: &str) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM platform_user WHERE tenant_id = $1 AND lower(email) = lower($2) AND status = 'ACTIVE'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(email)
    .fetch_optional(tx.conn())
    .await
}

/// The node of assignment `id`.
pub(crate) async fn assignment_node(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT org_node_id FROM org_assignment WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
}

/// Whether a form was started with `version` of template `id`.
pub(crate) async fn has_revision(tx: &mut TenantTx<'_>, template: Uuid, version: i32) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM form_template_revision WHERE tenant_id = $1 AND template_id = $2 AND version = $3)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(template)
    .bind(version)
    .fetch_one(tx.conn())
    .await
}

/// The signed forms of `record` of `collection`, or of the whole collection.
pub(crate) async fn signed_of(
    tx: &mut TenantTx<'_>,
    collection: &str,
    record: Option<Uuid>,
) -> Result<Vec<Gone>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, template, collection, record FROM form_document WHERE tenant_id = $1 AND collection = $2 \
         AND ($3::uuid IS NULL OR record = $3) AND status = 'signed'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(collection)
    .bind(record)
    .fetch_all(tx.conn())
    .await
}

/// The records of `collection` with a signed form.
pub(crate) async fn signed_records(tx: &mut TenantTx<'_>, collection: &str) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT record FROM form_document WHERE tenant_id = $1 AND collection = $2 AND status = 'signed'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(collection)
    .fetch_all(tx.conn())
    .await
}

/// Every revision's definition of `tenant`, for the migrate step `document-value-formats` (kn-dev
/// spec p8/45 R20).
pub(crate) async fn revision_definitions(
    tx: &mut PlatformTx<'_>,
    tenant: TenantId,
) -> Result<Vec<(Uuid, Value)>, sqlx::Error> {
    sqlx::query_as("SELECT id, definition FROM form_template_revision WHERE tenant_id = $1 ORDER BY id")
        .bind(tenant.as_uuid())
        .fetch_all(tx.conn())
        .await
}

/// Stores the rewritten `definition` of revision `id`: its formats only, never its source or blank
/// form (kn-dev spec p8/45 R20).
pub(crate) async fn set_revision_definition(
    tx: &mut PlatformTx<'_>,
    tenant: TenantId,
    id: Uuid,
    definition: &Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE form_template_revision SET definition = $3, updated_at = now() WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant.as_uuid())
    .bind(id)
    .bind(definition)
    .execute(tx.conn())
    .await
    .map(drop)
}
