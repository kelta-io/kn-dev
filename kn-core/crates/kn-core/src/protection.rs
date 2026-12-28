//! `kn-core protection …` (spec p2/21 Annex C; runbook `docs/runbooks/field-keys.md`): the field
//! key operator commands. `key-id` reads one key from stdin; `status`, `rewrap` and `clear` read
//! the `DATABASE_*` values and the key ring, and walk every tenant row of any status. Rewrap is
//! the one place outside the response projection that opens a stored value, and it seals it again
//! at once; `clear` only tests that a value opens. Output holds ids and counts, never a value,
//! ciphertext or key.
//!
//! The vault's sealed secrets (spec p3/05 C6) are covered by the same three commands
//! ([`vault`]): `status` and `rewrap` walk every tenant's `credential_secret` and, without
//! `--tenant`, `platform_credential_secret`; `clear --credential` removes one unopenable secret.

use std::collections::BTreeMap;
use std::io::{Read as _, Write};
use std::process::ExitCode;

use clap::Subcommand;
use core_catalogs::{FieldTypeCatalog, StorageType};
use core_protection::{
    FieldKeys, KeyId, OpenFailure, Owner, PURPOSE_FIELD, RewrapFailure, Slot, StorageTag, claimed_dek, parse_key,
};
use core_storage::definition::{self, UserCollection};
use core_storage::plan;
use core_tenancy::registry::{self, Tenant};
use kn_config::{DatabaseBootstrap, EXIT_CONFIG, ServiceVars};
use kn_db::{Db, DbOptions, TenantTx};
use kn_service::BoxError;
use serde::Serialize;
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use crate::cli::{config_errors, run_command};

/// The key that seals and opens.
const ENCRYPTION_KEY: &str = "KELTA_ENCRYPTION_KEY";

/// The platform transaction's label.
const REGISTRY_TX: &str = "protection";

/// The byte range of an envelope's key id, as SQL's one-based `substring` reads it.
const KID_SQL: &str = "from 4 for 16";

/// The shortest value that carries a key id.
const KID_END: i32 = 19;

/// `kn-core protection …`.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum ProtectionCommand {
    /// Print the key id of a Base64 key read from stdin. Touches nothing else.
    KeyId,
    /// Rows per DEK id of every protected column. Exit 0 when every row is on its owner's active DEK.
    Status {
        /// Only this tenant.
        #[arg(long)]
        tenant: Option<String>,
        /// One JSON object per line.
        #[arg(long)]
        json: bool,
    },
    /// Seal every row off its owner's active DEK under it (spec p10/18 R24), without touching
    /// `updatedAt`, versions or events.
    Rewrap {
        /// Only this tenant.
        #[arg(long)]
        tenant: Option<String>,
        /// Rows per transaction.
        #[arg(long, default_value_t = 500)]
        batch_size: i64,
    },
    /// List a tenant's (or, with `--platform`, the platform's) data keys: id, purpose, state,
    /// provider and KEK. Never a key byte (spec p10/18 R32).
    Keys {
        /// The tenant's slug.
        #[arg(long, required_unless_present = "platform", conflicts_with = "platform")]
        tenant: Option<String>,
        /// The platform's keys.
        #[arg(long)]
        platform: bool,
        /// One JSON object per line.
        #[arg(long)]
        json: bool,
    },
    /// Revoke every data key of a tenant (R27): no value of it seals or opens past the cache's
    /// bound. Deletes nothing; `restore` undoes it.
    Revoke {
        /// The tenant's slug.
        #[arg(long)]
        tenant: String,
    },
    /// Restore a tenant's revoked data keys (R28), after the provider says the KEK is usable.
    Restore {
        /// The tenant's slug.
        #[arg(long)]
        tenant: String,
    },
    /// Rotate a tenant's (or, with `--platform`, the platform's) data keys now (R22): a new
    /// active key per purpose; run `rewrap` to seal the values under it.
    Rotate {
        /// The tenant's slug.
        #[arg(long, required_unless_present = "platform", conflicts_with = "platform")]
        tenant: Option<String>,
        /// The platform's keys.
        #[arg(long)]
        platform: bool,
        /// Only this purpose (`field`, `vault` or `documents`).
        #[arg(long)]
        purpose: Option<String>,
    },
    /// Destroy a tenant's revoked data keys (R30): crypto-shredding, IRREVERSIBLE. Needs every
    /// revoked key's id, listed exactly, revoked at least `protection.destroy.min-revoked-days`
    /// ago, with no value still sealed under it.
    Destroy {
        /// The tenant's slug.
        #[arg(long)]
        tenant: String,
        /// One revoked key's id; repeat for each.
        #[arg(long = "confirm-dek-id", required = true)]
        confirm_dek_ids: Vec<Uuid>,
    },
    /// Move a tenant's key rows onto the configured KEK now (R25).
    RewrapKeys {
        /// The tenant's slug.
        #[arg(long)]
        tenant: String,
    },
    /// Empty one column of one record whose value is lost, remove one vault secret that does
    /// not open (`--credential`, with `--tenant` or `--platform`), or remove one module signing
    /// key that does not open and fill its ring (`--module-signing-key`).
    Clear {
        /// The tenant's slug.
        #[arg(
            long,
            required_unless_present_any = ["platform", "module_signing_key"],
            conflicts_with_all = ["platform", "module_signing_key"]
        )]
        tenant: Option<String>,
        /// A platform credential's secret (with `--credential`).
        #[arg(long, requires = "credential")]
        platform: bool,
        /// The collection's id.
        #[arg(
            long,
            required_unless_present_any = ["credential", "module_signing_key"],
            conflicts_with_all = ["credential", "module_signing_key"]
        )]
        collection: Option<Uuid>,
        /// The field's id.
        #[arg(
            long,
            required_unless_present_any = ["credential", "module_signing_key"],
            conflicts_with_all = ["credential", "module_signing_key"]
        )]
        field: Option<Uuid>,
        /// The companion suffix; omitted for the field's own column.
        #[arg(long, default_value = "", conflicts_with_all = ["credential", "module_signing_key"])]
        part: String,
        /// The record's id.
        #[arg(
            long,
            required_unless_present_any = ["credential", "module_signing_key"],
            conflicts_with_all = ["credential", "module_signing_key"]
        )]
        record: Option<Uuid>,
        /// The credential whose vault secret to remove (spec p3/05 C6).
        #[arg(long, conflicts_with = "module_signing_key")]
        credential: Option<Uuid>,
        /// The module signing key to remove (kn-dev spec p4/02 C2): its row id, as the admin
        /// route `module-signing-keys` lists it.
        #[arg(long)]
        module_signing_key: Option<Uuid>,
        /// The exact key id of a value whose key is outside the ring.
        #[arg(long)]
        unmatched_kid: Option<String>,
    },
}

/// `protection …`: exit `0` when done, `1` when rows remain or a refusal stands, `78` on a config
/// problem.
pub fn protection(command: ProtectionCommand) -> ExitCode {
    protection_with(command, &[crate::config::VARS])
}

/// [`protection`] in a binary that also runs other services: the config read accepts the `KN_*`
/// names `declared` lists.
pub fn protection_with(command: ProtectionCommand, declared: &[ServiceVars]) -> ExitCode {
    if command == ProtectionCommand::KeyId {
        return key_id();
    }
    let database = match DatabaseBootstrap::from_env_with(declared) {
        Ok(config) => config,
        Err(errors) => return config_errors(&errors),
    };
    let keys = match ring_from_env() {
        Ok(keys) => keys,
        Err(errors) => return config_errors(&errors),
    };
    if let Err(code) = crate::cli::load_distribution(&database.database) {
        return code;
    }
    let registry = match crate::wiring::registry() {
        Ok(registry) => registry,
        Err(problems) => {
            eprintln!("the core registry: {}", problems.join("; "));
            return ExitCode::FAILURE;
        }
    };
    let catalog = registry.catalog().clone();
    let out = &mut std::io::stdout().lock();
    run_refusable(async move {
        let db = Db::connect(&database.database, DbOptions::default())?;
        let provider = keys::ProviderConfig::from(|name| std::env::var(name).ok()).map_err(|e| e.to_string())?;
        let directory = keys::attach(&keys, db.clone(), None, provider).map_err(|e| e.to_string())?;
        if matches!(
            command,
            ProtectionCommand::Revoke { .. }
                | ProtectionCommand::Restore { .. }
                | ProtectionCommand::Rotate { .. }
                | ProtectionCommand::Destroy { .. }
                | ProtectionCommand::RewrapKeys { .. }
        ) {
            // R19: the broadcast is enqueued with the state change; the relay publishes it.
            let outbox = crate::audit::outbox();
            outbox.load(&db).await?;
            directory.set_emitter(
                core_outbox::Emitter::new(kn_outbox::Outbox::connect(&db).await?, || None)
                    .with_audit(crate::audit::queue(outbox)),
            );
        }
        let outcome = match command {
            ProtectionCommand::KeyId => Ok(Outcome::Done),
            ProtectionCommand::Keys { tenant, platform, json } => {
                let owner = if platform {
                    Owner::Platform
                } else {
                    match one_tenant(&db, tenant.as_deref()).await? {
                        Some(id) => Owner::Tenant(id),
                        None => return Ok(Outcome::Refused),
                    }
                };
                actions::list(&directory, owner, json, out).await
            }
            ProtectionCommand::Revoke { tenant } => match one_tenant(&db, Some(&tenant)).await? {
                Some(id) => actions::revoke(&directory, id, out).await,
                None => Ok(Outcome::Refused),
            },
            ProtectionCommand::Restore { tenant } => match one_tenant(&db, Some(&tenant)).await? {
                Some(id) => actions::restore(&directory, id, out).await,
                None => Ok(Outcome::Refused),
            },
            ProtectionCommand::Rotate {
                tenant,
                platform,
                purpose,
            } => {
                let id = if platform {
                    None
                } else {
                    match one_tenant(&db, tenant.as_deref()).await? {
                        Some(id) => Some(id),
                        None => return Ok(Outcome::Refused),
                    }
                };
                actions::rotate(&directory, id, purpose.as_deref(), out).await
            }
            ProtectionCommand::Destroy {
                tenant,
                confirm_dek_ids,
            } => match one_tenant(&db, Some(&tenant)).await? {
                Some(id) => {
                    // R26: a key with a row still sealed under it is in use.
                    let ids: Vec<core_protection::DekId> =
                        confirm_dek_ids.iter().copied().map(core_protection::DekId).collect();
                    let in_use = keys_in_use(&db, &catalog, &keys, id, &ids).await?;
                    actions::destroy(&directory, id, &ids, &in_use, out).await
                }
                None => Ok(Outcome::Refused),
            },
            ProtectionCommand::RewrapKeys { tenant } => match one_tenant(&db, Some(&tenant)).await? {
                Some(id) => actions::rewrap_keys(&directory, id, out).await,
                None => Ok(Outcome::Refused),
            },
            ProtectionCommand::Status { tenant, json } => {
                status(&db, &catalog, &keys, tenant.as_deref(), json, out).await
            }
            ProtectionCommand::Rewrap { tenant, batch_size } => {
                rewrap(&db, &catalog, &keys, tenant.as_deref(), batch_size, out).await
            }
            ProtectionCommand::Clear {
                module_signing_key: Some(key),
                unmatched_kid,
                ..
            } => {
                let outbox = crate::audit::outbox();
                outbox.load(&db).await?;
                let emitter = core_outbox::Emitter::new(kn_outbox::Outbox::connect(&db).await?, || None)
                    .with_audit(crate::audit::queue(outbox));
                module_keys::clear(&db, &keys, &emitter, key, unmatched_kid.as_deref(), out).await
            }
            ProtectionCommand::Clear {
                tenant,
                platform: _,
                collection,
                field,
                part,
                record,
                credential,
                module_signing_key: None,
                unmatched_kid,
            } => match (credential, tenant, collection, field, record) {
                (Some(credential), tenant, ..) => {
                    let outbox = crate::audit::outbox();
                    outbox.load(&db).await?;
                    let queue = crate::audit::queue(outbox);
                    let target = vault::VaultTarget {
                        tenant: tenant.as_deref(),
                        credential,
                        unmatched_kid: unmatched_kid.as_deref(),
                    };
                    vault::clear(&db, &keys, &queue, target, out).await
                }
                (None, Some(tenant), Some(collection), Some(field), Some(record)) => {
                    let target = Target {
                        collection,
                        field,
                        part: &part,
                        record,
                        unmatched_kid: unmatched_kid.as_deref(),
                    };
                    clear(&db, &catalog, &keys, &tenant, target, out).await
                }
                _ => {
                    eprintln!("clear needs --credential, or --tenant with --collection, --field and --record");
                    Ok(Outcome::Refused)
                }
            },
        };
        db.close().await;
        outcome
    })
}

/// The id of the tenant `slug` names; `None` (and a message) when there is none.
async fn one_tenant(db: &Db, slug: Option<&str>) -> Result<Option<Uuid>, BoxError> {
    let Some(slug) = slug else { return Ok(None) };
    match tenants(db, Some(slug)).await?.into_iter().next() {
        Some(tenant) => Ok(Some(tenant.id.as_uuid())),
        None => {
            eprintln!("no such tenant");
            Ok(None)
        }
    }
}

/// The DEK ids among `ids` that still have a row sealed under them in `tenant`'s columns, vault or
/// form documents /// (R26): the counts `status` prints.
pub(crate) async fn keys_in_use(
    db: &Db,
    base: &FieldTypeCatalog,
    keys: &FieldKeys,
    tenant: Uuid,
    ids: &[core_protection::DekId],
) -> Result<Vec<core_protection::DekId>, BoxError> {
    let Some(found) = tenant_by_id(db, tenant).await? else {
        return Ok(Vec::new());
    };
    let slug = found.slug.clone();
    let lines = status_lines(db, base, keys, Some(&slug)).await?;
    let mut vault = vault::status_lines(db, keys, Some(&slug)).await?;
    vault.extend(documents::status_lines(db, keys, Some(&slug)).await?);
    let used = |key_id: Option<&str>, rows: i64| {
        rows > 0 && key_id.and_then(vault::parse_dek).is_some_and(|id| ids.contains(&id))
    };
    let mut in_use: Vec<core_protection::DekId> = lines
        .iter()
        .filter(|line| used(line.key_id.as_deref(), line.rows))
        .filter_map(|line| line.key_id.as_deref().and_then(vault::parse_dek))
        .chain(
            vault
                .iter()
                .filter(|line| used(Some(&line.key_id), line.rows))
                .filter_map(|line| vault::parse_dek(&line.key_id)),
        )
        .collect();
    in_use.sort();
    in_use.dedup();
    Ok(in_use)
}

/// How a command ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Exit `0`.
    Done,
    /// Exit `1`: rows remain, or the command refused the value.
    Remaining,
    /// Exit `78`: the command refused its arguments.
    Refused,
}

fn run_refusable(command: impl Future<Output = Result<Outcome, BoxError>>) -> ExitCode {
    let refused = std::cell::Cell::new(false);
    let code = run_command(async {
        match command.await? {
            Outcome::Done => Ok(true),
            Outcome::Remaining => Ok(false),
            Outcome::Refused => {
                refused.set(true);
                Ok(false)
            }
        }
    });
    if refused.get() {
        ExitCode::from(EXIT_CONFIG)
    } else {
        code
    }
}

pub(crate) fn ring_from_env() -> Result<FieldKeys, kn_config::ConfigErrors> {
    let current = std::env::var(ENCRYPTION_KEY)
        .ok()
        .as_deref()
        .and_then(parse_key)
        .ok_or_else(|| crate::config::key_problem(ENCRYPTION_KEY, "must be Base64 of 32 bytes".to_owned()))?;
    crate::config::field_keys_from_env(&current)
}

fn key_id() -> ExitCode {
    let mut text = String::new();
    if std::io::stdin().read_to_string(&mut text).is_err() {
        eprintln!("stdin is not text");
        return ExitCode::from(EXIT_CONFIG);
    }
    match parse_key(text.trim()) {
        Some(key) => match writeln!(std::io::stdout(), "{}", KeyId::of(&key)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        },
        None => {
            eprintln!("stdin is not Base64 of 32 bytes");
            ExitCode::from(EXIT_CONFIG)
        }
    }
}

/// One protected column of a user collection, of an active or an inactive field.
#[derive(Clone, Debug)]
pub(crate) struct Column {
    collection: Uuid,
    table: String,
    field: Uuid,
    name: String,
    part: String,
    column: String,
    tag: StorageTag,
}

impl Column {
    fn slot(&self, tenant: Uuid, record: Uuid) -> Slot<'_> {
        Slot {
            tenant,
            collection: self.collection,
            record,
            field: self.field,
            part: &self.part,
            storage: self.tag,
        }
    }

    fn quoted(&self) -> String {
        format!("\"{}\"", self.column.replace('"', "\"\""))
    }
}

fn tag_of(storage: Option<StorageType>) -> Result<StorageTag, BoxError> {
    storage
        .and_then(StorageTag::of)
        .ok_or_else(|| "a protected field has a storage type encryption refuses".into())
}

/// The protected columns of `user`, a companion's beside its field's.
fn columns_of(user: &UserCollection, base: &FieldTypeCatalog) -> Result<Vec<Column>, BoxError> {
    let catalog = user.catalog(base);
    let mut columns = Vec::new();
    for field in user.fields.iter().filter(|field| field.attributes.encrypted) {
        let entry = catalog
            .get(&field.type_key)
            .ok_or_else(|| format!("field {} has no type", field.id))?;
        let column = |part: &str, column: String, tag| Column {
            collection: user.id,
            table: user.name.clone(),
            field: field.id,
            name: field.name.clone(),
            part: part.to_owned(),
            column,
            tag,
        };
        columns.push(column("", field.column.clone(), tag_of(entry.storage_type)?));
        for companion in entry.companions() {
            columns.push(column(
                &companion.suffix,
                plan::companion_column(&field.column, &companion.suffix),
                tag_of(Some(companion.storage_type))?,
            ));
        }
    }
    Ok(columns)
}

/// The tenant `id`, if there is one.
async fn tenant_by_id(db: &Db, id: Uuid) -> Result<Option<Tenant>, BoxError> {
    let mut tx = db.begin_platform(REGISTRY_TX).await?;
    let all = registry::read_all(&mut tx).await?;
    tx.commit().await?;
    Ok(all.into_iter().find(|tenant| tenant.id.as_uuid() == id))
}

async fn tenants(db: &Db, slug: Option<&str>) -> Result<Vec<Tenant>, BoxError> {
    let mut tx = db.begin_platform(REGISTRY_TX).await?;
    let all = registry::read_all(&mut tx).await?;
    tx.commit().await?;
    Ok(all
        .into_iter()
        .filter(|tenant| slug.is_none_or(|slug| tenant.slug == slug))
        .collect())
}

async fn tenant_columns(db: &Db, tenant: &Tenant, base: &FieldTypeCatalog) -> Result<Vec<Column>, BoxError> {
    let mut tx = db
        .begin_tenant(&tenant.scope(), kn_db::NodeBinding::root("kn-core:protection"))
        .await?;
    let users = definition::load_all(&mut tx).await?;
    tx.commit().await?;
    let mut columns = Vec::new();
    for user in &users {
        columns.extend(columns_of(user, base)?);
    }
    Ok(columns)
}

/// `FROM <table> WHERE tenant_id = <tenant>`, as a statement's tail.
fn from_table(tx: &TenantTx<'_>, head: String, column: &Column) -> Result<QueryBuilder<Postgres>, BoxError> {
    let mut query = QueryBuilder::new(format!("{head} FROM {} AS t WHERE t.tenant_id = ", table(tx, column)?));
    query.push_bind(tx.tenant().as_uuid());
    Ok(query)
}

fn table(tx: &TenantTx<'_>, column: &Column) -> Result<String, BoxError> {
    Ok(tx.user_table(&column.table)?.quoted())
}

/// One line of `status --json`: `metadata/protection-status-line.v1`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusLine {
    /// The tenant.
    pub tenant_id: Uuid,
    /// The collection.
    pub collection_id: Uuid,
    /// The field.
    pub field_id: Uuid,
    /// Empty, or the companion suffix.
    pub part: String,
    /// `None` for a value too short to carry a key id.
    pub key_id: Option<String>,
    /// Whether this ring holds the key id.
    pub known: bool,
    /// The rows.
    pub rows: i64,
}

async fn status_lines(
    db: &Db,
    base: &FieldTypeCatalog,
    keys: &FieldKeys,
    slug: Option<&str>,
) -> Result<Vec<StatusLine>, BoxError> {
    let mut lines = Vec::new();
    for tenant in tenants(db, slug).await? {
        let columns = tenant_columns(db, &tenant, base).await?;
        let mut tx = db
            .begin_tenant(&tenant.scope(), kn_db::NodeBinding::root("kn-core:protection"))
            .await?;
        for column in &columns {
            let c = column.quoted();
            let mut query = from_table(
                &tx,
                format!(
                    "SELECT CASE WHEN length(t.{c}) >= {KID_END} \
                     THEN encode(substring(t.{c} {KID_SQL}), 'hex') END AS kid, count(*)"
                ),
                column,
            )?;
            query.push(format!(" AND t.{c} IS NOT NULL GROUP BY 1 ORDER BY 1"));
            let counts: Vec<(Option<String>, i64)> = query.build_query_as().fetch_all(tx.conn()).await?;
            for (key_id, rows) in counts {
                let known = match key_id.as_deref().and_then(vault::parse_dek) {
                    Some(id) => keys.is_known(Owner::Tenant(tenant.id.as_uuid()), id).await,
                    None => false,
                };
                lines.push(StatusLine {
                    tenant_id: tenant.id.as_uuid(),
                    collection_id: column.collection,
                    field_id: column.field,
                    part: column.part.clone(),
                    key_id,
                    known,
                    rows,
                });
            }
        }
        tx.commit().await?;
    }
    Ok(lines)
}

/// `status`: [`Outcome::Remaining`] while a row is off the current key.
pub async fn status(
    db: &Db,
    base: &FieldTypeCatalog,
    keys: &FieldKeys,
    slug: Option<&str>,
    json: bool,
    out: &mut impl Write,
) -> Result<Outcome, BoxError> {
    let lines = status_lines(db, base, keys, slug).await?;
    let vault_lines = vault::status_lines(db, keys, slug).await?;
    // Each owner's active DEK (made when it has none): a row is current when it names it.
    let mut current: BTreeMap<Uuid, String> = BTreeMap::new();
    for tenant in tenants(db, slug).await? {
        let owner = Owner::Tenant(tenant.id.as_uuid());
        let field = keys
            .current_dek(owner, PURPOSE_FIELD)
            .await
            .map_err(|e| format!("{e:?}"))?;
        current.insert(tenant.id.as_uuid(), field.0.simple().to_string());
    }
    let mut vault_current: BTreeMap<Option<Uuid>, String> = BTreeMap::new();
    for owner in vault::owners(db, slug).await? {
        let dek = keys
            .current_dek(owner.key_owner(), core_protection::PURPOSE_VAULT)
            .await
            .map_err(|e| format!("{e:?}"))?;
        vault_current.insert(owner.tenant_id_public(), dek.0.simple().to_string());
    }
    // Kn-dev spec p6/17 R31: the form documents, for the tenants that sealed one.
    let document_lines = documents::status_lines(db, keys, slug).await?;
    let mut documents_current: BTreeMap<Uuid, String> = BTreeMap::new();
    for tenant in document_lines.iter().filter_map(|line| line.tenant_id) {
        if !documents_current.contains_key(&tenant) {
            let dek = keys
                .current_dek(Owner::Tenant(tenant), core_protection::PURPOSE_DOCUMENTS)
                .await
                .map_err(|e| format!("{e:?}"))?;
            documents_current.insert(tenant, dek.0.simple().to_string());
        }
    }
    for line in &lines {
        if json {
            writeln!(out, "{}", serde_json::to_string(line)?)?;
        } else {
            writeln!(
                out,
                "tenant {} collection {} field {} part '{}' key {} known {} rows {}",
                line.tenant_id,
                line.collection_id,
                line.field_id,
                line.part,
                line.key_id.as_deref().unwrap_or("-"),
                line.known,
                line.rows
            )?;
        }
    }
    for line in vault_lines.iter().chain(&document_lines) {
        if json {
            writeln!(out, "{}", serde_json::to_string(line)?)?;
        } else {
            writeln!(out, "{}", line.text())?;
        }
    }
    Ok(
        if lines
            .iter()
            .all(|line| line.key_id.as_deref() == current.get(&line.tenant_id).map(String::as_str))
            && vault_lines
                .iter()
                .all(|line| vault_current.get(&line.tenant_id) == Some(&line.key_id))
            && document_lines.iter().all(|line| {
                line.tenant_id.and_then(|tenant| documents_current.get(&tenant)) == Some(&line.key_id)
            })
        {
            Outcome::Done
        } else {
            Outcome::Remaining
        },
    )
}

/// Rows of `column` off `current`.
fn off_current(c: &str, query: &mut QueryBuilder<Postgres>, current: &[u8]) {
    query.push(format!(
        " AND t.{c} IS NOT NULL AND (length(t.{c}) < {KID_END} OR substring(t.{c} {KID_SQL}) <> "
    ));
    query.push_bind(current.to_vec());
    query.push(")");
}

/// One batch of `column`: what it re-sealed, and the id it stopped at, `None` at the end.
async fn rewrap_batch(
    tx: &mut TenantTx<'_>,
    keys: &FieldKeys,
    column: &Column,
    after: Uuid,
    limit: i64,
    out: &mut impl Write,
) -> Result<Option<Uuid>, BoxError> {
    let c = column.quoted();
    let tenant = tx.tenant().as_uuid();
    let current = keys
        .current_dek(Owner::Tenant(tenant), PURPOSE_FIELD)
        .await
        .map_err(|e| format!("{e:?}"))?;
    // Every key that opens a value of this tenant is in the cache before the rows are read.
    keys.ensure_owner(Owner::Tenant(tenant))
        .await
        .map_err(|e| format!("{e:?}"))?;
    let mut query = from_table(tx, format!("SELECT t.id, t.{c}"), column)?;
    query.push(" AND t.id > ");
    query.push_bind(after);
    off_current(&c, &mut query, &current.bytes());
    query.push(" ORDER BY t.id LIMIT ");
    query.push_bind(limit);
    query.push(" FOR UPDATE SKIP LOCKED");
    let rows: Vec<(Uuid, Vec<u8>)> = query.build_query_as().fetch_all(tx.conn()).await?;
    let mut last = None;
    let full = i64::try_from(rows.len()).is_ok_and(|n| n >= limit);
    for (id, envelope) in rows {
        last = Some(id);
        match keys.rewrap(&column.slot(tenant, id), &envelope) {
            Ok(sealed) => {
                let mut update =
                    QueryBuilder::<Postgres>::new(format!("UPDATE {} AS t SET {c} = ", table(tx, column)?));
                update.push_bind(sealed);
                update.push(" WHERE t.tenant_id = ");
                update.push_bind(tenant);
                update.push(" AND t.id = ");
                update.push_bind(id);
                update.build().execute(tx.conn()).await?;
            }
            Err(RewrapFailure::Open(failure)) => {
                writeln!(
                    out,
                    "unreadable: tenant {tenant} collection {} record {id} field {} ({}) part '{}' reason {}",
                    column.collection,
                    column.field,
                    column.name,
                    column.part,
                    failure.reason()
                )?;
            }
            Err(RewrapFailure::Seal(failure)) => return Err(failure.to_string().into()),
        }
    }
    Ok(last.filter(|_| full))
}

/// `rewrap`: seals every row off its owner's active DEK under it; [`Outcome::Remaining`] unless
/// the walk ends with no row off the active DEK. A locked row is hidden from the walk, so the
/// count is taken without `SKIP LOCKED`.
pub async fn rewrap(
    db: &Db,
    base: &FieldTypeCatalog,
    keys: &FieldKeys,
    slug: Option<&str>,
    batch_size: i64,
    out: &mut impl Write,
) -> Result<Outcome, BoxError> {
    rewrap_of(db, base, keys, tenants(db, slug).await?, slug, batch_size, out).await
}

/// [`rewrap`] for the one tenant `id`: the columns and the vault of that tenant only (the
/// scheduled job `core.protection.rewrap-values`, spec p10/18 R24).
pub async fn rewrap_tenant(
    db: &Db,
    base: &FieldTypeCatalog,
    keys: &FieldKeys,
    id: Uuid,
    batch_size: i64,
    out: &mut impl Write,
) -> Result<Outcome, BoxError> {
    let Some(tenant) = tenant_by_id(db, id).await? else {
        return Ok(Outcome::Done);
    };
    let slug = tenant.slug.clone();
    rewrap_of(db, base, keys, vec![tenant], Some(&slug), batch_size, out).await
}

async fn rewrap_of(
    db: &Db,
    base: &FieldTypeCatalog,
    keys: &FieldKeys,
    selected: Vec<Tenant>,
    slug: Option<&str>,
    batch_size: i64,
    out: &mut impl Write,
) -> Result<Outcome, BoxError> {
    let limit = batch_size.max(1);
    let mut remaining = 0_i64;
    for tenant in selected {
        let columns = tenant_columns(db, &tenant, base).await?;
        for column in &columns {
            let mut after = Uuid::nil();
            loop {
                let mut tx = db
                    .begin_tenant(&tenant.scope(), kn_db::NodeBinding::root("kn-core:protection"))
                    .await?;
                let next = rewrap_batch(&mut tx, keys, column, after, limit, out).await?;
                tx.commit().await?;
                match next {
                    Some(id) => after = id,
                    None => break,
                }
            }
            let mut tx = db
                .begin_tenant(&tenant.scope(), kn_db::NodeBinding::root("kn-core:protection"))
                .await?;
            let c = column.quoted();
            let mut query = from_table(&tx, "SELECT count(*)".to_owned(), column)?;
            let current = keys
                .current_dek(Owner::Tenant(tenant.id.as_uuid()), PURPOSE_FIELD)
                .await
                .map_err(|e| format!("{e:?}"))?;
            off_current(&c, &mut query, &current.bytes());
            let left: i64 = query.build_query_scalar().fetch_one(tx.conn()).await?;
            tx.commit().await?;
            remaining += left;
        }
        remaining += documents::rewrap(db, keys, &tenant, limit, out).await?;
    }
    remaining += vault::rewrap(db, keys, slug, limit, out).await?;
    writeln!(out, "rows off the current key: {remaining}")?;
    Ok(if remaining == 0 {
        Outcome::Done
    } else {
        Outcome::Remaining
    })
}

/// The one value `clear` empties.
#[derive(Clone, Copy, Debug)]
pub struct Target<'a> {
    /// The collection.
    pub collection: Uuid,
    /// The field.
    pub field: Uuid,
    /// Empty, or the companion suffix.
    pub part: &'a str,
    /// The record.
    pub record: Uuid,
    /// The exact key id of a value whose key is outside the ring.
    pub unmatched_kid: Option<&'a str>,
}

/// `clear`: the value is judged under the row's lock, so a concurrent repair wins.
pub async fn clear(
    db: &Db,
    base: &FieldTypeCatalog,
    keys: &FieldKeys,
    slug: &str,
    target: Target<'_>,
    out: &mut impl Write,
) -> Result<Outcome, BoxError> {
    let Some(tenant) = tenants(db, Some(slug)).await?.into_iter().next() else {
        eprintln!("no such tenant");
        return Ok(Outcome::Refused);
    };
    let columns: BTreeMap<(Uuid, Uuid, String), Column> = tenant_columns(db, &tenant, base)
        .await?
        .into_iter()
        .map(|column| ((column.collection, column.field, column.part.clone()), column))
        .collect();
    let Some(column) = columns.get(&(target.collection, target.field, target.part.to_owned())) else {
        eprintln!("that field is not encrypted");
        return Ok(Outcome::Refused);
    };
    let mut tx = db
        .begin_tenant(&tenant.scope(), kn_db::NodeBinding::root("kn-core:protection"))
        .await?;
    let id = tenant.id.as_uuid();
    let c = column.quoted();
    let mut query = from_table(&tx, format!("SELECT t.{c}"), column)?;
    query.push(" AND t.id = ");
    query.push_bind(target.record);
    query.push(" FOR UPDATE");
    let found: Option<(Option<Vec<u8>>,)> = query.build_query_as().fetch_optional(tx.conn()).await?;
    let Some((Some(envelope),)) = found else {
        tx.rollback().await?;
        eprintln!("no value in that record");
        return Ok(Outcome::Remaining);
    };
    let refusal = match keys.ensure_envelope(Owner::Tenant(id), &envelope).await {
        Err(OpenFailure::KeyUnavailable | OpenFailure::KeyRevoked) => Some("the key is not available now"),
        _ => match keys.open(&column.slot(id, target.record), &envelope) {
            Ok(_) => Some("the value opens"),
            Err(OpenFailure::UnknownKey) => {
                let named = target.unmatched_kid.and_then(vault::parse_dek);
                (named.is_none() || named != claimed_dek(&envelope))
                    .then_some("the value's key is outside the key hierarchy")
            }
            Err(OpenFailure::KeyUnavailable | OpenFailure::KeyRevoked) => Some("the key is not available now"),
            Err(OpenFailure::Malformed | OpenFailure::Tag | OpenFailure::KeyDestroyed) => None,
        },
    };
    if let Some(refusal) = refusal {
        tx.rollback().await?;
        eprintln!("{refusal}: nothing cleared");
        return Ok(Outcome::Remaining);
    }
    let mut update = QueryBuilder::<Postgres>::new(format!("UPDATE {} AS t SET {c} = NULL", table(&tx, column)?));
    update.push(" WHERE t.tenant_id = ");
    update.push_bind(id);
    update.push(" AND t.id = ");
    update.push_bind(target.record);
    update.build().execute(tx.conn()).await?;
    tx.commit().await?;
    tracing::warn!(
        tenant = %id,
        collection = %target.collection,
        field = %target.field,
        part = target.part,
        record = %target.record,
        "a protected value was cleared"
    );
    writeln!(
        out,
        "cleared: tenant {id} collection {} field {} part '{}' record {}",
        target.collection, target.field, target.part, target.record
    )?;
    Ok(Outcome::Done)
}

pub mod actions;
pub mod api;
pub mod background;
pub mod certificate_keys;
pub mod jobs;
pub mod keys;
pub mod kms;
pub mod metrics;
pub mod module_keys;
pub mod documents;
pub mod vault;

#[cfg(test)]
mod it;
