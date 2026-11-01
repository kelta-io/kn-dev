use kn_saml_sp::config::BootstrapConfig;
use kn_saml_sp::keys::SpKeys;
use kn_saml_sp::provider::resolve;
use kn_saml_sp::store::Stores;
use kn_saml_sp::urls::SpUrls;
use kn_saml_sp::web::{AppState, router};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let path = std::env::args().nth(1).expect("usage: spike-f-sp <config.json>");
    let cfg = BootstrapConfig::load(std::path::Path::new(&path)).unwrap_or_else(|e| panic!("config: {e}"));
    let keys = SpKeys::load(&cfg).unwrap_or_else(|e| panic!("keys: {e}"));
    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("http client");
    let mut providers = HashMap::new();
    for p in &cfg.providers {
        let r = resolve(p, &http).await.unwrap_or_else(|e| panic!("provider {}: {e}", p.registration_key()));
        tracing::info!(reg = %r.reg, source = %r.source, certs = r.signing_certs.len(), "provider ready");
        providers.insert(r.reg.clone(), Arc::new(r));
    }
    let listen = cfg.listen;
    let state = Arc::new(AppState {
        urls: SpUrls { base: cfg.base_url.trim_end_matches('/').to_string() },
        cfg,
        keys,
        providers: RwLock::new(providers),
        stores: Stores::default(),
        http,
    });
    let listener = tokio::net::TcpListener::bind(listen).await.expect("bind");
    tracing::info!(%listen, "spike-f-sp listening");
    axum::serve(listener, router(state)).await.expect("serve");
}
