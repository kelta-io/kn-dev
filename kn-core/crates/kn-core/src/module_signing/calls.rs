//! The module call client of a core process (kn-dev spec p4/02 C11, C22). **Security path**
//! (module-host code).
//!
//! `serve` builds one [`CallClient`] per process: the guarded egress client of
//! [`core_modules::call::egress`] (never a loopback or link-local address), the module signing
//! rings and the principal-token client of kn-identity's internal listener. The background task
//! [`TOKEN_INVALIDATIONS`] follows `kn.inval.principal.>` so a suspended or retired principal's
//! token leaves the cache; until it is subscribed, no token is cached.

use std::sync::Arc;

use core_modules::call::CallClient;
use core_modules::signing::Rings;
use core_modules::token::{self, Metrics, TokenClient};
use kn_config::{Live, Secret};
use kn_nats::{BroadcastSettings, Nats};
use kn_service::{BackgroundTask, BoxError};
use kn_settings::Settings;

use crate::config::Outbound;

/// The background task that follows principal invalidations.
pub const TOKEN_INVALIDATIONS: &str = "module token invalidations";

/// The process's module call client and its invalidation task; `None` without
/// [`Outbound::principal_tokens`] (a process that makes no module call).
pub fn client(
    rings: &Rings,
    settings: &Settings,
    outbound: &Outbound,
    lookup: core_modules::call::SharedLookup,
    internal_token: &Secret<String>,
    nats: &Nats,
    broadcast: Live<BroadcastSettings>,
) -> Result<Option<(CallClient, BackgroundTask)>, BoxError> {
    let Some(principal_tokens) = &outbound.principal_tokens else {
        return Ok(None);
    };
    let tokens = TokenClient::new(
        &principal_tokens.identity_internal_url,
        internal_token.clone(),
        &principal_tokens.issuer_base,
        rings.clone(),
        settings.clone(),
        Metrics::global(),
    )
    .map_err(BoxError::from)?;
    let egress = core_modules::call::egress_with(&outbound.egress_roots, lookup).map_err(BoxError::from)?;
    let calls = CallClient::new(Arc::new(egress), rings.clone(), tokens.clone(), settings.clone());
    let nats = nats.clone();
    let task = BackgroundTask::critical(TOKEN_INVALIDATIONS, move |cancel| {
        let (nats, tokens, broadcast) = (nats.clone(), tokens.clone(), broadcast.clone());
        async move {
            let subscription = token::subscribe(&nats, broadcast, &cancel)
                .await
                .map_err(BoxError::from)?;
            token::run(subscription, tokens, cancel).await;
            Ok(())
        }
    });
    Ok(Some((calls, task)))
}
