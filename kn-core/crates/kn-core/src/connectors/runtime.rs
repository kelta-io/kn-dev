//! The connector runtime (kn-dev spec p10/16 R11, R15, R19, R23, R26, R35): the one place that
//! loads a connector, picks its sender, runs [`core_connectors::call::call`] and everything that
//! follows a call: the `connector.attempt` job's tasks (an asynchronous attempt, a poll, the
//! expiry of a pending request, a double's callback) and the retention sweep.
//!
//! Every door (the flow tool, `connector-calls`, the internal route, kn-notify) enters through
//! [`Connectors::call`], so a call cannot differ by door (R30).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use core_connectors::call::{self, Call, CallError, Caller, Correlation, Deps, Outcome, Settings as CallSettings};
use core_connectors::config::{CallerKind, Connector, Kind, Mode, Operation};
use core_connectors::errors::{ErrorName, Failure};
use core_connectors::status::Status;
use core_events::{ConfigDelivery, ConfigDispatcher};
use core_modules::api::ModulesState;
use core_outbox::Emitter;
use core_tenancy::TenantRegistry;
use kn_db::{Db, NodeBinding, TenantScope};
use kn_jobs::{JobQueue, NewJob};
use kn_settings::Settings;
use serde_json::{Value, json};
use uuid::Uuid;

use super::inbound::{self, Delivery};
use super::oauth2::Minter;
use super::sender::{AnySender, ApiSender, ModuleSender};
use super::store::{StoreSettings, TenantStore};
use crate::api_calls::caller::Caller as ApiCaller;

/// The collection whose `ConfigChanged` rebuilds the inbound registry (R21).
pub const CONNECTORS: &str = core_metadata::connectors::COLLECTION;

/// A connector with its operations resolved (R3, R4).
#[derive(Clone, Debug)]
pub struct Loaded {
    /// The item.
    pub connector: Connector,
    /// Its operations: the `apis` item's with the connector's additions, or its own list.
    pub operations: Vec<Operation>,
}

impl Loaded {
    /// The operation `key`.
    pub fn operation(&self, key: &str) -> Option<&Operation> {
        self.operations.iter().find(|op| op.key == key)
    }
}

/// What a door asks for.
#[derive(Clone, Debug)]
pub struct Request {
    /// The connector's name.
    pub connector: String,
    /// The operation's key.
    pub operation: String,
    /// The caller's kind.
    pub caller_kind: CallerKind,
    /// The flow run, install or module id.
    pub caller: String,
    /// The input.
    pub input: Value,
    /// The idempotency key (R12).
    pub idempotency_key: String,
    /// The caller's own record.
    pub correlation: Option<Correlation>,
    /// `options.mode: "async"`.
    pub asynchronous: bool,
    /// The caller's timeout, milliseconds.
    pub timeout_ms: Option<u64>,
}

/// The process's connector runtime.
#[derive(Clone)]
pub struct Connectors {
    db: Db,
    settings: Settings,
    tenants: TenantRegistry,
    emitter: Emitter,
    queue: JobQueue,
    api: ApiCaller,
    minter: Minter,
    modules: ModulesState,
    in_flight: Arc<tokio::sync::Semaphore>,
}

impl std::fmt::Debug for Connectors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connectors").finish_non_exhaustive()
    }
}

/// R34: calls in flight in one process (`connectors.call.max-in-flight`, platform).
const MAX_IN_FLIGHT: usize = 256;

/// The first bad pointer of `input` against `schema`, never a value (R11 step 4).
pub fn validate(schema: &Value, input: &Value) -> Result<(), String> {
    let Ok(validator) = jsonschema::draft202012::options().build(schema) else {
        // A schema that does not build is the connector's own mistake: the call is refused.
        return Err(String::new());
    };
    match validator.iter_errors(input).next() {
        Some(error) => Err(error.instance_path().to_string()),
        None => Ok(()),
    }
}

fn unit() -> f64 {
    // The jitter of a backoff needs no cryptographic source.
    f64::from(Uuid::new_v4().as_u128() as u32) / f64::from(u32::MAX)
}

impl Connectors {
    /// The runtime over its parts, wired once in `service()`.
    #[allow(clippy::too_many_arguments)] // the process's parts, each used by a door
    pub fn new(
        db: Db,
        settings: Settings,
        tenants: TenantRegistry,
        emitter: Emitter,
        queue: JobQueue,
        api: ApiCaller,
        minter: Minter,
        modules: ModulesState,
    ) -> Self {
        Self {
            db,
            settings,
            tenants,
            emitter,
            queue,
            api,
            minter,
            modules,
            in_flight: Arc::new(tokio::sync::Semaphore::new(MAX_IN_FLIGHT)),
        }
    }

    /// The job queue.
    pub fn queue(&self) -> &JobQueue {
        &self.queue
    }

    /// The tenant's database handle.
    pub fn db(&self) -> &Db {
        &self.db
    }

    /// The tenant's emitter.
    pub fn emitter(&self) -> &Emitter {
        &self.emitter
    }

    /// The settings view of `tenant`, the platform's when the tenant's does not read.
    pub async fn settings_view(&self, tenant: &TenantScope) -> kn_settings::View {
        self.settings
            .tenant(tenant.id())
            .await
            .unwrap_or_else(|_| self.settings.platform())
    }

    /// The minter, for the credential test and the self-test.
    pub fn minter(&self) -> &Minter {
        &self.minter
    }

    /// The tenant `scope`'s registry entry.
    pub fn tenant(&self, scope: &TenantScope) -> Option<Arc<core_tenancy::registry::Tenant>> {
        self.tenants.get(scope.id())
    }

    /// The connector `name` of `tenant` with its operations, read now (never a cache: a call
    /// reads the row it acts on).
    pub async fn load(&self, tenant: &TenantScope, name: &str) -> Result<Option<Loaded>, kn_service::BoxError> {
        let mut tx = self
            .db
            .begin_tenant(tenant, NodeBinding::root("kn-core:connectors/load"))
            .await?;
        let loaded = load(&mut tx, name).await?;
        tx.commit().await?;
        Ok(loaded)
    }

    fn sender(&self, tenant: &TenantScope, loaded: &Loaded) -> Result<AnySender, Failure> {
        match loaded.connector.kind {
            Some(Kind::Api) => Ok(AnySender::Api(Box::new(ApiSender::new(
                self.db.clone(),
                self.api.clone(),
                self.minter.clone(),
                tenant.clone(),
                loaded.connector.api.clone().unwrap_or_default(),
            )))),
            Some(Kind::Module) => {
                let entry = self
                    .tenants
                    .get(tenant.id())
                    .ok_or_else(|| Failure::new(ErrorName::Unavailable, "tenant-unknown"))?;
                Ok(AnySender::Module(Box::new(ModuleSender::new(
                    self.modules.clone(),
                    entry,
                    loaded.connector.port.clone().unwrap_or_default(),
                ))))
            }
            None => Err(Failure::new(ErrorName::Unavailable, "connector-incomplete")),
        }
    }

    async fn settings_of(&self, tenant: &TenantScope) -> (CallSettings, StoreSettings, Vec<String>) {
        let platform = self.settings.platform();
        let view = self
            .settings
            .tenant(tenant.id())
            .await
            .unwrap_or_else(|_| platform.clone());
        let call = CallSettings {
            default_timeout: platform.u64_or("connectors.call.default-timeout-seconds", 30),
            max_timeout: platform.u64_or("connectors.call.max-timeout-seconds", 120),
            record_max_bytes: usize::try_from(platform.u64_or("connectors.record.max-bytes", 16_384)).unwrap_or(16_384),
            honor_retry_after: platform.get("connectors.call.honor-retry-after").unwrap_or(true),
            max_pause: platform.u64_or("connectors.call.max-pause-seconds", 300),
        };
        let store = StoreSettings {
            retention_days: u32::try_from(view.u64_or("connectors.requests.retention-days", 90)).unwrap_or(90),
            tenant_per_minute: view.u64_or("connectors.call.max-per-minute", 3000),
            honor_pause: call.honor_retry_after,
        };
        let system: Vec<String> = platform.get("connectors.system-callers").unwrap_or_default();
        (call, store, system)
    }

    fn store(&self, tenant: &TenantScope, settings: StoreSettings) -> TenantStore {
        TenantStore::new(
            self.db.clone(),
            tenant.clone(),
            self.emitter.clone(),
            settings,
            self.queue.clone(),
        )
    }

    /// R11: one call through the call function. The in-flight bound of R34 holds per process.
    pub async fn call(&self, tenant: &TenantScope, request: Request) -> Result<Outcome, CallError> {
        let refuse = |name, cause| CallError::Refused(Failure::new(name, cause));
        let loaded = self
            .load(tenant, &request.connector)
            .await
            .map_err(|e| {
                tracing::warn!(error = %e, "a connector could not be read");
                CallError::Store(core_connectors::call::StoreError(
                    "the connector could not be read".into(),
                ))
            })?
            .ok_or_else(|| refuse(ErrorName::InputInvalid, "unknown-connector"))?;
        let operation = loaded
            .operation(&request.operation)
            .ok_or_else(|| refuse(ErrorName::InputInvalid, "unknown-operation"))?;
        let (call_settings, store_settings, system) = self.settings_of(tenant).await;
        let sender = self.sender(tenant, &loaded).map_err(CallError::Refused)?;
        let store = self.store(tenant, store_settings);
        let deps = Deps {
            store: &store,
            sender: &sender,
            validate,
            settings: call_settings,
            unit,
        };
        // R34: the in-flight bound waits for the call timeout, then fails RateLimited.
        let wait = Duration::from_secs(loaded.connector.timeout_seconds(
            operation,
            call_settings.default_timeout,
            call_settings.max_timeout,
        ));
        let _permit = tokio::time::timeout(wait, self.in_flight.clone().acquire_owned())
            .await
            .map_err(|_| refuse(ErrorName::RateLimited, "in-flight"))?
            .map_err(|_| refuse(ErrorName::Unavailable, "shutting-down"))?;
        let outcome = call::call(
            &deps,
            Call {
                connector: &loaded.connector,
                operation,
                caller: Caller {
                    kind: request.caller_kind,
                    id: &request.caller,
                },
                system_callers: &system,
                input: request.input,
                idempotency_key: request.idempotency_key,
                correlation: request.correlation,
                asynchronous: request.asynchronous,
                timeout_ms: request.timeout_ms,
                now: jiff::Timestamp::now().as_second(),
                secrets: &[],
            },
        )
        .await?;
        if let Err(error) = self.follow_up(tenant, &loaded, operation, &outcome).await {
            tracing::warn!(error = %error, "a connector request's follow-up job could not be enqueued");
        }
        Ok(outcome)
    }

    /// What a finished first attempt leaves behind: a retry's job (R14), a poll (R15), the expiry
    /// of a pending request (R18) and a double's callback (R35).
    pub(super) async fn follow_up(
        &self,
        tenant: &TenantScope,
        loaded: &Loaded,
        operation: &Operation,
        outcome: &Outcome,
    ) -> Result<(), kn_service::BoxError> {
        let mut jobs: Vec<(Duration, Value)> = Vec::new();
        let id = outcome.request_id;
        if outcome.replayed {
            return Ok(());
        }
        if outcome.status == Status::Pending {
            jobs.push((
                Duration::from_secs(loaded.connector.callback_timeout()),
                json!({"task": "expire", "requestId": id, "connector": loaded.connector.name}),
            ));
            if let Some(poll) = &operation.poll {
                jobs.push((
                    Duration::from_secs(poll.every_seconds),
                    json!({"task": "poll", "requestId": id, "connector": loaded.connector.name,
                           "operation": operation.key, "pollOperation": poll.operation,
                           "everySeconds": poll.every_seconds, "maxSeconds": poll.max_seconds,
                           "startedAt": jiff::Timestamp::now().as_second()}),
                ));
            }
        }
        if let Some(callback) = &outcome.callback {
            jobs.push((
                Duration::from_secs(callback.after_seconds),
                json!({"task": "double-callback", "requestId": id, "connector": loaded.connector.name,
                       "status": callback.status, "body": callback.body, "deliveryId": callback.delivery_id}),
            ));
        }
        if let (Some(after), Status::Queued) = (outcome.requeue_after, outcome.status) {
            // A first attempt that waited on a limit: the claim's job already exists and is due
            // at once; the wait is the job's next run.
            let _ = after;
        }
        if jobs.is_empty() {
            return Ok(());
        }
        let mut tx = self
            .db
            .begin_tenant(tenant, NodeBinding::root("kn-core:connectors/follow-up"))
            .await?;
        let context = kn_jobs::NodeContext::system(tx.tenant(), "core.connectors.follow-up");
        for (delay, payload) in jobs {
            self.queue
                .enqueue(
                    &mut tx,
                    &context,
                    NewJob::new(super::ATTEMPT_KIND, payload).after(delay),
                )
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// R26: a request becomes terminal. The awaiting task's signal is delivered by the flow
    /// engine's own `connector-result` waiter (see [`super::signals`]).
    pub fn tenants(&self) -> &TenantRegistry {
        &self.tenants
    }

    /// The settings the receiver reads.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// R23: the same function a vendor's signed message and a module's report run.
    pub async fn receive(
        &self,
        tenant: &TenantScope,
        loaded: &Loaded,
        source: &'static str,
        body: &Value,
        raw: &[u8],
    ) -> Result<inbound::Outcome, core_connectors::call::StoreError> {
        let Some(matching) = loaded
            .connector
            .inbound
            .as_ref()
            .map(core_connectors::config::Inbound::matching)
        else {
            return Err(core_connectors::call::StoreError(
                "the connector takes no inbound".into(),
            ));
        };
        let platform = self.settings.platform();
        let pointers: BTreeMap<String, Vec<String>> = loaded
            .operations
            .iter()
            .map(|op| (op.key.clone(), op.record.response.clone()))
            .collect();
        let delivery = Delivery {
            connector: &loaded.connector.name,
            matching: &matching,
            source,
            body,
            raw,
            response_pointers: &pointers,
            secrets: &[],
            max_bytes: usize::try_from(platform.u64_or("connectors.record.max-bytes", 16_384)).unwrap_or(16_384),
            max_orphans: i64::try_from(platform.u64_or("connectors.events.max-orphans", 1000)).unwrap_or(1000),
        };
        inbound::receive(&self.db, tenant, &self.emitter, &self.queue, &delivery).await
    }

    /// The store of `tenant` with its settings, for the job handler.
    pub(super) async fn store_of(&self, tenant: &TenantScope) -> TenantStore {
        let (_, store_settings, _) = self.settings_of(tenant).await;
        self.store(tenant, store_settings)
    }

    /// The call settings, for the job handler.
    pub(super) async fn call_settings(&self, tenant: &TenantScope) -> CallSettings {
        self.settings_of(tenant).await.0
    }

    /// The sender of `loaded`, for the job handler.
    pub(super) fn sender_of(&self, tenant: &TenantScope, loaded: &Loaded) -> Result<AnySender, Failure> {
        self.sender(tenant, loaded)
    }

    /// The mode of a connector, for the doors.
    pub fn is_double(loaded: &Loaded) -> bool {
        loaded.connector.mode == Mode::Double
    }
}

/// Reads a connector row and resolves its operations (R3, R4).
pub async fn load(tx: &mut kn_db::TenantTx<'_>, name: &str) -> Result<Option<Loaded>, sqlx::Error> {
    let row: Option<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('name', name, 'kind', kind, 'api', api, 'module', module, 'port', port, \
             'operations', operations, 'operationSettings', operation_settings, 'enabled', enabled, \
             'mode', mode, 'allowedCallers', allowed_callers, 'retry', retry, 'limits', limits, \
             'record', record, 'inbound', inbound, 'callbackTimeoutSeconds', callback_timeout_seconds, \
             'timeoutSeconds', timeout_seconds) \
         FROM connector WHERE tenant_id = $1 AND name = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(name)
    .fetch_optional(tx.conn())
    .await?;
    let Some(Value::Object(members)) = row else {
        return Ok(None);
    };
    let members: serde_json::Map<String, Value> = members.into_iter().filter(|(_, v)| !v.is_null()).collect();
    let Ok(connector) = serde_json::from_value::<Connector>(Value::Object(members)) else {
        return Ok(None);
    };
    let operations = match (&connector.kind, &connector.api) {
        (Some(Kind::Api), Some(api)) => {
            let items: Option<Value> =
                sqlx::query_scalar("SELECT operations FROM api WHERE tenant_id = $1 AND name = $2")
                    .bind(tx.tenant().as_uuid())
                    .bind(api)
                    .fetch_optional(tx.conn())
                    .await?;
            let items = items.and_then(|v| v.as_array().cloned()).unwrap_or_default();
            core_metadata::connectors::resolve_api_operations(&connector, api, &items)
        }
        _ => connector.operations.clone(),
    };
    Ok(Some(Loaded { connector, operations }))
}

/// Follows `connectors` for the inbound registry (rule 3): see [`super::registry`].
pub fn follow(dispatcher: ConfigDispatcher, registry: super::registry::Registry) -> ConfigDispatcher {
    dispatcher.on(CONNECTORS, move |delivery: ConfigDelivery| {
        let registry = registry.clone();
        async move { registry.apply(&delivery).await }
    })
}
