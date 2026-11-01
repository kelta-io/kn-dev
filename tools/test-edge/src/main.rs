//! `test-edge`: the test stack's stand-in for slice p1/10's edge. Never deployed.

use std::process::ExitCode;
use std::sync::Arc;

use test_edge::app::{Edge, serve};
use test_edge::config::{Config, EXIT_CONFIG};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with_writer(std::io::stderr)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .init();
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(error) => {
            for (variable, problem) in &error.problems {
                tracing::error!(%variable, %problem, "invalid configuration");
            }
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            tracing::error!(%error, "cannot start the runtime");
            return ExitCode::FAILURE;
        }
    };
    runtime.block_on(run(config))
}

async fn run(config: Config) -> ExitCode {
    let listen = config.listen;
    let issuer = config.issuer.base().to_owned();
    let core = format!("{:?}", config.core);
    let identity = format!("{:?}", config.identity);
    let edge = Arc::new(Edge::new(config));
    let listener = match TcpListener::bind(listen).await {
        Ok(listener) => listener,
        Err(error) => {
            tracing::error!(%listen, %error, "cannot bind the listen address");
            return ExitCode::FAILURE;
        }
    };
    tracing::info!(
        %listen,
        %issuer,
        %core,
        %identity,
        kid = edge.signer().kid(),
        "test edge started (test only, never deploy)"
    );
    match serve(listener, edge, shutdown_signal()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "the listener failed");
            ExitCode::FAILURE
        }
    }
}

/// `SIGTERM` (`docker stop`) or `SIGINT`.
async fn shutdown_signal() {
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        () = terminate => {}
    }
    tracing::info!("shutting down");
}
