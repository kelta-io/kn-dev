//! Where DEK rows live (spec p10/18 R2, R5): the port kn-core implements over `data_key` and
//! `platform_data_key`, and an in-memory directory for tests and tools that hold no database.

use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use kn_config::Secret;

use crate::OpenFailure;
use crate::cache::CacheSettings;
use crate::dek::{DekId, DekRecord, DekState, Owner, WrapContext};
use crate::provider::{LocalProvider, ProviderError};

/// Why a key could not be had. It holds no bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    /// The provider or the store did not answer (R17, R18).
    #[error("the key is unavailable")]
    Unavailable,
    /// The owner's key is `REVOKED`, or the provider denies it (R27, R29).
    #[error("the key is revoked")]
    Revoked,
    /// The key was destroyed (R30).
    #[error("the key was destroyed")]
    Destroyed,
    /// No row has this id.
    #[error("no such key")]
    Unknown,
    /// The wrapped bytes do not verify.
    #[error("the key does not verify")]
    Invalid,
}

impl KeyError {
    /// The reason a read leaves a value out (R9).
    pub fn open_failure(self) -> OpenFailure {
        match self {
            Self::Unavailable => OpenFailure::KeyUnavailable,
            Self::Revoked => OpenFailure::KeyRevoked,
            Self::Destroyed => OpenFailure::KeyDestroyed,
            Self::Unknown => OpenFailure::UnknownKey,
            Self::Invalid => OpenFailure::Tag,
        }
    }

    /// A provider's error as a key error (R29: `Denied` and `NotFound` read as revoked).
    pub fn of_provider(error: ProviderError) -> Self {
        match error {
            ProviderError::Unavailable => Self::Unavailable,
            ProviderError::Denied | ProviderError::NotFound => Self::Revoked,
            ProviderError::Invalid => Self::Invalid,
        }
    }
}

/// A DEK created by [`DekDirectory::create`]: the row and, when this caller made it, its key.
pub struct Created {
    /// The `ACTIVE` row (the winner's, when another creator won the lock).
    pub record: DekRecord,
    /// The plaintext of a key this call generated.
    pub key: Option<Secret<[u8; 32]>>,
}

/// The rows of the key hierarchy.
#[async_trait]
pub trait DekDirectory: Send + Sync {
    /// The cache's settings.
    async fn settings(&self) -> CacheSettings;

    /// The row of `id` for `owner`.
    async fn find(&self, owner: Owner, id: DekId) -> Result<Option<DekRecord>, KeyError>;

    /// The `ACTIVE` row of `owner` and `purpose`; `Ok(None)` when the owner has no key of the
    /// purpose at all; [`KeyError::Revoked`] or [`KeyError::Destroyed`] when it has keys and none
    /// is `ACTIVE` (R10).
    async fn active(&self, owner: Owner, purpose: &str) -> Result<Option<DekRecord>, KeyError>;

    /// Every row of `owner` that opens a value (`ACTIVE` or `DECRYPT_ONLY`): a path that reads
    /// platform keys inside a transaction makes them all available first.
    async fn openable(&self, owner: Owner) -> Result<Vec<DekRecord>, KeyError>;

    /// Creates the first `ACTIVE` DEK of `owner` and `purpose` (R5): generates outside any
    /// transaction, inserts under the advisory lock, and returns the winner's row.
    async fn create(&self, owner: Owner, purpose: &str) -> Result<Created, KeyError>;

    /// The key `record` wraps, through the provider it names.
    async fn unwrap(&self, record: &DekRecord) -> Result<Secret<[u8; 32]>, KeyError>;
}

/// A directory in memory over the `local` provider: tests, and tools with no database.
pub struct MemoryDirectory {
    provider: LocalProvider,
    rows: Mutex<Vec<DekRecord>>,
    settings: Mutex<CacheSettings>,
}

impl MemoryDirectory {
    /// An empty directory.
    pub fn new(provider: LocalProvider) -> Self {
        Self {
            provider,
            rows: Mutex::new(Vec::new()),
            settings: Mutex::new(CacheSettings::default()),
        }
    }

    fn rows(&self) -> std::sync::MutexGuard<'_, Vec<DekRecord>> {
        self.rows.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets the cache settings.
    pub fn set_settings(&self, settings: CacheSettings) {
        *self.settings.lock().unwrap_or_else(PoisonError::into_inner) = settings;
    }

    /// Sets the state of `id`.
    pub fn set_state(&self, id: DekId, state: DekState) {
        for row in self.rows().iter_mut().filter(|row| row.id == id) {
            row.state = state;
            if state == DekState::Destroyed {
                row.wrapped.clear();
            }
        }
    }

    /// A copy of the rows.
    pub fn snapshot(&self) -> Vec<DekRecord> {
        self.rows().clone()
    }

    /// Creates an `ACTIVE` DEK now (the in-memory form of R5), demoting none: a rotation test
    /// calls [`Self::rotate`].
    pub(crate) fn create_now(&self, owner: Owner, purpose: &str) -> Result<Created, KeyError> {
        let mut rows = self.rows();
        if let Some(active) = rows
            .iter()
            .find(|row| row.owner == owner && row.purpose == purpose && row.state == DekState::Active)
        {
            return Ok(Created {
                record: active.clone(),
                key: None,
            });
        }
        let id = DekId::new();
        let context = WrapContext {
            owner,
            purpose: purpose.to_owned(),
            dek: id,
        };
        let generated = self
            .provider
            .generate_now("default", &context)
            .map_err(KeyError::of_provider)?;
        let record = DekRecord {
            id,
            owner,
            purpose: purpose.to_owned(),
            state: DekState::Active,
            provider: "local".to_owned(),
            kek_ref: "default".to_owned(),
            wrapped: generated.wrapped,
        };
        rows.push(record.clone());
        Ok(Created {
            record,
            key: Some(generated.plaintext),
        })
    }

    /// An `ACTIVE` DEK of `owner` and `purpose`, created now, and its id: tests of the cache.
    #[cfg(any(test, feature = "testing"))]
    pub fn create_now_for_tests(&self, owner: Owner, purpose: &str) -> DekId {
        self.create_now(owner, purpose)
            .map(|created| created.record.id)
            .unwrap_or_default()
    }

    /// R22 in memory: a new `ACTIVE` DEK, the previous `DECRYPT_ONLY`.
    pub fn rotate(&self, owner: Owner, purpose: &str) -> Result<DekId, KeyError> {
        for row in self
            .rows()
            .iter_mut()
            .filter(|row| row.owner == owner && row.purpose == purpose && row.state == DekState::Active)
        {
            row.state = DekState::DecryptOnly;
        }
        Ok(self.create_now(owner, purpose)?.record.id)
    }
}

#[async_trait]
impl DekDirectory for MemoryDirectory {
    async fn settings(&self) -> CacheSettings {
        *self.settings.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn find(&self, owner: Owner, id: DekId) -> Result<Option<DekRecord>, KeyError> {
        Ok(self
            .rows()
            .iter()
            .find(|row| row.id == id && row.owner == owner)
            .cloned())
    }

    async fn active(&self, owner: Owner, purpose: &str) -> Result<Option<DekRecord>, KeyError> {
        let rows = self.rows();
        let mine: Vec<_> = rows
            .iter()
            .filter(|row| row.owner == owner && row.purpose == purpose)
            .collect();
        if let Some(active) = mine.iter().find(|row| row.state == DekState::Active) {
            return Ok(Some((*active).clone()));
        }
        if mine.iter().any(|row| row.state == DekState::Revoked) {
            return Err(KeyError::Revoked);
        }
        if mine.iter().any(|row| row.state == DekState::Destroyed) {
            return Err(KeyError::Destroyed);
        }
        Ok(None)
    }

    async fn openable(&self, owner: Owner) -> Result<Vec<DekRecord>, KeyError> {
        Ok(self
            .rows()
            .iter()
            .filter(|row| row.owner == owner && row.state.opens())
            .cloned()
            .collect())
    }

    async fn create(&self, owner: Owner, purpose: &str) -> Result<Created, KeyError> {
        self.create_now(owner, purpose)
    }

    async fn unwrap(&self, record: &DekRecord) -> Result<Secret<[u8; 32]>, KeyError> {
        self.provider
            .unwrap_now(&record.kek_ref, &record.wrapped, &record.context())
            .map_err(KeyError::of_provider)
    }
}

/// A shared directory.
pub type SharedDirectory = Arc<dyn DekDirectory>;
