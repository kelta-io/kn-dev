//! [`FieldKeys`]: what every sealing and opening site holds (spec p10/18). The seal and open calls
//! stay synchronous and read only the per-pod cache of unwrapped DEKs; the async `ensure_*` calls
//! fill that cache, outside any row lock (R16), from the directory and the provider. A site that
//! seals or opens calls the matching `ensure_*` first.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use uuid::Uuid;

use crate::cache::{CacheSettings, Dek, DekCache, Lookup, dek};
use crate::dek::{DekId, Owner};
#[cfg(any(test, feature = "testing"))]
use crate::directory::MemoryDirectory;
use crate::directory::{DekDirectory, KeyError};
use crate::keys::{KeyId, KeyRingError, Ring};
use crate::provider::LocalProvider;
use crate::{OpenFailure, SealFailure};

/// The keys of a process: the ring (the `local` provider's masters), the DEK cache and the
/// directory that fills it.
pub struct FieldKeys {
    ring: Arc<Ring>,
    cache: Arc<DekCache>,
    directory: std::sync::OnceLock<Arc<dyn DekDirectory>>,
    /// The settings the last `ensure_*` read: the synchronous paths judge by them.
    last_settings: std::sync::Mutex<CacheSettings>,
    #[cfg(any(test, feature = "testing"))]
    memory: Option<Arc<MemoryDirectory>>,
}

impl std::fmt::Debug for FieldKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FieldKeys")
            .field("ring", &self.ring)
            .field("cached", &self.cache.len())
            .field("directory", &self.directory.get().is_some())
            .finish()
    }
}

impl FieldKeys {
    /// A ring with no directory: it derives kn-notify's token key and knows its masters, and
    /// seals nothing. A pod that seals attaches a directory ([`Self::with_directory`]).
    pub fn new(current: [u8; 32], previous: Vec<[u8; 32]>) -> Result<Self, KeyRingError> {
        Ok(Self::from_ring(Arc::new(Ring::new(current, previous)?)))
    }

    /// The keys of `ring`, with no directory.
    pub fn from_ring(ring: Arc<Ring>) -> Self {
        Self {
            ring,
            cache: Arc::new(DekCache::new()),
            directory: std::sync::OnceLock::new(),
            last_settings: std::sync::Mutex::new(CacheSettings::default()),
            #[cfg(any(test, feature = "testing"))]
            memory: None,
        }
    }

    /// These keys with `directory` as the source of DEK rows.
    #[must_use]
    pub fn with_directory(self, directory: Arc<dyn DekDirectory>) -> Self {
        self.attach_directory(directory);
        self
    }

    /// A ring whose DEKs live in memory, created on first use: tests only. Nothing persists.
    #[cfg(any(test, feature = "testing"))]
    pub fn ephemeral(current: [u8; 32], previous: Vec<[u8; 32]>) -> Result<Self, KeyRingError> {
        let ring = Arc::new(Ring::new(current, previous)?);
        let memory = Arc::new(MemoryDirectory::new(LocalProvider::new(ring.clone())));
        let mut keys = Self::from_ring(ring);
        let _ = keys.directory.set(memory.clone());
        keys.memory = Some(memory);
        Ok(keys)
    }

    /// Holds a known DEK `id` of `owner` and `purpose` as the `ACTIVE` one: the published vectors
    /// only.
    #[cfg(any(test, feature = "testing"))]
    pub fn install_dek(&self, owner: Owner, purpose: &str, id: DekId, key: [u8; 32]) {
        let settings = self.settings_now();
        self.cache.insert(
            owner,
            dek(id, crate::dek::DekState::Active, kn_config::Secret::new(key)),
            &settings,
        );
        self.cache.set_active(owner, purpose, id);
    }

    /// The in-memory directory of an [`Self::ephemeral`] set of keys.
    #[cfg(any(test, feature = "testing"))]
    pub fn memory(&self) -> Option<&Arc<MemoryDirectory>> {
        self.memory.as_ref()
    }

    /// The ring: the `local` provider's masters.
    pub fn ring(&self) -> &Arc<Ring> {
        &self.ring
    }

    /// The cache of unwrapped DEKs.
    pub fn cache(&self) -> &Arc<DekCache> {
        &self.cache
    }

    /// The directory, when one is attached.
    pub fn directory(&self) -> Option<&Arc<dyn DekDirectory>> {
        self.directory.get()
    }

    /// Attaches `directory` to keys already shared (`main()` builds the ring before the pool
    /// exists). The first call wins; `false` when one was attached.
    pub fn attach_directory(&self, directory: Arc<dyn DekDirectory>) -> bool {
        self.directory.set(directory).is_ok()
    }

    /// The `ACTIVE` DEK of `owner` and `purpose` (made if the owner has none): the key a value
    /// sealed now is under (operator tools compare rows against it).
    pub async fn current_dek(&self, owner: Owner, purpose: &str) -> Result<DekId, KeyError> {
        self.ensure_seal(owner, purpose).await?;
        self.active_dek(owner, purpose)
            .map(|dek| dek.id)
            .map_err(|_| KeyError::Unavailable)
    }

    /// Whether `owner` has a DEK `id` that opens values.
    pub async fn is_known(&self, owner: Owner, id: DekId) -> bool {
        self.ensure_open(owner, id).await.is_ok()
    }

    /// The master that wraps new `local` DEKs.
    pub fn current(&self) -> KeyId {
        self.ring.current()
    }

    /// Whether the ring holds the master `id`.
    pub fn knows(&self, id: KeyId) -> bool {
        self.ring.knows(id)
    }

    /// kn-notify's unsubscribe token key (kn-dev spec p5/13 C7): a domain of the ring's master.
    pub fn unsubscribe_token_key(&self, id: KeyId) -> Option<kn_config::Secret<[u8; 32]>> {
        self.ring.unsubscribe_token_key(id)
    }

    /// The `local` provider over this ring.
    pub fn local_provider(&self) -> LocalProvider {
        LocalProvider::new(self.ring.clone())
    }

    fn settings_now(&self) -> CacheSettings {
        *self
            .last_settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn remember(&self, settings: CacheSettings) {
        *self
            .last_settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = settings;
    }

    // ------------------------------------------------------------------ synchronous: the cache

    /// The `ACTIVE` DEK of `owner` and `purpose`, from the cache.
    pub(crate) fn active_dek(&self, owner: Owner, purpose: &str) -> Result<Dek, SealFailure> {
        let settings = self.settings_now();
        let now = Instant::now();
        let found = self.cache.active_id(owner, purpose, &settings, now).and_then(|id| {
            match self.cache.lookup_at(owner, id, &settings, now) {
                Lookup::Fresh(dek) | Lookup::Stale(dek) => Some(dek),
                Lookup::Miss => None,
            }
        });
        if let Some(dek) = found {
            return Ok(dek);
        }
        #[cfg(any(test, feature = "testing"))]
        if let Some(memory) = &self.memory {
            let created = memory.create_now(owner, purpose).map_err(|_| SealFailure::Cipher)?;
            let key = match created.key {
                Some(key) => key,
                None => LocalProvider::new(self.ring.clone())
                    .unwrap_now(
                        &created.record.kek_ref,
                        &created.record.wrapped,
                        &created.record.context(),
                    )
                    .map_err(|_| SealFailure::Cipher)?,
            };
            let dek = dek(created.record.id, created.record.state, key);
            self.cache.insert(owner, dek.clone(), &settings);
            self.cache.set_active(owner, purpose, dek.id);
            return Ok(dek);
        }
        Err(SealFailure::KeyUnavailable)
    }

    /// The DEK `id` of `owner`, from the cache.
    pub(crate) fn open_dek(&self, owner: Owner, id: DekId) -> Result<Dek, OpenFailure> {
        let settings = self.settings_now();
        match self.cache.lookup(owner, id, &settings) {
            Lookup::Fresh(dek) | Lookup::Stale(dek) => Ok(dek),
            Lookup::Miss => {
                if let Some(failure) = self.cache.failure(id, &settings) {
                    return Err(failure);
                }
                #[cfg(any(test, feature = "testing"))]
                if let Some(memory) = &self.memory {
                    let row = memory
                        .snapshot()
                        .into_iter()
                        .find(|row| row.id == id && row.owner == owner);
                    return match row {
                        None => Err(OpenFailure::UnknownKey),
                        Some(row) if row.state == crate::dek::DekState::Revoked => Err(OpenFailure::KeyRevoked),
                        Some(row) if row.state == crate::dek::DekState::Destroyed => Err(OpenFailure::KeyDestroyed),
                        Some(row) => {
                            let key = LocalProvider::new(self.ring.clone())
                                .unwrap_now(&row.kek_ref, &row.wrapped, &row.context())
                                .map_err(|_| OpenFailure::Tag)?;
                            let dek = dek(row.id, row.state, key);
                            self.cache.insert(owner, dek.clone(), &settings);
                            Ok(dek)
                        }
                    };
                }
                Err(OpenFailure::KeyUnavailable)
            }
        }
    }

    // ------------------------------------------------------------------ async: fill the cache

    /// Makes the `ACTIVE` DEK of `owner` and `purpose` available to [`Self::seal`] and the vault
    /// seal (R8, R10): from the cache, or the directory and the provider, creating the first key
    /// when the owner has none (R5). Call it before opening the transaction that seals (R16).
    pub async fn ensure_seal(&self, owner: Owner, purpose: &str) -> Result<(), KeyError> {
        let Some(directory) = self.directory.get() else {
            return Err(KeyError::Unavailable);
        };
        let settings = directory.settings().await;
        self.remember(settings);
        let now = Instant::now();
        if let Some(id) = self.cache.active_id(owner, purpose, &settings, now)
            && matches!(self.cache.lookup_at(owner, id, &settings, now), Lookup::Fresh(_))
        {
            self.cache.stats().hit.fetch_add(1, Ordering::Relaxed);
            return Ok(());
        }
        let gate_id = DekId(Uuid::new_v5(
            &Uuid::NAMESPACE_OID,
            format!("{}:{purpose}", owner.context()).as_bytes(),
        ));
        let _gate = self.cache.gate(gate_id).await;
        if let Some(id) = self.cache.active_id(owner, purpose, &settings, Instant::now())
            && matches!(self.cache.lookup(owner, id, &settings), Lookup::Fresh(_))
        {
            return Ok(());
        }
        self.cache.stats().miss.fetch_add(1, Ordering::Relaxed);
        let row = match directory.active(owner, purpose).await {
            Ok(Some(row)) => row,
            Ok(None) => {
                let created = directory.create(owner, purpose).await?;
                if let Some(key) = created.key {
                    let dek = dek(created.record.id, created.record.state, key);
                    self.cache.insert(owner, dek, &settings);
                    self.cache.set_active(owner, purpose, created.record.id);
                    return Ok(());
                }
                created.record
            }
            Err(error) => return Err(error),
        };
        if let Lookup::Fresh(_) = self.cache.lookup(owner, row.id, &settings) {
            self.cache.set_active(owner, purpose, row.id);
            return Ok(());
        }
        match directory.unwrap(&row).await {
            Ok(key) => {
                self.cache.insert(owner, dek(row.id, row.state, key), &settings);
                self.cache.set_active(owner, purpose, row.id);
                Ok(())
            }
            Err(KeyError::Unavailable) => {
                // R18(b): a held key stays usable for the stale period past its life.
                if let Lookup::Stale(held) = self.cache.lookup(owner, row.id, &settings) {
                    self.cache.stats().stale.fetch_add(1, Ordering::Relaxed);
                    let _ = held;
                    self.cache.set_active(owner, purpose, row.id);
                    return Ok(());
                }
                Err(KeyError::Unavailable)
            }
            Err(error) => Err(error),
        }
    }

    /// Makes the DEK `id` of `owner` available to [`Self::open`] and the vault open (R8). A key
    /// that does not open is remembered with its reason, so the synchronous open reports it (R9).
    pub async fn ensure_open(&self, owner: Owner, id: DekId) -> Result<(), OpenFailure> {
        let Some(directory) = self.directory.get() else {
            return Err(OpenFailure::KeyUnavailable);
        };
        let settings = directory.settings().await;
        self.remember(settings);
        let mut stale = false;
        match self.cache.lookup(owner, id, &settings) {
            Lookup::Fresh(_) => {
                self.cache.stats().hit.fetch_add(1, Ordering::Relaxed);
                return Ok(());
            }
            Lookup::Stale(_) => stale = true,
            Lookup::Miss => {
                if let Some(failure) = self.cache.failure(id, &settings) {
                    return Err(failure);
                }
            }
        }
        // Single flight per DEK id (R15).
        let _gate = self.cache.gate(id).await;
        match self.cache.lookup(owner, id, &settings) {
            Lookup::Fresh(_) => return Ok(()),
            Lookup::Stale(_) => stale = true,
            Lookup::Miss => {
                if let Some(failure) = self.cache.failure(id, &settings) {
                    return Err(failure);
                }
            }
        }
        self.cache.stats().miss.fetch_add(1, Ordering::Relaxed);
        let served_stale = |this: &Self| {
            if stale {
                this.cache.stats().stale.fetch_add(1, Ordering::Relaxed);
                Ok(())
            } else {
                Err(OpenFailure::KeyUnavailable)
            }
        };
        let row = match directory.find(owner, id).await {
            Ok(Some(row)) => row,
            Ok(None) => {
                self.cache.set_failure(id, OpenFailure::UnknownKey);
                return Err(OpenFailure::UnknownKey);
            }
            Err(KeyError::Unavailable) => return served_stale(self),
            Err(error) => return Err(error.open_failure()),
        };
        match row.state {
            crate::dek::DekState::Revoked => {
                self.cache.evict(id);
                self.cache.set_failure(id, OpenFailure::KeyRevoked);
                return Err(OpenFailure::KeyRevoked);
            }
            crate::dek::DekState::Destroyed => {
                self.cache.evict(id);
                self.cache.set_failure(id, OpenFailure::KeyDestroyed);
                return Err(OpenFailure::KeyDestroyed);
            }
            _ => {}
        }
        match directory.unwrap(&row).await {
            Ok(key) => {
                self.cache.insert(owner, dek(row.id, row.state, key), &settings);
                Ok(())
            }
            Err(KeyError::Unavailable) => served_stale(self),
            Err(error) => {
                let failure = error.open_failure();
                if matches!(error, KeyError::Revoked) {
                    self.cache.evict(id);
                    self.cache.set_failure(id, failure);
                }
                Err(failure)
            }
        }
    }

    /// Makes `owner`'s `ACTIVE` DEK of every purpose in code, and every DEK of it that still
    /// opens, available to the synchronous seal and open: for a path that seals or opens keys
    /// inside a transaction (the platform's module signing, certificate and audit keys, R38).
    /// Call it before opening that transaction (R16).
    pub async fn ensure_owner(&self, owner: Owner) -> Result<(), KeyError> {
        let Some(directory) = self.directory.get() else {
            return Err(KeyError::Unavailable);
        };
        for purpose in crate::dek::PURPOSES {
            if owner == Owner::Platform && purpose != crate::dek::PURPOSE_VAULT {
                continue;
            }
            self.ensure_seal(owner, purpose).await?;
        }
        for row in directory.openable(owner).await? {
            self.ensure_open(owner, row.id).await.map_err(|failure| match failure {
                OpenFailure::KeyUnavailable => KeyError::Unavailable,
                OpenFailure::KeyRevoked => KeyError::Revoked,
                OpenFailure::KeyDestroyed => KeyError::Destroyed,
                _ => KeyError::Invalid,
            })?;
        }
        Ok(())
    }

    /// [`Self::ensure_open`] for the DEK id an envelope's header names. `Ok` when the envelope is
    /// not one of ours (the open reports it).
    pub async fn ensure_envelope(&self, owner: Owner, envelope: &[u8]) -> Result<(), OpenFailure> {
        match crate::envelope::claimed_dek(envelope) {
            Some(id) => self.ensure_open(owner, id).await,
            None => Ok(()),
        }
    }

    /// The seals counted per DEK since the last call (R23).
    pub fn drain_seal_counts(&self) -> Vec<(DekId, u64)> {
        self.cache.drain_seal_counts()
    }

    /// Evicts DEK `id` (R19: the broadcast handler, and the writing pod's own eviction).
    pub fn evict(&self, id: DekId) {
        self.cache.evict(id);
    }

    pub(crate) fn count_seal(dek: &Dek) {
        dek.seals.fetch_add(1, Ordering::Relaxed);
    }
}
