//! Core's realtime socket (spec p2/02 → Core): the `core-realtime` service wired with the record
//! routes' gate and engine, its `ConfigChanged` handlers and its tasks.

#[cfg(test)]
mod it;

use std::collections::BTreeSet;
use std::sync::Arc;

use core_authz::RecordGate;
use core_events::ConfigDispatcher;
use core_model::{Kind, SystemCollectionRegistry};
use core_query::Engine;
use core_realtime::{Parts, Realtime};
use core_tenancy::{TENANTS, TenantRegistry};
use kn_db::Db;
use kn_settings::Settings;

/// Core's realtime service.
pub type CoreRealtime = Realtime<RecordGate>;

/// The realtime service of this replica: the record routes' gate and engine, and the tenant
/// registry's routable answer.
pub fn service(gate: RecordGate, engine: Engine, db: Db, settings: Settings, tenants: TenantRegistry) -> CoreRealtime {
    let routable = Arc::new(move |tenant| tenants.get(tenant).is_some_and(|t| t.is_routable()));
    Realtime::new(Parts {
        gate,
        engine,
        db,
        settings,
        routable,
    })
}

/// The config names the realtime handler follows: every config-kind system collection (profiles,
/// grants, collection definitions, … are all config: spec p2/02 D8), `tenants`, and every name
/// the dispatcher already follows.
pub fn config_names(dispatcher: &ConfigDispatcher, registry: &SystemCollectionRegistry) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = dispatcher.collections().map(str::to_owned).collect();
    names.insert(TENANTS.to_owned());
    names.extend(
        registry
            .package()
            .collections
            .iter()
            .filter(|c| c.kind == Kind::Config)
            .map(|c| c.name.clone()),
    );
    names
}

/// Registers the realtime handler last on each of [`config_names`], so it runs after this
/// replica's registries applied the change (rule 3: the scope recompute happens only here and in
/// the principal invalidation handler).
pub fn follow(
    mut dispatcher: ConfigDispatcher,
    registry: &SystemCollectionRegistry,
    realtime: &CoreRealtime,
) -> ConfigDispatcher {
    for name in config_names(&dispatcher, registry) {
        let realtime = realtime.clone();
        dispatcher = dispatcher.on(&name, move |delivery| {
            let realtime = realtime.clone();
            async move { realtime.on_config(delivery).await }
        });
    }
    dispatcher
}
