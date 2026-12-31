//! `kn serve`: the edge in front of Core, Identity and Notify, in one process (spec p1/01 Q10; spec p1/10
//! → Bootstrap config, Forwarding → Assertion → All-in-one).
//!
//! - The edge holds the public listener on `SERVER_PORT` (and the health-only listener on
//!   `KN_EDGE_HEALTH_PORT` when set).
//! - Core, Identity and Notify serve one loopback listener on an ephemeral port ([`LOOPBACK`]), which
//!   only the edge calls. `main()` hands its bound address to the edge as the `kn-core` and
//!   `kn-identity` and `kn-notify` upstreams (routes and internal API), to Identity/Notify as Core's
//!   address unless `KN_CORE_URL` is set (identity's mail goes through core's
//!   `POST /internal/port-calls` there, spec p4/07 C9, C25), and to Core as kn-notify's native
//!   address `http://127.0.0.1:<port>/modules/kn-notify` (`KN_NATIVE_MODULE_URLS`, spec p4/07 C16:
//!   its action, job, port and `smtp-login` credential test are signed native calls, C15) and
//!   kn-identity's `…/modules/kn-identity` (its retention job, kn-dev spec p5/08 C24). Core's
//!   vault capability route (`/internal/vault/**`, spec p3/05 C14) is an internal route of that
//!   listener; the edge never forwards `/internal/**` or `/modules/**`.
//! - Core's outbound TLS roots (`KN_TLS_EXTRA_CA_FILE`, spec p3/05 C18) are read once here.
//! - The edge's signing key is the key the in-process `Kn-Assertion` verifiers trust: its public
//!   half goes into the bootstrap's `assertion_public_keys`, so `KN_ASSERTION_PUBLIC_KEYS` may be
//!   unset. When it is set, it must list that key (exit `78`).
//!
//! This module builds the trust between the edge and the services behind it: a security path
//! (CLAUDE.md rule 10, `.github/CODEOWNERS`).

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::process::ExitCode;
use std::sync::Arc;

use kn_config::{Bootstrap, ConfigError, ConfigErrors, EXIT_CONFIG};
use kn_core::tenancy::CoreSegments;
use kn_edge::AdapterOptions;
use kn_edge_core::Edge;
use kn_edge_core::assertion::Signer;
use kn_edge_core::bootstrap::{EdgeConfig, Topology as EdgeTopology, UpstreamUrl};
use kn_identity::config::{IdentityConfig, Topology};
use kn_nats::{Nats, NatsOptions};
use kn_service::assertion::AssertionKeys;
use kn_service::{BoxError, Intake, IntakeContext, ServeOptions, Service};
use tokio::net::TcpListener;
use url::Url;

use crate::{BUILD, MIGRATE_COMMAND};

/// The variable that lists the keys `Kn-Assertion` verifiers trust (spec p1/06).
pub const ASSERTION_PUBLIC_KEYS: &str = "KN_ASSERTION_PUBLIC_KEYS";

/// Where core and identity listen: the loopback address, an ephemeral port (spec p1/01 Q10).
/// Nothing outside the process reaches it; the edge is its only client.
pub const LOOPBACK: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

/// The health-only listener's intake name (in logs).
pub const HEALTH_LISTENER: &str = "edge-health-listener";

/// The validated config of `kn serve`: kn-sdk-rust's bootstrap, kn-identity's values and
/// kn-edge's. Only [`config_from`] builds it, so its bootstrap always trusts the edge's key.
#[derive(Debug, Clone)]
pub struct ServeConfig {
    bootstrap: Bootstrap,
    identity: IdentityConfig,
    notify: kn_notify::config::Config,
    /// kn-observability's values (spec p5/17 C28), before `main()` wires core's address.
    observability: kn_observability::config::Config,
    /// kn-mcp's values (kn-dev spec p5/14 C21), before `main()` wires core's address and the
    /// edge's.
    mcp: kn_mcp::config::Config,
    /// kn-files' values (kn-dev spec p6/04 C1), before `main()` wires core's address.
    files: kn_files::config::Config,
    /// `KN_CORE_INTERNAL_URL` is unset: kn-files calls core on the loopback listener.
    files_core_placeholder: bool,
    /// `KN_CORE_INTERNAL_URL` is unset: kn-mcp calls core on the loopback listener.
    mcp_core_placeholder: bool,
    edge: EdgeConfig,
    /// Core's field keys (spec p2/21): `KELTA_ENCRYPTION_KEY` and `KELTA_ENCRYPTION_KEY_PREVIOUS`.
    field_keys: Arc<kn_core::config::FieldKeys>,
    /// Core's outbound TLS roots (spec p3/05 C18): the webpki roots plus `KN_TLS_EXTRA_CA_FILE`.
    egress_roots: Arc<kn_core::config::EgressRoots>,
    /// Core's ACME roots (kn-dev spec p9/10 R15): webpki plus `KN_DOMAINS_ACME_CA_FILE`.
    acme_roots: Arc<kn_core::config::EgressRoots>,
    /// The push services browsers enroll at (kn-dev spec p6/14 R12, R16); kn-notify's config reads
    /// the same two variables.
    web_push: kn_core::config::WebPushProviders,
    /// `KN_CORE_URL` is set: identity calls core there instead of on the loopback listener.
    core_url_set: bool,
    /// `KN_CORE_INTERNAL_URL` is unset: kn-observability calls core on the loopback listener.
    observability_core_placeholder: bool,
}

impl ServeConfig {
    /// kn-sdk-rust's bootstrap; its `assertion_public_keys` list the edge's key.
    pub fn bootstrap(&self) -> &Bootstrap {
        &self.bootstrap
    }

    /// kn-identity's values, before `main()` wires core's address ([`services`]).
    pub fn identity(&self) -> &IdentityConfig {
        &self.identity
    }

    /// kn-edge's values, before `main()` wires the upstreams ([`services`]).
    pub fn edge(&self) -> &EdgeConfig {
        &self.edge
    }

    /// Identity's config with core's address: the loopback listener, unless `KN_CORE_URL` is set.
    fn identity_on(&self, loopback: &UpstreamUrl) -> IdentityConfig {
        let mut identity = self.identity.clone();
        identity.egress_roots = Arc::clone(&self.egress_roots);
        if !self.core_url_set {
            identity.core_url = loopback.url().clone();
        }
        identity
    }

    /// Core's outbound values: its TLS roots, kn-notify's native address on the loopback listener
    /// (spec p4/07 C16: `{loopback}/modules/kn-notify`, where kn-notify's module routes join the
    /// listener), and identity's `POST /internal/oauth2/token` there too, for the principal tokens
    /// of module calls, with the issuer base their grants' `aud` names (spec p4/02 C22). An
    /// explicit `KN_NATIVE_MODULE_URLS` or `KN_IDENTITY_INTERNAL_URL` is refused.
    fn outbound_on(&self, loopback: &UpstreamUrl) -> Result<kn_core::config::Outbound, BoxError> {
        let notify = loopback.url().join(kn_notify::module_calls::BASE_PATH)?;
        // Kn-dev spec p5/08 C24: kn-identity's native job is a module route on the same listener;
        // its module id is its build name. Kn-dev spec p5/17 C32: kn-observability's routes join
        // the loopback listener too.
        let identity = loopback.url().join(kn_identity::retention::BASE_PATH)?;
        let observability = loopback.url().join(kn_observability::wiring::BASE_PATH)?;
        // Kn-dev spec p5/14 C21: kn-mcp's route `mcp` joins the loopback listener too.
        let mcp = loopback.url().join(kn_mcp::wiring::BASE_PATH)?;
        // Kn-dev spec p6/04 C1: kn-files' routes, port and job join it as well.
        let files = loopback.url().join(kn_files::wiring::BASE_PATH)?;
        Ok(kn_core::config::Outbound {
            egress_roots: Arc::clone(&self.egress_roots),
            acme_roots: Arc::clone(&self.acme_roots),
            web_push: self.web_push.clone(),
            native_modules: kn_core::config::native_modules_from(Some(&format!(
                "{}={notify},{}={identity},{}={observability},{}={mcp},{}={files}",
                kn_notify::package::MODULE_ID,
                kn_identity::BUILD.name,
                kn_observability::package::MODULE_ID,
                kn_mcp::package::MODULE_ID,
                kn_files::package::MODULE_ID
            )))?,
            principal_tokens: Some(kn_core::config::PrincipalTokens {
                identity_internal_url: loopback.url().clone(),
                issuer_base: self.identity.issuer.as_str().to_owned(),
            }),
        })
    }

    /// What [`services`] hands `kn_core::service` as its outbound values when the loopback
    /// listener is bound at `loopback`. `kn/tests/modules.rs` builds core's principal-token
    /// client from it, so the test mints through the addresses `kn serve` wires (spec p4/02 C22).
    ///
    /// # Errors
    ///
    /// `loopback` does not make an upstream URL.
    pub fn core_outbound(&self, loopback: SocketAddr) -> Result<kn_core::config::Outbound, BoxError> {
        self.outbound_on(&UpstreamUrl::parse(&format!("http://{loopback}"))?)
    }

    /// Notify's Core address uses the same explicit override or shared loopback as Identity.
    fn notify_on(&self, loopback: &UpstreamUrl) -> kn_notify::config::Config {
        let mut notify = self.notify.clone();
        if !self.core_url_set {
            notify.core_url = loopback.url().clone();
        }
        notify
    }

    /// kn-observability's core address: always the loopback listener's internal API (spec p5/17
    /// C28), unless `KN_CORE_INTERNAL_URL` names another.
    fn observability_on(&self, loopback: &UpstreamUrl) -> kn_observability::config::Config {
        let mut observability = self.observability.clone();
        if self.observability_core_placeholder {
            observability.core_url = loopback.url().clone();
        }
        observability
    }

    /// kn-files' core address: the loopback listener's internal API (kn-dev spec p6/04 C1),
    /// unless `KN_CORE_INTERNAL_URL` names another.
    fn files_on(&self, loopback: &UpstreamUrl) -> kn_files::config::Config {
        let mut files = self.files.clone();
        if self.files_core_placeholder {
            files.core_url = loopback.url().clone();
        }
        files
    }

    /// kn-mcp's core address (the loopback listener's internal API, unless `KN_CORE_INTERNAL_URL`
    /// names another) and its API base: the edge's own public listener on loopback, `public`,
    /// unless `KN_MODULE_API_BASE` is set (kn-dev spec p5/14 C21).
    fn mcp_on(&self, loopback: &UpstreamUrl, public: SocketAddr) -> kn_mcp::config::Config {
        let mut mcp = self.mcp.clone();
        if self.mcp_core_placeholder {
            mcp.core_url = loopback.url().clone();
        }
        if let Ok(edge) = Url::parse(&format!("http://{}:{}", Ipv4Addr::LOCALHOST, public.port())) {
            mcp.set_api_base(&edge);
        }
        mcp
    }

    /// The edge's config with every in-process upstream on the loopback listener. The shell
    /// (`KN_SHELL_URL`) never runs in `kn` and keeps its own address.
    fn edge_on(&self, loopback: &UpstreamUrl) -> EdgeConfig {
        let mut edge = self.edge.clone();
        edge.upstreams.core = Some(loopback.clone());
        edge.upstreams.notify = Some(loopback.clone());
        edge.upstreams.identity = Some(loopback.clone());
        edge.upstreams.identity_internal = Some(loopback.clone());
        edge
    }
}

/// The trimmed value, `None` when unset or blank (kn-config's rule).
fn raw<'a>(vars: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
    vars.get(name).map(|v| v.trim()).filter(|v| !v.is_empty())
}

fn problem(variable: &str, problem: impl Into<String>) -> ConfigErrors {
    ConfigErrors(vec![ConfigError {
        variable: variable.to_owned(),
        problem: problem.into(),
    }])
}

/// The four configs of `kn serve`, from the same variables:
///
/// - kn-edge's [`EdgeConfig`] (all-in-one: the upstream addresses are not read);
/// - [`Bootstrap`], which accepts the `KN_*` names of [`crate::DECLARED_VARS`] (kn-identity's and
///   kn-edge's) and still refuses any other unknown one, with `KN_ASSERTION_PUBLIC_KEYS` set to
///   the public half of the edge's signing key when it is unset;
/// - [`IdentityConfig`] and Notify config, each reading only its own values;
/// - core's field-key ring (spec p2/21) from the bootstrap's encryption key and
///   `KELTA_ENCRYPTION_KEY_PREVIOUS`.
///
/// Every problem of all of them, never a value.
pub fn config_from<I, K, V>(vars: I) -> Result<ServeConfig, Vec<ConfigErrors>>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<String>,
    V: Into<String>,
{
    let all: BTreeMap<String, String> = vars.into_iter().map(|(k, v)| (k.into(), v.into())).collect();
    let core_url_set = raw(&all, kn_identity::config::CORE_URL).is_some();

    let mut edge = EdgeConfig::from_vars(&all, EdgeTopology::AllInOne);
    // The edge reaches identity and notify in process, core's principal-token client reaches
    // identity there (spec p4/02 C22) and core's native calls reach kn-notify there (spec p4/07
    // C16): an address for any of them would be silently ignored.
    let ignored: Vec<ConfigError> = [
        kn_edge_core::bootstrap::IDENTITY_URL,
        kn_edge_core::bootstrap::IDENTITY_INTERNAL_URL,
        kn_edge_core::bootstrap::NOTIFY_URL,
        kn_core::config::NATIVE_MODULE_URLS,
    ]
    .into_iter()
    .filter(|name| raw(&all, name).is_some())
    .map(|name| ConfigError {
        variable: name.to_owned(),
        problem: "is not read by kn serve: module services run in the same process".to_owned(),
    })
    .collect();
    if !ignored.is_empty() {
        edge = match edge {
            Ok(_) => Err(ConfigErrors(ignored)),
            Err(mut errors) => {
                errors.0.extend(ignored);
                Err(errors)
            }
        };
    }
    let signer = match &edge {
        Ok(edge) => Some(Signer::from_pem(&edge.assertion_signing_key)),
        Err(_) => None,
    };
    let keys_set = raw(&all, ASSERTION_PUBLIC_KEYS).is_some();
    let mut bootstrap_vars = all.clone();
    if !keys_set && let Some(Ok(signer)) = &signer {
        bootstrap_vars.insert(ASSERTION_PUBLIC_KEYS.to_owned(), signer.public_key_pem());
    }
    let mut bootstrap = Bootstrap::from_vars_with(bootstrap_vars, crate::DECLARED_VARS);
    if !keys_set && let Err(errors) = &mut bootstrap {
        // Unset is allowed; the edge's own error names its missing or bad signing key.
        errors.0.retain(|e| e.variable != ASSERTION_PUBLIC_KEYS);
    }
    let mut trust = Ok(());
    match (&signer, &bootstrap) {
        (Some(Err(e)), _) => trust = Err(problem(kn_edge_core::bootstrap::SIGNING_KEY, e.clone())),
        (Some(Ok(signer)), Ok(bootstrap)) => {
            let trusted = AssertionKeys::from_pems(&bootstrap.assertion_public_keys);
            if !trusted.is_ok_and(|keys| keys.kids().contains(&signer.kid())) {
                trust = Err(problem(
                    ASSERTION_PUBLIC_KEYS,
                    "must list the public key of the edge's signing key (KN_EDGE_ASSERTION_SIGNING_KEY_FILE \
                     or KN_EDGE_ASSERTION_SIGNING_KEY), or be unset",
                ));
            }
        }
        _ => {}
    }

    let port = bootstrap.as_ref().map_or(8080, |b| b.server_port);
    // A placeholder that only satisfies the reader: `services` sets core's real address, the
    // loopback listener, unless KN_CORE_URL is set.
    let placeholder = Url::parse(&format!("http://{}", LOOPBACK.ip())).ok();
    let identity = IdentityConfig::from_vars(&all, Topology::AllInOne, port, placeholder.clone());
    // Identity's federation client reads `KN_TLS_EXTRA_CA_FILE` too (spec p5/06 C8); Core reports
    // it, and `identity_on` hands identity core's roots.
    // Identity reads `KELTA_ENCRYPTION_KEY_PREVIOUS` too (kn-dev spec p5/05 C5): its TOTP seeds
    // ride core's ring, which reports a bad value.
    let identity = identity.map_err(|mut errors| {
        errors.0.retain(|e| {
            e.variable != kn_core::config::EXTRA_CA_FILE && e.variable != kn_identity::config::ENCRYPTION_KEY_PREVIOUS
        });
        errors
    });
    let notify =
        kn_notify::config::Config::from_vars(&all, kn_notify::config::Topology::AllInOne, port, placeholder.clone());
    let observability_core_placeholder = raw(&all, kn_observability::config::CORE_INTERNAL_URL).is_none();
    let observability = kn_observability::config::Config::from_vars(
        &all,
        kn_observability::config::Topology::AllInOne,
        placeholder.clone(),
    );
    // Kn-dev spec p5/14 C21: kn-mcp's API base defaults to the edge's public listener on
    // loopback; `services` sets its bound port.
    let mcp_core_placeholder = raw(&all, kn_mcp::config::CORE_INTERNAL_URL).is_none();
    let edge_loopback = Url::parse(&format!("http://{}:{port}", Ipv4Addr::LOCALHOST)).ok();
    let files_core_placeholder = raw(&all, kn_files::config::CORE_INTERNAL_URL).is_none();
    let files = kn_files::config::Config::from_vars(&all, kn_files::config::Topology::AllInOne, placeholder.clone());
    let mcp = kn_mcp::config::Config::from_vars(&all, kn_mcp::config::Topology::AllInOne, placeholder, edge_loopback);
    // Core and Notify both read `KN_TLS_EXTRA_CA_FILE` (kn-egress's declaration); Core reports it.
    let notify = notify.map_err(|mut errors| {
        errors.0.retain(|e| {
            e.variable != kn_core::config::EXTRA_CA_FILE && e.variable != kn_core::config::WEB_PUSH_STANDIN_VAR.name
        });
        errors
    });
    // Both read `KN_WEB_PUSH_STANDIN` as well (kn-dev spec p6/14 R16); Core reports it.
    let web_push = kn_core::config::web_push_from(
        raw(&all, kn_core::config::WEB_PUSH_STANDIN_VAR.name),
        raw(&all, kn_core::config::ISSUER_URI),
    );
    let egress_roots = kn_core::config::egress_roots_from(raw(&all, kn_core::config::EXTRA_CA_FILE)).map(Arc::new);
    let acme_roots = kn_core::config::acme_roots_from(raw(&all, kn_core::config::ACME_CA_FILE)).map(Arc::new);
    // One result for the outbound values, so the match below keeps its shape.
    let egress_roots = match (egress_roots, acme_roots, web_push) {
        (Ok(egress), Ok(acme), Ok(web_push)) => Ok((egress, acme, web_push)),
        (egress, acme, web_push) => Err(ConfigErrors(
            [egress.err(), acme.err(), web_push.err()]
                .into_iter()
                .flatten()
                .flat_map(|e| e.0)
                .collect(),
        )),
    };
    let field_keys = match &bootstrap {
        Ok(bootstrap) => kn_core::config::field_keys_from(
            bootstrap.encryption_key.expose(),
            raw(&all, kn_core::config::PREVIOUS_KEYS),
        )
        .map(Arc::new),
        // The bootstrap's own error names a missing or bad current key.
        Err(_) => Err(ConfigErrors(Vec::new())),
    };
    match (
        bootstrap,
        identity,
        (notify, observability, mcp, files),
        edge,
        trust,
        field_keys,
        egress_roots,
    ) {
        (
            Ok(bootstrap),
            Ok(identity),
            (Ok(notify), Ok(observability), Ok(mcp), Ok(files)),
            Ok(edge),
            Ok(()),
            Ok(field_keys),
            Ok((egress_roots, acme_roots, web_push)),
        ) => Ok(ServeConfig {
            bootstrap,
            identity,
            notify,
            observability,
            mcp,
            mcp_core_placeholder,
            files,
            files_core_placeholder,
            edge,
            field_keys,
            egress_roots,
            acme_roots,
            web_push,
            core_url_set,
            observability_core_placeholder,
        }),
        (bootstrap, identity, (notify, observability, mcp, files), edge, trust, field_keys, egress_roots) => Err([
            bootstrap.err(),
            identity.err(),
            notify.err(),
            observability.err(),
            mcp.err(),
            files.err(),
            edge.err(),
            trust.err(),
            field_keys.err(),
            egress_roots.err(),
        ]
        .into_iter()
        .flatten()
        .filter(|errors| !errors.0.is_empty())
        .collect()),
    }
}

/// [`config_from`] on the process environment; a problem prints one line each and exits `78`.
pub fn read_config() -> Result<ServeConfig, ExitCode> {
    config_from(kn_edge_core::bootstrap::env_vars()).map_err(|problems| {
        for errors in problems {
            for line in errors.to_string().lines() {
                eprintln!("config error: {line}");
            }
        }
        ExitCode::from(EXIT_CONFIG)
    })
}

/// The sockets of `kn serve`, bound inside the runtime.
#[derive(Debug)]
pub struct Listeners {
    /// The bound address of the loopback listener of core and identity ([`LOOPBACK`]).
    pub loopback: SocketAddr,
    /// The edge's public listener (`SERVER_PORT`).
    pub public: TcpListener,
    /// The health-only listener (`KN_EDGE_HEALTH_PORT`), when set.
    pub health: Option<TcpListener>,
    /// The custom hosts' TLS listener (`KN_EDGE_TLS_PORT`, kn-dev spec p9/10 R22), when set.
    pub tls: Option<TcpListener>,
}

impl Listeners {
    /// Binds `SERVER_PORT`, `KN_EDGE_HEALTH_PORT` and `KN_EDGE_TLS_PORT` on every interface; `loopback` is the bound
    /// address of the process's [`LOOPBACK`] listener. Call it inside the runtime.
    pub fn bind(config: &ServeConfig, loopback: SocketAddr) -> Result<Self, BoxError> {
        let on = |port: u16, name: &str| {
            kn_edge::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))
                .map_err(|e| BoxError::from(format!("cannot bind {name} {port}: {e}")))
        };
        let public = on(config.edge.server_port, "SERVER_PORT")?;
        let health = match config.edge.health_port {
            Some(port) => Some(on(port, kn_edge_core::bootstrap::HEALTH_PORT)?),
            None => None,
        };
        let tls = match config.edge.tls_port {
            Some(port) => Some(on(port, kn_edge_core::bootstrap::TLS_PORT)?),
            None => None,
        };
        Ok(Self {
            loopback,
            public,
            health,
            tls,
        })
    }
}

/// The services `kn` runs: Core, Identity and Notify on the loopback listener (identity in the
/// all-in-one topology: its internal route joins core's `/internal/**`), and the edge on the
/// public listener, its upstreams on the loopback listener. Call it inside a tokio runtime: the
/// database pools and NATS connect lazily.
pub fn services(config: &ServeConfig, listeners: Listeners) -> Result<Vec<Service>, BoxError> {
    let loopback = UpstreamUrl::parse(&format!("http://{}", listeners.loopback))?;
    let identity = config.identity_on(&loopback);
    let notify = config.notify_on(&loopback);
    let observability = config.observability_on(&loopback);
    let mcp = config.mcp_on(&loopback, listeners.public.local_addr()?);
    let files = config.files_on(&loopback);
    let outbound = config.outbound_on(&loopback)?;
    let edge_config = config.edge_on(&loopback);
    let edge = Edge::from_config(&edge_config)?;
    // The in-process verifiers trust the key this edge signs with (config_from put it there).
    let trusted = AssertionKeys::from_pems(&config.bootstrap.assertion_public_keys)?;
    if !trusted.kids().contains(&edge.signer().kid()) {
        return Err(format!("{ASSERTION_PUBLIC_KEYS} does not list the edge's signing key").into());
    }
    let nats = Nats::connect(&edge_config.nats, BUILD.name, NatsOptions::default())?;
    let options = AdapterOptions {
        upstream_pool_max: edge_config.upstream_pool_max,
    };
    let mut edge_service = kn_edge::service(&edge, &nats, listeners.public, listeners.tls, options);
    if let Some(health) = listeners.health {
        edge_service = edge_service.intake(health_intake(health));
    }
    Ok(vec![
        // Core reserves the first segment of the issuer base's path as a tenant slug (spec p1/10 Q7).
        kn_core::service(
            &config.bootstrap,
            CoreSegments::new(Some(config.identity.issuer.path())),
            Arc::clone(&config.field_keys),
            outbound,
            BUILD.name,
            MIGRATE_COMMAND,
        )?,
        kn_identity::service(
            &config.bootstrap,
            &identity,
            Topology::AllInOne,
            BUILD.name,
            MIGRATE_COMMAND,
        )?,
        kn_notify::service(
            &config.bootstrap,
            &notify,
            kn_notify::config::Topology::AllInOne,
            BUILD.name,
            MIGRATE_COMMAND,
            config.field_keys.clone(),
        )?,
        kn_observability::service(
            &config.bootstrap,
            &observability,
            kn_observability::config::Topology::AllInOne,
            BUILD.name,
            MIGRATE_COMMAND,
        )?,
        kn_mcp::service(
            &config.bootstrap,
            &mcp,
            kn_mcp::config::Topology::AllInOne,
            BUILD.name,
            MIGRATE_COMMAND,
        )?,
        kn_files::service(
            &config.bootstrap,
            &files,
            kn_files::config::Topology::AllInOne,
            BUILD.name,
            MIGRATE_COMMAND,
        )?,
        edge_service,
    ])
}

/// `KN_EDGE_HEALTH_PORT` in `kn serve`: spec p1/01's health and info routes alone, without PROXY
/// (spec p1/10 → Listeners and trust, M4). Every axum listener of a process serves every
/// service's routes, so this listener is an intake that serves kn-service's health router only:
/// core's and identity's routes are never reachable on it.
fn health_intake(listener: TcpListener) -> Intake {
    Intake::new(HEALTH_LISTENER, move |context: IntakeContext| async move {
        axum::serve(listener, context.health)
            .with_graceful_shutdown(context.stop.cancelled_owned())
            .await
            .map_err(BoxError::from)
    })
}

/// `kn serve`: telemetry, the loopback listener, then [`Listeners::bind`] and [`services`]
/// inside the runtime, until a signal. `KN_EDGE_THREADS` sets the process's worker threads.
pub fn serve(config: &ServeConfig) -> ExitCode {
    let options = ServeOptions {
        listen: vec![LOOPBACK],
        worker_threads: config.edge.threads,
    };
    kn_service::serve_with(BUILD, &config.bootstrap.telemetry, options, |addresses| {
        let loopback = *addresses.first().ok_or("the loopback listener is not bound")?;
        tracing::info!(loopback_address = %loopback, "all-in-one loopback listener bound");
        services(config, Listeners::bind(config, loopback)?)
    })
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]

    use kn_edge_core::bootstrap::{SIGNING_KEY, SIGNING_KEY_FILE};
    use kn_service::Process;
    use kn_service::assertion::testing::TestSigner;

    use super::*;

    /// Every value `kn serve` needs, with kn-identity's and kn-edge's: a fresh edge signing key,
    /// no `KN_ASSERTION_PUBLIC_KEYS`.
    pub(crate) fn serve_vars() -> Vec<(&'static str, String)> {
        vec![
            ("DATABASE_URL", "postgres://kelta@db/kelta".to_owned()),
            ("NATS_URL", "nats://nats:4222".to_owned()),
            (
                "KELTA_ENCRYPTION_KEY",
                "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=".to_owned(),
            ),
            ("KN_INTERNAL_TOKEN", "dev-internal-token-0123456789abcdef".to_owned()),
            ("KELTA_AUTH_ISSUER_URI", "http://localhost:8080/auth".to_owned()),
            ("JWK_SET", kn_identity::keys::testing::jwk_set()),
            (
                "KN_IDENTITY_HASH_KEY",
                "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8".to_owned(),
            ),
            (SIGNING_KEY, kn_edge_core::testing::signing_key_pem()),
        ]
    }

    fn signer_of(vars: &[(&'static str, String)]) -> Signer {
        let pem = &vars.iter().find(|(k, _)| *k == SIGNING_KEY).unwrap().1;
        Signer::from_pem(&kn_config::Secret::new(pem.clone())).unwrap()
    }

    fn variables(problems: &[ConfigErrors]) -> Vec<String> {
        problems
            .iter()
            .flat_map(|errors| errors.0.iter().map(|e| e.variable.clone()))
            .collect()
    }

    fn loopback() -> UpstreamUrl {
        UpstreamUrl::parse("http://127.0.0.1:41000").unwrap()
    }

    /// The services of [`serve_vars`] on listeners bound to free loopback ports. Call it inside a
    /// tokio runtime.
    pub(crate) fn wired_services() -> Vec<Service> {
        let config = config_from(serve_vars()).unwrap();
        let listeners = Listeners {
            loopback: "127.0.0.1:41000".parse().unwrap(),
            public: kn_edge::bind("127.0.0.1:0".parse().unwrap()).unwrap(),
            health: None,
            tls: None,
        };
        services(&config, listeners).unwrap()
    }

    /// Spec p1/10 → Assertion → All-in-one: unset, `KN_ASSERTION_PUBLIC_KEYS` is the public half
    /// of the edge's signing key, and only that key is trusted.
    #[test]
    fn unset_assertion_keys_trust_only_the_edge() {
        let vars = serve_vars();
        let config = config_from(vars.clone()).unwrap();
        let trusted = AssertionKeys::from_pems(&config.bootstrap().assertion_public_keys).unwrap();
        assert_eq!(trusted.kids(), vec![signer_of(&vars).kid()]);
    }

    /// Set, `KN_ASSERTION_PUBLIC_KEYS` must list the edge's key (exit `78` otherwise); it may list
    /// more (a rotation).
    #[test]
    fn set_assertion_keys_must_list_the_edge_key() {
        let other = TestSigner::new().public_key_pem();
        let mut vars = serve_vars();
        vars.push((ASSERTION_PUBLIC_KEYS, other.clone()));
        let problems = config_from(vars.clone()).unwrap_err();
        assert_eq!(variables(&problems), [ASSERTION_PUBLIC_KEYS]);

        let edge = signer_of(&vars).public_key_pem();
        vars.retain(|(k, _)| *k != ASSERTION_PUBLIC_KEYS);
        vars.push((ASSERTION_PUBLIC_KEYS, format!("{edge}{other}")));
        let config = config_from(vars.clone()).unwrap();
        let trusted = AssertionKeys::from_pems(&config.bootstrap().assertion_public_keys).unwrap();
        assert_eq!(trusted.kids().len(), 2);
        assert!(trusted.kids().contains(&signer_of(&vars).kid()));
    }

    /// Spec p2/21: a bad `KELTA_ENCRYPTION_KEY_PREVIOUS` is a config error naming the variable,
    /// never its value; a good one joins core's ring.
    #[test]
    fn previous_field_keys_are_read_and_refused_by_name() {
        let mut vars = serve_vars();
        vars.push((kn_core::config::PREVIOUS_KEYS, "not-base64!".to_owned()));
        let problems = config_from(vars).unwrap_err();
        assert_eq!(variables(&problems), [kn_core::config::PREVIOUS_KEYS]);
        assert!(!format!("{problems:?}").contains("not-base64!"));

        let mut vars = serve_vars();
        vars.push((
            kn_core::config::PREVIOUS_KEYS,
            "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA=".to_owned(),
        ));
        config_from(vars).unwrap();
    }

    /// Kn-dev spec p5/05 C5: kn-identity reads the same previous key for its TOTP seeds; a bad
    /// value is reported once, by name.
    #[test]
    fn identity_reads_the_previous_key() {
        let mut vars = serve_vars();
        vars.push((
            kn_core::config::PREVIOUS_KEYS,
            "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA=".to_owned(),
        ));
        let config = config_from(vars).unwrap();
        assert_eq!(config.identity.previous_keys.len(), 1);
        assert_eq!(config.identity.previous_keys[0].expose()[0], 1);

        let mut vars = serve_vars();
        vars.push((kn_core::config::PREVIOUS_KEYS, "AAAA".to_owned()));
        let problems = config_from(vars).unwrap_err();
        assert_eq!(variables(&problems), [kn_core::config::PREVIOUS_KEYS]);
    }

    /// No signing key: the edge names its variable, and the derived KN_ASSERTION_PUBLIC_KEYS is
    /// not reported as missing too.
    #[test]
    fn a_missing_signing_key_is_named_once() {
        let mut vars = serve_vars();
        vars.retain(|(k, _)| *k != SIGNING_KEY);
        let problems = variables(&config_from(vars).unwrap_err());
        assert_eq!(problems, [SIGNING_KEY_FILE]);
    }

    #[test]
    fn config_names_the_problems_of_every_config_and_never_a_value() {
        let vars = [
            ("DATABASE_URL", "postgres://kelta@db/kelta"),
            ("KN_IDENTITY_HASH_KEY", "too-short"),
            ("KN_EDGE_PUBLIC_SCHEME", "gopher"),
            ("KN_NOT_A_VARIABLE", "x"),
        ];
        let problems = variables(&config_from(vars).unwrap_err());
        for variable in [
            "NATS_URL",
            "KN_NOT_A_VARIABLE",
            "KELTA_AUTH_ISSUER_URI",
            "JWK_SET",
            "KN_IDENTITY_HASH_KEY",
            "KN_EDGE_PUBLIC_SCHEME",
            SIGNING_KEY_FILE,
        ] {
            assert!(
                problems.iter().any(|p| p == variable),
                "{variable} not reported: {problems:?}"
            );
        }
        for problem in config_from(vars).unwrap_err() {
            let text = problem.to_string();
            assert!(
                !text.contains("too-short") && !text.contains("gopher"),
                "a value was printed: {text}"
            );
        }
    }

    /// Spec p1/10 → Bootstrap config: `kn serve` reads no upstream address of kn-identity or
    /// kn-notify; one that is set would be ignored, so it is refused. `KN_NOTIFY_INTERNAL_URL` is
    /// declared by no service any more (spec p4/07 C16, C25): an unknown `KN_*` name.
    #[test]
    fn identity_addresses_are_refused() {
        for name in [
            kn_edge_core::bootstrap::IDENTITY_URL,
            kn_edge_core::bootstrap::IDENTITY_INTERNAL_URL,
            kn_edge_core::bootstrap::NOTIFY_URL,
            kn_core::config::NATIVE_MODULE_URLS,
            "KN_NOTIFY_INTERNAL_URL",
        ] {
            let mut vars = serve_vars();
            vars.push((name, "http://identity:8080".to_owned()));
            assert_eq!(variables(&config_from(vars).unwrap_err()), [name]);
        }
    }

    /// Spec p1/01 Q10: the edge's upstreams and identity's core address are the loopback
    /// listener; `KN_CORE_URL` still moves identity's, and the shell keeps its own address.
    #[test]
    fn the_edge_and_identity_reach_the_loopback_listener() {
        let config = config_from(serve_vars()).unwrap();
        let edge = config.edge_on(&loopback());
        for upstream in [
            &edge.upstreams.core,
            &edge.upstreams.notify,
            &edge.upstreams.identity,
            &edge.upstreams.identity_internal,
        ] {
            assert_eq!(upstream.as_ref(), Some(&loopback()));
        }
        assert_eq!(edge.upstreams.shell, None);
        assert_eq!(config.notify_on(&loopback()).core_url, loopback().url().clone());
        assert_eq!(
            config.identity_on(&loopback()).core_url.as_str(),
            "http://127.0.0.1:41000/"
        );

        let mut vars = serve_vars();
        vars.push(("KN_CORE_URL", "http://core.example.test:8080".to_owned()));
        vars.push(("KN_SHELL_URL", "http://shell.example.test:8080".to_owned()));
        let config = config_from(vars).unwrap();
        assert_eq!(
            config.identity_on(&loopback()).core_url.as_str(),
            "http://core.example.test:8080/"
        );
        assert_eq!(
            config.edge_on(&loopback()).upstreams.shell.map(|s| s.authority()),
            Some("shell.example.test:8080".to_owned())
        );
    }

    /// Spec p4/07 C16: core reaches kn-notify, kn-identity (kn-dev spec p5/08 C24),
    /// kn-observability (p5/17 C32) and kn-mcp (p5/14 C21), the native modules `kn` composes, at their module routes on
    /// the loopback listener; an explicit `KN_NATIVE_MODULE_URLS` would be ignored, so it
    /// is refused (exit `78`), naming the variable and never its value.
    #[test]
    fn native_module_urls_are_the_loopback_and_explicit_is_refused() {
        let config = config_from(serve_vars()).unwrap();
        let outbound = config.outbound_on(&loopback()).unwrap();
        let mut ids: Vec<&str> = outbound.native_modules.ids().collect();
        ids.sort_unstable();
        assert_eq!(
            ids,
            ["kn-files", "kn-identity", "kn-mcp", "kn-notify", "kn-observability"]
        );
        assert_eq!(
            outbound.native_modules.get("kn-files"),
            Some("http://127.0.0.1:41000/modules/kn-files")
        );
        assert_eq!(
            outbound.native_modules.get("kn-notify"),
            Some("http://127.0.0.1:41000/modules/kn-notify")
        );
        assert_eq!(
            outbound.native_modules.get("kn-identity"),
            Some("http://127.0.0.1:41000/modules/kn-identity")
        );
        assert_eq!(
            outbound.native_modules.get("kn-observability"),
            Some("http://127.0.0.1:41000/modules/kn-observability")
        );
        assert_eq!(
            outbound.native_modules.get("kn-mcp"),
            Some("http://127.0.0.1:41000/modules/kn-mcp")
        );
        assert_eq!(
            config
                .core_outbound("127.0.0.1:41000".parse().unwrap())
                .unwrap()
                .native_modules,
            outbound.native_modules
        );

        let mut vars = serve_vars();
        vars.push((
            kn_core::config::NATIVE_MODULE_URLS,
            "kn-notify=http://sekrit.example.test:8081/modules/kn-notify".to_owned(),
        ));
        let problems = config_from(vars).unwrap_err();
        assert_eq!(variables(&problems), [kn_core::config::NATIVE_MODULE_URLS]);
        assert!(!format!("{problems:?}").contains("sekrit"), "a value was printed");
    }

    /// Core's outbound values when the loopback listener is at `loopback` (`kn::tests`).
    pub(crate) fn outbound_at(loopback: SocketAddr) -> kn_core::config::Outbound {
        config_from(serve_vars()).unwrap().core_outbound(loopback).unwrap()
    }

    /// Whether an explicit `KN_NATIVE_MODULE_URLS` naming kn-mcp is refused, by name only.
    pub(crate) fn explicit_native_modules_are_refused() -> bool {
        let mut vars = serve_vars();
        vars.push((
            kn_core::config::NATIVE_MODULE_URLS,
            "kn-mcp=http://sekrit.example.test:8081/modules/kn-mcp".to_owned(),
        ));
        config_from(vars).is_err_and(|problems| {
            variables(&problems) == [kn_core::config::NATIVE_MODULE_URLS] && !format!("{problems:?}").contains("sekrit")
        })
    }

    /// Kn-dev spec p5/14 C21: kn-mcp calls core on the loopback listener and the platform API at
    /// the edge's own public listener on loopback; an explicit `KN_MODULE_API_BASE` is kept.
    #[test]
    fn kn_mcp_reaches_core_and_the_edge_on_loopback() {
        let token = kn_config::Secret::new("dev-internal-token-0123456789abcdef".to_owned());
        let issuer = Some("http://localhost:8080/api/modules");
        let public: SocketAddr = "0.0.0.0:41999".parse().unwrap();
        let config = config_from(serve_vars()).unwrap();
        let mcp = config.mcp_on(&loopback(), public);
        assert_eq!(mcp.core_url, loopback().url().clone());
        assert_eq!(mcp.module(issuer, &token).unwrap().api_base, "http://127.0.0.1:41999");
        // Kn-dev spec p8/06 R18: how the edge there serves kn-identity, from the same issuer base.
        assert!(mcp.module(issuer, &token).unwrap().issuer_base.is_some());

        let mut vars = serve_vars();
        vars.push((
            kn_mcp::config::CORE_INTERNAL_URL,
            "http://core.example.test:8081".to_owned(),
        ));
        vars.push(("KN_MODULE_API_BASE", "http://10.0.0.7:8080".to_owned()));
        let config = config_from(vars).unwrap();
        let mcp = config.mcp_on(&loopback(), public);
        assert_eq!(mcp.core_url.as_str(), "http://core.example.test:8081/");
        assert_eq!(mcp.module(issuer, &token).unwrap().api_base, "http://10.0.0.7:8080");
    }

    #[test]
    fn the_loopback_listener_is_loopback_only() {
        assert!(LOOPBACK.ip().is_loopback());
        assert_eq!(LOOPBACK.port(), 0, "an ephemeral port");
    }

    /// Rule 7: the public listener has no axum route of its own (the edge's routes are registry
    /// data), and the loopback listener serves every internal call the edge makes (spec p1/10 →
    /// Internal calls) next to core's and identity's routes: core's port broker for identity's
    /// mail and the module-call JWKS kn-notify verifies with (spec p4/07 C9, C18), and kn-notify's
    /// module routes, core's native address (C24). kn-notify serves no `/internal/**` route.
    #[tokio::test]
    async fn the_loopback_listener_serves_the_edges_internal_calls() {
        let services = wired_services();
        let edge = services.iter().find(|s| s.name() == kn_edge::BUILD.name).unwrap();
        assert!(edge.routes().table().is_empty(), "the edge serves no axum route");

        let mut process = Process::new(BUILD);
        for service in services {
            process = process.service(service);
        }
        let table: Vec<String> = process.route_table().iter().map(ToString::to_string).collect();
        for call in [
            "GET /internal/settings/layers",
            "GET /internal/tenants",
            "GET /internal/tenants/{id}",
            "GET /internal/edge-routes",
            "GET /internal/edge-route-policies",
            "GET /internal/principals/{tenantId}/{userId}",
            "GET /internal/jwks",
            "POST /internal/port-calls",
            "GET /internal/modules/module-call-jwks",
            "GET /modules/kn-notify/health",
            "POST /modules/kn-notify/actions/email",
            "POST /modules/kn-notify/jobs/email-log.retention",
            "POST /modules/kn-notify/ports/kn-notify.send/send",
            "POST /modules/kn-notify/credential-tests/smtp-login",
            // Spec p5/17 C32: kn-observability's native routes.
            "GET /modules/kn-observability/health",
            "GET /modules/kn-observability/routes/requests",
            "GET /modules/kn-observability/routes/requests/{trace}",
            "GET /modules/kn-observability/routes/logs",
            // Kn-dev spec p5/14 C21: kn-mcp's route `mcp` and its health.
            "GET /modules/kn-mcp/health",
            "GET /modules/kn-mcp/routes",
            "POST /modules/kn-mcp/routes",
            "GET /modules/kn-mcp/routes/",
            "POST /modules/kn-mcp/routes/",
            // Kn-dev spec p8/41 R14: its admin address.
            "GET /modules/kn-mcp/routes/admin",
            "POST /modules/kn-mcp/routes/admin",
            "POST /modules/kn-identity/jobs/authorization.retention",
            // Kn-dev spec p6/04 C1: kn-files' routes, port, job and health.
            "GET /modules/kn-files/health",
            "GET /modules/kn-files/routes/attachments",
            "POST /modules/kn-files/routes/attachments",
            "GET /modules/kn-files/routes/attachments/{id}",
            "DELETE /modules/kn-files/routes/attachments/{id}",
            "POST /modules/kn-files/routes/attachments/{id}/completions",
            "POST /modules/kn-files/routes/attachments/{id}/download-links",
            "POST /modules/kn-files/ports/kn-files.attachments/{op}",
            "POST /modules/kn-files/jobs/sweep",
            "POST /modules/kn-files/jobs/public-media-proof",
            "POST /modules/kn-files/routes/public-media-uploads",
            "GET /modules/kn-files/routes/public-media-uploads",
            "POST /modules/kn-files/routes/public-media-uploads/{id}/completions",
            "GET /modules/kn-files/routes/public-media",
            "GET /modules/kn-files/routes/public-media/{id}/content",
            "POST /modules/kn-files/routes/public-media-publications",
            "GET /modules/kn-files/routes/public-media-uploads/{id}/content",
            "POST /modules/kn-files/routes/public-media-uploads/{id}/approvals",
            "DELETE /modules/kn-files/routes/public-media-publications/{id}",
        ] {
            assert!(table.iter().any(|r| r == call), "{call} is not served: {table:?}");
        }
        for gone in [
            "POST /internal/notify/send",
            "POST /internal/flow-tools/calls",
            "POST /internal/jobs/runs",
            "POST /internal/notify/credential-tests",
        ] {
            assert!(!table.iter().any(|r| r == gone), "{gone} is still served");
        }
    }

    /// Readiness waits for every startup task (spec p1/01 R2): the edge's nine (spec p1/10 →
    /// Startup) join core's and identity's, each once.
    #[tokio::test]
    async fn readiness_waits_for_every_edge_startup_task() {
        let tasks: Vec<&str> = wired_services().iter().flat_map(Service::startup_task_names).collect();
        for task in kn_edge_core::startup::STARTUP_TASKS {
            assert_eq!(tasks.iter().filter(|t| **t == task).count(), 1, "{task}: {tasks:?}");
        }
    }
}
