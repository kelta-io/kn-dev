//! Every replica's rings in memory (kn-dev spec p4/02 C1, C4, C6, C20). **Security path.**
//!
//! The startup task `module signing keys` runs [`Rings::load`]: under each purpose's advisory
//! lock it fills a missing `current` and `next` ([`crate::keys::fill`]), then reads both rings
//! and opens them. After that the rings change only in [`Rings::apply`], the `ConfigChanged`
//! handler of `module-signing-keys` (its `reloaded` deliveries included; rule 3), which reads
//! again and writes nothing.
//!
//! Only `current`'s private key stays in memory. `next` is opened at each load to check its
//! binding and then dropped; `previous` is never opened (only modules verify with it). A row
//! whose `public_jwk` or `kid` differs from its private key is refused: the startup load fails, a
//! reload keeps the rings it has, and a `security` line `module_signing.key_mismatch` names the
//! row.

use std::sync::{Arc, OnceLock};

use core_events::{ConfigDelivery, ConfigDispatcher, ConfigRegistry};
use core_protection::FieldKeys;
use kn_db::{Db, PlatformTx};
use kn_jose::{KeySet, PublicKey, SigningKey};
use uuid::Uuid;

use crate::keys::{self, KeyRow, RESOURCE, RingError};
use crate::ring::{self, KeyError, Purpose, State};

/// The startup task's label.
pub const STARTUP: &str = "module signing keys";

/// The platform transaction labels (`kn_db::Db::begin_platform`).
const LOAD_TX: &str = "module signing keys load";
const FILL_TX: &str = "module signing keys fill";

/// A published key set: its JSON body and strong `ETag` (C6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Published {
    /// The RFC 7517 JWK Set, `next`, `current`, `previous`.
    pub body: Arc<[u8]>,
    /// `"<sha256 of the body, base64url>"`.
    pub etag: String,
}

impl Published {
    fn of(set: &KeySet) -> Self {
        let body = serde_json::to_vec(&set.document()).unwrap_or_else(|_| b"{\"keys\":[]}".to_vec());
        let etag = format!("\"{}\"", kn_jose::sha256_b64url(&body));
        Self {
            body: body.into(),
            etag,
        }
    }
}

/// One loaded ring.
#[derive(Clone)]
pub struct Ring {
    current: Arc<SigningKey>,
    keys: Arc<KeySet>,
    published: Published,
    activated_at: Option<jiff::Timestamp>,
}

impl std::fmt::Debug for Ring {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ring")
            .field("current", &self.current.kid())
            .field("keys", &self.keys.len())
            .finish_non_exhaustive()
    }
}

impl Ring {
    /// The key that signs.
    pub fn current(&self) -> &Arc<SigningKey> {
        &self.current
    }

    /// The published public keys, `next`, `current`, `previous`.
    pub fn keys(&self) -> &Arc<KeySet> {
        &self.keys
    }

    /// The JWK Set document.
    pub fn published(&self) -> &Published {
        &self.published
    }

    /// When `current` became `current`.
    pub fn activated_at(&self) -> Option<jiff::Timestamp> {
        self.activated_at
    }
}

/// Both rings.
#[derive(Clone, Debug)]
pub struct Loaded {
    module_call: Ring,
    principal_grant: Ring,
}

impl Loaded {
    /// The ring of `purpose`.
    pub fn ring(&self, purpose: Purpose) -> &Ring {
        match purpose {
            Purpose::ModuleCall => &self.module_call,
            Purpose::PrincipalGrant => &self.principal_grant,
        }
    }
}

/// Why the rings did not load. It names rows, never key material.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// A ring has no row in `state` (a reload after a `clear` that did not fill).
    #[error("the {purpose} ring has no {state} key")]
    Missing {
        /// The ring.
        purpose: Purpose,
        /// The missing state.
        state: &'static str,
    },
    /// A row did not open, or its public half or `kid` differs from its private key.
    #[error("the {purpose} key {id} ({kid}) is refused: {error}")]
    Refused {
        /// The ring.
        purpose: Purpose,
        /// The row id.
        id: Uuid,
        /// Its `kid` column.
        kid: String,
        /// Why.
        error: KeyError,
    },
    /// The fill step.
    #[error(transparent)]
    Fill(#[from] RingError),
    /// The database.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    /// A transaction did not begin or commit.
    #[error(transparent)]
    Tx(#[from] kn_db::DbError),
}

impl LoadError {
    /// Writes the `security` line of a refused row (C1, C26).
    fn report(&self) {
        if let Self::Refused {
            purpose,
            id,
            kid,
            error,
        } = self
        {
            tracing::error!(
                target: "security",
                action = "module_signing.key_mismatch",
                purpose = purpose.as_str(),
                key_id = %id,
                kid = kid.as_str(),
                %error,
                "a module signing key is refused"
            );
        }
    }
}

fn refused(row: &KeyRow, error: KeyError) -> LoadError {
    LoadError::Refused {
        purpose: row.purpose,
        id: row.id,
        kid: row.kid.clone(),
        error,
    }
}

/// Opens `rows` (one purpose's ring, as [`keys::ring`] reads it).
fn open_ring(field_keys: &FieldKeys, purpose: Purpose, rows: &[KeyRow]) -> Result<Ring, LoadError> {
    let find = |state: State| rows.iter().find(|row| row.state == state);
    let missing = |state: State| LoadError::Missing {
        purpose,
        state: state.as_str(),
    };
    let current_row = find(State::Current).ok_or_else(|| missing(State::Current))?;
    let next_row = find(State::Next).ok_or_else(|| missing(State::Next))?;
    let current = ring::open(field_keys, current_row.stored()).map_err(|e| refused(current_row, e))?;
    // `next` is opened to check its binding and dropped at once.
    let next = ring::open(field_keys, next_row.stored()).map_err(|e| refused(next_row, e))?;
    let mut published: Vec<PublicKey> = vec![next.public_key().clone(), current.public_key().clone()];
    drop(next);
    if let Some(previous_row) = find(State::Previous) {
        published.push(ring::published(previous_row.stored()).map_err(|e| refused(previous_row, e))?);
    }
    let keys = KeySet::new(published);
    Ok(Ring {
        current: Arc::new(current),
        published: Published::of(&keys),
        keys: Arc::new(keys),
        activated_at: current_row.activated_at,
    })
}

/// Reads and opens both rings in `tx`.
pub async fn read(tx: &mut PlatformTx<'_>, field_keys: &FieldKeys) -> Result<Loaded, LoadError> {
    let module_call = keys::ring(tx, Purpose::ModuleCall).await?;
    let principal_grant = keys::ring(tx, Purpose::PrincipalGrant).await?;
    Ok(Loaded {
        module_call: open_ring(field_keys, Purpose::ModuleCall, &module_call)?,
        principal_grant: open_ring(field_keys, Purpose::PrincipalGrant, &principal_grant)?,
    })
}

struct Inner {
    db: Db,
    keys: Arc<FieldKeys>,
    registry: OnceLock<ConfigRegistry<Loaded>>,
    init: tokio::sync::Mutex<()>,
}

/// Every replica's two rings: loaded once at startup, changed only by `ConfigChanged` on
/// `module-signing-keys` (rule 3). Core reads keys only through it, never per call (C4).
#[derive(Clone)]
pub struct Rings {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Rings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rings")
            .field("loaded", &self.is_loaded())
            .finish_non_exhaustive()
    }
}

impl Rings {
    /// Empty until [`Rings::load`].
    pub fn new(db: Db, keys: Arc<FieldKeys>) -> Self {
        Self {
            inner: Arc::new(Inner {
                db,
                keys,
                registry: OnceLock::new(),
                init: tokio::sync::Mutex::new(()),
            }),
        }
    }

    /// The field-key ring the keys are sealed under.
    pub fn field_keys(&self) -> &Arc<FieldKeys> {
        &self.inner.keys
    }

    /// The database the rings are read from.
    pub fn db(&self) -> &Db {
        &self.inner.db
    }

    /// The startup load (C4): fills each purpose under its lock, then reads and opens both rings.
    /// Subscribe the handler first: a change that arrives during the load is applied after it. A
    /// second call does nothing.
    pub async fn load(&self) -> Result<(), LoadError> {
        let _init = self.inner.init.lock().await;
        if self.inner.registry.get().is_some() {
            return Ok(());
        }
        self.warm_keys().await;
        for purpose in Purpose::ALL {
            let mut tx = self.inner.db.begin_platform(FILL_TX).await?;
            let added = keys::fill(&mut tx, &self.inner.keys, purpose).await?;
            tx.commit().await?;
            if !added.is_empty() {
                tracing::info!(
                    target: "security",
                    action = "module_signing.filled",
                    purpose = purpose.as_str(),
                    kids = ?added,
                    "a module signing ring was filled"
                );
            }
        }
        let loaded = self.read_all().await.inspect_err(LoadError::report)?;
        let _ = self.inner.registry.set(ConfigRegistry::new(loaded));
        Ok(())
    }

    /// Fills the key cache with the platform's vault keys before a transaction seals or opens a
    /// ring's envelope (kn-dev spec p10/18 R16): the seal and open paths read the cache only. A
    /// failure is left to the seal or open that needs the key, which names it.
    async fn warm_keys(&self) {
        let keys = &self.inner.keys;
        let _ = keys
            .ensure_seal(core_protection::Owner::Platform, core_protection::PURPOSE_VAULT)
            .await;
        let _ = keys.ensure_owner(core_protection::Owner::Platform).await;
    }

    async fn read_all(&self) -> Result<Loaded, LoadError> {
        self.warm_keys().await;
        let mut tx = self.inner.db.begin_platform(LOAD_TX).await?;
        let loaded = read(&mut tx, &self.inner.keys).await?;
        tx.commit().await?;
        Ok(loaded)
    }

    /// Whether the startup load has succeeded.
    pub fn is_loaded(&self) -> bool {
        self.inner.registry.get().is_some()
    }

    /// The loaded rings, `None` before the load.
    pub fn get(&self) -> Option<Arc<Loaded>> {
        self.inner.registry.get().map(ConfigRegistry::get)
    }

    /// The ring of `purpose`, `None` before the load.
    pub fn ring(&self, purpose: Purpose) -> Option<Ring> {
        self.get().map(|loaded| loaded.ring(purpose).clone())
    }

    /// The handler: every delivery on `module-signing-keys`, and every `reloaded`, reads both
    /// rings again. A ring that fails to read or open keeps the rings this replica has.
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), kn_service::BoxError> {
        let _init = self.inner.init.lock().await;
        let Some(registry) = self.inner.registry.get() else {
            // Not loaded yet: the load reads the rings after this change.
            return Ok(());
        };
        registry
            .apply(delivery, |_, _| async {
                self.read_all().await.inspect_err(LoadError::report)
            })
            .await?;
        Ok(())
    }

    /// Adds the handler to `dispatcher`.
    pub fn follow(&self, dispatcher: ConfigDispatcher) -> ConfigDispatcher {
        let rings = self.clone();
        dispatcher.on(RESOURCE, move |delivery| {
            let rings = rings.clone();
            async move { rings.apply(&delivery).await }
        })
    }
}
