//! Personal access tokens (spec p2/01 → Token, Store, Lifecycle): the token generator, the
//! mint and revoke rules, the reads, and the `security` lines. The table is
//! `personal_access_token`, a tenant table that is not a collection (D4): only this module
//! writes it, always in a transaction of the owner's tenant.
//!
//! A token is `klt_` plus 40 characters from `[A-Za-z0-9]`, drawn from the OS CSPRNG with
//! rejection sampling. Only its SHA-256 is stored (32 bytes, read as a [`Secret`]); the token
//! itself lives only in the mint's answer. No log line, error or trace attribute carries a token
//! or its hash: they name the token by id.
//!
//! A revoke keeps the row (`revoked_at`, `revoked_by`) and enqueues the `pat.<sha256>`
//! revocation marker in the revoking transaction (kn-revocation `pat_revoked_message`), so a
//! rolled-back revoke leaves no marker and a committed one cannot lose it (C6).

use core_metadata::store::Tx;
use core_metadata::{Actor, FieldError, WriteError};
use kn_audit::details::{PatCreated, PatRevoked};
use kn_audit::{AuditError, AuditEvent, AuditEventBuilder, AuditQueue, Target};
use kn_config::Secret;
use kn_db::TenantId;
use kn_db::TenantTx;
use kn_outbox::{EventScope, Outbox, OutboxError, PendingReceipt};
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

/// The JSON:API type of a token.
pub const PERSONAL_ACCESS_TOKENS: &str = "personal-access-tokens";

/// Every token starts with this.
pub const TOKEN_PREFIX: &str = "klt_";

/// The characters after the prefix.
pub const TOKEN_BODY_LEN: usize = 40;

/// The characters a token's prefix column keeps (`klt_` and 4 more).
pub const LISTED_PREFIX_LEN: usize = 8;

/// The longest name, in characters, after trimming.
pub const NAME_MAX: usize = 200;

/// `TOO_MANY_TOKENS` (409): the owner holds `pat.max-live-per-user` live tokens.
pub const TOO_MANY_TOKENS: &str = "TOO_MANY_TOKENS";

/// The setting that caps a user's live tokens.
pub const MAX_LIVE_SETTING: &str = "pat.max-live-per-user";
/// The setting that caps a token's lifetime, in days.
pub const MAX_LIFETIME_SETTING: &str = "pat.max-lifetime-days";
/// The setting that allows the self-service mint.
pub const SELF_SERVICE_SETTING: &str = "pat.self-service-enabled";

/// `pat.max-live-per-user`'s default (today's constant).
pub const MAX_LIVE_DEFAULT: u64 = 10;
/// `pat.max-lifetime-days`' default (today's constant).
pub const MAX_LIFETIME_DEFAULT: u64 = 365;

/// Details of the refusals.
pub const NOT_ACTIVE_DETAIL: &str = "The user is not active";
/// A `SERVICE` user's refusal (R10).
pub const SERVICE_DETAIL: &str = "Service principals cannot hold personal access tokens";
/// The self-service switch's refusal (D5).
pub const TURNED_OFF_DETAIL: &str = "Personal access tokens are turned off";

const ALPHABET: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

/// A fresh token: `klt_` plus 40 characters drawn uniformly from [`ALPHABET`] with the OS
/// CSPRNG. A byte is kept only below 248 (4 × 62), so `byte % 62` has no bias.
///
/// # Errors
///
/// The OS random source failed.
pub fn generate() -> Result<Secret<String>, getrandom::Error> {
    let mut token = String::with_capacity(TOKEN_PREFIX.len() + TOKEN_BODY_LEN);
    token.push_str(TOKEN_PREFIX);
    let mut buffer = [0_u8; 64];
    while token.len() < TOKEN_PREFIX.len() + TOKEN_BODY_LEN {
        getrandom::fill(&mut buffer)?;
        for byte in buffer {
            if token.len() == TOKEN_PREFIX.len() + TOKEN_BODY_LEN {
                break;
            }
            if byte < 248 {
                token.push(char::from(ALPHABET[usize::from(byte % 62)]));
            }
        }
    }
    Ok(Secret::new(token))
}

/// Whether `token` has a PAT's shape: `^klt_[A-Za-z0-9]{40}$`.
pub fn is_token_shape(token: &str) -> bool {
    token.len() == TOKEN_PREFIX.len() + TOKEN_BODY_LEN
        && token.starts_with(TOKEN_PREFIX)
        && token[TOKEN_PREFIX.len()..].bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The token hash: SHA-256 of the whole token's UTF-8 bytes.
pub fn hash(token: &str) -> Secret<[u8; 32]> {
    Secret::new(Sha256::digest(token.as_bytes()).into())
}

/// One token as the API lists it: never the token or its hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    /// The token's id (UUIDv7).
    pub id: Uuid,
    /// The owner.
    pub user_id: Uuid,
    /// The name.
    pub name: String,
    /// The first 8 characters.
    pub token_prefix: String,
    /// When it expires.
    pub expires_at: jiff::Timestamp,
    /// The last use the edge reported.
    pub last_used_at: Option<jiff::Timestamp>,
    /// When it was minted.
    pub created_at: jiff::Timestamp,
    /// Who minted it.
    pub created_by: Option<Uuid>,
    /// The assignment it is bound to (kn-dev spec p9/02 R24); `None` only for a token
    /// `create-root-assignments` has not bound yet.
    pub org_assignment_id: Option<Uuid>,
    /// That assignment's node.
    pub org_node_id: Option<Uuid>,
}

/// What the edge needs of a token (`GET /internal/pats/{tenantId}/{sha256}`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lookup {
    /// The token's id.
    pub id: Uuid,
    /// The owner.
    pub user_id: Uuid,
    /// When it expires.
    pub expires_at: jiff::Timestamp,
    /// When it was minted: the credential's bound time (kn-dev spec p9/02 R34).
    pub created_at: jiff::Timestamp,
    /// The assignment it is bound to (kn-dev spec p9/02 R24).
    pub org_assignment_id: Option<Uuid>,
    /// That assignment's node.
    pub org_node_id: Option<Uuid>,
}

/// Which assignment a mint binds the token to (kn-dev spec p9/02 R24).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MintBinding {
    /// The owner's root assignment.
    Root,
    /// This assignment, which must be the owner's and live.
    Assignment(Uuid),
}

/// Why a token operation was refused.
#[derive(Debug, thiserror::Error)]
pub enum PatError {
    /// Field rules (step 3) or the name's uniqueness (step 6).
    #[error("validation failed")]
    Validation(Vec<FieldError>),
    /// The owner is not `ACTIVE` (409 `CONFLICT`).
    #[error("{NOT_ACTIVE_DETAIL}")]
    NotActive,
    /// The owner is a `SERVICE` user (403).
    #[error("{SERVICE_DETAIL}")]
    Service,
    /// The owner holds the maximum (409 `TOO_MANY_TOKENS`).
    #[error("A user can hold at most {0} active personal access tokens")]
    TooMany(u64),
    /// The token (by its id as sent) is not one of the owner's tokens that is not revoked.
    #[error("Personal access token '{0}' not found")]
    NotFound(String),
    /// The owner does not exist in the tenant.
    #[error("User '{0}' not found")]
    UserNotFound(Uuid),
    /// The binding names no live assignment of the owner (kn-dev spec p9/02 R24): `400`
    /// `reference` at `/data/relationships/orgAssignment`.
    #[error("The assignment is not a live assignment of the token's owner")]
    Assignment,
    /// The database.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    /// The outbox.
    #[error(transparent)]
    Outbox(#[from] OutboxError),
    /// The audit event could not be written: the action rolls back.
    #[error(transparent)]
    Audit(kn_audit::AuditError),
    /// The random source.
    #[error("random source: {0}")]
    Random(getrandom::Error),
}

/// Why a token was revoked (the `reason` of the `pat.revoked` line).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevokeReason {
    /// The owner revoked it.
    SelfService,
    /// An admin revoked it.
    Admin,
    /// Its owner left `ACTIVE`.
    UserInactive,
    /// Its assignment was removed (kn-dev spec p9/02 R29).
    AssignmentRemoved,
    /// Its assignment was suspended (R29).
    AssignmentSuspended,
    /// Its node or an ancestor was suspended (R30).
    NodeSuspended,
}

impl RevokeReason {
    /// The value logged.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SelfService => "self",
            Self::Admin => "admin",
            Self::UserInactive => "user-inactive",
            Self::AssignmentRemoved => "assignment-removed",
            Self::AssignmentSuspended => "assignment-suspended",
            Self::NodeSuspended => "node-suspended",
        }
    }
}

/// A mint's limits, resolved from the settings for the owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// `pat.max-live-per-user`.
    pub max_live: u64,
    /// `pat.max-lifetime-days`.
    pub max_lifetime_days: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_live: MAX_LIVE_DEFAULT,
            max_lifetime_days: MAX_LIFETIME_DEFAULT,
        }
    }
}

/// What a mint answers: the row and the token, once.
#[derive(Debug)]
pub struct Minted {
    /// Its `pat.created` audit event; commit with the transaction.
    pub pending: Vec<PendingReceipt>,
    /// The row.
    pub token: Token,
    /// The token itself; never stored, logged or listed.
    pub secret: Secret<String>,
}

fn micros(value: i64) -> jiff::Timestamp {
    jiff::Timestamp::from_microsecond(value).unwrap_or(jiff::Timestamp::UNIX_EPOCH)
}

/// Step 3's field rules, every failure at once: the trimmed name and the expiry.
pub fn validate(
    attributes: &Map<String, Value>,
    now: jiff::Timestamp,
    max_lifetime_days: u64,
) -> Result<(String, jiff::Timestamp), Vec<FieldError>> {
    use core_metadata::messages::render;
    let mut errors = Vec::new();
    let name = match attributes.get("name") {
        None | Some(Value::Null) => {
            errors.push(FieldError::new("name", "nullable", render("nullable", &[])));
            None
        }
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                errors.push(FieldError::new("name", "nullable", render("nullable", &[])));
                None
            } else if trimmed.chars().count() > NAME_MAX {
                let max = NAME_MAX.to_string();
                errors.push(FieldError::new(
                    "name",
                    "maxLength",
                    render("maxLength", &[("n", &max)]),
                ));
                None
            } else if trimmed.chars().any(char::is_control) {
                errors.push(FieldError::new("name", "pattern", render("pattern", &[])));
                None
            } else {
                Some(trimmed.to_owned())
            }
        }
        Some(_) => {
            errors.push(FieldError::new("name", "type", render("type", &[("type", "STRING")])));
            None
        }
    };
    let expires_at = match attributes.get("expiresAt") {
        None | Some(Value::Null) => {
            errors.push(FieldError::new("expiresAt", "nullable", render("nullable", &[])));
            None
        }
        Some(value) => match value.as_str().map(str::parse::<jiff::Timestamp>) {
            Some(Ok(at)) => {
                let days = i64::try_from(max_lifetime_days).unwrap_or(i64::MAX);
                let latest = jiff::SignedDuration::from_hours(days.saturating_mul(24));
                if at <= now {
                    errors.push(FieldError::new("expiresAt", "minValue", "Value must be in the future"));
                    None
                } else if now.checked_add(latest).is_ok_and(|limit| at > limit) {
                    errors.push(FieldError::new(
                        "expiresAt",
                        "maxValue",
                        format!("Value must be at most {max_lifetime_days} days from now"),
                    ));
                    None
                } else {
                    Some(at)
                }
            }
            _ => {
                errors.push(FieldError::new(
                    "expiresAt",
                    "type",
                    render("type", &[("type", "DATETIME")]),
                ));
                None
            }
        },
    };
    match (name, expires_at) {
        (Some(name), Some(at)) if errors.is_empty() => Ok((name, at)),
        _ => Err(errors),
    }
}

const NOW_MICROS: &str = "SELECT (extract(epoch FROM now()) * 1000000)::bigint";

const LOCK_OWNER: &str = "SELECT status, user_type FROM platform_user WHERE tenant_id = $1 AND id = $2 FOR UPDATE";

const COUNT_LIVE: &str = "SELECT count(*) FROM personal_access_token \
     WHERE tenant_id = $1 AND user_id = $2 AND revoked_at IS NULL AND expires_at > now()";

const NAME_TAKEN: &str = "SELECT EXISTS (SELECT 1 FROM personal_access_token \
     WHERE tenant_id = $1 AND user_id = $2 AND name = $3 AND revoked_at IS NULL)";

const INSERT: &str = "INSERT INTO personal_access_token \
     (id, tenant_id, user_id, name, token_prefix, token_hash, expires_at, created_at, created_by, \
      org_assignment_id, org_node_id) \
     VALUES ($1, $2, $3, $4, $5, $6, $7::timestamptz, now(), $8, $9, $10)";

/// The owner's live assignment a mint binds to: `$3` the id, or the root (`$3` null). The row is
/// locked so a concurrent removal or suspension waits for the mint (R29 revokes it then).
const MINT_BINDING: &str = "SELECT a.id, a.org_node_id FROM org_assignment a \
     WHERE a.tenant_id = $1 AND a.user_id = $2 AND (($3::uuid IS NULL AND a.org_node_id = $1) OR a.id = $3) \
       AND a.status = 'ACTIVE' AND NOT EXISTS (SELECT 1 FROM org_node_closure c \
         JOIN org_node s ON s.tenant_id = c.tenant_id AND s.id = c.ancestor_id \
         WHERE c.tenant_id = a.tenant_id AND c.descendant_id = a.org_node_id AND s.status = 'SUSPENDED') \
     FOR SHARE OF a";

/// The listed columns of a token row.
macro_rules! columns {
    () => {
        "id, user_id, name, token_prefix, \
         (extract(epoch FROM expires_at) * 1000000)::bigint, \
         (extract(epoch FROM last_used_at) * 1000000)::bigint, \
         (extract(epoch FROM created_at) * 1000000)::bigint, created_by, org_assignment_id, org_node_id"
    };
}

/// What a revoke returns: the marker's inputs.
macro_rules! revoked_returning {
    () => {
        " RETURNING id, token_hash, \
         (extract(epoch FROM expires_at) * 1000)::bigint, (extract(epoch FROM now()) * 1000)::bigint"
    };
}

const LIST: &str = concat!(
    "SELECT ",
    columns!(),
    " FROM personal_access_token WHERE tenant_id = $1 AND user_id = $2 AND revoked_at IS NULL \
     ORDER BY created_at DESC, id DESC"
);

const GET: &str = concat!(
    "SELECT ",
    columns!(),
    " FROM personal_access_token WHERE tenant_id = $1 AND user_id = $2 AND id = $3 AND revoked_at IS NULL"
);

const REVOKE_ONE: &str = concat!(
    "UPDATE personal_access_token SET revoked_at = now(), revoked_by = $4 \
     WHERE tenant_id = $1 AND user_id = $2 AND id = $3 AND revoked_at IS NULL",
    revoked_returning!()
);

const REVOKE_BOUND: &str = concat!(
    "UPDATE personal_access_token SET revoked_at = now(), revoked_by = $4 \
     WHERE tenant_id = $1 AND user_id = $2 AND org_assignment_id = $3 AND revoked_at IS NULL",
    revoked_returning!()
);

/// The batch of kn-dev spec p9/02 C7's job: `$2` the suspended node, `$3` the batch size.
const REVOKE_UNDER_NODE: &str = "UPDATE personal_access_token t SET revoked_at = now() \
     WHERE t.tenant_id = $1 AND t.id IN ( \
       SELECT p.id FROM personal_access_token p \
       JOIN org_node_closure d ON d.tenant_id = p.tenant_id AND d.descendant_id = p.org_node_id AND d.ancestor_id = $2 \
       WHERE p.tenant_id = $1 AND p.revoked_at IS NULL \
         AND date_trunc('second', p.created_at) <= date_trunc('second', ( \
           SELECT max(s.access_cutoff_at) FROM org_node_closure c \
           JOIN org_node s ON s.tenant_id = c.tenant_id AND s.id = c.ancestor_id \
           WHERE c.tenant_id = p.tenant_id AND c.descendant_id = p.org_node_id)) \
       ORDER BY p.id LIMIT $3) \
     RETURNING t.user_id, t.id, t.token_hash, \
       (extract(epoch FROM t.expires_at) * 1000)::bigint, (extract(epoch FROM now()) * 1000)::bigint";

/// Kn-dev spec p9/02 R4: binds every PAT of the tenant `$1` without a binding to its user's root
/// assignment (the node whose id is the tenant's).
const BIND_TO_ROOTS: &str = "UPDATE personal_access_token p SET org_assignment_id = a.id, org_node_id = a.org_node_id \
     FROM org_assignment a \
     WHERE p.tenant_id = $1 AND p.org_assignment_id IS NULL \
       AND a.tenant_id = p.tenant_id AND a.user_id = p.user_id AND a.org_node_id = $1";

/// Kn-dev spec p9/02 R4: the live PATs still without a binding: their users have no root
/// assignment.
const REVOKE_UNBOUND: &str = "UPDATE personal_access_token SET revoked_at = now(), revoked_by = $2 \
     WHERE tenant_id = $1 AND org_assignment_id IS NULL AND revoked_at IS NULL \
     RETURNING user_id, id, token_hash, \
       (extract(epoch FROM expires_at) * 1000)::bigint, (extract(epoch FROM now()) * 1000)::bigint";

const REVOKE_ALL: &str = concat!(
    "UPDATE personal_access_token SET revoked_at = now(), revoked_by = $3 \
     WHERE tenant_id = $1 AND user_id = $2 AND revoked_at IS NULL",
    revoked_returning!()
);

type TokenRow = (
    Uuid,
    Uuid,
    String,
    String,
    i64,
    Option<i64>,
    i64,
    Option<Uuid>,
    Option<Uuid>,
    Option<Uuid>,
);

fn token(row: TokenRow) -> Token {
    let (id, user_id, name, token_prefix, expires, used, created, created_by, assignment, node) = row;
    Token {
        id,
        user_id,
        name,
        token_prefix,
        expires_at: micros(expires),
        last_used_at: used.map(micros),
        created_at: micros(created),
        created_by,
        org_assignment_id: assignment,
        org_node_id: node,
    }
}

/// The owner's tokens that are not revoked, expired ones included, newest first (R7).
pub async fn list(tx: &mut TenantTx<'_>, owner: Uuid) -> Result<Vec<Token>, sqlx::Error> {
    let rows: Vec<TokenRow> = sqlx::query_as(LIST)
        .bind(tx.tenant().as_uuid())
        .bind(owner)
        .fetch_all(tx.conn())
        .await?;
    Ok(rows.into_iter().map(token).collect())
}

/// One of the owner's tokens that is not revoked.
pub async fn get(tx: &mut TenantTx<'_>, owner: Uuid, id: Uuid) -> Result<Option<Token>, sqlx::Error> {
    let row: Option<TokenRow> = sqlx::query_as(GET)
        .bind(tx.tenant().as_uuid())
        .bind(owner)
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    Ok(row.map(token))
}

/// The id, the stamp of an actor: the user of `actor` (any tenant's), or none.
fn actor_user(actor: &Actor) -> Option<Uuid> {
    match actor {
        Actor::User { user_id, .. } | Actor::PlatformAdmin { user_id, .. } => Some(*user_id),
        Actor::Guest { .. } | Actor::Platform(_) => None,
    }
}

/// Mint steps 3 to 7 (but the commit) in `tx`, a transaction of the owner's tenant: field rules,
/// the owner locked, `ACTIVE` and not `SERVICE`, the live count, the name, then the row and the
/// `pat.created` line.
pub async fn mint(
    tx: &mut TenantTx<'_>,
    audit: &Audit<'_>,
    owner: Uuid,
    actor: &Actor,
    attributes: &Map<String, Value>,
    limits: Limits,
    binding: MintBinding,
) -> Result<Minted, PatError> {
    let tenant = tx.tenant();
    let now = micros(sqlx::query_scalar::<_, i64>(NOW_MICROS).fetch_one(tx.conn()).await?);
    let (name, expires_at) = validate(attributes, now, limits.max_lifetime_days).map_err(PatError::Validation)?;
    let owner_row: Option<(String, String)> = sqlx::query_as(LOCK_OWNER)
        .bind(tenant.as_uuid())
        .bind(owner)
        .fetch_optional(tx.conn())
        .await?;
    let Some((status, user_type)) = owner_row else {
        return Err(PatError::UserNotFound(owner));
    };
    if status != "ACTIVE" {
        return Err(PatError::NotActive);
    }
    if user_type == "SERVICE" {
        return Err(PatError::Service);
    }
    let bound: Option<(Uuid, Uuid)> = sqlx::query_as(MINT_BINDING)
        .bind(tenant.as_uuid())
        .bind(owner)
        .bind(match binding {
            MintBinding::Root => None,
            MintBinding::Assignment(id) => Some(id),
        })
        .fetch_optional(tx.conn())
        .await?;
    let (assignment, node) = bound.ok_or(PatError::Assignment)?;
    let live: i64 = sqlx::query_scalar(COUNT_LIVE)
        .bind(tenant.as_uuid())
        .bind(owner)
        .fetch_one(tx.conn())
        .await?;
    if u64::try_from(live).unwrap_or(0) >= limits.max_live {
        return Err(PatError::TooMany(limits.max_live));
    }
    let taken: bool = sqlx::query_scalar(NAME_TAKEN)
        .bind(tenant.as_uuid())
        .bind(owner)
        .bind(&name)
        .fetch_one(tx.conn())
        .await?;
    if taken {
        return Err(name_unique());
    }
    let secret = generate().map_err(PatError::Random)?;
    let hashed = hash(secret.expose());
    let prefix: String = secret.expose().chars().take(LISTED_PREFIX_LEN).collect();
    let id = Uuid::now_v7();
    let created_by = actor_user(actor);
    let inserted = sqlx::query(INSERT)
        .bind(id)
        .bind(tenant.as_uuid())
        .bind(owner)
        .bind(&name)
        .bind(&prefix)
        .bind(hashed.expose().as_slice())
        .bind(expires_at.to_string())
        .bind(created_by)
        .bind(assignment)
        .bind(node)
        .execute(tx.conn())
        .await;
    if let Err(error) = inserted {
        // A concurrent mint of the same name (the partial unique index, C3).
        if constraint(&error) == Some("personal_access_token_live_name") {
            return Err(name_unique());
        }
        return Err(error.into());
    }
    let row = get(tx, owner, id)
        .await?
        .ok_or_else(|| PatError::NotFound(id.to_string()))?;
    let details = PatCreated {
        expires_at: row.expires_at.to_string(),
    };
    let mut event = audit
        .event("pat.created", actor, owner, id, Some(row.name.clone()))
        .details(&details);
    // Kn-dev spec p9/06 R56: the PAT routes bind the root, so an owner minting their own token is
    // placed at the binding it was minted through (the token's own node and assignment).
    if matches!(actor, Actor::User { user_id, .. } if *user_id == owner) {
        event = event.actor(core_metadata::audit::audit_actor(actor).0.at(node, Some(assignment)));
    }
    let event = event.build().map_err(PatError::Audit)?;
    let pending = kn_audit::enqueue(audit.queue, tx, event)
        .await
        .map_err(PatError::Audit)?;
    security("pat.created", id, tenant, owner, actor, None);
    Ok(Minted {
        pending: vec![pending],
        token: row,
        secret,
    })
}

fn name_unique() -> PatError {
    PatError::Validation(vec![FieldError::new(
        "name",
        "unique",
        core_metadata::messages::render("unique", &[]),
    )])
}

fn constraint(error: &sqlx::Error) -> Option<&str> {
    error.as_database_error().and_then(|e| e.constraint())
}

/// A revoked token: what its marker needs.
struct Revoked {
    id: Uuid,
    hash: Secret<[u8; 32]>,
    expires_at_ms: i64,
    now_ms: i64,
}

type RevokedRow = (Uuid, Vec<u8>, i64, i64);

fn revoked(rows: Vec<RevokedRow>) -> Result<Vec<Revoked>, PatError> {
    rows.into_iter()
        .map(|(id, hash, expires_at_ms, now_ms)| {
            let hash: [u8; 32] = hash
                .try_into()
                .map_err(|_| PatError::Db(sqlx::Error::Protocol("a token hash is not 32 bytes".into())))?;
            Ok(Revoked {
                id,
                hash: Secret::new(hash),
                expires_at_ms,
                now_ms,
            })
        })
        .collect()
}

/// What a token's audit event carries beside the action: the source's queue and the request.
#[derive(Clone, Copy, Debug)]
pub struct Audit<'a> {
    /// The audit queue.
    pub queue: &'a AuditQueue,
    /// The request id.
    pub correlation_id: Option<&'a str>,
    /// The request's client.
    pub client: Option<&'a kn_audit::Client>,
}

impl Audit<'_> {
    fn event(&self, name: &str, actor: &Actor, owner: Uuid, token: Uuid, label: Option<String>) -> AuditEventBuilder {
        core_metadata::audit::builder(name, actor, self.correlation_id, self.client)
            .user(Some(owner))
            .target(Some(Target::new("pat", token.to_string(), label)))
    }
}

/// Where a marker is enqueued: the write's own transaction.
pub enum MarkerTx<'c, 't> {
    /// A `TenantTx` (the request paths).
    Tenant(&'c mut kn_db::TenantTx<'t>),
    /// A platform transaction writing into `tenant` (a trusted users write).
    Platform(&'c mut kn_db::PlatformTx<'t>, TenantId),
}

impl MarkerTx<'_, '_> {
    fn tenant(&self) -> TenantId {
        match self {
            Self::Tenant(t) => t.tenant(),
            Self::Platform(_, tenant) => *tenant,
        }
    }

    async fn audited(&mut self, queue: &AuditQueue, event: AuditEvent) -> Result<PendingReceipt, AuditError> {
        match self {
            Self::Tenant(t) => kn_audit::enqueue(queue, t, event).await,
            Self::Platform(p, tenant) => kn_audit::enqueue_for(queue, p, *tenant, event).await,
        }
    }

    /// The revoked token's two markers, with one expiry: `pat.<sha256>` for the edge's PAT cache,
    /// and `pid.<id>`, which ends every delegated token minted from it (kn-dev spec p5/01 C15).
    async fn enqueue(&mut self, outbox: &Outbox, revoked: &Revoked) -> Result<Vec<PendingReceipt>, OutboxError> {
        let messages = [
            kn_revocation::pat_revoked_message(revoked.hash.expose(), revoked.expires_at_ms, revoked.now_ms)?,
            kn_revocation::pat_id_revoked_message(revoked.id, revoked.expires_at_ms, revoked.now_ms)?,
        ];
        let mut pending = Vec::with_capacity(messages.len());
        for message in messages {
            pending.push(match self {
                Self::Tenant(t) => outbox.enqueue(t, message).await?,
                Self::Platform(p, tenant) => outbox.enqueue_platform(p, EventScope::Tenant(*tenant), message).await?,
            });
        }
        Ok(pending)
    }
}

/// Revokes one of `owner`'s tokens that is not revoked, by `id` as sent (a malformed id is
/// [`PatError::NotFound`]), and enqueues its marker in `tx`. Commit with the outbox.
pub async fn revoke(
    tx: &mut MarkerTx<'_, '_>,
    outbox: &Outbox,
    audit: &Audit<'_>,
    owner: Uuid,
    id: &str,
    actor: &Actor,
    reason: RevokeReason,
) -> Result<Vec<PendingReceipt>, PatError> {
    let not_found = || PatError::NotFound(id.to_owned());
    let token_id = Uuid::parse_str(id).map_err(|_| not_found())?;
    let tenant = tx.tenant();
    let query = sqlx::query_as(REVOKE_ONE)
        .bind(tenant.as_uuid())
        .bind(owner)
        .bind(token_id)
        .bind(actor_user(actor));
    let rows: Vec<RevokedRow> = match tx {
        MarkerTx::Tenant(t) => query.fetch_all(t.conn()).await?,
        MarkerTx::Platform(p, _) => query.fetch_all(p.conn()).await?,
    };
    let revoked = revoked(rows)?.into_iter().next().ok_or_else(not_found)?;
    let mut pending = tx.enqueue(outbox, &revoked).await?;
    let event = audit
        .event("pat.revoked", actor, owner, revoked.id, None)
        .details(&PatRevoked {
            reason: reason.as_str().to_owned(),
        })
        .build()
        .map_err(PatError::Audit)?;
    let audited = tx.audited(audit.queue, event).await.map_err(PatError::Audit)?;
    security("pat.revoked", revoked.id, tenant, owner, actor, Some(reason));
    pending.push(audited);
    Ok(pending)
}

/// Revokes every token of `owner` that is not revoked (a user who left `ACTIVE`, R12, C7), a
/// marker and a `pat.revoked` line each.
pub async fn revoke_all(
    tx: &mut MarkerTx<'_, '_>,
    outbox: &Outbox,
    audit: &Audit<'_>,
    owner: Uuid,
    actor: &Actor,
) -> Result<Vec<PendingReceipt>, PatError> {
    let tenant = tx.tenant();
    let query = sqlx::query_as(REVOKE_ALL)
        .bind(tenant.as_uuid())
        .bind(owner)
        .bind(actor_user(actor));
    let rows: Vec<RevokedRow> = match tx {
        MarkerTx::Tenant(t) => query.fetch_all(t.conn()).await?,
        MarkerTx::Platform(p, _) => query.fetch_all(p.conn()).await?,
    };
    let mut pending = Vec::new();
    for token in revoked(rows)? {
        pending.extend(tx.enqueue(outbox, &token).await?);
        let event = audit
            .event("pat.revoked", actor, owner, token.id, None)
            .details(&PatRevoked {
                reason: RevokeReason::UserInactive.as_str().to_owned(),
            })
            .build()
            .map_err(PatError::Audit)?;
        pending.push(tx.audited(audit.queue, event).await.map_err(PatError::Audit)?);
        security(
            "pat.revoked",
            token.id,
            tenant,
            owner,
            actor,
            Some(RevokeReason::UserInactive),
        );
    }
    Ok(pending)
}

/// Revokes every token of `owner` bound to `assignment` that is not revoked (kn-dev spec p9/02
/// R29: the assignment was suspended or removed), a marker and a `pat.revoked` line each, in the
/// assignment write's transaction.
pub async fn revoke_bound(
    tx: &mut MarkerTx<'_, '_>,
    outbox: &Outbox,
    audit: &Audit<'_>,
    owner: Uuid,
    assignment: Uuid,
    actor: &Actor,
    reason: RevokeReason,
) -> Result<Vec<PendingReceipt>, PatError> {
    let tenant = tx.tenant();
    let query = sqlx::query_as(REVOKE_BOUND)
        .bind(tenant.as_uuid())
        .bind(owner)
        .bind(assignment)
        .bind(actor_user(actor));
    let rows: Vec<RevokedRow> = match tx {
        MarkerTx::Tenant(t) => query.fetch_all(t.conn()).await?,
        MarkerTx::Platform(p, _) => query.fetch_all(p.conn()).await?,
    };
    revoked_lines(
        tx,
        outbox,
        audit,
        actor,
        reason,
        rows.into_iter().map(|row| (owner, row)).collect(),
    )
    .await
}

/// Up to `limit` tokens that are not revoked, bound at `node` or a descendant and minted at or
/// before that node's effective cutoff (whole seconds, kn-dev spec p9/02 R30, R34), revoked in
/// `tx` with their markers and `pat.revoked` lines (reason `node-suspended`). Fewer than `limit`
/// revoked means none is left.
pub async fn revoke_under_node(
    tx: &mut TenantTx<'_>,
    outbox: &Outbox,
    audit: &Audit<'_>,
    node: Uuid,
    limit: i64,
    actor: &Actor,
) -> Result<(usize, Vec<PendingReceipt>), PatError> {
    let rows: Vec<(Uuid, Uuid, Vec<u8>, i64, i64)> = sqlx::query_as(REVOKE_UNDER_NODE)
        .bind(tx.tenant().as_uuid())
        .bind(node)
        .bind(limit)
        .fetch_all(tx.conn())
        .await?;
    let count = rows.len();
    let rows = rows
        .into_iter()
        .map(|(owner, id, hash, expires, now)| (owner, (id, hash, expires, now)))
        .collect();
    let mut marker = MarkerTx::Tenant(tx);
    let pending = revoked_lines(&mut marker, outbox, audit, actor, RevokeReason::NodeSuspended, rows).await?;
    Ok((count, pending))
}

/// Kn-dev spec p9/02 R4 (the step `create-root-assignments`): binds the tenant's PATs that have no
/// binding to their users' root assignments, then revokes the live ones still unbound (their
/// users have none; reason `assignment-removed`), a marker and a `pat.revoked` line each. Answers
/// how many were bound, how many revoked and the revocations' receipts. A repeat binds and revokes nothing.
pub async fn bind_to_roots(
    tx: &mut TenantTx<'_>,
    outbox: &Outbox,
    audit: &Audit<'_>,
    actor: &Actor,
) -> Result<(u64, usize, Vec<PendingReceipt>), PatError> {
    let tenant = tx.tenant().as_uuid();
    let bound = sqlx::query(BIND_TO_ROOTS)
        .bind(tenant)
        .execute(tx.conn())
        .await?
        .rows_affected();
    let rows: Vec<(Uuid, Uuid, Vec<u8>, i64, i64)> = sqlx::query_as(REVOKE_UNBOUND)
        .bind(tenant)
        .bind(actor_user(actor))
        .fetch_all(tx.conn())
        .await?;
    let revoked = rows.len();
    let rows = rows
        .into_iter()
        .map(|(owner, id, hash, expires, now)| (owner, (id, hash, expires, now)))
        .collect();
    let mut marker = MarkerTx::Tenant(tx);
    let pending = revoked_lines(&mut marker, outbox, audit, actor, RevokeReason::AssignmentRemoved, rows).await?;
    Ok((bound, revoked, pending))
}

async fn revoked_lines(
    tx: &mut MarkerTx<'_, '_>,
    outbox: &Outbox,
    audit: &Audit<'_>,
    actor: &Actor,
    reason: RevokeReason,
    rows: Vec<(Uuid, RevokedRow)>,
) -> Result<Vec<PendingReceipt>, PatError> {
    let tenant = tx.tenant();
    let mut pending = Vec::new();
    for (owner, row) in rows {
        let Some(token) = revoked(vec![row])?.into_iter().next() else {
            continue;
        };
        pending.extend(tx.enqueue(outbox, &token).await?);
        let event = audit
            .event("pat.revoked", actor, owner, token.id, None)
            .details(&PatRevoked {
                reason: reason.as_str().to_owned(),
            })
            .build()
            .map_err(PatError::Audit)?;
        pending.push(tx.audited(audit.queue, event).await.map_err(PatError::Audit)?);
        security("pat.revoked", token.id, tenant, owner, actor, Some(reason));
    }
    Ok(pending)
}

/// The token whose hash is `hash` and that is not revoked, expired or not (the edge's lookup,
/// in the URL's tenant only: C5).
pub async fn lookup(tx: &mut TenantTx<'_>, hash: &[u8; 32]) -> Result<Option<Lookup>, sqlx::Error> {
    type LookupRow = (Uuid, Uuid, i64, i64, Option<Uuid>, Option<Uuid>);
    let row: Option<LookupRow> = sqlx::query_as(
        "SELECT id, user_id, (extract(epoch FROM expires_at) * 1000000)::bigint, \
         (extract(epoch FROM created_at) * 1000000)::bigint, org_assignment_id, org_node_id \
         FROM personal_access_token WHERE tenant_id = $1 AND token_hash = $2 AND revoked_at IS NULL",
    )
    .bind(tx.tenant().as_uuid())
    .bind(hash.as_slice())
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(|(id, user_id, expires, created, assignment, node)| Lookup {
        id,
        user_id,
        expires_at: micros(expires),
        created_at: micros(created),
        org_assignment_id: assignment,
        org_node_id: node,
    }))
}

/// Stamps `last_used_at` = `LEAST(at, now())` on the tenant's tokens among `hashes` that are not
/// revoked, never moving a stamp back (R14, C11). The number of rows stamped.
pub async fn stamp_last_used(
    tx: &mut TenantTx<'_>,
    at: jiff::Timestamp,
    hashes: &[[u8; 32]],
) -> Result<u64, sqlx::Error> {
    let hashes: Vec<Vec<u8>> = hashes.iter().map(|h| h.to_vec()).collect();
    let done = sqlx::query(
        "UPDATE personal_access_token SET last_used_at = LEAST($2::timestamptz, now()) \
         WHERE tenant_id = $1 AND token_hash = ANY($3) AND revoked_at IS NULL \
         AND (last_used_at IS NULL OR last_used_at < LEAST($2::timestamptz, now()))",
    )
    .bind(tx.tenant().as_uuid())
    .bind(at.to_string())
    .bind(hashes)
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected())
}

/// One `security` line per mint or revoke: the action, the token's id, the tenant, the owner, the
/// actor and, for a revoke, the reason. Never the token, its hash, or an email.
pub fn security(action: &str, token: Uuid, tenant: TenantId, owner: Uuid, actor: &Actor, reason: Option<RevokeReason>) {
    let (actor_tenant, actor_user) = match actor {
        Actor::User { tenant_id, user_id, .. } => (Some(tenant_id.as_uuid()), Some(*user_id)),
        Actor::PlatformAdmin {
            user_id,
            home_tenant_id,
        } => (Some(home_tenant_id.as_uuid()), Some(*user_id)),
        Actor::Guest { tenant_id } => (Some(tenant_id.as_uuid()), None),
        Actor::Platform(_) => (None, None),
    };
    tracing::info!(
        target: "security",
        action,
        token_id = %token,
        tenant_id = %tenant.as_uuid(),
        owner_id = %owner,
        actor_tenant_id = ?actor_tenant,
        actor_user_id = ?actor_user,
        reason = ?reason.map(RevokeReason::as_str),
        "personal access token"
    );
}

/// The `users` stage that revokes every token of a user who leaves `ACTIVE` (R12, C7), in the
/// write's transaction. Bound after the grant-holder stage, so a refused write revokes nothing.
#[derive(Debug)]
pub struct RevokeOnDeactivation;

impl core_metadata::hooks::EffectHook for RevokeOnDeactivation {
    fn after_write<'a>(
        &'a self,
        context: core_metadata::hooks::HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a core_metadata::store::Record>,
        stored: &'a core_metadata::store::Record,
    ) -> futures::future::BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        Box::pin(async move {
            let status = |r: &core_metadata::store::Record| r.get("status").and_then(Value::as_str).map(str::to_owned);
            let Some(previous) = previous else {
                return Ok(Vec::new());
            };
            if status(previous).as_deref() != Some("ACTIVE") || status(stored).as_deref() == Some("ACTIVE") {
                return Ok(Vec::new());
            }
            let user = stored
                .get("id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| WriteError::Internal("a user without an id".into()))?;
            let tenant = tx
                .tenant()
                .ok_or_else(|| WriteError::Internal("users needs a tenant transaction".into()))?;
            let outbox = context.emitter.outbox();
            let mut marker_tx = match tx {
                Tx::Tenant(t) => MarkerTx::Tenant(t),
                Tx::PlatformFor(p, _) | Tx::Platform(p) => MarkerTx::Platform(p, tenant),
            };
            let audit = Audit {
                queue: core_metadata::audit::queue(&context)?,
                correlation_id: context.correlation_id,
                client: context.client,
            };
            revoke_all(&mut marker_tx, outbox, &audit, user, context.actor)
                .await
                .map_err(|e| match e {
                    PatError::Audit(e) => core_metadata::audit::refused(e),
                    PatError::Db(e) => WriteError::from(e),
                    e => WriteError::Internal(e.to_string()),
                })
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    #[test]
    fn token_alphabet_and_length() {
        // spec R1: klt_ plus 40 characters of [A-Za-z0-9]; tokens differ.
        let mut seen = std::collections::HashSet::new();
        let mut counts = [0_u32; 62];
        for _ in 0..2000 {
            let token = generate().unwrap();
            let token = token.expose();
            assert!(is_token_shape(token), "{} characters", token.len());
            for b in token[4..].bytes() {
                let i = ALPHABET.iter().position(|a| *a == b).unwrap();
                counts[i] += 1;
            }
            assert!(seen.insert(token.clone()));
        }
        // 80,000 draws over 62 letters: every letter appears, none wildly more than another.
        let (min, max) = (counts.iter().min().unwrap(), counts.iter().max().unwrap());
        assert!(*min > 1000 && *max < 1600, "{min}..{max}");
        assert!(!is_token_shape("klt_short"));
        assert!(!is_token_shape(&format!("klt_{}-", "a".repeat(39))));
        assert!(!is_token_shape(&format!("xyz_{}", "a".repeat(40))));
    }

    #[test]
    fn hash_is_sha256_of_the_token() {
        assert_eq!(
            kn_revocation::sha256_hex(hash("klt_abc").expose()),
            "c7b7577dab26df90475373876197e76f6db6e02f64bf908e1676e8d1dc90513d"
        );
    }

    fn attrs(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    fn codes(result: Result<(String, jiff::Timestamp), Vec<FieldError>>) -> Vec<(String, String)> {
        result
            .unwrap_err()
            .into_iter()
            .map(|e| (e.field.unwrap_or_default(), e.code.unwrap_or_default()))
            .collect()
    }

    #[test]
    fn field_rules() {
        let now: jiff::Timestamp = "2026-11-03T09:00:00Z".parse().unwrap();
        let ok = validate(
            &attrs(json!({"name": "  a  ", "expiresAt": "2026-11-04T09:00:00+01:00"})),
            now,
            365,
        )
        .unwrap();
        assert_eq!(ok.0, "a");
        assert_eq!(
            codes(validate(&attrs(json!({})), now, 365)),
            [
                ("name".into(), "nullable".into()),
                ("expiresAt".into(), "nullable".into())
            ]
        );
        let at = "2026-11-04T00:00:00Z";
        for (name, code) in [
            (json!("   "), "nullable"),
            (json!("x".repeat(201)), "maxLength"),
            (json!("bell\u{7}"), "pattern"),
            (json!(3), "type"),
        ] {
            assert_eq!(
                codes(validate(&attrs(json!({"name": name, "expiresAt": at})), now, 365)),
                [("name".into(), code.into())]
            );
        }
        assert!(validate(&attrs(json!({"name": "y".repeat(200), "expiresAt": at})), now, 365).is_ok());
        for (expires, code) in [
            (json!("tomorrow"), "type"),
            (json!("2026-11-04T00:00:00"), "type"),
            (json!("2026-11-03T09:00:00Z"), "minValue"),
            (json!("2027-11-04T09:00:00Z"), "maxValue"),
        ] {
            assert_eq!(
                codes(validate(&attrs(json!({"name": "n", "expiresAt": expires})), now, 365)),
                [("expiresAt".into(), code.into())]
            );
        }
        let seven = validate(
            &attrs(json!({"name": "n", "expiresAt": "2026-11-11T09:00:01Z"})),
            now,
            7,
        )
        .unwrap_err();
        assert_eq!(seven[0].message, "Value must be at most 7 days from now");
        // No minimum lifetime (D8).
        assert!(
            validate(
                &attrs(json!({"name": "n", "expiresAt": "2026-11-03T09:00:01Z"})),
                now,
                365
            )
            .is_ok()
        );
    }
}
