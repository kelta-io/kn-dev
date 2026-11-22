//! The rules of `egress-hosts` (kn-dev spec p6/10 C2): the outside hosts a tenant's flows may
//! call. A security path (`.github/security-paths.yaml`).
//!
//! The hook `egress-host-rules` validates:
//!
//! - `host`: a DNS name in lower case and A-label form, without a trailing dot or a wildcard, that
//!   the WHATWG host parser reads as a domain: an IPv4 address in any notation (`203.0.113.7`,
//!   `0x7f.1`) and a name whose last label is a number (`a.1`, which WHATWG parses as IPv4 and
//!   refuses) are refused (`400 pattern` at `host`).
//! - `port`: one of the platform setting `net.egress.allowed-ports`, read in the write's
//!   transaction (`400 portNotAllowed` at `port`).
//!
//! An `apis` item's `baseUrl` is a graph edge to its host's item ([`crate::graph::api_edges`]), so
//! deleting a host an API uses is `409 IN_USE`. Approval never opens a private address: `kn-egress`
//! still refuses every resolved address in `net.egress.denied-cidrs`. The PAT consent an add or a
//! `host`/`port` change needs (C15) is core-authz's `EgressHostConsent`.
//!
//! The hook `egress-host-audit` (C17) enqueues, in the write's transaction, the security events
//! `egress-host.approved` (a create, or the new `host:port` of a change) and `egress-host.removed`
//! (a delete, or the old `host:port` of a change), each with the host, port and actor.

use std::sync::Arc;

use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_settings::Settings;
use serde_json::Value;

use crate::error::{FieldError, WriteError};
use crate::hooks::{DeleteGuard, EffectHook, HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::store::{Record, Tx};
use kn_audit::Target;
use kn_outbox::PendingReceipt;

/// The collection.
pub const COLLECTION: &str = "egress-hosts";

/// The hook name in the binding snapshot.
pub const NAME: &str = "egress-host-rules";

/// The audit hook's name in the binding snapshot.
pub const AUDIT_NAME: &str = "egress-host-audit";

/// C17: a host approved (a create, or the new `host:port` of a change).
pub const APPROVED: &str = "egress-host.approved";
/// C17: a host no longer approved (a delete, or the old `host:port` of a change).
pub const REMOVED: &str = "egress-host.removed";

/// `400`: the port is not one of `net.egress.allowed-ports`.
pub const PORT_NOT_ALLOWED: &str = "portNotAllowed";

/// The platform setting that lists the ports any outbound call may reach (spec p3/05 C18).
pub const ALLOWED_PORTS: &str = "net.egress.allowed-ports";

/// The port an item has when it sets none.
pub const DEFAULT_PORT: u16 = 443;

/// Whether `host` is an approvable host: a lower-case DNS name of at least two labels, each 1-63
/// letters, digits and inner hyphens, at most 253 characters, that the WHATWG host parser reads as
/// a domain (so no IPv4 address in any notation and no name ending in a number) and that it leaves
/// unchanged (so A-label form, no trailing dot).
pub fn host_ok(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 || host.ends_with('.') {
        return false;
    }
    let labels: Vec<&str> = host.split('.').collect();
    let label_ok = |label: &&str| {
        let bytes = label.as_bytes();
        !bytes.is_empty()
            && bytes.len() <= 63
            && bytes
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
            && bytes.first() != Some(&b'-')
            && bytes.last() != Some(&b'-')
    };
    if labels.len() < 2 || !labels.iter().all(label_ok) {
        return false;
    }
    // WHATWG's host parser: a name whose last label is a number is an IPv4 address (or a failure).
    match url::Host::parse(host) {
        Ok(url::Host::Domain(domain)) => domain == host,
        _ => false,
    }
}

/// The port of `record`, [`DEFAULT_PORT`] when it sets none.
pub fn port_of(record: &Record) -> Option<u16> {
    match record.get("port") {
        None | Some(Value::Null) => Some(DEFAULT_PORT),
        Some(value) => value.as_u64().and_then(|p| u16::try_from(p).ok()),
    }
}

/// The field problems of `record` (the merged row) given the platform's allowed ports.
pub fn problems(record: &Record, allowed_ports: &[u16]) -> Vec<FieldError> {
    let mut errors = Vec::new();
    if let Some(host) = record.get("host").and_then(Value::as_str)
        && !host_ok(host)
    {
        errors.push(FieldError::new(
            "host",
            "pattern",
            "The host is a lower-case DNS name in A-label form, not an IP address, without a wildcard or a trailing dot",
        ));
    }
    if let Some(port) = port_of(record)
        && !allowed_ports.contains(&port)
    {
        errors.push(FieldError::new(
            "port",
            PORT_NOT_ALLOWED,
            format!("Port {port} is not one of the platform's allowed ports"),
        ));
    }
    errors
}

/// The `egress-hosts` validator.
pub struct Rules(Settings);

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules").finish_non_exhaustive()
    }
}

impl Rules {
    /// Binds the rules on `egress-hosts`.
    pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
        let audit = Arc::new(Audit);
        builder
            .validator(COLLECTION, NAME, Arc::new(Self(settings.clone())))
            .effect(COLLECTION, AUDIT_NAME, audit.clone())
            .delete_guard(COLLECTION, AUDIT_NAME, audit)
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let tenant = tx
                .tenant()
                .ok_or_else(|| WriteError::Internal("an approved host is written in a tenant transaction".into()))?;
            let view = self
                .0
                .tenant(tenant)
                .await
                .map_err(|e| WriteError::Internal(e.to_string()))?;
            // A setting that does not read refuses every port: nothing opens by default.
            let allowed: Vec<u16> = view.get(ALLOWED_PORTS).unwrap_or_default();
            Ok(problems(after, &allowed))
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // An update checks the merged row's host and port.
        StoredRead::each(&Trigger::AnyUpdate, COLLECTION, &["host", "port"])
    }
}

/// The `host:port` of `record`, when it has a host.
fn destination(record: &Record) -> Option<(String, u16)> {
    Some((record.get("host")?.as_str()?.to_owned(), port_of(record)?))
}

/// Enqueues `name` for `record` (target `egress-host`) with its `host:port`.
async fn audit(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    name: &str,
    record: &Record,
    (host, port): (String, u16),
) -> Result<PendingReceipt, WriteError> {
    let id = record.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
    let queue = crate::audit::queue(context)?;
    let event = crate::audit::builder(name, context.actor, context.correlation_id, context.client)
        .target(Some(Target::new("egress-host", id, Some(host.clone()))))
        .details(&serde_json::json!({"host": host, "port": port}))
        .build()
        .map_err(crate::audit::refused)?;
    crate::audit::record(queue, tx, event).await
}

/// C17's audit of approved hosts.
#[derive(Debug, Default)]
pub struct Audit;

impl EffectHook for Audit {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let now = destination(stored);
            let was = previous.and_then(destination);
            let mut pending = Vec::new();
            if was == now {
                return Ok(pending);
            }
            if let Some(was) = was {
                pending.push(audit(&context, tx, REMOVED, stored, was).await?);
            }
            if let Some(now) = now {
                pending.push(audit(&context, tx, APPROVED, stored, now).await?);
            }
            Ok(pending)
        }
        .boxed()
    }
}

impl DeleteGuard for Audit {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async { Ok(()) })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::Delete, COLLECTION, &["host", "port"])
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            match destination(record) {
                Some(was) => Ok(vec![audit(&context, tx, REMOVED, record, was).await?]),
                None => Ok(Vec::new()),
            }
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn record(value: Value) -> Record {
        match value {
            Value::Object(map) => map,
            _ => unreachable!("a test record is an object"),
        }
    }

    /// C2: the host grammar, with WHATWG's IPv4 readings.
    #[test]
    fn host_grammar() {
        for good in [
            "api.example.com",
            "a-b.example.co",
            "x1.example.com",
            "xn--bcher-kva.example",
            "a.b",
        ] {
            assert!(host_ok(good), "{good}");
        }
        for bad in [
            "203.0.113.7",
            "0x7f.1",
            "a.1",
            "example.123",
            "0x7f000001.0",
            "*.x.com",
            "example.com.",
            "Upper.Example.com",
            "localhost",
            "[2001:db8::1]",
            "bücher.example",
            "-a.example.com",
            "a-.example.com",
            "a..example.com",
            "",
            "a_b.example.com",
            "example.com:443",
        ] {
            assert!(!host_ok(bad), "{bad}");
        }
        assert!(!host_ok(&format!("{}.com", "a".repeat(64))));
        assert!(host_ok(&format!("{}.com", "a".repeat(63))));
    }

    /// C2: the port must be one of the platform's allowed ports; 443 when unset.
    #[test]
    fn ports_follow_the_platform_setting() {
        let unset = record(json!({"host": "api.example.com"}));
        assert!(problems(&unset, &[443]).is_empty());
        let other = record(json!({"host": "api.example.com", "port": 8443}));
        let errors = problems(&other, &[443]);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code(), PORT_NOT_ALLOWED);
        assert!(problems(&other, &[443, 8443]).is_empty());
        assert_eq!(problems(&unset, &[]).len(), 1);
    }
}
