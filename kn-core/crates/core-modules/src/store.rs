//! The two stores of module versions (spec p4/01 C15, rule 4, migration `0066_module_versions`):
//!
//! - The **platform registry**: `module_version`, its `module_version_file` rows and
//!   `module_blob`, written and read in a `PlatformTx` ([`platform`]). A tenant's request reads it
//!   with a labelled `begin_platform_read` ([`REGISTRY_READ`], [`BLOB_READ`]).
//! - A **tenant's own versions**: `tenant_module_version`, `tenant_module_version_file` and
//!   `tenant_module_blob`, with `tenant_id` and RLS, every access in a `TenantTx` ([`tenant`]).
//!
//! A blob is content-addressed by its `sha256` and belongs to one store: a tenant's blob is never
//! shared with another tenant or the platform. Blobs sit behind the [`ModuleBlobs`] port
//! ([`PgBlobs`] keeps them as `bytea`); deleting a version drops, in the same transaction, the
//! blobs no other version of its store references.

use std::collections::{BTreeMap, BTreeSet};

use bytes::Bytes;
use futures::future::BoxFuture;
use kn_db::{Db, DbError, PlatformTx, TenantScope, TenantTx};
use serde_json::Value;
use sqlx::Row as _;
use sqlx::postgres::PgRow;
use uuid::Uuid;

use crate::fetch::{self, Kind};
use crate::manifest::{Manifest, Tier};

/// The label of a tenant request's read of the platform registry.
pub const REGISTRY_READ: &str = "module-registry-read";
/// The label of a tenant request's read of a registry version's blob.
pub const BLOB_READ: &str = "module-blob-read";

/// Where a version lives: the `source` attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Partition {
    /// The platform registry.
    Platform,
    /// A tenant's own versions.
    Tenant,
}

impl Partition {
    /// The wire form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Platform => "platform",
            Self::Tenant => "tenant",
        }
    }

    /// The partition of `value`.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "platform" => Some(Self::Platform),
            "tenant" => Some(Self::Tenant),
            _ => None,
        }
    }
}

/// How a version came: the `origin` attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Seeded by `migrate` from the distribution.
    Distribution,
    /// Registered by the operator, by URL.
    Registered,
    /// Fetched by a tenant admin, by URL.
    Fetched,
}

impl Origin {
    /// The wire form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Distribution => "distribution",
            Self::Registered => "registered",
            Self::Fetched => "fetched",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "distribution" => Some(Self::Distribution),
            "registered" => Some(Self::Registered),
            "fetched" => Some(Self::Fetched),
            _ => None,
        }
    }
}

/// One file of a stored version (C9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    /// What it is.
    pub kind: Kind,
    /// Relative to the manifest's directory.
    pub path: String,
    /// Lower-case hex SHA-256 of its bytes.
    pub sha256: String,
    /// Its size.
    pub bytes: u64,
}

/// A stored version.
#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    /// The row's id.
    pub id: Uuid,
    /// Its store.
    pub partition: Partition,
    /// The manifest's `id`.
    pub module_id: String,
    /// The manifest's `version`.
    pub version: String,
    /// The manifest's `tier`.
    pub tier: Tier,
    /// How it came.
    pub origin: Origin,
    /// The manifest URL; `None` for a distribution version.
    pub url: Option<String>,
    /// The normalized `baseUrl`.
    pub base_url: Option<String>,
    /// The manifest's `name`.
    pub name: String,
    /// The manifest's `description`.
    pub description: Option<String>,
    /// The manifest's `author`.
    pub author: Option<String>,
    /// The manifest as fetched, when the read asked for it.
    pub manifest: Option<Value>,
    /// The manifest's digest.
    pub manifest_sha256: String,
    /// The package document's digest.
    pub package_sha256: String,
    /// The UI manifest's digest.
    pub ui_sha256: Option<String>,
    /// The sum of its files' bytes.
    pub bytes: u64,
    /// Its files, in fetch order.
    pub files: Vec<FileEntry>,
    /// Withdrawn from the tenants' lists (a platform version only).
    pub withdrawn: bool,
    /// When it was stored.
    pub created_at: jiff::Timestamp,
}

impl Version {
    /// Whether `files` are this version's bytes (C9): the same digest for every (kind, path).
    pub fn same_files(&self, files: &[fetch::File]) -> bool {
        let stored: BTreeSet<(Kind, &str, &str)> = self
            .files
            .iter()
            .map(|f| (f.kind, f.path.as_str(), f.sha256.as_str()))
            .collect();
        let fetched: BTreeSet<(Kind, &str, &str)> = files
            .iter()
            .map(|f| (f.kind, f.path.as_str(), f.sha256.as_str()))
            .collect();
        stored == fetched
    }
}

/// A version to store: its manifest and every fetched file, in fetch order.
#[derive(Clone, Copy, Debug)]
pub struct NewVersion<'a> {
    /// The new row's id.
    pub id: Uuid,
    /// How it came.
    pub origin: Origin,
    /// The manifest URL; `None` for a distribution version.
    pub url: Option<&'a str>,
    /// The checked manifest.
    pub manifest: &'a Manifest,
    /// The files.
    pub files: &'a [fetch::File],
    /// The writer.
    pub by: Option<Uuid>,
}

impl NewVersion<'_> {
    fn bytes(&self) -> i64 {
        i64::try_from(self.files.iter().map(|f| f.bytes.len() as u64).sum::<u64>()).unwrap_or(i64::MAX)
    }

    fn digest(&self, kind: Kind) -> Option<&str> {
        self.files.iter().find(|f| f.kind == kind).map(|f| f.sha256.as_str())
    }

    fn manifest_text(&self) -> String {
        self.manifest.document.to_string()
    }

    /// The distinct blobs, by digest.
    fn blobs(&self) -> BTreeMap<&str, &Bytes> {
        self.files.iter().map(|f| (f.sha256.as_str(), &f.bytes)).collect()
    }
}

/// A list's filters (C16).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// `filter[moduleId]`.
    pub module_id: Option<String>,
    /// `filter[tier]`.
    pub tier: Option<Tier>,
    /// `filter[withdrawn]`; tenants' lists always `Some(false)` for the registry.
    pub withdrawn: Option<bool>,
}

/// A transaction of either store, for the [`ModuleBlobs`] port.
pub enum BlobTx<'a, 'db> {
    /// The platform registry's.
    Platform(&'a mut PlatformTx<'db>),
    /// A tenant's own.
    Tenant(&'a mut TenantTx<'db>),
}

/// The blob port (C15): content-addressed bytes of one store, written and read in that store's
/// transaction. Phase 5 can move them to kn-files' object storage.
pub trait ModuleBlobs: Send + Sync + 'static {
    /// Stores every blob of `blobs` the store lacks, and holds the ones it has until commit, so no
    /// concurrent delete drops them.
    fn put<'a>(
        &'a self,
        tx: &'a mut BlobTx<'_, '_>,
        blobs: &'a BTreeMap<&'a str, &'a Bytes>,
    ) -> BoxFuture<'a, Result<u64, sqlx::Error>>;

    /// The bytes of `sha256` in the store.
    fn get<'a>(
        &'a self,
        tx: &'a mut BlobTx<'_, '_>,
        sha256: &'a str,
    ) -> BoxFuture<'a, Result<Option<Bytes>, sqlx::Error>>;

    /// Drops every blob of `candidates` no version of the store references.
    fn collect<'a>(
        &'a self,
        tx: &'a mut BlobTx<'_, '_>,
        candidates: &'a [String],
    ) -> BoxFuture<'a, Result<(), sqlx::Error>>;
}

/// [`ModuleBlobs`] as `bytea` rows: `module_blob` and `tenant_module_blob`.
#[derive(Clone, Copy, Debug, Default)]
pub struct PgBlobs;

const P_HELD: &str = "SELECT sha256 FROM module_blob WHERE sha256 = ANY($1) FOR KEY SHARE";
const T_HELD: &str = "SELECT sha256 FROM tenant_module_blob WHERE tenant_id = $1 AND sha256 = ANY($2) FOR KEY SHARE";
const P_PUT: &str = "INSERT INTO module_blob (sha256, content, bytes) VALUES ($1, $2, $3)";
const T_PUT: &str = "INSERT INTO tenant_module_blob (tenant_id, sha256, content, bytes) VALUES ($1, $2, $3, $4)";
const P_GET: &str = "SELECT content FROM module_blob WHERE sha256 = $1";
const T_GET: &str = "SELECT content FROM tenant_module_blob WHERE tenant_id = $1 AND sha256 = $2";
const P_COLLECT: &str = "DELETE FROM module_blob b WHERE b.sha256 = ANY($1) \
     AND NOT EXISTS (SELECT 1 FROM module_version_file f WHERE f.sha256 = b.sha256)";
const T_COLLECT: &str = "DELETE FROM tenant_module_blob b WHERE b.tenant_id = $1 AND b.sha256 = ANY($2) \
     AND NOT EXISTS (SELECT 1 FROM tenant_module_version_file f WHERE f.tenant_id = b.tenant_id AND f.sha256 = b.sha256)";

fn size(bytes: &Bytes) -> i64 {
    i64::try_from(bytes.len()).unwrap_or(i64::MAX)
}

impl ModuleBlobs for PgBlobs {
    fn put<'a>(
        &'a self,
        tx: &'a mut BlobTx<'_, '_>,
        blobs: &'a BTreeMap<&'a str, &'a Bytes>,
    ) -> BoxFuture<'a, Result<u64, sqlx::Error>> {
        Box::pin(async move {
            let digests: Vec<String> = blobs.keys().map(|d| (*d).to_owned()).collect();
            let held: Vec<String> = match tx {
                BlobTx::Platform(tx) => sqlx::query_scalar(P_HELD).bind(&digests).fetch_all(tx.conn()).await?,
                BlobTx::Tenant(tx) => {
                    let tenant = tx.tenant().as_uuid();
                    sqlx::query_scalar(T_HELD)
                        .bind(tenant)
                        .bind(&digests)
                        .fetch_all(tx.conn())
                        .await?
                }
            };
            let held: BTreeSet<String> = held.into_iter().collect();
            let mut added = 0u64;
            for (digest, bytes) in blobs {
                if held.contains(*digest) {
                    continue;
                }
                match tx {
                    BlobTx::Platform(tx) => {
                        sqlx::query(P_PUT)
                            .bind(*digest)
                            .bind(bytes.as_ref())
                            .bind(size(bytes))
                            .execute(tx.conn())
                            .await?;
                    }
                    BlobTx::Tenant(tx) => {
                        let tenant = tx.tenant().as_uuid();
                        sqlx::query(T_PUT)
                            .bind(tenant)
                            .bind(*digest)
                            .bind(bytes.as_ref())
                            .bind(size(bytes))
                            .execute(tx.conn())
                            .await?;
                    }
                }
                added += bytes.len() as u64;
            }
            Ok(added)
        })
    }

    fn get<'a>(
        &'a self,
        tx: &'a mut BlobTx<'_, '_>,
        sha256: &'a str,
    ) -> BoxFuture<'a, Result<Option<Bytes>, sqlx::Error>> {
        Box::pin(async move {
            let content: Option<Vec<u8>> = match tx {
                BlobTx::Platform(tx) => sqlx::query_scalar(P_GET).bind(sha256).fetch_optional(tx.conn()).await?,
                BlobTx::Tenant(tx) => {
                    let tenant = tx.tenant().as_uuid();
                    sqlx::query_scalar(T_GET)
                        .bind(tenant)
                        .bind(sha256)
                        .fetch_optional(tx.conn())
                        .await?
                }
            };
            Ok(content.map(Bytes::from))
        })
    }

    fn collect<'a>(
        &'a self,
        tx: &'a mut BlobTx<'_, '_>,
        candidates: &'a [String],
    ) -> BoxFuture<'a, Result<(), sqlx::Error>> {
        Box::pin(async move {
            match tx {
                BlobTx::Platform(tx) => {
                    sqlx::query(P_COLLECT).bind(candidates).execute(tx.conn()).await?;
                }
                BlobTx::Tenant(tx) => {
                    let tenant = tx.tenant().as_uuid();
                    sqlx::query(T_COLLECT)
                        .bind(tenant)
                        .bind(candidates)
                        .execute(tx.conn())
                        .await?;
                }
            }
            Ok(())
        })
    }
}

/// The columns of a version row; `$manifest` is a boolean parameter: the manifest only when asked.
macro_rules! columns {
    ($manifest:literal) => {
        concat!(
            "id, module_id, version, tier, origin, url, base_url, name, description, author, ",
            "CASE WHEN ",
            $manifest,
            " THEN manifest::text END, manifest_sha256, package_sha256, ui_sha256, bytes, withdrawn, ",
            "(EXTRACT(EPOCH FROM created_at) * 1000000)::bigint"
        )
    };
}

fn version_of(row: &PgRow, partition: Partition) -> Result<Version, sqlx::Error> {
    let bad = |column: &str| sqlx::Error::ColumnDecode {
        index: column.to_owned(),
        source: "an unknown value".into(),
    };
    let tier: String = row.try_get(3)?;
    let origin: String = row.try_get(4)?;
    let manifest: Option<String> = row.try_get(10)?;
    let bytes: i64 = row.try_get(14)?;
    let created: i64 = row.try_get(16)?;
    Ok(Version {
        id: row.try_get(0)?,
        partition,
        module_id: row.try_get(1)?,
        version: row.try_get(2)?,
        tier: Tier::parse(&tier).ok_or_else(|| bad("tier"))?,
        origin: Origin::parse(&origin).ok_or_else(|| bad("origin"))?,
        url: row.try_get(5)?,
        base_url: row.try_get(6)?,
        name: row.try_get(7)?,
        description: row.try_get(8)?,
        author: row.try_get(9)?,
        manifest: manifest.and_then(|text| serde_json::from_str(&text).ok()),
        manifest_sha256: row.try_get(11)?,
        package_sha256: row.try_get(12)?,
        ui_sha256: row.try_get(13)?,
        bytes: u64::try_from(bytes).unwrap_or_default(),
        files: Vec::new(),
        withdrawn: row.try_get(15)?,
        created_at: jiff::Timestamp::from_microsecond(created).unwrap_or(jiff::Timestamp::UNIX_EPOCH),
    })
}

fn attach(versions: &mut [Version], rows: Vec<(Uuid, String, String, String, i64)>) {
    let mut by_id: BTreeMap<Uuid, Vec<FileEntry>> = BTreeMap::new();
    for (id, kind, path, sha256, bytes) in rows {
        if let Some(kind) = Kind::parse(&kind) {
            by_id.entry(id).or_default().push(FileEntry {
                kind,
                path,
                sha256,
                bytes: u64::try_from(bytes).unwrap_or_default(),
            });
        }
    }
    for version in versions {
        version.files = by_id.remove(&version.id).unwrap_or_default();
    }
}

fn version_args(new: &NewVersion<'_>) -> (String, i64, Option<String>, Option<String>) {
    (
        new.manifest_text(),
        new.bytes(),
        new.digest(Kind::Package).map(str::to_owned),
        new.digest(Kind::UiManifest).map(str::to_owned),
    )
}

/// A version's file rows as the arrays one `INSERT … SELECT unnest(…)` binds.
#[derive(Default)]
struct FileRows {
    ordinals: Vec<i32>,
    kinds: Vec<String>,
    paths: Vec<String>,
    digests: Vec<String>,
    sizes: Vec<i64>,
}

impl FileRows {
    fn of(files: &[fetch::File]) -> Self {
        let mut rows = Self::default();
        for (ordinal, file) in files.iter().enumerate() {
            rows.ordinals.push(i32::try_from(ordinal).unwrap_or(i32::MAX));
            rows.kinds.push(file.kind.as_str().to_owned());
            rows.paths.push(file.path.clone());
            rows.digests.push(file.sha256.clone());
            rows.sizes.push(size(&file.bytes));
        }
        rows
    }
}

/// Whether `error` is a unique violation: another writer stored the same `id` and `version`.
pub fn is_unique(error: &sqlx::Error) -> bool {
    matches!(error, sqlx::Error::Database(e) if e.code().as_deref() == Some("23505"))
}

/// The platform registry, in a `PlatformTx`.
pub mod platform {
    use super::*;

    const FIND: &str = concat!(
        "SELECT ",
        columns!("$3"),
        " FROM module_version WHERE module_id = $1 AND version = $2"
    );
    const GET: &str = concat!("SELECT ", columns!("$2"), " FROM module_version WHERE id = $1");
    const LOCK: &str = concat!(
        "SELECT ",
        columns!("false"),
        " FROM module_version WHERE id = $1 FOR UPDATE"
    );
    const LIST: &str = concat!(
        "SELECT ",
        columns!("$4"),
        " FROM module_version WHERE ($1::text IS NULL OR module_id = $1) \
         AND ($2::text IS NULL OR tier = $2) AND ($3::boolean IS NULL OR withdrawn = $3) \
         ORDER BY module_id, created_at, id LIMIT $5"
    );
    const FILES: &str = "SELECT version_id, kind, path, sha256, bytes FROM module_version_file \
         WHERE version_id = ANY($1) ORDER BY version_id, ordinal";
    const COUNT: &str = "SELECT count(*) FROM module_version";
    const HOLDS: &str = "SELECT EXISTS (SELECT 1 FROM module_version WHERE module_id = $1)";
    const MODULE_IDS: &str = "SELECT DISTINCT module_id FROM module_version";
    const SERIALIZE: &str = "LOCK TABLE module_version IN SHARE ROW EXCLUSIVE MODE";
    const INSERT: &str = "INSERT INTO module_version (id, module_id, version, tier, origin, url, base_url, name, \
         description, author, manifest, manifest_sha256, package_sha256, ui_sha256, bytes, created_by, updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11::jsonb, $12, $13, $14, $15, $16, $16)";
    const INSERT_FILES: &str = "INSERT INTO module_version_file (version_id, ordinal, kind, path, sha256, bytes) \
         SELECT $1, * FROM unnest($2::int[], $3::text[], $4::text[], $5::text[], $6::bigint[])";
    const WITHDRAW: &str =
        "UPDATE module_version SET withdrawn = $2, updated_at = now(), updated_by = $3 WHERE id = $1";
    const DELETE: &str = "DELETE FROM module_version WHERE id = $1";
    const DISTRIBUTION: &str = "SELECT id, module_id, version FROM module_version \
         WHERE origin = 'distribution' AND NOT withdrawn";
    const SEEDED: &str =
        "SELECT EXISTS (SELECT 1 FROM module_version WHERE module_id = $1 AND origin = 'distribution')";
    const SEEDED_IDS: &str = "SELECT DISTINCT module_id FROM module_version WHERE origin = 'distribution'";
    const DISTRIBUTION_OF: &str = concat!(
        "SELECT ",
        columns!("true"),
        " FROM module_version WHERE module_id = $1 AND origin = 'distribution' AND NOT withdrawn"
    );

    /// The version `module_id` `version`.
    pub async fn find(
        tx: &mut PlatformTx<'_>,
        module_id: &str,
        version: &str,
        manifest: bool,
    ) -> Result<Option<Version>, sqlx::Error> {
        let row = sqlx::query(FIND)
            .bind(module_id)
            .bind(version)
            .bind(manifest)
            .fetch_optional(tx.conn())
            .await?;
        with_files(tx, row).await
    }

    /// The version `id`.
    pub async fn get(tx: &mut PlatformTx<'_>, id: Uuid, manifest: bool) -> Result<Option<Version>, sqlx::Error> {
        let row = sqlx::query(GET)
            .bind(id)
            .bind(manifest)
            .fetch_optional(tx.conn())
            .await?;
        with_files(tx, row).await
    }

    /// The version `id`, locked for a write.
    pub async fn lock(tx: &mut PlatformTx<'_>, id: Uuid) -> Result<Option<Version>, sqlx::Error> {
        let row = sqlx::query(LOCK).bind(id).fetch_optional(tx.conn()).await?;
        with_files(tx, row).await
    }

    async fn with_files(tx: &mut PlatformTx<'_>, row: Option<PgRow>) -> Result<Option<Version>, sqlx::Error> {
        let Some(row) = row else { return Ok(None) };
        let mut versions = vec![version_of(&row, Partition::Platform)?];
        files(tx, &mut versions).await?;
        Ok(versions.pop())
    }

    async fn files(tx: &mut PlatformTx<'_>, versions: &mut [Version]) -> Result<(), sqlx::Error> {
        let ids: Vec<Uuid> = versions.iter().map(|v| v.id).collect();
        let rows = sqlx::query_as(FILES).bind(&ids).fetch_all(tx.conn()).await?;
        attach(versions, rows);
        Ok(())
    }

    /// The versions `filter` selects, at most `limit`.
    pub async fn list(
        tx: &mut PlatformTx<'_>,
        filter: &Filter,
        manifest: bool,
        limit: u64,
    ) -> Result<Vec<Version>, sqlx::Error> {
        let rows = sqlx::query(LIST)
            .bind(filter.module_id.as_deref())
            .bind(filter.tier.map(Tier::as_str))
            .bind(filter.withdrawn)
            .bind(manifest)
            .bind(i64::try_from(limit).unwrap_or(i64::MAX))
            .fetch_all(tx.conn())
            .await?;
        let mut versions = rows
            .iter()
            .map(|row| version_of(row, Partition::Platform))
            .collect::<Result<Vec<_>, _>>()?;
        files(tx, &mut versions).await?;
        Ok(versions)
    }

    /// How many versions the registry holds.
    pub async fn count(tx: &mut PlatformTx<'_>) -> Result<u64, sqlx::Error> {
        let count: i64 = sqlx::query_scalar(COUNT).fetch_one(tx.conn()).await?;
        Ok(u64::try_from(count).unwrap_or_default())
    }

    /// Whether the registry holds any version of `module_id` (C7).
    pub async fn holds(tx: &mut PlatformTx<'_>, module_id: &str) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(HOLDS).bind(module_id).fetch_one(tx.conn()).await
    }

    /// Every module id the registry holds, withdrawn versions included (C7).
    pub async fn module_ids(tx: &mut PlatformTx<'_>) -> Result<BTreeSet<String>, sqlx::Error> {
        let ids: Vec<String> = sqlx::query_scalar(MODULE_IDS).fetch_all(tx.conn()).await?;
        Ok(ids.into_iter().collect())
    }

    /// Serializes the registry's writers until commit, so its count stays bounded.
    pub async fn serialize(tx: &mut PlatformTx<'_>) -> Result<(), sqlx::Error> {
        sqlx::query(SERIALIZE).execute(tx.conn()).await.map(|_| ())
    }

    /// Stores `new` and the blobs the registry lacks.
    pub async fn insert(
        tx: &mut PlatformTx<'_>,
        blobs: &dyn ModuleBlobs,
        new: &NewVersion<'_>,
    ) -> Result<(), sqlx::Error> {
        let manifest = new.manifest;
        let (text, bytes, package, ui) = version_args(new);
        sqlx::query(INSERT)
            .bind(new.id)
            .bind(&manifest.id)
            .bind(&manifest.version)
            .bind(manifest.tier.as_str())
            .bind(new.origin.as_str())
            .bind(new.url)
            .bind(manifest.base_url.as_deref())
            .bind(&manifest.name)
            .bind(manifest.description.as_deref())
            .bind(manifest.author.as_deref())
            .bind(text)
            .bind(new.digest(Kind::Manifest))
            .bind(package)
            .bind(ui)
            .bind(bytes)
            .bind(new.by)
            .execute(tx.conn())
            .await?;
        let wanted = new.blobs();
        blobs.put(&mut BlobTx::Platform(tx), &wanted).await?;
        let rows = FileRows::of(new.files);
        sqlx::query(INSERT_FILES)
            .bind(new.id)
            .bind(rows.ordinals)
            .bind(rows.kinds)
            .bind(rows.paths)
            .bind(rows.digests)
            .bind(rows.sizes)
            .execute(tx.conn())
            .await?;
        Ok(())
    }

    /// Sets `withdrawn` of `id`.
    pub async fn set_withdrawn(
        tx: &mut PlatformTx<'_>,
        id: Uuid,
        withdrawn: bool,
        by: Option<Uuid>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(WITHDRAW)
            .bind(id)
            .bind(withdrawn)
            .bind(by)
            .execute(tx.conn())
            .await
            .map(|_| ())
    }

    /// Deletes `version` and the blobs no other registry version references.
    pub async fn delete(
        tx: &mut PlatformTx<'_>,
        blobs: &dyn ModuleBlobs,
        version: &Version,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(DELETE).bind(version.id).execute(tx.conn()).await?;
        let candidates: Vec<String> = version.files.iter().map(|f| f.sha256.clone()).collect();
        blobs.collect(&mut BlobTx::Platform(tx), &candidates).await
    }

    /// The distribution versions not withdrawn: (id, module id, version).
    pub async fn distribution(tx: &mut PlatformTx<'_>) -> Result<Vec<(Uuid, String, String)>, sqlx::Error> {
        sqlx::query_as(DISTRIBUTION).fetch_all(tx.conn()).await
    }

    /// Whether the seed holds, or ever held, a distribution version of `module_id`, withdrawn or
    /// not (kn-dev spec p4/13 C8): such an id is the platform's, and only its non-withdrawn
    /// distribution version serves its ports, never an install.
    pub async fn seeded(tx: &mut PlatformTx<'_>, module_id: &str) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(SEEDED).bind(module_id).fetch_one(tx.conn()).await
    }

    /// Every module id the seed holds or ever held (see [`seeded`]).
    pub async fn seeded_ids(tx: &mut PlatformTx<'_>) -> Result<std::collections::BTreeSet<String>, sqlx::Error> {
        let ids: Vec<String> = sqlx::query_scalar(SEEDED_IDS).fetch_all(tx.conn()).await?;
        Ok(ids.into_iter().collect())
    }

    /// The non-withdrawn distribution version of `module_id`, with its manifest (kn-dev spec p4/07
    /// C10): the highest version when more than one is not withdrawn. Its files are not read.
    pub async fn distribution_of(tx: &mut PlatformTx<'_>, module_id: &str) -> Result<Option<Version>, sqlx::Error> {
        let rows = sqlx::query(DISTRIBUTION_OF)
            .bind(module_id)
            .fetch_all(tx.conn())
            .await?;
        let mut versions = rows
            .iter()
            .map(|row| version_of(row, Partition::Platform))
            .collect::<Result<Vec<_>, _>>()?;
        versions.sort_by(
            |a, b| match (semver::Version::parse(&a.version), semver::Version::parse(&b.version)) {
                (Ok(a), Ok(b)) => a.cmp(&b),
                _ => a.version.cmp(&b.version),
            },
        );
        Ok(versions.pop())
    }

    /// The bytes of `sha256` in the registry.
    pub async fn blob(
        tx: &mut PlatformTx<'_>,
        blobs: &dyn ModuleBlobs,
        sha256: &str,
    ) -> Result<Option<Bytes>, sqlx::Error> {
        blobs.get(&mut BlobTx::Platform(tx), sha256).await
    }
}

/// A tenant's own versions, in its `TenantTx`.
pub mod tenant {
    use super::*;

    macro_rules! tenant_columns {
        ($manifest:literal) => {
            concat!(
                "id, module_id, version, tier, 'fetched', url, base_url, name, description, author, ",
                "CASE WHEN ",
                $manifest,
                " THEN manifest::text END, manifest_sha256, package_sha256, ui_sha256, bytes, false, ",
                "(EXTRACT(EPOCH FROM created_at) * 1000000)::bigint"
            )
        };
    }

    const FIND: &str = concat!(
        "SELECT ",
        tenant_columns!("$4"),
        " FROM tenant_module_version WHERE tenant_id = $1 AND module_id = $2 AND version = $3"
    );
    const GET: &str = concat!(
        "SELECT ",
        tenant_columns!("$3"),
        " FROM tenant_module_version WHERE tenant_id = $1 AND id = $2"
    );
    const LIST: &str = concat!(
        "SELECT ",
        tenant_columns!("$4"),
        " FROM tenant_module_version WHERE tenant_id = $1 AND ($2::text IS NULL OR module_id = $2) \
         AND ($3::text IS NULL OR tier = $3) ORDER BY module_id, created_at, id LIMIT $5"
    );
    const FILES: &str = "SELECT version_id, kind, path, sha256, bytes FROM tenant_module_version_file \
         WHERE tenant_id = $1 AND version_id = ANY($2) ORDER BY version_id, ordinal";
    const COUNT: &str = "SELECT count(*) FROM tenant_module_version WHERE tenant_id = $1";
    const STORED: &str = "SELECT COALESCE(sum(bytes), 0)::bigint FROM tenant_module_blob WHERE tenant_id = $1";
    const INSERT: &str = "INSERT INTO tenant_module_version (id, tenant_id, module_id, version, tier, url, base_url, \
         name, description, author, manifest, manifest_sha256, package_sha256, ui_sha256, bytes, created_by, \
         updated_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11::jsonb, $12, $13, $14, $15, $16, $16)";
    const INSERT_FILES: &str = "INSERT INTO tenant_module_version_file \
         (tenant_id, version_id, ordinal, kind, path, sha256, bytes) \
         SELECT $1, $2, * FROM unnest($3::int[], $4::text[], $5::text[], $6::text[], $7::bigint[])";
    const DELETE: &str = "DELETE FROM tenant_module_version WHERE tenant_id = $1 AND id = $2";
    const BUDGET_ROW: &str = "INSERT INTO module_fetch_budget (tenant_id, window_started_at, count) \
         VALUES ($1, clock_timestamp(), 0) ON CONFLICT (tenant_id) DO NOTHING";
    const BUDGET: &str = "SELECT count, EXTRACT(EPOCH FROM clock_timestamp() - window_started_at)::float8 \
         FROM module_fetch_budget WHERE tenant_id = $1 FOR UPDATE";
    const BUDGET_RESET: &str =
        "UPDATE module_fetch_budget SET window_started_at = clock_timestamp(), count = 1 WHERE tenant_id = $1";
    const BUDGET_TAKE: &str = "UPDATE module_fetch_budget SET count = count + 1 WHERE tenant_id = $1";
    const BUDGET_LOCK: &str = "SELECT 1 FROM module_fetch_budget WHERE tenant_id = $1 FOR UPDATE";

    /// The length of the fetch budget's window: fetches per minute (C19).
    const WINDOW_SECS: f64 = 60.0;

    fn id(tx: &TenantTx<'_>) -> Uuid {
        tx.tenant().as_uuid()
    }

    /// The version `module_id` `version`.
    pub async fn find(
        tx: &mut TenantTx<'_>,
        module_id: &str,
        version: &str,
        manifest: bool,
    ) -> Result<Option<Version>, sqlx::Error> {
        let tenant = id(tx);
        let row = sqlx::query(FIND)
            .bind(tenant)
            .bind(module_id)
            .bind(version)
            .bind(manifest)
            .fetch_optional(tx.conn())
            .await?;
        with_files(tx, row).await
    }

    /// The version `id`.
    pub async fn get(tx: &mut TenantTx<'_>, version: Uuid, manifest: bool) -> Result<Option<Version>, sqlx::Error> {
        let tenant = id(tx);
        let row = sqlx::query(GET)
            .bind(tenant)
            .bind(version)
            .bind(manifest)
            .fetch_optional(tx.conn())
            .await?;
        with_files(tx, row).await
    }

    async fn with_files(tx: &mut TenantTx<'_>, row: Option<PgRow>) -> Result<Option<Version>, sqlx::Error> {
        let Some(row) = row else { return Ok(None) };
        let mut versions = vec![version_of(&row, Partition::Tenant)?];
        files(tx, &mut versions).await?;
        Ok(versions.pop())
    }

    async fn files(tx: &mut TenantTx<'_>, versions: &mut [Version]) -> Result<(), sqlx::Error> {
        let tenant = id(tx);
        let ids: Vec<Uuid> = versions.iter().map(|v| v.id).collect();
        let rows = sqlx::query_as(FILES)
            .bind(tenant)
            .bind(&ids)
            .fetch_all(tx.conn())
            .await?;
        attach(versions, rows);
        Ok(())
    }

    /// The versions `filter` selects, at most `limit`.
    pub async fn list(
        tx: &mut TenantTx<'_>,
        filter: &Filter,
        manifest: bool,
        limit: u64,
    ) -> Result<Vec<Version>, sqlx::Error> {
        let tenant = id(tx);
        let rows = sqlx::query(LIST)
            .bind(tenant)
            .bind(filter.module_id.as_deref())
            .bind(filter.tier.map(Tier::as_str))
            .bind(manifest)
            .bind(i64::try_from(limit).unwrap_or(i64::MAX))
            .fetch_all(tx.conn())
            .await?;
        let mut versions = rows
            .iter()
            .map(|row| version_of(row, Partition::Tenant))
            .collect::<Result<Vec<_>, _>>()?;
        files(tx, &mut versions).await?;
        Ok(versions)
    }

    /// How many versions the tenant holds.
    pub async fn count(tx: &mut TenantTx<'_>) -> Result<u64, sqlx::Error> {
        let tenant = id(tx);
        let count: i64 = sqlx::query_scalar(COUNT).bind(tenant).fetch_one(tx.conn()).await?;
        Ok(u64::try_from(count).unwrap_or_default())
    }

    /// The bytes of the tenant's blobs.
    pub async fn stored_bytes(tx: &mut TenantTx<'_>) -> Result<u64, sqlx::Error> {
        let tenant = id(tx);
        let bytes: i64 = sqlx::query_scalar(STORED).bind(tenant).fetch_one(tx.conn()).await?;
        Ok(u64::try_from(bytes).unwrap_or_default())
    }

    /// Takes one fetch of the tenant's budget, `max` per minute; `Err(seconds)` until the window
    /// ends when it is spent.
    pub async fn take_budget(tx: &mut TenantTx<'_>, max: u64) -> Result<Result<(), u32>, sqlx::Error> {
        let tenant = id(tx);
        sqlx::query(BUDGET_ROW).bind(tenant).execute(tx.conn()).await?;
        let (count, elapsed): (i32, f64) = sqlx::query_as(BUDGET).bind(tenant).fetch_one(tx.conn()).await?;
        if elapsed >= WINDOW_SECS {
            sqlx::query(BUDGET_RESET).bind(tenant).execute(tx.conn()).await?;
            return Ok(Ok(()));
        }
        if u64::try_from(count).unwrap_or(u64::MAX) >= max {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 1..=60
            let left = (WINDOW_SECS - elapsed).ceil().max(1.0) as u32;
            return Ok(Err(left));
        }
        sqlx::query(BUDGET_TAKE).bind(tenant).execute(tx.conn()).await?;
        Ok(Ok(()))
    }

    /// Serializes the tenant's version writers until commit (its budget row), so its quota and
    /// stored bytes stay bounded.
    pub async fn serialize(tx: &mut TenantTx<'_>) -> Result<(), sqlx::Error> {
        let tenant = id(tx);
        sqlx::query(BUDGET_ROW).bind(tenant).execute(tx.conn()).await?;
        sqlx::query(BUDGET_LOCK)
            .bind(tenant)
            .execute(tx.conn())
            .await
            .map(|_| ())
    }

    /// Stores `new` and the blobs the tenant lacks; answers the bytes of the blobs added.
    pub async fn insert(
        tx: &mut TenantTx<'_>,
        blobs: &dyn ModuleBlobs,
        new: &NewVersion<'_>,
    ) -> Result<u64, sqlx::Error> {
        let tenant = id(tx);
        let manifest = new.manifest;
        let (text, bytes, package, ui) = version_args(new);
        sqlx::query(INSERT)
            .bind(new.id)
            .bind(tenant)
            .bind(&manifest.id)
            .bind(&manifest.version)
            .bind(manifest.tier.as_str())
            .bind(new.url)
            .bind(manifest.base_url.as_deref())
            .bind(&manifest.name)
            .bind(manifest.description.as_deref())
            .bind(manifest.author.as_deref())
            .bind(text)
            .bind(new.digest(Kind::Manifest))
            .bind(package)
            .bind(ui)
            .bind(bytes)
            .bind(new.by)
            .execute(tx.conn())
            .await?;
        let wanted = new.blobs();
        let added = blobs.put(&mut BlobTx::Tenant(tx), &wanted).await?;
        let rows = FileRows::of(new.files);
        sqlx::query(INSERT_FILES)
            .bind(tenant)
            .bind(new.id)
            .bind(rows.ordinals)
            .bind(rows.kinds)
            .bind(rows.paths)
            .bind(rows.digests)
            .bind(rows.sizes)
            .execute(tx.conn())
            .await?;
        Ok(added)
    }

    /// The bytes of the blobs of `files` the tenant lacks.
    pub async fn new_bytes(tx: &mut TenantTx<'_>, files: &[fetch::File]) -> Result<u64, sqlx::Error> {
        let tenant = id(tx);
        let distinct: BTreeMap<&str, usize> = files.iter().map(|f| (f.sha256.as_str(), f.bytes.len())).collect();
        let digests: Vec<String> = distinct.keys().map(|d| (*d).to_owned()).collect();
        let held: Vec<String> = sqlx::query_scalar(T_HELD)
            .bind(tenant)
            .bind(&digests)
            .fetch_all(tx.conn())
            .await?;
        let held: BTreeSet<String> = held.into_iter().collect();
        Ok(distinct
            .iter()
            .filter(|(d, _)| !held.contains(**d))
            .map(|(_, n)| *n as u64)
            .sum())
    }

    /// Deletes `version` and the blobs no other version of the tenant references.
    pub async fn delete(tx: &mut TenantTx<'_>, blobs: &dyn ModuleBlobs, version: &Version) -> Result<(), sqlx::Error> {
        let tenant = id(tx);
        sqlx::query(DELETE)
            .bind(tenant)
            .bind(version.id)
            .execute(tx.conn())
            .await?;
        let candidates: Vec<String> = version.files.iter().map(|f| f.sha256.clone()).collect();
        blobs.collect(&mut BlobTx::Tenant(tx), &candidates).await
    }

    /// The bytes of `sha256` in the tenant's store.
    pub async fn blob(
        tx: &mut TenantTx<'_>,
        blobs: &dyn ModuleBlobs,
        sha256: &str,
    ) -> Result<Option<Bytes>, sqlx::Error> {
        blobs.get(&mut BlobTx::Tenant(tx), sha256).await
    }
}

/// Why [`file`] could not answer.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    /// The database.
    #[error(transparent)]
    Db(#[from] DbError),
    /// A query.
    #[error(transparent)]
    Sql(#[from] sqlx::Error),
}

/// The file of `kind` at `path` of version `id`, in a tenant's request (C15): the tenant's own
/// store in its `TenantTx`, else a registry version's blob through the labelled platform read
/// [`BLOB_READ`]. It answers for any version the tenant can read; whether the version is installed
/// is the caller's check.
pub async fn file(
    db: &Db,
    blobs: &dyn ModuleBlobs,
    scope: &TenantScope,
    id: Uuid,
    kind: Kind,
    path: &str,
) -> Result<Option<Bytes>, ReadError> {
    let find = |version: &Version| {
        version
            .files
            .iter()
            .find(|f| f.kind == kind && f.path == path)
            .map(|f| f.sha256.clone())
    };
    let mut tx = db
        .begin_tenant_read(scope, kn_db::NodeBinding::root("core-modules:store"))
        .await?;
    if let Some(version) = tenant::get(&mut tx, id, false).await? {
        let found = match find(&version) {
            Some(digest) => tenant::blob(&mut tx, blobs, &digest).await?,
            None => None,
        };
        tx.commit().await?;
        return Ok(found);
    }
    tx.commit().await?;
    let mut tx = db.begin_platform_read(BLOB_READ).await?;
    let found = match platform::get(&mut tx, id, false).await? {
        Some(version) => match find(&version) {
            Some(digest) => platform::blob(&mut tx, blobs, &digest).await?,
            None => None,
        },
        None => None,
    };
    tx.commit().await?;
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partitions_and_origins_round_trip() {
        for partition in [Partition::Platform, Partition::Tenant] {
            assert_eq!(Partition::parse(partition.as_str()), Some(partition));
        }
        for origin in [Origin::Distribution, Origin::Registered, Origin::Fetched] {
            assert_eq!(Origin::parse(origin.as_str()), Some(origin));
        }
        assert_eq!(Partition::parse("system"), None);
    }
}
