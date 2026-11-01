//! `kn-oidc-spike`: reads `KN_OIDC_CONFIG` (a JSON bootstrap config), refuses to start on any
//! invalid value, and serves the provider over TLS (rustls on aws-lc-rs).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use hyper_util::service::TowerToHyperService;
use kn_oidc_spike::config::{BootstrapConfig, Seed, TlsConfig};
use kn_oidc_spike::keys::SigningKeys;
use kn_oidc_spike::{AppState, router};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tracing_subscriber::EnvFilter;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), BoxError> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let path: PathBuf = std::env::var_os("KN_OIDC_CONFIG")
        .map(PathBuf::from)
        .ok_or("KN_OIDC_CONFIG is not set")?;
    let cfg = BootstrapConfig::load(&path)?;
    let keys = SigningKeys::from_jwk_set(&std::fs::read_to_string(&cfg.jwk_set_path)?)?;
    let seed = Seed::load(&cfg.seed_path)?;
    tracing::info!(
        issuer = %cfg.issuer,
        kid = keys.kid(),
        clients = seed.clients.len(),
        users = seed.users.len(),
        "starting"
    );
    let state = AppState::new(cfg.issuer.clone(), seed, keys);

    let sweeper = state.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            tick.tick().await;
            sweeper.0.store.sweep();
        }
    });

    let app = router(state);
    let listener = TcpListener::bind(cfg.bind).await?;
    tracing::info!(addr = %cfg.bind, tls = cfg.tls.is_some(), "listening");
    match &cfg.tls {
        Some(tls) => serve_tls(listener, app, tls_acceptor(tls)?).await,
        None => {
            axum::serve(listener, app)
                .with_graceful_shutdown(shutdown())
                .await?;
            Ok(())
        }
    }
}

fn tls_acceptor(tls: &TlsConfig) -> Result<TlsAcceptor, BoxError> {
    let certs: Vec<CertificateDer<'static>> =
        CertificateDer::pem_file_iter(&tls.cert_pem)?.collect::<Result<_, _>>()?;
    let key = PrivateKeyDer::from_pem_file(&tls.key_pem)?;
    let mut config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(certs, key)?;
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}

async fn serve_tls(
    listener: TcpListener,
    app: axum::Router,
    acceptor: TlsAcceptor,
) -> Result<(), BoxError> {
    let stop = shutdown();
    tokio::pin!(stop);
    loop {
        tokio::select! {
            () = &mut stop => break,
            accepted = listener.accept() => {
                let (tcp, peer) = match accepted {
                    Ok(x) => x,
                    Err(e) => { tracing::warn!(error = %e, "accept failed"); continue; }
                };
                let acceptor = acceptor.clone();
                let app = app.clone();
                tokio::spawn(async move {
                    let tls = match tokio::time::timeout(Duration::from_secs(10), acceptor.accept(tcp)).await {
                        Ok(Ok(s)) => s,
                        Ok(Err(e)) => { tracing::debug!(%peer, error = %e, "TLS handshake failed"); return; }
                        Err(_) => { tracing::debug!(%peer, "TLS handshake timed out"); return; }
                    };
                    let svc = TowerToHyperService::new(app);
                    if let Err(e) = Builder::new(TokioExecutor::new())
                        .serve_connection_with_upgrades(TokioIo::new(tls), svc)
                        .await
                    {
                        tracing::debug!(%peer, error = %e, "connection ended with an error");
                    }
                });
            }
        }
    }
    tracing::info!("shutting down");
    Ok(())
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = term => {},
    }
}
