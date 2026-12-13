//! The split binary's command: `kn-edge [serve]`.
//!
//! `serve` reads the bootstrap config (a problem exits `78`, one line per variable), sets up
//! telemetry, binds the health listener on `KN_EDGE_HEALTH_PORT` when set, runs
//! `KN_EDGE_THREADS` worker threads, and serves the edge on `SERVER_PORT` until a signal.
//! kn-service owns the shutdown timing (`service.shutdown.*`, M6).

use std::net::{Ipv4Addr, SocketAddr};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use kn_edge_core::Edge;
use kn_edge_core::bootstrap::{EdgeConfig, read_split};
use kn_nats::{Nats, NatsOptions};
use kn_service::{BoxError, ServeOptions, Service};

use crate::{AdapterOptions, BUILD, bind, service};

/// `kn-edge [serve]`.
#[derive(Debug, Parser)]
#[command(name = "kn-edge", version)]
pub struct Cli {
    /// The command; `serve` when omitted.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// The commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Serve until a signal.
    Serve,
}

impl Cli {
    /// The command to run.
    pub fn command(&self) -> Command {
        self.command.unwrap_or(Command::Serve)
    }
}

/// The binary's `main`.
pub fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let code = e.exit_code();
            let _ = e.print();
            return ExitCode::from(u8::try_from(code).unwrap_or(2));
        }
    };
    match cli.command() {
        Command::Serve => serve(),
    }
}

fn serve() -> ExitCode {
    let config = match read_split() {
        Ok(config) => config,
        Err(code) => return code,
    };
    let options = ServeOptions {
        listen: config
            .health_port
            .map(|port| vec![SocketAddr::from((Ipv4Addr::UNSPECIFIED, port))])
            .unwrap_or_default(),
        worker_threads: config.threads,
    };
    kn_service::serve_with(BUILD, &config.telemetry, options, |_| Ok(vec![split_service(&config)?]))
}

/// The split topology's service: the edge over core's and kn-identity's internal APIs, NATS, the
/// public listener on `SERVER_PORT` and, with `KN_EDGE_TLS_PORT`, the custom hosts' TLS listener.
fn split_service(config: &EdgeConfig) -> Result<Service, BoxError> {
    let edge = Edge::from_config(config)?;
    let nats = Nats::connect(&config.nats, BUILD.name, NatsOptions::default())?;
    let listener = bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, config.server_port)))
        .map_err(|e| format!("cannot bind SERVER_PORT {}: {e}", config.server_port))?;
    // Kn-dev spec p9/10 R22: the custom hosts' TLS listener, only when its port is set.
    let tls = config
        .tls_port
        .map(|port| {
            bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))
                .map_err(|e| format!("cannot bind KN_EDGE_TLS_PORT {port}: {e}"))
        })
        .transpose()?;
    Ok(service(
        &edge,
        &nats,
        listener,
        tls,
        AdapterOptions {
            upstream_pool_max: config.upstream_pool_max,
        },
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn serve_is_the_default() {
        assert_eq!(Cli::try_parse_from(["kn-edge"]).unwrap().command(), Command::Serve);
        assert_eq!(
            Cli::try_parse_from(["kn-edge", "serve"]).unwrap().command(),
            Command::Serve
        );
        assert!(Cli::try_parse_from(["kn-edge", "migrate"]).is_err());
    }
}
