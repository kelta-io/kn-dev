//! The process's store (kn-dev spec p6/04 C3): one adapter, rebuilt only by the `ConfigChanged`
//! handler of the settings and of `platform-credentials`, and by the initial load (rule 3).
//!
//! A rebuild runs, in order: the store settings (unset: [`State::Unconfigured`]); the site check
//! against every platform origin (`FILES_STORE_SAME_SITE`); the credential read; the adapter; the
//! self-test (`FILES_STORE_UNSAFE`). Anything but [`State::Ready`] makes every route answer
//! `424 FILES_STORE_UNAVAILABLE`. A refusal is logged with its code only: no endpoint, bucket or
//! key.
use super::ObjectStore;
use super::s3::{S3Config, S3Store};
use super::selftest::{self, SelfTestError, Unsafe};
use super::sigv4::Credentials;
use crate::core::Core;
use crate::settings::{StoreSettings, Values, same_site};
use std::sync::{Arc, RwLock};

/// Why the store is not usable, or that it is.
#[derive(Clone)]
pub enum State {
    /// The store settings are not all set.
    Unconfigured,
    /// The public endpoint is on a platform origin's site.
    SameSite,
    /// The credential could not be read, or the store did not answer the self-test.
    Unavailable,
    /// The store failed the self-test.
    Unsafe(Unsafe),
    /// Usable.
    Ready(Arc<dyn ObjectStore>),
}

impl State {
    /// The code logged for a refusal, `None` when ready.
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::Unconfigured => Some("FILES_STORE_UNCONFIGURED"),
            Self::SameSite => Some("FILES_STORE_SAME_SITE"),
            Self::Unavailable => Some("FILES_STORE_UNAVAILABLE"),
            Self::Unsafe(_) => Some("FILES_STORE_UNSAFE"),
            Self::Ready(_) => None,
        }
    }
}

struct Current {
    state: State,
    built_from: Option<(StoreSettings, Vec<url::Url>)>,
    /// Whether a rebuild has set the state (the first one always logs a refusal).
    rebuilt: bool,
}

/// The slot. Clone freely: clones share it.
#[derive(Clone)]
pub struct StoreSlot {
    current: Arc<RwLock<Current>>,
    core: Option<Core>,
}

impl StoreSlot {
    /// An unconfigured slot whose credential comes from `core`.
    pub fn new(core: Core) -> Self {
        Self {
            current: Arc::new(RwLock::new(Current {
                state: State::Unconfigured,
                built_from: None,
                rebuilt: false,
            })),
            core: Some(core),
        }
    }

    /// A slot holding `store`, ready (tests and the conformance stand-in).
    pub fn ready(store: Arc<dyn ObjectStore>) -> Self {
        Self {
            current: Arc::new(RwLock::new(Current {
                state: State::Ready(store),
                built_from: None,
                rebuilt: false,
            })),
            core: None,
        }
    }

    /// A slot in `state` (tests).
    pub fn with_state(state: State) -> Self {
        Self {
            current: Arc::new(RwLock::new(Current {
                state,
                built_from: None,
                rebuilt: false,
            })),
            core: None,
        }
    }

    /// Replaces the state (tests: a stack's store goes bad).
    #[cfg(test)]
    pub(crate) fn replace(&self, state: State) {
        let _ = self.set(state, None);
    }

    /// The store, when ready.
    pub fn store(&self) -> Option<Arc<dyn ObjectStore>> {
        match &self.read().state {
            State::Ready(store) => Some(store.clone()),
            _ => None,
        }
    }

    /// The current state.
    pub fn state(&self) -> State {
        self.read().state.clone()
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Current> {
        self.current
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Replaces the state; warns on the first refusal and on each change to another, not on
    /// every rebuild.
    fn set(&self, state: State, built_from: Option<(StoreSettings, Vec<url::Url>)>) -> bool {
        let mut current = self
            .current
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let warn = state
            .code()
            .filter(|code| !current.rebuilt || current.state.code() != Some(code));
        if let Some(code) = warn {
            tracing::warn!(
                code,
                "kn-files' store is not usable: every route answers 424 until it is"
            );
        }
        *current = Current {
            state,
            built_from,
            rebuilt: true,
        };
        warn.is_some()
    }

    /// Rebuilds from `values`: the `ConfigChanged` handler and the initial load only. `force`
    /// rebuilds even when nothing it is built from changed (the credential's own change).
    pub async fn refresh(&self, values: &Values, force: bool) {
        let Some(core) = self.core.as_ref() else {
            return;
        };
        let Some(settings) = values.store() else {
            let _ = self.set(State::Unconfigured, None);
            return;
        };
        let origins = values.platform_origins();
        let from = (settings.clone(), origins.clone());
        if !force
            && matches!(self.read().state, State::Ready(_))
            && self.read().built_from.as_ref() == Some(&from)
        {
            return;
        }
        if same_site(&settings.public_endpoint, &origins) {
            let _ = self.set(State::SameSite, Some(from));
            return;
        }
        let state = build(core, settings).await;
        let _ = self.set(state, Some(from));
    }
}

async fn build(core: &Core, settings: StoreSettings) -> State {
    let Ok(key) = core.store_credential(&settings.credential).await else {
        return State::Unavailable;
    };
    let config = S3Config {
        endpoint: settings.endpoint,
        public_endpoint: settings.public_endpoint,
        bucket: settings.bucket,
        region: settings.region,
        path_style: settings.path_style,
        credentials: Credentials {
            access_key_id: key.access_key_id,
            secret: key.secret,
        },
        connect_timeout: settings.connect_timeout,
        request_timeout: settings.request_timeout,
    };
    let Ok(store) = S3Store::new(config) else {
        return State::Unavailable;
    };
    match selftest::run(&store).await {
        Ok(()) => State::Ready(Arc::new(store)),
        Err(SelfTestError::Unsafe(why)) => State::Unsafe(why),
        Err(SelfTestError::Unavailable(_)) => State::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_warns_once_per_change() {
        let slot = StoreSlot::with_state(State::Unconfigured);
        assert!(
            slot.set(State::Unconfigured, None),
            "the first rebuild warns"
        );
        assert!(
            !slot.set(State::Unconfigured, None),
            "unchanged: no warning"
        );
        assert!(slot.set(State::Unavailable, None), "a new refusal warns");
        assert!(!slot.set(State::Unavailable, None));
        assert!(slot.set(State::Unconfigured, None));
    }
}
