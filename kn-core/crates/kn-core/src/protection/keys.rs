//! The key hierarchy's rows (spec p10/18 R1-R5, R22-R30): the one module that names `data_key`,
//! `platform_data_key` and `data_key_action` (R2; the scan test `only_this_module_names_the_key_tables`).
//! [`DbDirectory`] is the [`DekDirectory`] core-protection's cache fills from; the functions
//! below it are the actions: rotate, revoke, restore, destroy and the KEK re-wrap.
//!
//! A tenant's rows are read and written in that tenant's `TenantTx` bound to its root node (a
//! labelled `NodeBinding::root`, listed in the scan test), the platform's in a `PlatformTx`.
//! Nothing here logs or returns a key, a wrapped value or a context.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use core_protection::cache::CacheSettings;
use core_protection::directory::Created;
use core_protection::{
    DekDirectory, DekId, DekRecord, DekState, KeyError, KeyProvider, LocalProvider, Owner, ProviderError, WrapContext,
};
use core_tenancy::registry;
use kn_config::Secret;
use kn_db::{Db, NodeBinding, PlatformTx, TenantId, TenantScope, TenantTx};
use kn_settings::Settings;
use sqlx::Row as _;
use uuid::Uuid;

/// The platform transaction's label for the tenant scope lookup.
const SCOPE_TX: &str = "kn-core:protection/keys-scope";
/// The platform transaction's label for the platform's key rows.
const PLATFORM_TX: &str = "kn-core:protection/keys";
/// The tenant transactions' root-node label (spec p9/03 R38).
pub const TENANT_TX: &str = "kn-core:protection/keys";

/// `protection.kek-ref` (R4): the KEK new DEKs are wrapped under.
pub const KEK_REF: &str = "protection.kek-ref";
/// `protection.dek.max-age-days`.
pub const MAX_AGE_DAYS: &str = "protection.dek.max-age-days";
/// `protection.dek.max-seals`.
pub const MAX_SEALS: &str = "protection.dek.max-seals";
/// `protection.destroy.min-revoked-days`.
pub const MIN_REVOKED_DAYS: &str = "protection.destroy.min-revoked-days";

/// A key row's tenant or platform transaction.
pub(crate) enum Tx<'a> {
    /// A tenant's, bound to its root node.
    Tenant(TenantTx<'a>, Uuid),
    /// The platform's.
    Platform(PlatformTx<'a>),
}

macro_rules! run {
    ($tx:expr, $query:expr, $method:ident) => {{
        let query = $query;
        match $tx {
            Tx::Tenant(tx, _) => query.$method(tx.conn()).await,
            Tx::Platform(tx) => query.$method(tx.conn()).await,
        }
    }};
}

/// A statement over the owner's table as one `'static` string, built at compile time for both
/// tables (`TABLE`, the filter on `$1` `FILTER` and the column list `COLS` stand in for the
/// parts that differ): no dynamic SQL (kn-dev spec p1/02 C6).
macro_rules! stmt {
    ($tx:expr; $($t:tt)*) => {
        match $tx {
            Tx::Tenant(..) => stmt!(@go "data_key" "tenant_id = $1" [] $($t)*),
            Tx::Platform(_) => stmt!(@go "platform_data_key" "$1::uuid IS NULL" [] $($t)*),
        }
    };
    (@go $tb:literal $fl:literal [$($a:literal),*]) => { concat!($($a),*) };
    (@go $tb:literal $fl:literal [$($a:literal),*] TABLE $($r:tt)*) => { stmt!(@go $tb $fl [$($a,)* $tb] $($r)*) };
    (@go $tb:literal $fl:literal [$($a:literal),*] FILTER $($r:tt)*) => { stmt!(@go $tb $fl [$($a,)* $fl] $($r)*) };
    (@go $tb:literal $fl:literal [$($a:literal),*] COLS $($r:tt)*) => {
        stmt!(@go $tb $fl [$($a,)* "id, purpose, state, provider, kek_ref, wrapped"] $($r)*)
    };
    (@go $tb:literal $fl:literal [$($a:literal),*] $l:literal $($r:tt)*) => { stmt!(@go $tb $fl [$($a,)* $l] $($r)*) };
}

impl Tx<'_> {
    fn tenant(&self) -> Option<Uuid> {
        match self {
            Tx::Tenant(_, tenant) => Some(*tenant),
            Tx::Platform(_) => None,
        }
    }

    pub(crate) async fn commit(self) -> Result<(), KeyError> {
        match self {
            Tx::Tenant(tx, _) => tx.commit().await.map_err(db)?,
            Tx::Platform(tx) => tx.commit().await.map_err(db)?,
        }
        Ok(())
    }

    async fn rollback(self) {
        match self {
            Tx::Tenant(tx, _) => drop(tx.rollback().await),
            Tx::Platform(tx) => drop(tx.rollback().await),
        }
    }
}

fn db(error: impl std::fmt::Display) -> KeyError {
    // The store being unreachable is the provider-side `Unavailable` to every caller: serve
    // cached, then degrade (R10). The text names nothing sensitive.
    tracing::warn!(error = %error, "the key directory's store failed");
    KeyError::Unavailable
}

fn record(owner: Owner, row: &sqlx::postgres::PgRow) -> Result<DekRecord, KeyError> {
    let state: String = row.try_get("state").map_err(db)?;
    Ok(DekRecord {
        id: DekId(row.try_get("id").map_err(db)?),
        owner,
        purpose: row.try_get("purpose").map_err(db)?,
        state: DekState::parse(&state).ok_or(KeyError::Invalid)?,
        provider: row.try_get("provider").map_err(db)?,
        kek_ref: row.try_get("kek_ref").map_err(db)?,
        wrapped: row.try_get("wrapped").map_err(db)?,
    })
}

/// The directory over the database.
pub struct DbDirectory {
    db: Db,
    settings: Option<Settings>,
    local: LocalProvider,
    /// `KN_KEY_PROVIDER`: the provider new keys are generated by.
    generator: Arc<dyn KeyProvider>,
    /// The `kms` provider, when configured: it unwraps `kms` rows whatever generates new keys.
    kms: Option<Arc<dyn KeyProvider>>,
    scopes: Mutex<HashMap<Uuid, TenantScope>>,
    emitter: std::sync::OnceLock<core_outbox::Emitter>,
    owners: Mutex<HashMap<DekId, Owner>>,
}

impl DbDirectory {
    /// A directory over `db`. `generator` makes new keys (`local` or `kms`); `kms` unwraps rows
    /// the `kms` provider wrapped.
    pub fn new(
        db: Db,
        settings: Option<Settings>,
        local: LocalProvider,
        generator: Arc<dyn KeyProvider>,
        kms: Option<Arc<dyn KeyProvider>>,
    ) -> Self {
        Self {
            db,
            settings,
            local,
            generator,
            kms,
            scopes: Mutex::new(HashMap::new()),
            emitter: std::sync::OnceLock::new(),
            owners: Mutex::new(HashMap::new()),
        }
    }

    /// The emitter the state changes enqueue their `kn.inval.data-key` broadcast with (R19), once.
    pub fn set_emitter(&self, emitter: core_outbox::Emitter) {
        let _ = self.emitter.set(emitter);
    }

    /// Commits `tx`, with R19's broadcast of `owner` in it when an emitter is set: the event is
    /// enqueued in the same transaction as the state change (rule 8), and so are the audit
    /// entries of `notes` (R34, spec p2/11 C4): an action and its audit commit or roll back
    /// together. Only a tenant's keys are audited (the entries are tenant scope).
    async fn finish(&self, tx: Tx<'_>, owner: Owner, notes: Vec<Note>) -> Result<(), KeyError> {
        let Some(emitter) = self.emitter.get() else {
            return tx.commit().await;
        };
        let context = kn_nats::EventContext {
            correlation_id: None,
            user_id: None,
            org_node: None,
        };
        let event = super::background::inval(owner).map_err(|_| KeyError::Invalid)?;
        match tx {
            Tx::Tenant(mut tenant, _) => {
                let mut pending = vec![emitter.emit(&mut tenant, &context, event).await.map_err(db)?];
                if let Some(queue) = emitter.audit() {
                    let acting = ACTING.try_with(Clone::clone).unwrap_or_default();
                    for note in notes {
                        let entry = note.entry(&acting).map_err(db)?;
                        pending.push(kn_audit::enqueue(queue, &mut tenant, entry).await.map_err(db)?);
                    }
                }
                emitter.outbox().commit(tenant, pending).await.map_err(db)?;
            }
            Tx::Platform(mut platform) => {
                let pending = emitter
                    .emit_platform(&mut platform, kn_outbox::EventScope::Platform, &context, event)
                    .await
                    .map_err(db)?;
                emitter
                    .outbox()
                    .commit_platform(platform, vec![pending])
                    .await
                    .map_err(db)?;
            }
        }
        Ok(())
    }

    /// The database.
    pub fn db(&self) -> &Db {
        &self.db
    }

    /// The platform setting `key` as a number; `default` (the seeded one) in a tool that loads no
    /// settings.
    fn number(&self, key: &str, default: u64) -> u64 {
        self.settings
            .as_ref()
            .map_or(default, |s| s.platform().u64_or(key, default))
    }

    /// `protection.dek.count-flush-seconds`.
    pub fn flush_seconds(&self) -> u64 {
        self.number("protection.dek.count-flush-seconds", 30)
    }

    fn timeout(&self) -> Duration {
        Duration::from_millis(self.number("kms.timeout-ms", 2000))
    }

    fn kek_ref(&self) -> String {
        self.settings.as_ref().map_or_else(
            || "default".to_owned(),
            |s| s.platform().get_or(KEK_REF, "default".to_owned()),
        )
    }

    fn provider(&self, name: &str) -> Result<&dyn KeyProvider, KeyError> {
        match name {
            "local" => Ok(&self.local),
            "kms" => self.kms.as_deref().ok_or(KeyError::Unavailable),
            _ => Err(KeyError::Invalid),
        }
    }

    fn remember(&self, record: &DekRecord) {
        self.owners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(record.id, record.owner);
    }

    async fn scope(&self, tenant: Uuid) -> Result<TenantScope, KeyError> {
        if let Some(scope) = self.scopes.lock().unwrap_or_else(PoisonError::into_inner).get(&tenant) {
            return Ok(scope.clone());
        }
        let id = TenantId::from_uuid(tenant).map_err(db)?;
        let mut tx = self.db.begin_platform(SCOPE_TX).await.map_err(db)?;
        let found = registry::read_one(&mut tx, id).await.map_err(db)?;
        tx.commit().await.map_err(db)?;
        let scope = found.ok_or(KeyError::Unknown)?.scope();
        self.scopes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(tenant, scope.clone());
        Ok(scope)
    }

    /// A transaction on `owner`'s rows.
    pub(crate) async fn begin(&self, owner: Owner) -> Result<Tx<'_>, KeyError> {
        match owner {
            Owner::Tenant(tenant) => {
                let scope = self.scope(tenant).await?;
                let tx = self
                    .db
                    .begin_tenant(&scope, NodeBinding::root(TENANT_TX))
                    .await
                    .map_err(db)?;
                Ok(Tx::Tenant(tx, tenant))
            }
            Owner::Platform => Ok(Tx::Platform(self.db.begin_platform(PLATFORM_TX).await.map_err(db)?)),
        }
    }

    /// Every row of `owner` (any state), newest first.
    pub async fn rows(&self, owner: Owner) -> Result<Vec<DekRecord>, KeyError> {
        let mut tx = self.begin(owner).await?;
        let sql = stmt!(&tx; "SELECT " COLS " FROM " TABLE " WHERE " FILTER " ORDER BY created_at DESC, id DESC");
        let rows = run!(&mut tx, sqlx::query(sql).bind(tx_tenant(&tx)), fetch_all);
        tx.rollback().await;
        let rows = rows.map_err(db)?;
        let out = rows
            .iter()
            .map(|row| record(owner, row))
            .collect::<Result<Vec<_>, _>>()?;
        out.iter().for_each(|row| self.remember(row));
        Ok(out)
    }

    /// Adds `counts` to the rows' `seal_count` (R23): best effort, one transaction per owner.
    pub async fn flush_seal_counts(&self, counts: Vec<(DekId, u64)>) {
        let mut by_owner: HashMap<Owner, Vec<(DekId, u64)>> = HashMap::new();
        {
            let owners = self.owners.lock().unwrap_or_else(PoisonError::into_inner);
            for (id, n) in counts {
                if let Some(owner) = owners.get(&id) {
                    by_owner.entry(*owner).or_default().push((id, n));
                }
            }
        }
        for (owner, counts) in by_owner {
            let Ok(mut tx) = self.begin(owner).await else { continue };
            let sql = stmt!(&tx; "UPDATE " TABLE " SET seal_count = seal_count + $2 WHERE id = $3 AND " FILTER);
            for (id, n) in counts {
                let query = sqlx::query(sql)
                    .bind(tx_tenant(&tx))
                    .bind(i64::try_from(n).unwrap_or(i64::MAX))
                    .bind(id.0);
                if run!(&mut tx, query, execute).is_err() {
                    break;
                }
            }
            let _ = tx.commit().await;
        }
    }
}

fn tx_tenant(tx: &Tx<'_>) -> Option<Uuid> {
    tx.tenant()
}

#[async_trait]
impl DekDirectory for DbDirectory {
    async fn settings(&self) -> CacheSettings {
        let defaults = CacheSettings::default();
        CacheSettings {
            max_entries: usize::try_from(self.number("protection.dek-cache.max-entries", defaults.max_entries as u64))
                .unwrap_or(defaults.max_entries)
                .max(1),
            ttl: Duration::from_secs(self.number("protection.dek-cache.ttl-seconds", defaults.ttl.as_secs())),
            stale: Duration::from_secs(self.number("protection.dek-cache.stale-seconds", defaults.stale.as_secs())),
        }
    }

    async fn find(&self, owner: Owner, id: DekId) -> Result<Option<DekRecord>, KeyError> {
        let mut tx = self.begin(owner).await?;
        let sql = stmt!(&tx; "SELECT " COLS " FROM " TABLE " WHERE id = $2 AND " FILTER);
        let row = run!(
            &mut tx,
            sqlx::query(sql).bind(tx_tenant(&tx)).bind(id.0),
            fetch_optional
        );
        tx.rollback().await;
        let found = row.map_err(db)?.map(|row| record(owner, &row)).transpose()?;
        found.iter().for_each(|row| self.remember(row));
        Ok(found)
    }

    async fn active(&self, owner: Owner, purpose: &str) -> Result<Option<DekRecord>, KeyError> {
        let mut tx = self.begin(owner).await?;
        let sql = stmt!(&tx; "SELECT " COLS " FROM " TABLE " WHERE purpose = $2 AND " FILTER);
        let rows = run!(&mut tx, sqlx::query(sql).bind(tx_tenant(&tx)).bind(purpose), fetch_all);
        tx.rollback().await;
        let rows = rows.map_err(db)?;
        let rows = rows
            .iter()
            .map(|row| record(owner, row))
            .collect::<Result<Vec<_>, _>>()?;
        verdict(rows).inspect(|found| found.iter().for_each(|row| self.remember(row)))
    }

    async fn openable(&self, owner: Owner) -> Result<Vec<DekRecord>, KeyError> {
        Ok(self
            .rows(owner)
            .await?
            .into_iter()
            .filter(|row| row.state.opens())
            .collect())
    }

    async fn create(&self, owner: Owner, purpose: &str) -> Result<Created, KeyError> {
        // R5: generate outside any transaction (a KMS call must not hold a lock), insert under
        // the advisory lock; a creator that loses discards its key.
        let id = DekId::new();
        let kek_ref = self.kek_ref();
        let context = WrapContext {
            owner,
            purpose: purpose.to_owned(),
            dek: id,
        };
        let generated = self
            .generator
            .generate(&kek_ref, &context, self.timeout())
            .await
            .map_err(KeyError::of_provider)?;
        let mut tx = self.begin(owner).await?;
        let lock = format!("{}:{purpose}", owner.context());
        let locked = run!(
            &mut tx,
            sqlx::query("SELECT pg_advisory_xact_lock(hashtext('data-key'), hashtext($1))").bind(lock),
            execute
        );
        if let Err(error) = locked {
            tx.rollback().await;
            return Err(db(error));
        }
        let existing = stmt!(&tx; "SELECT " COLS " FROM " TABLE " WHERE purpose = $2 AND " FILTER);
        let rows = run!(
            &mut tx,
            sqlx::query(existing).bind(tx_tenant(&tx)).bind(purpose),
            fetch_all
        );
        let rows = match rows {
            Ok(rows) => rows,
            Err(error) => {
                tx.rollback().await;
                return Err(db(error));
            }
        };
        let rows = rows
            .iter()
            .map(|row| record(owner, row))
            .collect::<Result<Vec<_>, _>>()?;
        match verdict(rows) {
            Ok(Some(winner)) => {
                tx.rollback().await;
                self.remember(&winner);
                return Ok(Created {
                    record: winner,
                    key: None,
                });
            }
            Ok(None) => {}
            Err(error) => {
                tx.rollback().await;
                return Err(error);
            }
        }
        let insert = match owner {
            Owner::Tenant(_) => {
                "INSERT INTO data_key (id, tenant_id, purpose, state, provider, kek_ref, wrapped, activated_at) \
                 VALUES ($2, $1, $3, 'ACTIVE', $4, $5, $6, now())"
            }
            Owner::Platform => {
                "INSERT INTO platform_data_key (id, purpose, state, provider, kek_ref, wrapped, activated_at) \
                 SELECT $2, $3, 'ACTIVE', $4, $5, $6, now() WHERE $1::uuid IS NULL"
            }
        };
        let query = sqlx::query(insert)
            .bind(tx_tenant(&tx))
            .bind(id.0)
            .bind(purpose)
            .bind(self.generator.name())
            .bind(&kek_ref)
            .bind(&generated.wrapped);
        if let Err(error) = run!(&mut tx, query, execute) {
            tx.rollback().await;
            return Err(db(error));
        }
        let note = Note::Created {
            purpose: purpose.to_owned(),
            id,
            provider: self.generator.name().to_owned(),
            kek_ref: kek_ref.clone(),
        };
        // A tenant's key is announced and audited; the platform's is created at startup, before the
        // outbox is loaded, and needs neither.
        match owner {
            Owner::Tenant(_) => self.finish(tx, owner, vec![note]).await?,
            Owner::Platform => tx.commit().await?,
        }
        let created = DekRecord {
            id,
            owner,
            purpose: purpose.to_owned(),
            state: DekState::Active,
            provider: self.generator.name().to_owned(),
            kek_ref,
            wrapped: generated.wrapped,
        };
        self.remember(&created);
        Ok(Created {
            record: created,
            key: Some(generated.plaintext),
        })
    }

    async fn unwrap(&self, record: &DekRecord) -> Result<Secret<[u8; 32]>, KeyError> {
        self.provider(&record.provider)?
            .unwrap(&record.kek_ref, &record.wrapped, &record.context(), self.timeout())
            .await
            .map_err(KeyError::of_provider)
    }
}

/// What a set of rows of one owner and purpose says (R10): the `ACTIVE` row; none at all
/// (`Ok(None)`); or revoked or destroyed.
fn verdict(rows: Vec<DekRecord>) -> Result<Option<DekRecord>, KeyError> {
    if let Some(active) = rows.iter().find(|row| row.state == DekState::Active) {
        return Ok(Some(active.clone()));
    }
    if rows.iter().any(|row| row.state == DekState::Revoked) {
        return Err(KeyError::Revoked);
    }
    if rows.iter().any(|row| row.state == DekState::Destroyed) && !rows.iter().any(|row| row.state.opens()) {
        return Err(KeyError::Destroyed);
    }
    Ok(None)
}

/// Why an action was refused (R26-R30).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ActionError {
    /// A key outside the state the action needs.
    #[error("the key is in the wrong state: {0}")]
    State(&'static str),
    /// `DATA_KEY_IN_USE` (R26): a value is still sealed under the key.
    #[error("DATA_KEY_IN_USE")]
    InUse,
    /// `CONFIRMATION_MISMATCH` (R30).
    #[error("CONFIRMATION_MISMATCH")]
    ConfirmationMismatch,
    /// `DATA_KEY_DESTROYED` (R29).
    #[error("DATA_KEY_DESTROYED")]
    Destroyed,
    /// The destroy minimum has not passed (R30).
    #[error("the keys were revoked less than {0} days ago")]
    TooSoon(u64),
    /// `KEY_PROVIDER_REFUSES` (R29): the provider does not release the KEK.
    #[error("KEY_PROVIDER_REFUSES")]
    ProviderRefuses,
    /// The provider or the store did not answer.
    #[error("the key service did not answer")]
    Unavailable,
}

impl From<KeyError> for ActionError {
    fn from(error: KeyError) -> Self {
        match error {
            KeyError::Destroyed => Self::Destroyed,
            _ => Self::Unavailable,
        }
    }
}

impl DbDirectory {
    /// R22: a new `ACTIVE` DEK of `owner` and `purpose`, the previous one `DECRYPT_ONLY`, in one
    /// transaction. The key is generated first, outside it. Returns the new id.
    pub async fn rotate(&self, owner: Owner, purpose: &str) -> Result<DekId, ActionError> {
        let id = DekId::new();
        let kek_ref = self.kek_ref();
        let context = WrapContext {
            owner,
            purpose: purpose.to_owned(),
            dek: id,
        };
        let generated = self
            .generator
            .generate(&kek_ref, &context, self.timeout())
            .await
            .map_err(|_| ActionError::Unavailable)?;
        let mut tx = self.begin(owner).await?;
        let lock = format!("{}:{purpose}", owner.context());
        run!(
            &mut tx,
            sqlx::query("SELECT pg_advisory_xact_lock(hashtext('data-key'), hashtext($1))").bind(lock),
            execute
        )
        .map_err(db)?;
        let states = stmt!(&tx; "SELECT state FROM " TABLE " WHERE purpose = $2 AND " FILTER);
        let rows = run!(
            &mut tx,
            sqlx::query(states).bind(tx_tenant(&tx)).bind(purpose),
            fetch_all
        )
        .map_err(db)?;
        let states: Vec<String> = rows.iter().filter_map(|row| row.try_get("state").ok()).collect();
        if states.iter().any(|s| s == "REVOKED") {
            tx.rollback().await;
            return Err(ActionError::State("revoked"));
        }
        if !states.is_empty() && states.iter().all(|s| s == "DESTROYED") {
            tx.rollback().await;
            return Err(ActionError::Destroyed);
        }
        let retire = stmt!(&tx; "UPDATE " TABLE " SET state = 'DECRYPT_ONLY', retired_at = now() \
             WHERE purpose = $2 AND state = 'ACTIVE' AND " FILTER " RETURNING id");
        let retired = run!(
            &mut tx,
            sqlx::query(retire).bind(tx_tenant(&tx)).bind(purpose),
            fetch_all
        )
        .map_err(db)?;
        let previous = retired.first().and_then(|row| row.try_get::<Uuid, _>("id").ok());
        let insert = match owner {
            Owner::Tenant(_) => {
                "INSERT INTO data_key (id, tenant_id, purpose, state, provider, kek_ref, wrapped, activated_at) \
                 VALUES ($2, $1, $3, 'ACTIVE', $4, $5, $6, now())"
            }
            Owner::Platform => {
                "INSERT INTO platform_data_key (id, purpose, state, provider, kek_ref, wrapped, activated_at) \
                 SELECT $2, $3, 'ACTIVE', $4, $5, $6, now() WHERE $1::uuid IS NULL"
            }
        };
        let query = sqlx::query(insert)
            .bind(tx_tenant(&tx))
            .bind(id.0)
            .bind(purpose)
            .bind(self.generator.name())
            .bind(&kek_ref)
            .bind(&generated.wrapped);
        run!(&mut tx, query, execute).map_err(db)?;
        self.finish(
            tx,
            owner,
            vec![Note::Rotated {
                purpose: purpose.to_owned(),
                from: previous,
                to: id,
            }],
        )
        .await?;
        Ok(id)
    }

    /// R27: every `ACTIVE` or `DECRYPT_ONLY` key of `owner` becomes `REVOKED` (remembering which),
    /// and `destroy_after` is set. Returns the ids revoked.
    pub async fn revoke(&self, owner: Owner) -> Result<Vec<DekId>, ActionError> {
        self.revoke_purpose(owner, None).await
    }

    /// [`Self::revoke`] for one `purpose` (R27), or every purpose when `None`.
    pub async fn revoke_purpose(&self, owner: Owner, purpose: Option<&str>) -> Result<Vec<DekId>, ActionError> {
        let min_days = i32::try_from(self.number(MIN_REVOKED_DAYS, 7)).unwrap_or(i32::MAX);
        let mut tx = self.begin(owner).await?;
        let sql = stmt!(&tx; "UPDATE " TABLE " SET revoked_from = state, state = 'REVOKED', revoked_at = now(), \
             destroy_after = now() + make_interval(days => $3::int) \
             WHERE state IN ('ACTIVE', 'DECRYPT_ONLY') AND ($2::text IS NULL OR purpose = $2) AND " FILTER " RETURNING id");
        let rows = run!(
            &mut tx,
            sqlx::query(sql).bind(tx_tenant(&tx)).bind(purpose).bind(min_days),
            fetch_all
        )
        .map_err(db)?;
        let ids: Vec<DekId> = rows
            .iter()
            .filter_map(|row| row.try_get::<Uuid, _>("id").ok().map(DekId))
            .collect();
        let notes = vec![Note::Revoked {
            purpose: purpose.map(str::to_owned),
            ids: ids.clone(),
        }];
        self.finish(tx, owner, notes).await?;
        Ok(ids)
    }

    /// R29: every `REVOKED` key back to the state it was revoked from, after the provider says
    /// the KEK is usable (`check`, run by the caller through [`Self::check_provider`]).
    pub async fn restore(&self, owner: Owner) -> Result<Vec<DekId>, ActionError> {
        self.restore_purpose(owner, None).await
    }

    /// [`Self::restore`] for one `purpose`, or every purpose when `None`.
    pub async fn restore_purpose(&self, owner: Owner, purpose: Option<&str>) -> Result<Vec<DekId>, ActionError> {
        let mut tx = self.begin(owner).await?;
        let sql = stmt!(&tx; "UPDATE " TABLE " SET state = revoked_from, revoked_from = NULL, revoked_at = NULL, destroy_after = NULL \
             WHERE state = 'REVOKED' AND revoked_from IS NOT NULL AND ($2::text IS NULL OR purpose = $2) AND " FILTER " RETURNING id");
        let rows = run!(&mut tx, sqlx::query(sql).bind(tx_tenant(&tx)).bind(purpose), fetch_all).map_err(db)?;
        let ids: Vec<DekId> = rows
            .iter()
            .filter_map(|row| row.try_get::<Uuid, _>("id").ok().map(DekId))
            .collect();
        let notes = vec![Note::Restored {
            purpose: purpose.map(str::to_owned),
            ids: ids.clone(),
        }];
        self.finish(tx, owner, notes).await?;
        Ok(ids)
    }

    /// The provider's verdict on every KEK `owner`'s `REVOKED` rows name (R29): `Ok` when all are
    /// usable.
    pub async fn check_provider(&self, owner: Owner) -> Result<(), ActionError> {
        let revoked: Vec<DekRecord> = self
            .rows(owner)
            .await?
            .into_iter()
            .filter(|row| row.state == DekState::Revoked)
            .collect();
        let mut seen = Vec::new();
        for row in &revoked {
            let key = (row.provider.clone(), row.kek_ref.clone());
            if seen.contains(&key) {
                continue;
            }
            let check = self
                .provider(&row.provider)
                .map_err(|_| ActionError::Unavailable)?
                .check(&row.kek_ref, self.timeout())
                .await;
            match check {
                Ok(check) if check.usable => seen.push(key),
                Ok(_) | Err(ProviderError::Denied | ProviderError::NotFound) => {
                    return Err(ActionError::ProviderRefuses);
                }
                Err(_) => return Err(ActionError::Unavailable),
            }
        }
        Ok(())
    }

    /// R30: destroys `REVOKED` keys: the wrapped bytes are emptied and the state is `DESTROYED`.
    /// Refused unless the keys have been revoked at least `protection.destroy.min-revoked-days`
    /// and `confirm` equals exactly the ids of the keys to destroy, and (R26) unless
    /// `in_use(id)` is false for each (a value is still sealed under it).
    pub async fn destroy(&self, owner: Owner, confirm: &[DekId], in_use: &[DekId]) -> Result<Vec<DekId>, ActionError> {
        let min_days = self.number(MIN_REVOKED_DAYS, 7);
        let mut tx = self.begin(owner).await?;
        let select = stmt!(&tx; "SELECT id, (revoked_at <= now() - make_interval(days => $2::int)) AS old_enough FROM " TABLE " \
             WHERE state = 'REVOKED' AND " FILTER " ORDER BY id");
        let rows = run!(
            &mut tx,
            sqlx::query(select)
                .bind(tx_tenant(&tx))
                .bind(i32::try_from(min_days).unwrap_or(i32::MAX)),
            fetch_all
        )
        .map_err(db)?;
        let mut revoked: Vec<(DekId, bool)> = rows
            .iter()
            .filter_map(|row| {
                Some((
                    DekId(row.try_get::<Uuid, _>("id").ok()?),
                    row.try_get("old_enough").ok()?,
                ))
            })
            .collect();
        revoked.sort();
        let mut confirm = confirm.to_vec();
        confirm.sort();
        confirm.dedup();
        let named: Vec<DekId> = revoked.iter().map(|(id, _)| *id).collect();
        if named.is_empty() {
            tx.rollback().await;
            return Err(ActionError::State("no revoked key"));
        }
        if confirm != named {
            tx.rollback().await;
            return Err(ActionError::ConfirmationMismatch);
        }
        if revoked.iter().any(|(_, old)| !old) {
            tx.rollback().await;
            return Err(ActionError::TooSoon(min_days));
        }
        if named.iter().any(|id| in_use.contains(id)) {
            tx.rollback().await;
            return Err(ActionError::InUse);
        }
        let update = stmt!(&tx; "UPDATE " TABLE " SET state = 'DESTROYED', wrapped = '\\x'::bytea, destroyed_at = now() \
             WHERE state = 'REVOKED' AND " FILTER);
        run!(&mut tx, sqlx::query(update).bind(tx_tenant(&tx)), execute).map_err(db)?;
        self.finish(tx, owner, vec![Note::Destroyed { ids: named.clone() }])
            .await?;
        Ok(named)
    }

    /// R25: every row off the configured KEK, re-wrapped under `protection.kek-ref` through the
    /// provider (`rewrap`, so the plaintext never leaves it) one row at a time, each in its own
    /// transaction. Returns the rows changed. A `REVOKED` row is skipped (it is not opened).
    pub async fn rewrap_keys(&self, owner: Owner) -> Result<u32, ActionError> {
        let target = self.kek_ref();
        let mut changed = 0;
        for row in self.rows(owner).await? {
            let on_current = row.kek_ref == target
                && (row.provider != "local"
                    || LocalProvider::master_of(&row.wrapped) == Some(self.local.current_master()));
            if !row.state.opens() || (on_current && row.provider == self.generator.name()) {
                continue;
            }
            // A row never moves between providers here: only within the one that wrapped it.
            if row.provider != self.generator.name() {
                continue;
            }
            let moved = self
                .provider(&row.provider)
                .map_err(|_| ActionError::Unavailable)?
                .rewrap(&row.kek_ref, &target, &row.wrapped, &row.context(), self.timeout())
                .await
                .map_err(|e| match e {
                    ProviderError::Denied | ProviderError::NotFound => ActionError::ProviderRefuses,
                    _ => ActionError::Unavailable,
                })?;
            let mut tx = self.begin(owner).await?;
            let sql = stmt!(&tx; "UPDATE " TABLE " SET wrapped = $3, kek_ref = $4 WHERE id = $2 AND kek_ref = $5 AND " FILTER);
            let query = sqlx::query(sql)
                .bind(tx_tenant(&tx))
                .bind(row.id.0)
                .bind(&moved)
                .bind(&target)
                .bind(&row.kek_ref);
            let done = run!(&mut tx, query, execute).map_err(db)?;
            tx.commit().await?;
            changed += u32::try_from(done.rows_affected()).unwrap_or(0);
        }
        if changed > 0 && matches!(owner, Owner::Tenant(_)) {
            // R34: one event per run and tenant, counts only.
            let tx = self.begin(owner).await?;
            let note = Note::Rewrapped {
                keys: changed,
                kek_ref: target,
            };
            self.finish(tx, owner, vec![note]).await?;
        }
        Ok(changed)
    }

    /// The DEKs due for rotation (R22): `ACTIVE` rows older than `protection.dek.max-age-days` or
    /// sealed more than `protection.dek.max-seals` times. Pairs of purpose and the key's age check.
    pub async fn rotation_due(&self, owner: Owner) -> Result<Vec<String>, ActionError> {
        let max_age = self.number(MAX_AGE_DAYS, 365);
        let max_seals = self.number(MAX_SEALS, 1 << 30);
        let mut tx = self.begin(owner).await?;
        let sql = stmt!(&tx; "SELECT purpose FROM " TABLE " WHERE state = 'ACTIVE' AND " FILTER " AND \
             ((activated_at <= now() - make_interval(days => $2::int)) OR seal_count >= $3)");
        let rows = run!(
            &mut tx,
            sqlx::query(sql)
                .bind(tx_tenant(&tx))
                .bind(i32::try_from(max_age).unwrap_or(i32::MAX))
                .bind(i64::try_from(max_seals).unwrap_or(i64::MAX)),
            fetch_all
        )
        .map_err(db)?;
        tx.rollback().await;
        Ok(rows.iter().filter_map(|row| row.try_get("purpose").ok()).collect())
    }

    /// Appends the actions log row of `action` (R28) in its own transaction, and returns it.
    #[allow(clippy::too_many_arguments)]
    pub async fn log_action(
        &self,
        tenant: Uuid,
        action: &str,
        purpose: Option<&str>,
        status: &str,
        error_code: Option<&str>,
        keys_changed: u32,
        actor: Option<Uuid>,
        detail: Option<&str>,
    ) -> Result<ActionRow, KeyError> {
        let mut tx = self.begin(Owner::Tenant(tenant)).await?;
        let query = sqlx::query(
            "INSERT INTO data_key_action (id, tenant_id, action, purpose, status, error_code, keys_changed, actor_id, detail) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id, tenant_id, action, purpose, status, error_code, \
             detail, keys_changed, actor_id, (EXTRACT(EPOCH FROM created_at) * 1000000)::bigint AS at",
        )
        .bind(Uuid::now_v7())
        .bind(tenant)
        .bind(action)
        .bind(purpose)
        .bind(status)
        .bind(error_code)
        .bind(i32::try_from(keys_changed).unwrap_or(i32::MAX))
        .bind(actor)
        .bind(detail);
        let row = run!(&mut tx, query, fetch_one).map_err(db)?;
        let logged = action_row(&row)?;
        tx.commit().await?;
        Ok(logged)
    }

    /// The tenant's actions log (R28), newest first.
    pub async fn actions(&self, tenant: Uuid) -> Result<Vec<ActionRow>, KeyError> {
        let mut tx = self.begin(Owner::Tenant(tenant)).await?;
        let query = sqlx::query(
            "SELECT id, tenant_id, action, purpose, status, error_code, detail, keys_changed, actor_id, \
             (EXTRACT(EPOCH FROM created_at) * 1000000)::bigint AS at \
             FROM data_key_action WHERE tenant_id = $1 ORDER BY created_at DESC, id DESC",
        )
        .bind(tenant);
        let rows = run!(&mut tx, query, fetch_all);
        tx.rollback().await;
        rows.map_err(db)?.iter().map(action_row).collect()
    }

    /// A tenant's keys as the admin API lists them (R32): every state, newest first, with the
    /// dates and the seal count and never a key byte.
    pub async fn views(&self, tenant: Uuid) -> Result<Vec<KeyView>, KeyError> {
        let mut tx = self.begin(Owner::Tenant(tenant)).await?;
        let query = sqlx::query(
            "SELECT id, purpose, state, provider, kek_ref, seal_count, \
             (EXTRACT(EPOCH FROM created_at) * 1000000)::bigint AS created, \
             (EXTRACT(EPOCH FROM activated_at) * 1000000)::bigint AS activated, \
             (EXTRACT(EPOCH FROM revoked_at) * 1000000)::bigint AS revoked, \
             (EXTRACT(EPOCH FROM destroy_after) * 1000000)::bigint AS destroy_after \
             FROM data_key WHERE tenant_id = $1 ORDER BY created_at DESC, id DESC",
        )
        .bind(tenant);
        let rows = run!(&mut tx, query, fetch_all);
        tx.rollback().await;
        rows.map_err(db)?
            .iter()
            .map(|row| {
                let micros = |name: &str| row.try_get::<Option<i64>, _>(name).map_err(db);
                Ok(KeyView {
                    id: DekId(row.try_get("id").map_err(db)?),
                    purpose: row.try_get("purpose").map_err(db)?,
                    state: row.try_get("state").map_err(db)?,
                    provider: row.try_get("provider").map_err(db)?,
                    kek_ref: row.try_get("kek_ref").map_err(db)?,
                    seal_count: row.try_get("seal_count").map_err(db)?,
                    created_at: micros("created")?,
                    activated_at: micros("activated")?,
                    revoked_at: micros("revoked")?,
                    destroy_after: micros("destroy_after")?,
                })
            })
            .collect()
    }

    /// R14: in `kms` mode, warns once when keys still wrapped by the `local` provider exist (a
    /// tenant's or the platform's, any state but `DESTROYED`): the ring is still needed for them.
    /// Counts only; it names no tenant, key or value. A store that does not answer says nothing.
    pub async fn warn_local_wrapped(&self) {
        if self.generator.name() != "kms" {
            return;
        }
        let mut count: i64 = 0;
        if let Ok(mut tx) = self.begin(Owner::Platform).await {
            let query = sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM platform_data_key WHERE provider = 'local' AND state <> 'DESTROYED'",
            );
            if let Ok(n) = run!(&mut tx, query, fetch_one) {
                count += n;
            }
            tx.rollback().await;
        }
        let tenants = {
            let Ok(mut tx) = self.db.begin_platform(SCOPE_TX).await else {
                return;
            };
            let all = registry::read_all(&mut tx).await.unwrap_or_default();
            drop(tx.rollback().await);
            all
        };
        for tenant in tenants {
            let Ok(mut tx) = self.begin(Owner::Tenant(tenant.id.as_uuid())).await else {
                continue;
            };
            let query = sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM data_key WHERE provider = 'local' AND state <> 'DESTROYED' AND tenant_id = $1",
            )
            .bind(tenant.id.as_uuid());
            let found = run!(&mut tx, query, fetch_one);
            tx.rollback().await;
            count += found.unwrap_or(0);
        }
        if count > 0 {
            tracing::warn!(
                keys = count,
                "data keys are still wrapped by the local provider: the field-key ring stays required until `protection rewrap-keys` has moved them"
            );
        }
    }

    /// The seconds a revoke takes to reach every pod (R19): `protection.dek-cache.ttl-seconds`.
    pub fn cache_ttl_seconds(&self) -> u64 {
        self.number("protection.dek-cache.ttl-seconds", 300)
    }
}

fn action_row(row: &sqlx::postgres::PgRow) -> Result<ActionRow, KeyError> {
    Ok(ActionRow {
        id: row.try_get("id").map_err(db)?,
        tenant: row.try_get("tenant_id").map_err(db)?,
        action: row.try_get("action").map_err(db)?,
        purpose: row.try_get("purpose").map_err(db)?,
        status: row.try_get("status").map_err(db)?,
        error_code: row.try_get("error_code").map_err(db)?,
        detail: row.try_get("detail").map_err(db)?,
        keys_changed: row.try_get("keys_changed").map_err(db)?,
        actor: row.try_get("actor_id").map_err(db)?,
        created_at: row.try_get("at").map_err(db)?,
    })
}

/// One key as the admin API lists it (R32). Times are microseconds since the epoch.
#[derive(Clone, Debug)]
pub struct KeyView {
    /// The DEK id.
    pub id: DekId,
    /// The purpose.
    pub purpose: String,
    /// `ACTIVE`, `DECRYPT_ONLY`, `REVOKED` or `DESTROYED`.
    pub state: String,
    /// `local` or `kms`.
    pub provider: String,
    /// The KEK that wraps it.
    pub kek_ref: String,
    /// The approximate seal count (R23).
    pub seal_count: i64,
    /// Created.
    pub created_at: Option<i64>,
    /// Activated.
    pub activated_at: Option<i64>,
    /// Revoked.
    pub revoked_at: Option<i64>,
    /// The earliest a destroy is allowed.
    pub destroy_after: Option<i64>,
}

/// One row of the actions log (R28).
#[derive(Clone, Debug)]
pub struct ActionRow {
    /// The action's id.
    pub id: Uuid,
    /// The tenant.
    pub tenant: Uuid,
    /// `revoke`, `restore`, `rotate`, `destroy` or `rewrap-keys`.
    pub action: String,
    /// The purpose, when one was named.
    pub purpose: Option<String>,
    /// `DONE` or `FAILED`.
    pub status: String,
    /// The refusal's code, on `FAILED`.
    pub error_code: Option<String>,
    /// A line of detail (`destroy` says it is irreversible).
    pub detail: Option<String>,
    /// How many keys changed.
    pub keys_changed: i32,
    /// The platform admin, when a person ran it.
    pub actor: Option<Uuid>,
    /// Microseconds since the epoch.
    pub created_at: i64,
}

/// Who acts: set around an admin route's action by [`ACTING`], read where the state change commits
/// (R34: the actor is the platform admin, or `system` for a job).
#[derive(Clone, Debug, Default)]
pub struct Acting {
    /// The platform admin's home tenant and user.
    pub admin: Option<(Uuid, Uuid)>,
    /// The request's correlation id.
    pub correlation: Option<String>,
}

tokio::task_local! {
    /// The acting platform admin of the current action.
    pub static ACTING: Acting;
}

/// What an action did, for its audit entry (R34): ids, purposes, states and counts, never a key.
enum Note {
    Created {
        purpose: String,
        id: DekId,
        provider: String,
        kek_ref: String,
    },
    Rotated {
        purpose: String,
        from: Option<Uuid>,
        to: DekId,
    },
    Revoked {
        purpose: Option<String>,
        ids: Vec<DekId>,
    },
    Restored {
        purpose: Option<String>,
        ids: Vec<DekId>,
    },
    Destroyed {
        ids: Vec<DekId>,
    },
    Rewrapped {
        keys: u32,
        kek_ref: String,
    },
}

impl Note {
    fn entry(self, acting: &Acting) -> Result<kn_audit::AuditEvent, kn_audit::AuditError> {
        use kn_audit::details as d;
        let ids = |ids: &[DekId]| ids.iter().map(|id| id.0.to_string()).collect::<Vec<_>>();
        let (name, target, builder) = match self {
            Self::Created {
                purpose,
                id,
                provider,
                kek_ref,
            } => (
                "data-key.created",
                id.0,
                kn_audit::AuditEvent::builder("data-key.created").details(&d::DataKeyCreated {
                    purpose,
                    dek_id: id.0.to_string(),
                    provider,
                    kek_ref,
                }),
            ),
            Self::Rotated { purpose, from, to } => (
                "data-key.rotated",
                to.0,
                kn_audit::AuditEvent::builder("data-key.rotated").details(&d::DataKeyRotated {
                    purpose,
                    from: from.map(|id| id.to_string()),
                    to: to.0.to_string(),
                }),
            ),
            Self::Revoked { purpose, ids: dek } => (
                "data-key.revoked",
                dek.first().map_or_else(Uuid::nil, |id| id.0),
                kn_audit::AuditEvent::builder("data-key.revoked").details(&d::DataKeyRevoked {
                    purpose,
                    dek_ids: ids(&dek),
                }),
            ),
            Self::Restored { purpose, ids: dek } => (
                "data-key.restored",
                dek.first().map_or_else(Uuid::nil, |id| id.0),
                kn_audit::AuditEvent::builder("data-key.restored").details(&d::DataKeyRestored {
                    purpose,
                    dek_ids: ids(&dek),
                }),
            ),
            Self::Destroyed { ids: dek } => (
                "data-key.destroyed",
                dek.first().map_or_else(Uuid::nil, |id| id.0),
                kn_audit::AuditEvent::builder("data-key.destroyed")
                    .details(&d::DataKeyDestroyed { dek_ids: ids(&dek) }),
            ),
            Self::Rewrapped { keys, kek_ref } => (
                "data-key.rewrapped",
                Uuid::nil(),
                kn_audit::AuditEvent::builder("data-key.rewrapped").details(&d::DataKeyRewrapped {
                    keys: i64::from(keys),
                    kek_ref,
                }),
            ),
        };
        let builder = builder
            .correlation(acting.correlation.clone())
            .target((!target.is_nil()).then(|| kn_audit::Target::new("data-keys", target.to_string(), None)));
        let _ = name;
        match acting.admin {
            Some((home, user)) => builder
                .actor(kn_audit::Actor::platform_admin())
                .platform_actor(kn_audit::PlatformActor {
                    home_tenant: home,
                    user,
                })
                .build(),
            None => builder.actor(kn_audit::Actor::system()).build(),
        }
    }
}

/// The bootstrap names of the key provider (spec p10/18 R14).
pub const PROVIDER_VAR: &str = "KN_KEY_PROVIDER";
/// The adapter's endpoint.
pub const ENDPOINT_VAR: &str = "KN_KMS_ENDPOINT";
/// The adapter's bearer token (a secret).
pub const TOKEN_VAR: &str = "KN_KMS_TOKEN";
/// An extra CA file for the adapter's TLS.
pub const CA_VAR: &str = "KN_KMS_CA_FILE";

/// The provider values read from the environment, validated (R14): a bad value refuses to start
/// (exit 78) and names the variable, never the value.
pub struct ProviderConfig {
    /// `local` or `kms`.
    pub kms: Option<(url::Url, Secret<String>, Option<std::path::PathBuf>)>,
}

impl ProviderConfig {
    /// Reads `lookup` (the process environment, or a test's map).
    pub fn from(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, kn_config::ConfigErrors> {
        let fail = |variable: &str, problem: &str| {
            kn_config::ConfigErrors(vec![kn_config::ConfigError {
                variable: variable.to_owned(),
                problem: problem.to_owned(),
            }])
        };
        let value = |name: &str| lookup(name).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        match value(PROVIDER_VAR).as_deref() {
            None | Some("local") => Ok(Self { kms: None }),
            Some("kms") => {
                let endpoint =
                    value(ENDPOINT_VAR).ok_or_else(|| fail(ENDPOINT_VAR, "is required with KN_KEY_PROVIDER=kms"))?;
                let endpoint = super::kms::endpoint(&endpoint).map_err(|problem| fail(ENDPOINT_VAR, problem))?;
                let token = value(TOKEN_VAR).ok_or_else(|| fail(TOKEN_VAR, "is required with KN_KEY_PROVIDER=kms"))?;
                Ok(Self {
                    kms: Some((endpoint, Secret::new(token), value(CA_VAR).map(Into::into))),
                })
            }
            Some(_) => Err(fail(PROVIDER_VAR, "must be local or kms")),
        }
    }
}

/// Attaches the database directory to `keys` (spec p10/18 R4, R13): `local` wraps with the ring,
/// `kms` through the adapter. A KMS that is down does not stop the pod: nothing is called here.
pub fn attach(
    keys: &core_protection::FieldKeys,
    db: Db,
    settings: Option<Settings>,
    config: ProviderConfig,
) -> Result<Arc<DbDirectory>, kn_config::ConfigErrors> {
    use super::kms::{EgressWire, KmsProvider, PlainWire, Tuning, Wire};
    let local = keys.local_provider();
    let kms: Option<Arc<dyn KeyProvider>> = match config.kms {
        None => None,
        Some((endpoint, token, ca)) => {
            let fail = |variable: &str, problem: String| {
                kn_config::ConfigErrors(vec![kn_config::ConfigError {
                    variable: variable.to_owned(),
                    problem,
                }])
            };
            let wire: Arc<dyn Wire> = if endpoint.scheme() == "https" {
                let roots = kn_egress::Roots::from_file(ca.as_deref())
                    .map_err(|_| fail(CA_VAR, "the file holds no usable CA certificate (PEM)".to_owned()))?;
                Arc::new(EgressWire::new(endpoint, token, &roots).map_err(|e| fail(ENDPOINT_VAR, e))?)
            } else {
                Arc::new(
                    PlainWire::new(endpoint, token)
                        .map_err(|_| fail(ENDPOINT_VAR, "cannot build a client".to_owned()))?,
                )
            };
            let tuned = settings.clone();
            Some(Arc::new(KmsProvider::new(wire, move || {
                tuned.as_ref().map_or_else(Tuning::default, Tuning::of)
            })))
        }
    };
    let generator: Arc<dyn KeyProvider> = match &kms {
        Some(kms) => kms.clone(),
        None => Arc::new(local.clone()),
    };
    let directory = Arc::new(DbDirectory::new(db, settings, local, generator, kms));
    keys.attach_directory(directory.clone());
    Ok(directory)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R2: only this module names the key tables.
    #[test]
    fn only_this_module_names_the_key_tables() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut hits = Vec::new();
        let mut stack = vec![src];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let code: String = text
                        .lines()
                        .filter(|line| !line.trim_start().starts_with("//"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    if [
                        "FROM data_key",
                        "INTO data_key",
                        "UPDATE data_key",
                        "FROM platform_data_key",
                        "INTO platform_data_key",
                        "UPDATE platform_data_key",
                    ]
                    .iter()
                    .any(|needle| code.contains(needle))
                    {
                        hits.push(path.strip_prefix(env!("CARGO_MANIFEST_DIR")).unwrap().to_owned());
                    }
                }
            }
        }
        hits.sort();
        // The module itself, and its database test (which back-dates a row).
        let expected = ["src/protection/it.rs", "src/protection/keys.rs"].map(std::path::PathBuf::from);
        assert_eq!(hits, expected, "{hits:?}");
    }

    #[test]
    fn verdict_reads_a_keyset() {
        let row = |state| DekRecord {
            id: DekId::new(),
            owner: Owner::Platform,
            purpose: "field".into(),
            state,
            provider: "local".into(),
            kek_ref: "default".into(),
            wrapped: vec![],
        };
        assert!(verdict(vec![]).unwrap().is_none());
        assert_eq!(verdict(vec![row(DekState::Revoked)]).unwrap_err(), KeyError::Revoked);
        assert_eq!(
            verdict(vec![row(DekState::Destroyed)]).unwrap_err(),
            KeyError::Destroyed
        );
        assert!(
            verdict(vec![row(DekState::DecryptOnly), row(DekState::Active)])
                .unwrap()
                .is_some()
        );
    }
}
