//! One admission: the guards, the realm's sequence window, the current policy, the heads, one
//! clock sample after the last lock, and the debit and receipt in one durable commit.
//!
//! Lock order (spec p2/18 security review): authority, context, policy (all in
//! `rate_admission_gate`), realm head, ledger heads by hash, receipt.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::Duration;

use core_settings::layers::TenantScopes;
use kn_db::{Db, PlatformTx, TenantId, TenantScope, TenantTx};
use kn_rate::app_key;
use kn_rate::policy::{APP_PER_MINUTE, GUEST_KEYS, IP_KEYS, NODE_SHARE, TENANT_KEYS, app_per_minute};
use kn_rate::wire::{
    Admission, CONTEXT_LIFETIME_MS, CloseThrough, Context, Decision, DecisionKind, LimitingKey, Realm, Verdict, WINDOW,
};
use kn_rate::{
    Admit, GuestPolicy, IpPolicy, Key, PreauthFacts, Share, TenantPolicy, admit as gcra, guest_request_keys, node_key,
    preauth_keys, tenant_keys,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::FromRow;
use uuid::Uuid;

use super::clock::{SAMPLE, Sample};
use super::{Refusal, Unavailable};

/// The label of every admission `PlatformTx`.
pub const LABEL: &str = "rate-admission";

/// The most live contexts at once (technical closure → resource constants).
pub const MAX_LIVE_CONTEXTS: i64 = 4096;
/// The most contexts ever retained, tombstones included.
pub const MAX_TOMBSTONES: i64 = 1 << 20;

const MAX_SEQUENCE: u64 = (1 << 53) - 1;
const MAX_PATH_BYTES: usize = 4096;
const MAX_TIMEOUT_MS: u64 = 5000;
const MAX_APP_ID_BYTES: usize = 128;

/// The connected apps' own per-minute budgets (kn-dev spec p10/15 R17), read from core's registry
/// in memory, never from the database.
pub trait AppBudgets: Send + Sync {
    /// `tenant`'s app `client_id`'s own `rateLimitPerMinute`; `None` when it has none or is not
    /// known (the setting's default then applies).
    fn rate_limit_per_minute(&self, tenant: Uuid, client_id: &str) -> Option<u32>;
}

/// No registry: every app takes the setting's default.
pub struct NoApps;

impl AppBudgets for NoApps {
    fn rate_limit_per_minute(&self, _tenant: Uuid, _client_id: &str) -> Option<u32> {
        None
    }
}

/// The statements of a realm: the global-IP tables or the tenant tables. A tenant statement names
/// the tenant for its RLS check; the IP twins take the same binds and ignore it.
struct Statements {
    realm_insert: &'static str,
    realm_lock: &'static str,
    realm_update: &'static str,
    receipt_find: &'static str,
    receipt_collect: &'static str,
    receipt_insert: &'static str,
    head_insert: &'static str,
    head_lock: &'static str,
    head_update: &'static str,
}

const IP: Statements = Statements {
    realm_insert: "INSERT INTO rate_ip_realm (id, context_id) SELECT $1, $3 WHERE $2::uuid IS NULL \
                   ON CONFLICT (context_id) DO NOTHING",
    realm_lock: "SELECT closed_through, highest FROM rate_ip_realm WHERE context_id = $1 FOR UPDATE",
    realm_update: "UPDATE rate_ip_realm SET closed_through = $2, highest = $3, updated_at = now() \
                   WHERE context_id = $1",
    receipt_find: "SELECT fingerprint, decision FROM rate_ip_receipt WHERE context_id = $1 AND sequence = $2",
    receipt_collect: "DELETE FROM rate_ip_receipt WHERE context_id = $1 AND sequence <= $2",
    receipt_insert: "INSERT INTO rate_ip_receipt (id, context_id, sequence, fingerprint, decision) \
                     SELECT $1, $3, $4, $5, $6 WHERE $2::uuid IS NULL",
    head_insert: "INSERT INTO rate_ip_head (id, key_hash, key_kind, clock_epoch, last_tick) \
                  SELECT $1, $3, $4, $5, $6 WHERE $2::uuid IS NULL ON CONFLICT (key_hash) DO NOTHING",
    head_lock: "SELECT clock_epoch, tat_ns FROM rate_ip_head WHERE key_hash = $1 FOR UPDATE",
    head_update: "UPDATE rate_ip_head SET clock_epoch = $2, tat_ns = $3, last_tick = $4, updated_at = now() \
                  WHERE key_hash = $1",
};

const TENANT: Statements = Statements {
    realm_insert: "INSERT INTO rate_tenant_realm (id, tenant_id, context_id) VALUES ($1, $2, $3) \
                   ON CONFLICT (tenant_id, context_id) DO NOTHING",
    realm_lock: "SELECT closed_through, highest FROM rate_tenant_realm WHERE context_id = $1 FOR UPDATE",
    realm_update: "UPDATE rate_tenant_realm SET closed_through = $2, highest = $3, updated_at = now() \
                   WHERE context_id = $1",
    receipt_find: "SELECT fingerprint, decision FROM rate_tenant_receipt WHERE context_id = $1 AND sequence = $2",
    receipt_collect: "DELETE FROM rate_tenant_receipt WHERE context_id = $1 AND sequence <= $2",
    receipt_insert: "INSERT INTO rate_tenant_receipt (id, tenant_id, context_id, sequence, fingerprint, decision) \
                     VALUES ($1, $2, $3, $4, $5, $6)",
    head_insert: "INSERT INTO rate_tenant_head (id, tenant_id, key_hash, key_kind, clock_epoch, last_tick) \
                  VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (tenant_id, key_hash) DO NOTHING",
    head_lock: "SELECT clock_epoch, tat_ns FROM rate_tenant_head WHERE key_hash = $1 FOR UPDATE",
    head_update: "UPDATE rate_tenant_head SET clock_epoch = $2, tat_ns = $3, last_tick = $4, updated_at = now() \
                  WHERE key_hash = $1",
};

/// The transaction of one realm: a global-IP bundle is infrastructure under a labelled
/// `PlatformTx`, a tenant bundle runs in the target tenant's `TenantTx` (rule 4).
enum Ledger<'db> {
    Ip(PlatformTx<'db>),
    Tenant(TenantTx<'db>),
}

macro_rules! on {
    ($tx:expr, $query:expr, $run:ident) => {
        match &mut *$tx {
            Ledger::Ip(tx) => $query.$run(tx.conn()).await,
            Ledger::Tenant(tx) => $query.$run(tx.conn()).await,
        }
    };
}

impl<'db> Ledger<'db> {
    async fn begin(db: &'db Db, tenants: &dyn TenantScopes, realm: Realm) -> Result<Self, Refusal> {
        match realm {
            Realm::Ip => Ok(Self::Ip(db.begin_platform(LABEL).await?)),
            Realm::Tenant { tenant_id } => {
                let tenant =
                    TenantId::from_uuid(tenant_id).map_err(|_| Refusal::Invalid("the tenant is not a tenant id"))?;
                let scope = tenants
                    .scope(tenant)
                    .await
                    .map_err(|_| Unavailable::Storage)?
                    .ok_or(Refusal::Invalid("no such tenant"))?;
                Ok(Self::Tenant(
                    db.begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:admission/ledger"))
                        .await?,
                ))
            }
        }
    }

    fn statements(&self) -> &'static Statements {
        match self {
            Self::Ip(_) => &IP,
            Self::Tenant(_) => &TENANT,
        }
    }

    fn tenant(&self) -> Option<Uuid> {
        match self {
            Self::Ip(_) => None,
            Self::Tenant(tx) => Some(tx.tenant().as_uuid()),
        }
    }

    async fn commit(self) -> Result<(), Refusal> {
        match self {
            Self::Ip(tx) => tx.commit().await?,
            Self::Tenant(tx) => tx.commit().await?,
        }
        Ok(())
    }
}

/// What `rate_admission_gate` answers.
#[derive(Clone, Debug, FromRow)]
pub(crate) struct Gate {
    pub authority_state: String,
    pub guest_open: bool,
    pub clock_epoch: Uuid,
    pub domain_id: String,
    pub boot_id: String,
    pub authority_term: i64,
    pub last_tick: i64,
    pub context_state: Option<String>,
    pub context_epoch: Option<Uuid>,
    pub context_expires_tick: Option<i64>,
}

const GATE: &str = "SELECT authority_state, guest_open, clock_epoch, domain_id, boot_id, authority_term, last_tick, \
     context_state, context_epoch, context_expires_tick FROM rate_admission_gate($1, $2)";

impl Gate {
    /// A live context of the current epoch under an active authority, or why not.
    fn open(&self) -> Result<(), Unavailable> {
        if self.authority_state != "ACTIVE" {
            return Err(Unavailable::Recovering);
        }
        if self.context_state.as_deref() != Some("LIVE") || self.context_epoch != Some(self.clock_epoch) {
            return Err(Unavailable::Context);
        }
        Ok(())
    }

    fn tick(&self, sample: &Sample) -> Result<i64, Unavailable> {
        if !sample.continues(&self.domain_id, &self.boot_id, self.authority_term, self.last_tick) {
            return Err(Unavailable::Clock);
        }
        Ok(sample.tick_ns)
    }
}

fn valid_sequences(sequence: u64, closed_through: u64) -> Result<(), Refusal> {
    if sequence == 0 || sequence > MAX_SEQUENCE {
        return Err(Refusal::Invalid("the sequence is out of range"));
    }
    if closed_through >= sequence {
        return Err(Refusal::Invalid("the watermark is not below the sequence"));
    }
    Ok(())
}

fn valid_path(path: &str) -> Result<(), Refusal> {
    if path.len() > MAX_PATH_BYTES || !path.starts_with('/') || path.contains('?') {
        return Err(Refusal::Invalid("the path is not a canonical routing path"));
    }
    Ok(())
}

fn valid(body: &Admission) -> Result<(), Refusal> {
    valid_sequences(body.sequence(), body.closed_through())?;
    if !(1..=MAX_TIMEOUT_MS).contains(&body.timeout_ms()) {
        return Err(Refusal::Invalid("the timeout is out of range"));
    }
    match body {
        Admission::Preauth(body) => {
            valid_path(&body.path)?;
            valid_path(&body.origin_path)?;
            address(&body.client_ip)?;
            if body.login_get && !matches!(body.method.as_str(), "GET" | "HEAD") {
                return Err(Refusal::Invalid("a login page is a GET or HEAD"));
            }
            if body.login_get && body.pat_lookup {
                return Err(Refusal::Invalid("a login page is not a PAT lookup"));
            }
        }
        Admission::Postauth(body) => {
            valid_path(&body.path)?;
            if body
                .app_id
                .as_deref()
                .is_some_and(|app| app.is_empty() || app.len() > MAX_APP_ID_BYTES)
            {
                return Err(Refusal::Invalid("appId is empty or too long"));
            }
        }
        Admission::Guest(body) => valid_path(&body.path)?,
    }
    Ok(())
}

fn address(text: &str) -> Result<IpAddr, Refusal> {
    text.parse()
        .map_err(|_| Refusal::Invalid("clientIp is not an address literal"))
}

/// Binds every shape field but the cumulative watermark, with the context's epoch.
fn fingerprint(body: &Admission, epoch: Uuid) -> Result<String, Refusal> {
    let mut value = serde_json::to_value(body).map_err(|_| Refusal::Invalid("the body is not serializable"))?;
    if let Some(object) = value.as_object_mut() {
        object.remove("closedThrough");
        object.insert("clockEpoch".to_owned(), Value::String(epoch.to_string()));
    }
    let canonical = serde_json::to_vec(&value).map_err(|_| Refusal::Invalid("the body is not serializable"))?;
    Ok(Sha256::digest(canonical)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

async fn settings(tx: &mut Ledger<'_>, keys: &[&str]) -> Result<HashMap<String, Value>, Refusal> {
    let tenant = tx.tenant();
    let names: Vec<String> = keys.iter().map(|key| (*key).to_owned()).collect();
    let rows: Vec<(String, bool, Option<Value>)> = on!(
        tx,
        sqlx::query_as("SELECT key, found, value FROM rate_admission_settings($1, $2)")
            .bind(tenant)
            .bind(&names),
        fetch_all
    )?;
    let mut values = HashMap::new();
    for (key, found, value) in rows {
        if !found {
            return Err(Unavailable::Stale.into());
        }
        // A `null` default is stored as SQL NULL.
        values.insert(key, value.unwrap_or(Value::Null));
    }
    Ok(values)
}

/// The keys of this bundle under the current policy. A revision other than the caller's, a policy
/// that is not finite here, or a set with no key answers stale: Edge's view has not caught up.
async fn current_keys(tx: &mut Ledger<'_>, apps: &dyn AppBudgets, body: &Admission) -> Result<Vec<Key>, Refusal> {
    let stale = |_| Refusal::Unavailable(Unavailable::Stale);
    let (revision, keys) = match body {
        Admission::Preauth(body) => {
            let values = settings(tx, &IP_KEYS).await?;
            let [rules, exempt, login, pat, burst] = IP_KEYS.map(|key| values.get(key));
            let (Some(rules), Some(exempt), Some(login), Some(pat), Some(burst)) = (rules, exempt, login, pat, burst)
            else {
                return Err(Unavailable::Stale.into());
            };
            let policy = IpPolicy::read(rules, exempt, login, pat, burst).map_err(stale)?;
            let facts = PreauthFacts {
                method: &body.method,
                surface: body.surface,
                path: &body.path,
                origin_path: &body.origin_path,
                client: address(&body.client_ip)?,
                login_get: body.login_get,
                pat_lookup: body.pat_lookup,
                url_client: body.url_client,
            };
            (policy.revision(), preauth_keys(&policy, &facts))
        }
        Admission::Postauth(body) => {
            let values = settings(tx, &TENANT_KEYS).await?;
            let [per_day, share, burst] = TENANT_KEYS.map(|key| values.get(key));
            let (Some(per_day), Some(share), Some(burst)) = (per_day, share, burst) else {
                return Err(Unavailable::Stale.into());
            };
            let policy = TenantPolicy::read(body.tenant_id, per_day, share, burst).map_err(stale)?;
            // Kn-dev spec p10/15 R17: an `app` token's own budget. Read here and never in the
            // edge's revision, as the node key is; the setting is the switch, the registry the
            // app's own number.
            let app = match &body.app_id {
                Some(client) => {
                    let values = settings(tx, &[APP_PER_MINUTE]).await?;
                    let default = values.get(APP_PER_MINUTE).ok_or(Unavailable::Stale)?;
                    let default = app_per_minute(APP_PER_MINUTE, default).map_err(stale)?;
                    default.map(|default| {
                        let own = apps.rate_limit_per_minute(body.tenant_id, client);
                        app_key(client, own.map_or(default, u64::from), policy.burst_seconds)
                    })
                }
                None => None,
            };
            // A tenant with no finite daily budget still admits an app's budget, and only it.
            if !policy.is_finite() && app.is_none() {
                return Err(Unavailable::Stale.into());
            }
            let mut keys = tenant_keys(&policy, body.user_id);
            // Kn-dev spec p9/11 R21: the node key, read here and never in the edge's revision.
            if let Some(node) = body.org_node_id {
                keys.extend(node_keys(tx, &policy, node).await?);
            }
            keys.extend(app);
            (policy.revision(), keys)
        }
        Admission::Guest(body) => {
            let values = settings(tx, &GUEST_KEYS).await?;
            let [calls, records, burst] = GUEST_KEYS.map(|key| values.get(key));
            let (Some(calls), Some(records), Some(burst)) = (calls, records, burst) else {
                return Err(Unavailable::Stale.into());
            };
            let policy = GuestPolicy::read(body.tenant_id, calls, records, burst).map_err(stale)?;
            if !policy.is_open() {
                return Err(Unavailable::Stale.into());
            }
            (
                policy.revision(),
                guest_request_keys(&policy, &body.method, body.surface, &body.path),
            )
        }
    };
    if revision != body.policy_revision() || keys.is_empty() {
        return Err(Unavailable::Stale.into());
    }
    Ok(keys)
}

/// The node share of a request bound at a node, as the stored `org-node` values of
/// `rate.node-share` on its path, nearest first, each with the node that holds it.
/// Only the first matters (kn-dev spec p9/11 R20): its `null` means the subtree has no share, a
/// number is the share; an empty path is no node key. A value outside the schema is unknown, and
/// unknown is never unlimited: the caller answers stale.
pub(crate) fn nearest_share(path: &[(Uuid, Value)]) -> Result<Option<(Uuid, Share)>, kn_rate::PolicyError> {
    match path.first() {
        None | Some((_, Value::Null)) => Ok(None),
        Some((node, value)) => Ok(Some((*node, Share::parse_of(NODE_SHARE, value)?))),
    }
}

/// The node key of a postauth bundle bound at `node` (kn-dev spec p9/11 R20, R21): the closure's
/// ancestors-or-self of `node` that hold a value, nearest first, read in the admission
/// transaction. The root holds no `org-node` value (spec p9/08 R2), so a root binding forms none.
/// `setting_value` writes of a rate key take the tenant's policy guard, which the gate holds
/// shared, so the read is the policy the debit runs under.
async fn node_keys(tx: &mut Ledger<'_>, policy: &TenantPolicy, node: Uuid) -> Result<Option<Key>, Refusal> {
    let Some(tenant) = tx.tenant() else {
        return Ok(None);
    };
    if node == tenant {
        return Ok(None);
    }
    let path: Vec<(Uuid, Option<Value>)> = on!(
        tx,
        sqlx::query_as(
            "SELECT c.ancestor_id, v.value FROM org_node_closure c \
               JOIN setting_value v ON v.tenant_id = c.tenant_id AND v.scope = 'org-node' \
                AND v.org_node_id = c.ancestor_id AND v.key = $3 \
              WHERE c.tenant_id = $1 AND c.descendant_id = $2 \
              ORDER BY c.depth LIMIT 1",
        )
        .bind(tenant)
        .bind(node)
        .bind(NODE_SHARE),
        fetch_all
    )?;
    let path: Vec<(Uuid, Value)> = path
        .into_iter()
        .map(|(node, value)| (node, value.unwrap_or(Value::Null)))
        .collect();
    let share = nearest_share(&path).map_err(|_| Unavailable::Stale)?;
    Ok(share.and_then(|(holder, share)| node_key(policy, holder, share)))
}

/// One bundle, whole, within the caller's deadline: a call past it answers `503` and whatever
/// committed stays spent.
pub async fn admit(db: &Db, tenants: &dyn TenantScopes, body: &Admission) -> Result<Decision, Refusal> {
    admit_with(db, tenants, &NoApps, body).await
}

/// [`admit`], with the connected apps' own budgets (kn-dev spec p10/15 R17).
pub async fn admit_with(
    db: &Db,
    tenants: &dyn TenantScopes,
    apps: &dyn AppBudgets,
    body: &Admission,
) -> Result<Decision, Refusal> {
    valid(body)?;
    let deadline = Duration::from_millis(body.timeout_ms());
    tokio::time::timeout(deadline, admit_within(db, tenants, apps, body))
        .await
        .map_err(|_| Unavailable::Storage)?
}

async fn admit_within(
    db: &Db,
    tenants: &dyn TenantScopes,
    apps: &dyn AppBudgets,
    body: &Admission,
) -> Result<Decision, Refusal> {
    let mut ledger = Ledger::begin(db, tenants, body.realm()).await?;
    let tx = &mut ledger;
    let sql = tx.statements();
    let tenant = tx.tenant();
    let context = body.context_id();

    let gate: Option<Gate> = on!(tx, sqlx::query_as(GATE).bind(context).bind(tenant), fetch_optional)?;
    let gate = gate.ok_or(Unavailable::NoAuthority)?;
    gate.open()?;
    if matches!(body, Admission::Guest(_)) && !gate.guest_open {
        return Err(Unavailable::Recovering.into());
    }

    let started = on!(
        tx,
        sqlx::query(sql.realm_insert)
            .bind(Uuid::now_v7())
            .bind(tenant)
            .bind(context),
        execute
    )?
    .rows_affected();
    if started > 0 {
        take(tx, RECEIPT_SLOTS, &[realm_stripe(context, tenant)], WINDOW_SLOTS).await?;
    }
    let (closed, highest): (i64, i64) = on!(tx, sqlx::query_as(sql.realm_lock).bind(context), fetch_one)?;
    let sequence = i64::try_from(body.sequence()).map_err(|_| Refusal::Invalid("the sequence is out of range"))?;
    let watermark =
        i64::try_from(body.closed_through()).map_err(|_| Refusal::Invalid("the watermark is out of range"))?;
    if sequence <= closed {
        return Err(Refusal::Invalid("the sequence is closed"));
    }
    let window = i64::try_from(WINDOW).map_err(|_| Unavailable::Overflow)?;
    let closed_now = closed.max(watermark);
    if sequence > closed_now.saturating_add(window) {
        return Err(Unavailable::Window.into());
    }
    on!(
        tx,
        sqlx::query(sql.realm_update)
            .bind(context)
            .bind(closed_now)
            .bind(highest.max(sequence)),
        execute
    )?;
    if closed_now > closed {
        on!(
            tx,
            sqlx::query(sql.receipt_collect).bind(context).bind(closed_now),
            execute
        )?;
    }

    let print = fingerprint(body, gate.clock_epoch)?;
    let receipt: Option<(String, Value)> = on!(
        tx,
        sqlx::query_as(sql.receipt_find).bind(context).bind(sequence),
        fetch_optional
    )?;
    if let Some((stored, decision)) = receipt {
        if stored != print {
            return Err(Refusal::Invalid("the sequence has another fingerprint"));
        }
        let decision: Decision = serde_json::from_value(decision).map_err(|_| Unavailable::Storage)?;
        ledger.commit().await?;
        return Ok(decision);
    }

    let mut keys = current_keys(tx, apps, body).await?;
    keys.sort_by(|a, b| a.hash.cmp(&b.hash));
    let heads = lock_heads(tx, &gate, &keys).await?;

    let sample: Sample = on!(tx, sqlx::query_as(SAMPLE), fetch_one).map_err(|_| Unavailable::Clock)?;
    let tick = gate.tick(&sample)?;
    if gate.context_expires_tick.is_none_or(|expires| tick >= expires) {
        return Err(Unavailable::Context.into());
    }

    let evaluated = evaluate(&keys, current_tats(&gate, &heads), tick)?;
    let decision = decision(body, &evaluated);
    debit(tx, &gate, &evaluated, tick).await?;
    let stored = serde_json::to_value(&decision).map_err(|_| Unavailable::Storage)?;
    on!(
        tx,
        sqlx::query(sql.receipt_insert)
            .bind(Uuid::now_v7())
            .bind(tenant)
            .bind(context)
            .bind(sequence)
            .bind(print)
            .bind(stored),
        execute
    )?;
    ledger.commit().await?;
    Ok(decision)
}

/// Creates and locks the head of every key, in hash order (the lock order above).
async fn lock_heads(tx: &mut Ledger<'_>, gate: &Gate, keys: &[Key]) -> Result<Vec<(Uuid, Option<i64>)>, Refusal> {
    let sql = tx.statements();
    let tenant = tx.tenant();
    let mut heads = Vec::with_capacity(keys.len());
    let mut fresh = Vec::new();
    for key in keys {
        let inserted = on!(
            tx,
            sqlx::query(sql.head_insert)
                .bind(Uuid::now_v7())
                .bind(tenant)
                .bind(&key.hash)
                .bind(key.kind.as_str())
                .bind(gate.clock_epoch)
                .bind(gate.last_tick),
            execute
        )?
        .rows_affected();
        if inserted > 0 {
            fresh.push(key.hash.clone());
        }
        let head: (Uuid, Option<i64>) = on!(tx, sqlx::query_as(sql.head_lock).bind(&key.hash), fetch_one)?;
        heads.push(head);
    }
    // After every head lock, stripe by stripe: a full cap rolls the new heads back with the rest.
    take(tx, HEADS, &fresh, 1).await?;
    Ok(heads)
}

/// The `rate_capacity` kind of ledger heads.
pub const HEADS: &str = "heads";
/// The `rate_capacity` kind of receipt slots.
pub const RECEIPT_SLOTS: &str = "receipt-slots";
/// The receipt slots a realm takes when it starts: its whole sequence window, as migration 0125
/// counts it (`window_slots_are_the_window`).
pub const WINDOW_SLOTS: i64 = 4096;

/// The stripe key of a realm, as migration 0125 counts it.
pub(crate) fn realm_stripe(context: Uuid, tenant: Option<Uuid>) -> String {
    match tenant {
        Some(tenant) => format!("{context}:{tenant}"),
        None => format!("{context}:ip"),
    }
}

/// Takes `each` of `kind`'s cap for every stripe key, or answers `503 capacity`. The caller's
/// transaction then rolls back whatever it inserted.
async fn take(tx: &mut Ledger<'_>, kind: &str, stripe_keys: &[String], each: i64) -> Result<(), Refusal> {
    if stripe_keys.is_empty() {
        return Ok(());
    }
    let taken: bool = on!(
        tx,
        sqlx::query_scalar("SELECT rate_capacity_take($1, $2, $3)")
            .bind(kind)
            .bind(stripe_keys)
            .bind(each),
        fetch_one
    )?;
    if taken {
        Ok(())
    } else {
        tracing::warn!(kind, "rate admission capacity full");
        Err(Unavailable::Capacity.into())
    }
}

/// A head of an older epoch was discharged by a finished recovery: its debt is proved cleared
/// and it adopts full burst here, once. Guest heads reach this only once guests reopened.
fn current_tats<'h>(gate: &'h Gate, heads: &'h [(Uuid, Option<i64>)]) -> impl Iterator<Item = Option<i64>> + 'h {
    heads
        .iter()
        .map(|(epoch, tat)| if *epoch == gate.clock_epoch { *tat } else { None })
}

/// Writes an allowed bundle's debits; a denied one changes nothing.
async fn debit(tx: &mut Ledger<'_>, gate: &Gate, evaluated: &Outcome, tick: i64) -> Result<(), Refusal> {
    let sql = tx.statements();
    if let Outcome::Allow { debits, .. } = evaluated {
        for (key, tat) in debits {
            on!(
                tx,
                sqlx::query(sql.head_update)
                    .bind(key)
                    .bind(gate.clock_epoch)
                    .bind(*tat)
                    .bind(tick),
                execute
            )?;
        }
    }
    Ok(())
}

/// What one flow tool call took from its tenant's admission (kn-dev spec p3/06 D5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spend {
    /// The tenant's budget is unlimited: no head was read or written.
    Unlimited,
    /// One unit was taken from every key of the actor's bundle.
    Spent,
    /// A key is empty for `retry_ms` more; nothing was taken.
    Exhausted {
        /// When every key would pass again, in milliseconds from the sample.
        retry_ms: u64,
    },
    /// A key's budget is zero; nothing was taken.
    Zero,
}

/// One unit of `tenant`'s admission, spent as `user` with no HTTP request in between: a flow's
/// record tool call (kn-dev spec p3/06 D5). One admitted request can start a run of many calls,
/// so each call takes its own unit, from the bundle a request of `user` would spend.
///
/// It is [`admit`]'s tenant path without the edge's context, sequence and receipt, which only
/// make an edge's replay answer once: the gate's guards, the policy read under them, the heads in
/// hash order, one clock sample after the last lock, and the debit, in the tenant's own short
/// `TenantTx`, committed before the step's transaction opens. A repeated attempt spends again, as
/// a client's retried request does. Bounded by the authority's own deadline.
///
/// `node` is the run's node (kn-dev spec p9/11 R21): its share's node key joins the bundle, as on
/// the edge's request.
pub async fn spend(db: &Db, tenant: &TenantScope, user: Uuid, node: Option<Uuid>) -> Result<Spend, Refusal> {
    let deadline = Duration::from_millis(MAX_TIMEOUT_MS);
    tokio::time::timeout(deadline, spend_within(db, tenant, user, node))
        .await
        .map_err(|_| Unavailable::Storage)?
}

async fn spend_within(db: &Db, scope: &TenantScope, user: Uuid, node: Option<Uuid>) -> Result<Spend, Refusal> {
    let mut ledger = Ledger::Tenant(
        db.begin_tenant(scope, kn_db::NodeBinding::root("kn-core:admission/ledger"))
            .await?,
    );
    let tx = &mut ledger;
    let tenant = scope.id().as_uuid();
    // No edge context: the nil id matches no row, as for `create_context`.
    let gate: Option<Gate> = on!(
        tx,
        sqlx::query_as(GATE).bind(Uuid::nil()).bind(Some(tenant)),
        fetch_optional
    )?;
    let values = settings(tx, &TENANT_KEYS).await?;
    let [per_day, share, burst] = TENANT_KEYS.map(|key| values.get(key));
    let (Some(per_day), Some(share), Some(burst)) = (per_day, share, burst) else {
        return Err(Unavailable::Stale.into());
    };
    let policy = TenantPolicy::read(tenant, per_day, share, burst).map_err(|_| Unavailable::Stale)?;
    if !policy.is_finite() {
        ledger.commit().await?;
        return Ok(Spend::Unlimited);
    }
    let gate = gate.ok_or(Unavailable::NoAuthority)?;
    if gate.authority_state != "ACTIVE" {
        return Err(Unavailable::Recovering.into());
    }
    let mut keys = tenant_keys(&policy, user);
    if let Some(node) = node {
        keys.extend(node_keys(tx, &policy, node).await?);
    }
    keys.sort_by(|a, b| a.hash.cmp(&b.hash));
    let heads = lock_heads(tx, &gate, &keys).await?;
    let sample: Sample = on!(tx, sqlx::query_as(SAMPLE), fetch_one).map_err(|_| Unavailable::Clock)?;
    let tick = gate.tick(&sample)?;
    let evaluated = evaluate(&keys, current_tats(&gate, &heads), tick)?;
    debit(tx, &gate, &evaluated, tick).await?;
    ledger.commit().await?;
    Ok(match evaluated {
        Outcome::Allow { .. } => Spend::Spent,
        Outcome::Deny { retry_ms, .. } => Spend::Exhausted { retry_ms },
        Outcome::Zero { .. } => Spend::Zero,
    })
}

/// The result of evaluating every key before changing any.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Allow {
        debits: Vec<(String, i64)>,
        burst: u64,
        remaining: u64,
    },
    Deny {
        key: LimitingKey,
        burst: u64,
        retry_ms: u64,
    },
    Zero {
        key: LimitingKey,
    },
}

/// All-or-nothing over the bundle. A budget of zero outranks a wait, and among waits the longest
/// is reported: it is the first time every key would pass.
pub(crate) fn evaluate(
    keys: &[Key],
    tats: impl Iterator<Item = Option<i64>>,
    tick: i64,
) -> Result<Outcome, Unavailable> {
    let mut debits = Vec::with_capacity(keys.len());
    let mut tightest: Option<(u64, u64)> = None;
    let mut denied: Option<Outcome> = None;
    let mut longest = 0;
    for (key, tat) in keys.iter().zip(tats) {
        match gcra(tat, tick, key.rate) {
            Admit::Overflow => return Err(Unavailable::Overflow),
            Admit::Zero => return Ok(Outcome::Zero { key: key.kind.into() }),
            Admit::Deny { retry_ns } => {
                if denied.is_none() || retry_ns > longest {
                    longest = retry_ns;
                    denied = Some(Outcome::Deny {
                        key: key.kind.into(),
                        burst: key.rate.burst,
                        retry_ms: retry_ns.div_ceil(1_000_000),
                    });
                }
            }
            Admit::Allow { tat, remaining } => {
                debits.push((key.hash.clone(), tat));
                if tightest.is_none_or(|(_, least)| remaining < least) {
                    tightest = Some((key.rate.burst, remaining));
                }
            }
        }
    }
    if let Some(denied) = denied {
        return Ok(denied);
    }
    let (burst, remaining) = tightest.ok_or(Unavailable::Stale)?;
    Ok(Outcome::Allow {
        debits,
        burst,
        remaining,
    })
}

fn decision(body: &Admission, outcome: &Outcome) -> Decision {
    let (verdict, limiting_key, burst, remaining, retry_after_ms) = match outcome {
        Outcome::Allow { burst, remaining, .. } => {
            (Verdict::Allow, LimitingKey::None, Some(*burst), Some(*remaining), None)
        }
        Outcome::Deny { key, burst, retry_ms } => (Verdict::Deny, *key, Some(*burst), Some(0), Some(*retry_ms)),
        Outcome::Zero { key } => (Verdict::Deny, *key, Some(0), Some(0), None),
    };
    Decision {
        kind: DecisionKind::Kind,
        context_id: body.context_id(),
        sequence: body.sequence(),
        policy_revision: body.policy_revision().to_owned(),
        decision: verdict,
        limiting_key,
        burst,
        remaining,
        retry_after_ms,
        phase: body.phase(),
        realm: body.realm(),
    }
}

/// A context's end, `CONTEXT_LIFETIME_MS` from `tick`.
fn expiry(tick: i64) -> Result<i64, Unavailable> {
    let lifetime = i64::try_from(CONTEXT_LIFETIME_MS).map_err(|_| Unavailable::Overflow)?;
    tick.checked_add(lifetime.saturating_mul(1_000_000))
        .ok_or(Unavailable::Overflow)
}

/// The generation of the internal credential a call came through: a SHA-256 of a fixed label and
/// the credential, so the ledger never holds the credential (spec p2/18 → Ledger capacity).
pub fn credential_generation(credential: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(b"kn-rate-admission-credential-generation\0");
    digest.update(credential.as_bytes());
    digest.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Admits `generation` to create contexts. A retired one is refused. A new one becomes current and
/// retires the one before it, for good: no create through the old credential commits after this,
/// which is the fence that lets the recovery pass reclaim that credential's tombstones.
async fn admit_generation(tx: &mut PlatformTx<'_>, generation: &str) -> Result<(), Refusal> {
    let known: Vec<(String, String)> =
        sqlx::query_as("SELECT generation, state FROM rate_credential_generation ORDER BY id FOR UPDATE")
            .fetch_all(tx.conn())
            .await?;
    match known.iter().find(|(known, _)| known == generation) {
        Some((_, state)) if state == "RETIRED" => Err(Unavailable::Credential.into()),
        Some(_) => Ok(()),
        None => {
            let retired = sqlx::query(
                "UPDATE rate_credential_generation SET state = 'RETIRED', updated_at = now() WHERE state = 'CURRENT'",
            )
            .execute(tx.conn())
            .await?
            .rows_affected();
            sqlx::query("INSERT INTO rate_credential_generation (id, generation, state) VALUES ($1, $2, 'CURRENT')")
                .bind(Uuid::now_v7())
                .bind(generation)
                .execute(tx.conn())
                .await?;
            if retired > 0 {
                tracing::info!(target: "security", "rate admission: a new internal credential retired the previous one");
            }
            Ok(())
        }
    }
}

/// Creates the incarnation's context, or returns the one a lost reply left. A fenced or expired
/// one proves the incarnation over: the caller mints a new one. `generation` is
/// [`credential_generation`] of the credential the call came through.
pub async fn create_context(db: &Db, incarnation: Uuid, generation: &str) -> Result<Context, Refusal> {
    let mut tx = db.begin_platform(LABEL).await?;
    let gate: Option<Gate> = sqlx::query_as(GATE)
        .bind(Uuid::nil())
        .bind(None::<Uuid>)
        .fetch_optional(tx.conn())
        .await?;
    let gate = gate.ok_or(Unavailable::NoAuthority)?;
    if gate.authority_state != "ACTIVE" {
        return Err(Unavailable::Recovering.into());
    }
    let sample: Sample = sqlx::query_as(SAMPLE)
        .fetch_one(tx.conn())
        .await
        .map_err(|_| Unavailable::Clock)?;
    let tick = gate.tick(&sample)?;
    admit_generation(&mut tx, generation).await?;
    let existing: Option<(Uuid, Uuid, String, i64)> =
        sqlx::query_as("SELECT id, clock_epoch, state, expires_tick FROM rate_context WHERE incarnation_id = $1")
            .bind(incarnation)
            .fetch_optional(tx.conn())
            .await?;
    if let Some((id, epoch, state, expires)) = existing {
        if state != "LIVE" || epoch != gate.clock_epoch || tick >= expires {
            return Err(Unavailable::Fenced.into());
        }
        tx.commit().await?;
        return Ok(Context::new(id, epoch));
    }
    let (live, all): (i64, i64) =
        sqlx::query_as("SELECT count(*) FILTER (WHERE state = 'LIVE'), count(*) FROM rate_context")
            .fetch_one(tx.conn())
            .await?;
    if live >= MAX_LIVE_CONTEXTS || all >= MAX_TOMBSTONES {
        return Err(Unavailable::Capacity.into());
    }
    let id = Uuid::now_v7();
    let inserted = sqlx::query(
        "INSERT INTO rate_context (id, incarnation_id, clock_epoch, state, expires_tick, credential_generation) \
         VALUES ($1, $2, $3, 'LIVE', $4, $5) ON CONFLICT (incarnation_id) DO NOTHING",
    )
    .bind(id)
    .bind(incarnation)
    .bind(gate.clock_epoch)
    .bind(expiry(tick)?)
    .bind(generation)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if inserted == 0 {
        return Err(Unavailable::Context.into());
    }
    tx.commit().await?;
    Ok(Context::new(id, gate.clock_epoch))
}

/// Extends a live context in place.
pub async fn renew_context(db: &Db, context: Uuid) -> Result<Context, Refusal> {
    let mut tx = db.begin_platform(LABEL).await?;
    let gate: Option<Gate> = sqlx::query_as(GATE)
        .bind(context)
        .bind(None::<Uuid>)
        .fetch_optional(tx.conn())
        .await?;
    let gate = gate.ok_or(Unavailable::NoAuthority)?;
    gate.open()?;
    let sample: Sample = sqlx::query_as(SAMPLE)
        .fetch_one(tx.conn())
        .await
        .map_err(|_| Unavailable::Clock)?;
    let tick = gate.tick(&sample)?;
    if gate.context_expires_tick.is_none_or(|expires| tick >= expires) {
        return Err(Unavailable::Context.into());
    }
    sqlx::query("UPDATE rate_context SET expires_tick = $2, updated_at = now() WHERE id = $1")
        .bind(context)
        .bind(expiry(tick)?)
        .execute(tx.conn())
        .await?;
    tx.commit().await?;
    Ok(Context::new(context, gate.clock_epoch))
}

/// Raises a realm's watermark and collects its receipts. It never creates a realm and refunds
/// nothing; a stale close changes nothing.
pub async fn close_through(db: &Db, tenants: &dyn TenantScopes, body: &CloseThrough) -> Result<(), Refusal> {
    let mut ledger = Ledger::begin(db, tenants, body.realm).await?;
    let tx = &mut ledger;
    let sql = tx.statements();
    let tenant = tx.tenant();
    let context = body.context_id;
    let gate: Option<Gate> = on!(tx, sqlx::query_as(GATE).bind(context).bind(tenant), fetch_optional)?;
    gate.ok_or(Unavailable::NoAuthority)?.open()?;
    let found: Option<(i64, i64)> = on!(tx, sqlx::query_as(sql.realm_lock).bind(context), fetch_optional)?;
    let watermark =
        i64::try_from(body.closed_through).map_err(|_| Refusal::Invalid("the watermark is out of range"))?;
    let Some((closed, highest)) = found else {
        return if watermark == 0 {
            Ok(())
        } else {
            Err(Refusal::Invalid("the realm has no such sequence"))
        };
    };
    if watermark > highest {
        return Err(Refusal::Invalid("the realm has no such sequence"));
    }
    if watermark > closed {
        on!(
            tx,
            sqlx::query(sql.realm_update)
                .bind(context)
                .bind(watermark)
                .bind(highest),
            execute
        )?;
        on!(
            tx,
            sqlx::query(sql.receipt_collect).bind(context).bind(watermark),
            execute
        )?;
    }
    ledger.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::{Value, json};
    use uuid::Uuid;

    use super::nearest_share;

    #[test]
    fn window_slots_are_the_window() {
        assert_eq!(u64::try_from(super::WINDOW_SLOTS).ok(), Some(super::WINDOW));
    }

    /// Kn-dev spec p9/11 R20: the nearest node with a value holds the share; a farther one does
    /// not also apply (shares do not nest, §5 Q3).
    #[test]
    fn nearest_share_wins() {
        let (customer, reseller) = (Uuid::now_v7(), Uuid::now_v7());
        let path = [(customer, json!(0.1)), (reseller, json!(0.3))];
        let (holder, share) = nearest_share(&path).unwrap().unwrap();
        assert_eq!(holder, customer);
        assert_eq!((share.numerator, share.denominator), (1, 10));
    }

    /// R20: a `null` at the nearest node means the subtree has no share, whatever is above it.
    #[test]
    fn null_share_stops_the_walk() {
        let path = [(Uuid::now_v7(), Value::Null), (Uuid::now_v7(), json!(0.3))];
        assert_eq!(nearest_share(&path).unwrap(), None);
    }

    /// R20: no value on the path forms no node key; a value outside the schema is unknown.
    #[test]
    fn no_value_no_key() {
        assert_eq!(nearest_share(&[]).unwrap(), None);
        assert!(nearest_share(&[(Uuid::now_v7(), json!(1.5))]).is_err());
    }
}
