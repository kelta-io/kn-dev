//! The action engine of calculation kinds (kn-dev spec p10/06 R2, R14, R31): a kind's
//! `engine: {type: action, tool}` names a `pure: true` action of the module that owns the kind
//! (`module:<id>`), called over the install's signed HTTP call, outside any flow run. The digest a
//! run records is the action's manifest entry's; after the module changes the action, a run that
//! recorded the old one finds no engine (`ENGINE_UNAVAILABLE`).

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use core_modules::api::ModulesState;
use core_modules::pure_action::{self, Described, Failure};
use core_tenancy::registry::TenantRegistry;
use futures::future::BoxFuture;
use kn_db::{TenantId, TenantScope};
use serde_json::Value;
use uuid::Uuid;

use super::{Engine, Engines, Verdict};

/// The module host, set once `main()` has built it (the calculations state is built first).
#[derive(Clone, Default)]
pub struct HostSlot(Arc<OnceLock<ModulesState>>);

impl HostSlot {
    /// An empty slot.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Puts the module host in the slot; `false` when it was set already.
    pub fn set(&self, state: ModulesState) -> bool {
        self.0.set(state).is_ok()
    }
}

/// Engines of `{type: action}` kinds.
pub struct ActionEngines {
    host: HostSlot,
    tenants: TenantRegistry,
}

impl ActionEngines {
    /// The engines over the module host in `host`.
    #[must_use]
    pub fn new(host: HostSlot, tenants: TenantRegistry) -> Arc<Self> {
        Arc::new(Self { host, tenants })
    }
}

impl Engines for ActionEngines {
    fn engine<'a>(
        &'a self,
        tenant: TenantId,
        engine: &'a Value,
        recorded: Option<&'a Value>,
    ) -> BoxFuture<'a, Option<Arc<dyn Engine>>> {
        Box::pin(async move {
            if engine.get("type").and_then(Value::as_str) != Some("action") {
                return None;
            }
            let module = engine.get("owner")?.as_str()?.strip_prefix("module:")?.to_owned();
            let tool = engine.get("tool")?.as_str()?;
            let key = tool.strip_prefix(&format!("{module}."))?.to_owned();
            let host = self.host.0.get()?.clone();
            let scope = self.tenants.get(tenant)?.scope();
            let described = pure_action::describe(&host, &scope, &module, &key).await?;
            if recorded
                .and_then(|record| record.get("digest"))
                .and_then(Value::as_str)
                .is_some_and(|digest| digest != described.digest)
            {
                return None;
            }
            Some(Arc::new(ActionEngine {
                host,
                scope,
                module,
                key,
                described,
            }) as Arc<dyn Engine>)
        })
    }
}

struct ActionEngine {
    host: ModulesState,
    scope: TenantScope,
    module: String,
    key: String,
    described: Described,
}

impl Engine for ActionEngine {
    fn digest(&self) -> String {
        self.described.digest.clone()
    }

    fn module_version(&self) -> Option<String> {
        Some(self.described.module_version.clone())
    }

    fn calculate<'a>(&'a self, input: &'a str, timeout: Duration) -> BoxFuture<'a, Verdict> {
        Box::pin(async move {
            // One call per document: the id is the document's, so a repeat of one subject's call
            // (a retried chunk) is the same call to the module.
            let call_id = Uuid::new_v5(&Uuid::NAMESPACE_OID, input.as_bytes());
            match pure_action::call(
                &self.host,
                &self.scope,
                &self.module,
                &self.key,
                call_id,
                input,
                timeout,
            )
            .await
            {
                Ok(value) => Verdict::Ok(value),
                Err(Failure::Refused { code, cause }) => Verdict::Refused { code, cause },
                Err(Failure::Unavailable(cause) | Failure::Failed(cause)) => Verdict::Failed(cause),
            }
        })
    }
}
