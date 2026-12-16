//! The `connectors` item (spec p10/16 R1, R2, R13, R14, R17, R20) and its save checks.
//!
//! An api-backed connector's operations are its `apis` item's (R3): `operation_settings` adds what
//! p6/10 lacks, per operation key. A module-backed connector lists its `operations` as data (R4).
//! Either way the adapter resolves both into [`Operation`]s before [`Connector::check`].

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use crate::double::Double;
use crate::inbound::Mapped;
use crate::limits::Limits;
use crate::record;
use crate::retry;

/// `api` or `module` (immutable).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// An `apis` item.
    Api,
    /// A tenant module's port.
    Module,
}

/// `live` or `double` (R35).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Calls the vendor.
    #[default]
    Live,
    /// Answers from the operation's `double` data.
    Double,
}

/// R29's `allowedCallers`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct AllowedCallers {
    /// Whether flows may call.
    pub flows: bool,
    /// Tenant module ids.
    pub modules: Vec<String>,
    /// System module ids (also in `connectors.system-callers`).
    pub system: Vec<String>,
}

impl Default for AllowedCallers {
    fn default() -> Self {
        Self {
            flows: true,
            modules: Vec::new(),
            system: Vec::new(),
        }
    }
}

/// The kind of caller (R29).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallerKind {
    /// A flow run.
    Flow,
    /// A tenant module install.
    Module,
    /// A system module (kn-notify).
    System,
}

impl CallerKind {
    /// The stored text.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Flow => "flow",
            Self::Module => "module",
            Self::System => "system",
        }
    }
}

impl AllowedCallers {
    /// R29: whether `id` of `kind` may call. `system_setting` is `connectors.system-callers`
    /// (platform scope): a system module needs both lists.
    pub fn allows(&self, kind: CallerKind, id: &str, system_setting: &[String]) -> bool {
        match kind {
            CallerKind::Flow => self.flows,
            CallerKind::Module => self.modules.iter().any(|m| m == id),
            CallerKind::System => self.system.iter().any(|m| m == id) && system_setting.iter().any(|m| m == id),
        }
    }
}

/// An operation's polling (R15).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Poll {
    /// The read operation to run.
    pub operation: String,
    /// Seconds between polls, at least `connectors.poll.min-seconds`.
    pub every_seconds: u64,
    /// The longest wait before `EXPIRED`.
    pub max_seconds: u64,
}

/// One operation, resolved.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Operation {
    /// The key.
    pub key: String,
    /// What it does.
    pub description: String,
    /// The input's JSON Schema.
    pub input_schema: Value,
    /// The output's JSON Schema.
    pub output_schema: Value,
    /// Whether a repeat with the same key has the vendor's effect once.
    pub idempotent: bool,
    /// The header carrying the key; `None` for a vendor with none.
    pub idempotency_header: Option<String>,
    /// The call's timeout.
    pub timeout_seconds: Option<u64>,
    /// A pointer into the response: the external reference.
    pub reference: Option<String>,
    /// What is recorded.
    pub record: record::Policy,
    /// The result arrives by callback or poll (`PENDING` after acceptance).
    pub awaits_callback: bool,
    /// Polling.
    pub poll: Option<Poll>,
    /// A pointer into the response: the vendor's error code (allowlisted).
    pub error_code_path: Option<String>,
    /// Safe for the self-test (R38).
    pub safe_to_test: bool,
    /// The self-test's input.
    pub test_input: Option<Value>,
    /// The test double's data.
    pub double: Option<Double>,
}

impl Default for Operation {
    fn default() -> Self {
        Self {
            key: String::new(),
            description: String::new(),
            input_schema: Value::Object(Default::default()),
            output_schema: Value::Object(Default::default()),
            idempotent: false,
            idempotency_header: Some("Idempotency-Key".to_owned()),
            timeout_seconds: None,
            reference: None,
            record: record::Policy::default(),
            awaits_callback: false,
            poll: None,
            error_code_path: None,
            safe_to_test: false,
            test_input: None,
            double: None,
        }
    }
}

impl Operation {
    /// Whether a repeat is safe (R14): idempotent, or the key reaches the vendor.
    pub fn repeat_safe(&self) -> bool {
        self.idempotent || self.idempotency_header.is_some()
    }

    /// Whether the call leaves a `PENDING` request (R18).
    pub fn is_pending_kind(&self) -> bool {
        self.awaits_callback || self.poll.is_some()
    }
}

/// `inbound` (R20).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Inbound {
    /// Whether the route answers.
    #[serde(default)]
    pub enabled: bool,
    /// The scheme (`signature-schemes`).
    pub scheme: String,
    /// The header holding the signature.
    pub signature_header: String,
    /// The header holding the timestamp.
    #[serde(default)]
    pub timestamp_header: Option<String>,
    /// The `connector-webhook-secret` credential's name.
    #[serde(default)]
    pub secret: Option<String>,
    /// The clock tolerance, seconds.
    #[serde(default = "tolerance")]
    pub tolerance_seconds: u64,
    /// Where to find the delivery id.
    #[serde(default)]
    pub event_id_path: Option<String>,
    /// Where to find the external reference.
    pub reference_path: String,
    /// Where to find the vendor status.
    #[serde(default)]
    pub status_path: Option<String>,
    /// The status map.
    #[serde(default)]
    pub status_map: BTreeMap<String, Mapped>,
}

fn tolerance() -> u64 {
    300
}

impl Inbound {
    /// The matching part.
    pub fn matching(&self) -> crate::inbound::Matching {
        crate::inbound::Matching {
            event_id_path: self.event_id_path.clone(),
            reference_path: self.reference_path.clone(),
            status_path: self.status_path.clone(),
            status_map: self.status_map.clone(),
        }
    }
}

/// `record` on the connector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct RecordConfig {
    /// Whether `pii` members may be recorded.
    pub allow_pii: bool,
}

/// The item.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Connector {
    /// The natural key.
    pub name: String,
    /// `api` or `module`.
    pub kind: Option<Kind>,
    /// The `apis` item (kind `api`).
    pub api: Option<String>,
    /// The provider module (kind `module`).
    pub module: Option<String>,
    /// Its port, `<module>.connector`.
    pub port: Option<String>,
    /// Module-backed operations.
    pub operations: Vec<Operation>,
    /// Api-backed per-operation additions, by `apis` operation key.
    pub operation_settings: BTreeMap<String, Operation>,
    /// Default false.
    pub enabled: bool,
    /// `live` or `double`.
    pub mode: Mode,
    /// Who may call.
    pub allowed_callers: AllowedCallers,
    /// Retry.
    pub retry: retry::Policy,
    /// Limits.
    pub limits: Limits,
    /// Record policy.
    pub record: RecordConfig,
    /// Inbound.
    pub inbound: Option<Inbound>,
    /// How long `PENDING` waits.
    pub callback_timeout_seconds: Option<u64>,
    /// The connector's default call timeout.
    pub timeout_seconds: Option<u64>,
}

impl Default for Connector {
    fn default() -> Self {
        Self {
            name: String::new(),
            kind: None,
            api: None,
            module: None,
            port: None,
            operations: Vec::new(),
            operation_settings: BTreeMap::new(),
            enabled: false,
            mode: Mode::Live,
            allowed_callers: AllowedCallers::default(),
            retry: retry::Policy::default(),
            limits: Limits::default(),
            record: RecordConfig::default(),
            inbound: None,
            callback_timeout_seconds: None,
            timeout_seconds: None,
        }
    }
}

/// The seeded settings a save reads.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    /// `connectors.call.max-timeout-seconds`.
    pub max_timeout: u64,
    /// `connectors.callback.max-timeout-seconds`.
    pub max_callback_timeout: u64,
    /// `connectors.poll.min-seconds`.
    pub min_poll: u64,
    /// `connectors.inbound.max-tolerance-seconds`.
    pub max_tolerance: u64,
    /// `connectors.double.allowed`.
    pub double_allowed: bool,
}

impl Default for Bounds {
    fn default() -> Self {
        Self {
            max_timeout: 120,
            max_callback_timeout: 2_592_000,
            min_poll: 5,
            max_tolerance: 900,
            double_allowed: true,
        }
    }
}

/// A refused save: a pointer and an error code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// A JSON pointer below `/data/attributes`.
    pub pointer: String,
    /// The code (`maximum`, `required`, `retryNeedsIdempotency`, `recordClassified`...).
    pub code: &'static str,
}

fn bad(pointer: impl Into<String>, code: &'static str) -> Violation {
    Violation {
        pointer: pointer.into(),
        code,
    }
}

impl Connector {
    /// The call timeout (R13): the operation's, else the connector's, else the default; capped.
    pub fn timeout_seconds(&self, operation: &Operation, default: u64, max: u64) -> u64 {
        operation
            .timeout_seconds
            .or(self.timeout_seconds)
            .unwrap_or(default)
            .min(max)
    }

    /// The callback timeout (R18), default one day.
    pub fn callback_timeout(&self) -> u64 {
        self.callback_timeout_seconds.unwrap_or(86_400)
    }

    /// The save checks (R1, R13, R14, R15, R17, R20, R35) over the resolved `ops`.
    pub fn check(&self, ops: &[Operation], bounds: &Bounds) -> Vec<Violation> {
        let mut out = Vec::new();
        match self.kind {
            None => out.push(bad("/kind", "required")),
            Some(Kind::Api) => {
                if self.api.is_none() {
                    out.push(bad("/api", "required"));
                }
                if !self.operations.is_empty() {
                    out.push(bad("/operations", "operationsDeclaredTwice"));
                }
            }
            Some(Kind::Module) => {
                let (Some(module), Some(port)) = (&self.module, &self.port) else {
                    out.push(bad("/module", "required"));
                    return out;
                };
                if *port != format!("{module}.connector") {
                    out.push(bad("/port", "pattern"));
                }
                if self.operations.is_empty() {
                    out.push(bad("/operations", "minItems"));
                }
                if !self.operation_settings.is_empty() {
                    out.push(bad("/operationSettings", "additionalProperties"));
                }
            }
        }
        if self.mode == Mode::Double && !bounds.double_allowed {
            out.push(bad("/mode", "doubleNotAllowed"));
        }
        if self
            .timeout_seconds
            .is_some_and(|t| !(1..=bounds.max_timeout).contains(&t))
        {
            out.push(bad("/timeoutSeconds", "maximum"));
        }
        if self
            .callback_timeout_seconds
            .is_some_and(|t| !(1..=bounds.max_callback_timeout).contains(&t))
        {
            out.push(bad("/callbackTimeoutSeconds", "maximum"));
        }
        if let Err(pointer) = self.limits.check() {
            out.push(bad(pointer, "maximum"));
        }
        let repeat_safe = ops.iter().all(Operation::repeat_safe);
        if let Err((pointer, code)) = self.retry.check(repeat_safe) {
            out.push(bad(pointer, code));
        }
        for (i, op) in ops.iter().enumerate() {
            let at = format!("/operations/{i}");
            // R25: the key is the tool key's last part and the derived row's `operation`.
            let well_formed = op.key.len() <= 50
                && op.key.starts_with(|c: char| c.is_ascii_lowercase())
                && op
                    .key
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            if !well_formed {
                out.push(bad(format!("{at}/key"), "pattern"));
            } else if ops[..i].iter().any(|o| o.key == op.key) {
                out.push(bad(format!("{at}/key"), "unique"));
            }
            if op
                .timeout_seconds
                .is_some_and(|t| !(1..=bounds.max_timeout).contains(&t))
            {
                out.push(bad(format!("{at}/timeoutSeconds"), "maximum"));
            }
            if let Some(poll) = &op.poll {
                if poll.every_seconds < bounds.min_poll {
                    out.push(bad(format!("{at}/poll/everySeconds"), "minimum"));
                }
                if !ops.iter().any(|o| o.key == poll.operation) {
                    out.push(bad(format!("{at}/poll/operation"), "reference"));
                }
            }
            for (side, pointers, schema) in [
                ("request", &op.record.request, &op.input_schema),
                ("response", &op.record.response, &op.output_schema),
            ] {
                if let Err((pointer, code)) = record::check_pointers(schema, pointers, self.record.allow_pii) {
                    out.push(bad(format!("{at}/record/{side}{pointer}"), code));
                }
            }
            if self.mode == Mode::Double && op.double.is_none() {
                out.push(bad(format!("{at}/double"), "required"));
            }
        }
        if let Some(inbound) = &self.inbound {
            if inbound.tolerance_seconds == 0 || inbound.tolerance_seconds > bounds.max_tolerance {
                out.push(bad("/inbound/toleranceSeconds", "maximum"));
            }
            for (name, pointer) in [
                ("referencePath", Some(&inbound.reference_path)),
                ("eventIdPath", inbound.event_id_path.as_ref()),
                ("statusPath", inbound.status_path.as_ref()),
            ] {
                if pointer.is_some_and(|p| !record::pointer_ok(p)) {
                    out.push(bad(format!("/inbound/{name}"), "pattern"));
                }
            }
            if inbound.enabled && inbound.secret.is_none() {
                out.push(bad("/inbound/secret", "required"));
            }
        }
        out
    }

    /// R2: what an incomplete connector lacks, for `meta.missing` of `connectorIncomplete`.
    pub fn missing(&self, facts: &Facts) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if !facts.credential_ready {
            missing.push("credential");
        }
        if !facts.host_approved {
            missing.push("host");
        }
        if self.inbound.as_ref().is_some_and(|i| i.enabled) && !facts.inbound_secret_ready {
            missing.push("inbound.secret");
        }
        missing
    }
}

/// The facts about a connector's surroundings that R2's completeness reads.
#[derive(Clone, Copy, Debug)]
pub struct Facts {
    /// Its credential is active with a secret set (or it needs none).
    pub credential_ready: bool,
    /// Its host is approved (or it is module-backed).
    pub host_approved: bool,
    /// Its inbound secret is active with a secret set.
    pub inbound_secret_ready: bool,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn connector(value: Value) -> Connector {
        serde_json::from_value(value).unwrap()
    }

    /// Spec p10/16 R1, R13: kind rules, the timeout maximum, the double switch.
    #[test]
    fn save_checks() {
        let api = connector(json!({"name": "screening", "kind": "api", "api": "vendor", "timeoutSeconds": 500}));
        let codes: Vec<_> = api
            .check(&[], &Bounds::default())
            .into_iter()
            .map(|v| (v.pointer, v.code))
            .collect();
        assert_eq!(codes, [("/timeoutSeconds".to_owned(), "maximum")]);
        let module = connector(json!({"name": "m", "kind": "module", "module": "acme", "port": "acme.connector"}));
        assert_eq!(module.check(&[], &Bounds::default())[0].code, "minItems");
        let wrong = connector(
            json!({"kind": "module", "module": "acme", "port": "other.connector", "operations": [{"key": "a"}]}),
        );
        assert_eq!(
            wrong.check(&[Operation::default()], &Bounds::default())[0].pointer,
            "/port"
        );
        let double = connector(json!({"kind": "api", "api": "v", "mode": "double"}));
        let none_allowed = Bounds {
            double_allowed: false,
            ..Bounds::default()
        };
        assert!(
            double
                .check(&[], &none_allowed)
                .iter()
                .any(|v| v.code == "doubleNotAllowed")
        );
    }

    /// R14: a repeating connector over a non-idempotent operation is refused.
    #[test]
    fn retry_needs_idempotency() {
        let c = connector(json!({"kind": "api", "api": "v", "retry": {"maxAttempts": 3}}));
        let risky = Operation {
            idempotency_header: None,
            idempotent: false,
            key: "pay".into(),
            ..Operation::default()
        };
        assert!(
            c.check(&[risky], &Bounds::default())
                .iter()
                .any(|v| v.code == "retryNeedsIdempotency")
        );
        assert!(
            c.check(
                &[Operation {
                    key: "a".into(),
                    ..Operation::default()
                }],
                &Bounds::default()
            )
            .is_empty()
        );
    }

    /// R17: a pointer to a classified member is refused on save, with its place.
    #[test]
    fn a_pointer_to_a_secret_is_refused() {
        let op = Operation {
            key: "check".into(),
            input_schema: json!({"properties": {"ssn": {"x-kn-classification": "secret"}}}),
            record: record::Policy {
                request: vec!["/ssn".into()],
                response: vec![],
            },
            ..Operation::default()
        };
        let c = connector(json!({"kind": "api", "api": "v"}));
        let v = c.check(&[op], &Bounds::default());
        assert_eq!(
            (v[0].pointer.as_str(), v[0].code),
            ("/operations/0/record/request/ssn", "recordClassified")
        );
    }

    /// R2: the missing pieces; R29: who may call.
    #[test]
    fn completeness_and_callers() {
        let c = connector(
            json!({"kind": "api", "api": "v", "inbound": {"enabled": true, "scheme": "standard-webhooks", "signatureHeader": "webhook-signature", "referencePath": "/ref", "secret": "s"}}),
        );
        let facts = Facts {
            credential_ready: false,
            host_approved: true,
            inbound_secret_ready: false,
        };
        assert_eq!(c.missing(&facts), ["credential", "inbound.secret"]);
        let callers = AllowedCallers {
            flows: false,
            modules: vec!["m".into()],
            system: vec!["kn-notify".into()],
        };
        let setting = vec!["kn-notify".to_owned()];
        assert!(!callers.allows(CallerKind::Flow, "", &setting));
        assert!(callers.allows(CallerKind::Module, "m", &setting));
        assert!(!callers.allows(CallerKind::Module, "x", &setting));
        assert!(callers.allows(CallerKind::System, "kn-notify", &setting));
        assert!(!callers.allows(CallerKind::System, "kn-notify", &[]));
        assert!(
            !AllowedCallers {
                system: vec![],
                ..callers
            }
            .allows(CallerKind::System, "kn-notify", &setting)
        );
    }
}
