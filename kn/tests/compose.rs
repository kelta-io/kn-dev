//! The stacks' compose files (spec p1/09a Q8 and §6, spec p1/10, spec p1/12): only the test
//! overrides (`compose/overlays/test.yaml`, `compose/overlays/split.test.yaml`) allow direct login; the edge signs
//! `Kn-Assertion` with the dev stack's edge key, a file, and core and identity trust nothing else
//! in any stack; the issuer base sits under a path on the one published port (all-in-one) or on
//! its own `*.localhost` origin (split). The test stacks' admin gets first access by claim link,
//! the dev stacks' by its dev password (spec p1/09b Q9, X10). The gate overrides run only
//! `distribution.yaml`'s images and publish no port. Only the Phase 3 test overlays run the GitHub
//! stand-in and trust its test-only CA (spec p3/15 C18); the Phase 3 gate overlay closes its port
//! and hands the CA over by content (spec p3/16 C4). Only the Phase 5 overlays run kn-cli, behind
//! the edge (spec p5/19 C25). No database needed.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::path::{Path, PathBuf};

use p256::pkcs8::{DecodePrivateKey as _, DecodePublicKey as _};
use serde_json::Value;

const DIRECT_LOGIN: &str = "KN_IDENTITY_DIRECT_LOGIN_ALLOWED";
const BOOTSTRAP_PASSWORD: &str = "KELTA_BOOTSTRAP_ADMIN_PASSWORD";
/// Spec ops/dev-quickstart C1, C4.
const LOCAL_PASSWORD: &str = "KN_BOOTSTRAP_LOCAL_PASSWORD";
const APP_URL: &str = "KN_BOOTSTRAP_APP_URL";
/// What [`settings_of`] answers for a name without a value, which Compose leaves out of the
/// container.
const LEFT_OUT: &str = "null";
const CLAIM_LINK_OUT: &str = "--claim-link-out";
const SIGNING_KEY_FILE: &str = "KN_EDGE_ASSERTION_SIGNING_KEY_FILE";
const SIGNING_KEY: &str = "KN_EDGE_ASSERTION_SIGNING_KEY";
const PUBLIC_KEYS: &str = "KN_ASSERTION_PUBLIC_KEYS";
const ISSUER: &str = "KELTA_AUTH_ISSUER_URI";
const HASH_KEY: &str = "KN_IDENTITY_HASH_KEY";
const INTERNAL_TOKEN: &str = "KN_INTERNAL_TOKEN";
const JWK_SET: &str = "JWK_SET";
const ENCRYPTION_KEY: &str = "KELTA_ENCRYPTION_KEY";
const EXTRA_CA_FILE: &str = "KN_TLS_EXTRA_CA_FILE";

/// The GitHub stand-in's shared definition, which only the Phase 3 test overlays include, and its
/// test-only CA, which only they mount (spec p3/15 C18).
const STAND_IN_FILE: &str = "compose/github-stand-in.yaml";
const STAND_IN_CA: &str = "github-stand-in/certs/ca.test-only.pem";
/// The Phase 3 test overlays and the service that runs core in each topology.
const PHASE_THREE_TEST_OVERLAYS: [(&str, &str); 2] = [
    ("compose/overlays/p3.test.yaml", "kn"),
    ("compose/overlays/split.p3.test.yaml", "kn-core"),
];
/// The Phase 3 gate overlay, which both topologies' gate stacks layer last (spec p3/16 C4), and
/// the variable `scripts/gate.sh` hands the stand-in's CA over in, by content.
const PHASE_THREE_GATE_OVERLAY: &str = "compose/overlays/p3.gate.yaml";
const STAND_IN_CA_CONTENT: &str = "KN_GATE_GITHUB_STAND_IN_CA";

/// Spec p6/10 C20: the Phase 6 test overlays, which give the stand-in the echo API's two names on
/// the stack's network, and nothing else of it.
const PHASE_SIX_TEST_OVERLAYS: [&str; 2] = ["compose/overlays/p6.test.yaml", "compose/overlays/split.p6.test.yaml"];
const ECHO_ALIASES: [&str; 2] = ["api.stand-in.test", "api-private.stand-in.test"];

/// Spec p4/01 C24: the module fixture's test-only CA, and the bundle of the test CAs the Phase 4
/// test overlays trust (the stand-in's, then the fixture's, then, spec p5/12, the relay
/// stand-in's).
const FIXTURE_CA: &str = "acceptance/modules/support/certs/ca.test-only.pem";
/// Spec p5/13 Annex B: the SNS fixture's test-only CA, its one host and the entry that resolves it.
const SNS_CA: &str = "acceptance/platform-modules/support/certs/ca.test-only.pem";
const SNS_HOST: &str = "sns-fixture";
const SNS_HOST_ENTRY: &str = "sns-fixture:host-gateway";
/// Spec p5/12 → The relay stand-in: its definition, its test-only CA and its one host.
const RELAY_FILE: &str = "compose/mailpit-relay.yaml";
const RELAY_CA: &str = "compose/mailpit-relay/certs/ca.test-only.pem";
const TEST_CA_BUNDLE: &str = "compose/test-ca-bundle.test-only.pem";
/// Spec p5/06 → The test IdP: Keycloak's definition, its test-only certificates and its one host.
const KEYCLOAK_FILE: &str = "compose/keycloak.yaml";
const KEYCLOAK_CA: &str = "compose/keycloak/certs/ca.test-only.pem";
const KEYCLOAK: &str = "keycloak";
/// Spec p8/07 §6: the client document host, its test-only CA, its one name, the test overlay of each
/// topology that runs it and the gate overlay both share, which hands its files over by content.
const CLIENT_DOCS_FILE: &str = "compose/client-docs.yaml";
const CLIENT_DOCS_CA: &str = "compose/client-docs/certs/ca.test-only.pem";
const LLM_CA: &str = "compose/llm-stand-in/certs/ca.test-only.pem";
const VENDOR_CA: &str = "compose/vendor-stand-in/certs/ca.test-only.pem";
const CLIENT_DOCS: &str = "client-docs";
const CLIENT_DOCS_HOST: &str = "client-docs.test";
const CLIENT_DOCS_OVERLAYS: [&str; 2] = ["compose/overlays/p8.test.yaml", "compose/overlays/split.p8.test.yaml"];
const CLIENT_DOCS_GATE_OVERLAY: &str = "compose/overlays/p8.gate.yaml";
/// The Phase 5 test overlays that run Keycloak, with the services each gives the bundle (the split
/// stack's kn-core replicas have it from compose/overlays/split.p4.test.yaml).
const PHASE_FIVE_TEST_OVERLAYS: [(&str, &[&str]); 2] = [
    ("compose/overlays/p5.test.yaml", &[]),
    ("compose/overlays/split.p5.test.yaml", &["kn-identity", "kn-notify"]),
];
/// The Phase 5 gate overlays (kn-dev spec p5/23 C6), each with the service that runs core in its
/// topology, and the variable `scripts/gate.sh` hands each stand-in's committed test-only file over
/// in, by content, keyed by the config the test overlays mount it as.
const PHASE_FIVE_GATE_OVERLAYS: [(&str, &str); 2] = [
    ("compose/overlays/p5.gate.yaml", "kn"),
    ("compose/overlays/split.p5.gate.yaml", "kn-core"),
];
/// Spec p5/23 C9: the conformance twins of the split gate overlay, with their image variables, and
/// the config that holds the internal token they send to the kit's native JWKS route.
const PHASE_FIVE_TWINS: [(&str, &str); 2] = [
    ("kn-mcp-conformance", "KN_MCP_IMAGE"),
    ("kn-observability-conformance", "KN_OBSERVABILITY_IMAGE"),
];
const TWIN_TOKEN_CONFIG: &str = "conformance-internal-token";
/// Spec p5/23 C8: the OpenID conformance suite's services, which only the Phase 5 gate overlays
/// include.
const OIDF_FILE: &str = "compose/oidf.yaml";
const PHASE_FIVE_GATE_CONTENT: [(&str, &str); 6] = [
    ("keycloak-cert", "KN_GATE_KEYCLOAK_CERT"),
    ("keycloak-key", "KN_GATE_KEYCLOAK_KEY"),
    ("lgtm-tempo", "KN_GATE_LGTM_TEMPO"),
    ("mailpit-relay-cert", "KN_GATE_RELAY_CERT"),
    ("mailpit-relay-key", "KN_GATE_RELAY_KEY"),
    ("mailpit-relay-auth", "KN_GATE_RELAY_AUTH"),
];
/// The module fixture's one host and the host entry that resolves it on a local test stack.
const FIXTURE_HOST: &str = "module-fixture";
const FIXTURE_HOST_ENTRY: &str = "module-fixture:host-gateway";
/// The Phase 4 test overlays and gate overlays, with the service that runs core in each topology,
/// and the variable `scripts/gate.sh` hands the bundle over in, by content.
const PHASE_FOUR_TEST_OVERLAYS: [(&str, &str); 2] = [
    ("compose/overlays/p4.test.yaml", "kn"),
    ("compose/overlays/split.p4.test.yaml", "kn-core"),
];
const PHASE_FOUR_GATE_OVERLAYS: [(&str, &str); 2] = [
    ("compose/overlays/p4.gate.yaml", "kn"),
    ("compose/overlays/split.p4.gate.yaml", "kn-core"),
];
const TEST_CA_BUNDLE_CONTENT: &str = "KN_GATE_TEST_CA_BUNDLE";

/// Spec p4/12 C25, p4/15 C4: the module services, one shared definition which only the Phase 4
/// test overlays include, and the flag that lets kn-billing call the mock over plain HTTP.
const MODULES_FILE: &str = "compose/modules.yaml";
const BILLING_INSECURE_HTTP: &str = "KN_BILLING_STRIPE_INSECURE_HTTP";
const STRIPE_MOCK: &str = "stripe-mock";
/// Spec p4/15 C4, C7: the modules the stack installs (profile `modules`), with their loopback
/// port; the conformance probe's modules (profile `conformance`), each trusting the kit; the kit
/// (profile `kit`). Each module service with the image variable the gate runs it by (C5).
const INSTALLED_MODULES: [(&str, &str, &str); 2] = [
    (
        "kn-billing",
        "KN_BILLING_IMAGE",
        "127.0.0.1:${KN_DEV_BILLING_PORT:-8091}:8080",
    ),
    (
        "kn-module-stub",
        "KN_MODULE_STUB_IMAGE",
        "127.0.0.1:${KN_DEV_STUB_PORT:-8092}:8080",
    ),
];
const CONFORMANCE_MODULES: [(&str, &str); 2] = [
    ("kn-billing-conformance", "KN_BILLING_IMAGE"),
    ("kn-module-stub-conformance", "KN_MODULE_STUB_IMAGE"),
];
const KIT: (&str, &str) = ("kn-conformance", "KN_CONFORMANCE_IMAGE");
/// Spec p6/01 C15: kn-alerting, profile `tenant-modules`, and its loopback port.
const ALERTING: (&str, &str) = ("kn-alerting", "127.0.0.1:${KN_DEV_ALERTING_PORT:-8093}:8080");
/// Spec p6/05 C27: kn-support, profile `tenant-modules`, and its loopback port.
const SUPPORT: (&str, &str) = ("kn-support", "127.0.0.1:${KN_DEV_SUPPORT_PORT:-8094}:8080");
/// Kn-dev spec p6/08 C23: kn-campaigns, profile `tenant-modules`, and its loopback port.
const CAMPAIGNS: (&str, &str) = ("kn-campaigns", "127.0.0.1:${KN_DEV_CAMPAIGNS_PORT:-8096}:8080");
const KIT_ISSUER: &str = "http://kn-conformance:9000/api/modules";
/// Kn-dev spec p6/11 C5: the Phase 6 gate overlays, each with the healthy edge the tenant modules
/// wait for in its topology; the tenant modules they run, with their image variables
/// (`distribution.py env` names each from its `modules` key, C7); the conformance twins of C6 in
/// `compose/modules.yaml`; and kn-files' twin, which the split overlay alone defines.
const PHASE_SIX_GATE_OVERLAYS: [(&str, &str); 2] = [
    ("compose/overlays/p6.gate.yaml", "kn"),
    ("compose/overlays/split.p6.gate.yaml", "kn-edge"),
];
const TENANT_MODULES: [(&str, &str); 4] = [
    ("kn-alerting", "KN_ALERTING_IMAGE"),
    ("kn-alerting-previous", "KN_ALERTING_PREVIOUS_IMAGE"),
    ("kn-support", "KN_SUPPORT_IMAGE"),
    // Spec p6/11 C9: the `campaigns` group's module.
    ("kn-campaigns", "KN_CAMPAIGNS_IMAGE"),
];
const PHASE_SIX_TWINS: [(&str, &str); 3] = [
    ("kn-alerting-conformance", "KN_ALERTING_IMAGE"),
    ("kn-support-conformance", "KN_SUPPORT_IMAGE"),
    ("kn-campaigns-conformance", "KN_CAMPAIGNS_IMAGE"),
];
const FILES_TWIN: (&str, &str) = ("kn-files-conformance", "KN_FILES_IMAGE");
const MINIO_FILE: &str = "compose/minio.yaml";
/// The browser push service stand-in (spec p6/14 R16), and the value that makes it the whole
/// provider list of the services that enroll and send, each with the topology's overlay.
const PUSH_FILE: &str = "compose/push-stand-in.yaml";
const PUSH_STANDIN: &str = "https://push.stand-in.test,/etc/kn/web-push-stand-in.pem";
const PUSH_OVERLAYS: [(&str, &[&str]); 2] = [
    ("compose/overlays/p6.test.yaml", &["kn"]),
    ("compose/overlays/split.p6.test.yaml", &["kn-core", "kn-notify"]),
];
/// The kit's base URL the twins declare (`compose/modules.yaml`'s `x-kit-base`).
const KIT_BASE: &str = "https://module.conformance.test";
/// Spec p4/15 C6: kn-notify's conformance replica and what it alone runs on, in the split gate
/// overlay only; the variable that points it at the kit's keys; its own database and NATS.
const NOTIFY_REPLICA: [&str; 5] = [
    "kn-notify-conformance",
    "kn-notify-conformance-core-migrate",
    "kn-notify-conformance-db",
    "kn-notify-conformance-migrate",
    "nats-conformance",
];
const NOTIFY_JWKS_URL: &str = "KN_NOTIFY_MODULE_CALL_JWKS_URL";
const NOTIFY_DATABASE: &str = "postgres://kn_app@postgres:5432/kn_notify_conformance";
const NOTIFY_NATS: &str = "nats://nats-conformance:4222";

/// Every compose file of the stacks: the all-in-one stack, its test and gate overrides, the
/// infrastructure both topologies include, and the split stack with its overrides (spec p1/12).
const FILES: [&str; 7] = [
    "compose.yaml",
    "compose/overlays/test.yaml",
    "compose/overlays/gate.yaml",
    "compose/infra.yaml",
    "compose.split.yaml",
    "compose/overlays/split.test.yaml",
    "compose/overlays/split.gate.yaml",
];

/// The repo root, where the compose files are.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// A compose file of the repo root, its anchors resolved and `<<` merge keys applied.
fn load(name: &str) -> Value {
    let path = root().join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_saphyr::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Every place `name` is set in `value`, as `(dotted path, value)`: a mapping key, or a
/// `NAME=value` (or bare `NAME`) item of a list-form `environment`.
fn settings(value: &Value, name: &str, path: &str, found: &mut Vec<(String, String)>) {
    let join = |key: &str| {
        if path.is_empty() {
            key.to_owned()
        } else {
            format!("{path}.{key}")
        }
    };
    match value {
        Value::Object(mapping) => {
            for (key, item) in mapping {
                let here = join(key);
                if key == name {
                    let text = match item {
                        Value::String(text) => text.clone(),
                        // A YAML bool or number, which compose would refuse anyway.
                        other => other.to_string(),
                    };
                    found.push((here.clone(), text));
                }
                settings(item, name, &here, found);
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                let here = join(&index.to_string());
                if let Value::String(text) = item {
                    if text == name {
                        found.push((here.clone(), String::new()));
                    } else if let Some(rest) = text.strip_prefix(&format!("{name}=")) {
                        found.push((here.clone(), rest.to_owned()));
                    }
                }
                settings(item, name, &here, found);
            }
        }
        _ => {}
    }
}

fn settings_of(value: &Value, name: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    settings(value, name, "", &mut found);
    found
}

fn env<'a>(file: &'a Value, service: &str, name: &str) -> &'a str {
    file["services"][service]["environment"][name]
        .as_str()
        .unwrap_or_else(|| panic!("services.{service}.environment.{name} is not a string"))
}

#[test]
fn only_the_test_overrides_allow_direct_login() {
    for name in FILES {
        let set = settings_of(&load(name), DIRECT_LOGIN);
        let expected = match name {
            "compose/overlays/test.yaml" => {
                vec![(format!("services.kn.environment.{DIRECT_LOGIN}"), "true".to_owned())]
            }
            "compose/overlays/split.test.yaml" => vec![(
                format!("services.kn-identity.environment.{DIRECT_LOGIN}"),
                "true".to_owned(),
            )],
            // compose.yaml and compose.split.yaml: small installs copy them.
            _ => Vec::new(),
        };
        assert_eq!(
            set, expected,
            "{name}: only the test overrides set {DIRECT_LOGIN}, to \"true\", on the service that runs identity"
        );
    }
}

/// Spec p1/10 → Assertion: the dev stack's edge signs with a key from a file (a compose secret),
/// a P-256 PKCS#8 key; `kn serve` derives the public half, so neither file sets
/// `KN_ASSERTION_PUBLIC_KEYS`, and the test override sets no key of its own: core and identity
/// trust the edge alone.
#[test]
fn the_edge_signs_with_the_dev_key_file_and_kn_trusts_no_other() {
    let dev = load("compose.yaml");
    let test = load("compose/overlays/test.yaml");
    let path = env(&dev, "kn", SIGNING_KEY_FILE);
    let secret = path
        .strip_prefix("/run/secrets/")
        .unwrap_or_else(|| panic!("{SIGNING_KEY_FILE} is not a compose secret: {path}"));
    assert!(
        dev["services"]["kn"]["secrets"]
            .as_array()
            .is_some_and(|s| s.iter().any(|v| v.as_str() == Some(secret))),
        "kn does not mount the secret {secret}"
    );
    let file = dev["secrets"][secret]["file"].as_str().unwrap();
    assert!(
        file.contains("test-only"),
        "the dev key's file name says TEST ONLY: {file}"
    );
    let pem = std::fs::read_to_string(root().join(file)).unwrap();
    p256::SecretKey::from_pkcs8_pem(&pem).expect("a P-256 PKCS#8 private key");

    for (name, file) in [("compose.yaml", &dev), ("compose/overlays/test.yaml", &test)] {
        for variable in [PUBLIC_KEYS, SIGNING_KEY] {
            let set = settings_of(file, variable);
            assert!(set.is_empty(), "{name} sets {variable}: {set:?}");
        }
    }
    assert!(settings_of(&test, SIGNING_KEY_FILE).is_empty());
}

/// Clients use one port, `kn`'s (the edge's public listener): the issuer base is on it, under
/// `/auth`, for `kn` and `kn-bootstrap` alike, so core's routes answer on the same origin (spec
/// p1/10 → Matching 1). The test override keeps it and adds no service.
#[test]
fn the_issuer_base_is_under_a_path_on_the_one_published_port() {
    let dev = load("compose.yaml");
    let issuer = env(&dev, "kn", ISSUER);
    assert_eq!(issuer, "http://localhost:${KN_DEV_HTTP_PORT:-8080}/auth");
    assert_eq!(env(&dev, "kn-bootstrap", ISSUER), issuer);
    assert_eq!(
        dev["services"]["kn"]["ports"][0].as_str(),
        Some("127.0.0.1:${KN_DEV_HTTP_PORT:-8080}:8080")
    );

    let test = load("compose/overlays/test.yaml");
    assert!(
        settings_of(&test, ISSUER).is_empty(),
        "the test override moves the issuer"
    );
    let mut services: Vec<&String> = test["services"].as_object().unwrap().keys().collect();
    services.sort();
    assert_eq!(services, ["kn", "kn-bootstrap"], "the test override adds a service");
}

/// `kn identity-client-secret` runs in a one-off container of `kn-bootstrap`
/// (`.claude/docs/stacks.md` → Dev stack): it stores the secret's hash with identity's hash key,
/// so `kn-bootstrap` has the key `kn` checks secrets with, and the test override changes neither.
#[test]
fn kn_bootstrap_hashes_with_the_key_kn_checks() {
    let dev = load("compose.yaml");
    let key = env(&dev, "kn", HASH_KEY);
    assert!(!key.is_empty());
    assert_eq!(env(&dev, "kn-bootstrap", HASH_KEY), key);
    assert!(settings_of(&load("compose/overlays/test.yaml"), HASH_KEY).is_empty());
}

/// The `command` of a service, as strings (empty when the file does not set one).
/// Spec p1/11 → Serving, X1: the edge in `kn` serves the shell on the stack's one origin. The
/// shell is in the default stack (no profile), unpublished, on the same issuer base as `kn`.
#[test]
fn the_edge_serves_the_shell_on_the_stack_origin() {
    let dev = load("compose.yaml");
    let shell = &dev["services"]["kn-shell"];
    assert!(shell.is_object(), "compose.yaml has no kn-shell service");
    assert!(
        shell.get("profiles").is_none(),
        "kn-shell is in a profile: the default stack skips it"
    );
    assert!(
        shell.get("ports").is_none(),
        "kn-shell is published: only the edge reaches it"
    );
    assert_eq!(env(&dev, "kn-shell", ISSUER), env(&dev, "kn", ISSUER));
    assert_eq!(env(&dev, "kn", "KN_SHELL_URL"), "http://kn-shell:8080");
}

/// Spec p5/19 C25: kn-cli runs only in the Phase 5 overlays, by its pinned image variable, builds
/// nothing and is not published; the edge of each topology reaches it at KN_CLI_URL, and its
/// sign-in config names that topology's issuer base.
#[test]
fn the_kn_cli_service_is_in_the_phase_5_overlays_only_unpublished_with_kn_cli_url_on_the_edge() {
    const CLI: &str = "kn-cli";
    const CLI_URL: &str = "KN_CLI_URL";
    const SHARED: &str = "compose/overlays/p5.yaml";
    const ALL_IN_ONE: &str = "compose/overlays/p5.test.yaml";
    const SPLIT: &str = "compose/overlays/split.p5.yaml";

    for name in compose_files() {
        let file = load(&name);
        let defines = file["services"].get(CLI).is_some();
        let sets_url = !mentions_of(&file, CLI_URL).is_empty() || !settings_of(&file, CLI_URL).is_empty();
        if name != SHARED && name != SPLIT {
            assert!(!defines, "{name} defines {CLI}: only the Phase 5 overlays run it");
        }
        if name != ALL_IN_ONE && name != SPLIT {
            assert!(!sets_url, "{name} sets {CLI_URL}: only the Phase 5 overlays do");
        }
    }

    for name in [SHARED, ALL_IN_ONE, SPLIT] {
        assert_eq!(load(name)["x-kn-phase"], serde_json::json!(5), "{name}");
    }

    let shared = load(SHARED);
    let cli = &shared["services"][CLI];
    assert_eq!(
        image_variable(cli["image"].as_str().unwrap_or_default()),
        Some("KN_CLI_IMAGE"),
        "{SHARED}: {CLI} runs the pinned image"
    );
    for key in ["build", "ports", "profiles", "volumes"] {
        assert!(cli.get(key).is_none(), "{SHARED}: {CLI} sets {key}");
    }
    assert_eq!(
        cli["read_only"],
        serde_json::json!(true),
        "{SHARED}: {CLI} is read-only"
    );
    assert_eq!(
        env(&shared, CLI, ISSUER),
        env(&load("compose.yaml"), "kn", ISSUER),
        "{SHARED}: {CLI}'s issuer base is the all-in-one stack's"
    );

    assert_eq!(env(&load(ALL_IN_ONE), "kn", CLI_URL), "http://kn-cli:8080");
    let split = load(SPLIT);
    assert_eq!(env(&split, "kn-edge", CLI_URL), "http://kn-cli:8080");
    assert!(
        split["services"][CLI].get("image").is_none() && split["services"][CLI].get("ports").is_none(),
        "{SPLIT}: {CLI} changes only its issuer base"
    );
    assert_eq!(
        env(&split, CLI, ISSUER),
        env(&load("compose.split.yaml"), "kn-edge", ISSUER),
        "{SPLIT}: {CLI}'s issuer base is the split stack's"
    );
}

fn command(file: &Value, service: &str) -> Vec<String> {
    file["services"][service]["command"]
        .as_array()
        .map(|items| items.iter().map(|i| i.as_str().unwrap().to_owned()).collect())
        .unwrap_or_default()
}

/// Spec ops/dev-quickstart R15, R16, C5: the dev stack's well-known password is stored
/// loopback-only (`kn bootstrap` exits `78` under any other issuer), the address it writes is the
/// one the edge is published at, and every port binds to loopback alone.
#[test]
fn the_dev_stack_keeps_its_password_on_loopback_only() {
    let dev = load("compose.yaml");
    assert_eq!(env(&dev, "kn-bootstrap", LOCAL_PASSWORD), "true");
    assert!(!env(&dev, "kn-bootstrap", BOOTSTRAP_PASSWORD).is_empty());
    let origin = "http://localhost:${KN_DEV_HTTP_PORT:-8080}";
    assert_eq!(env(&dev, "kn-bootstrap", APP_URL), origin);
    assert_eq!(dev["x-issuer"][ISSUER], format!("{origin}/auth"));
    for (file, name) in [
        (&dev, "compose.yaml"),
        (&load("compose/infra.yaml"), "compose/infra.yaml"),
    ] {
        for (service, definition) in file["services"].as_object().unwrap() {
            for port in definition["ports"].as_array().into_iter().flatten() {
                let port = port.as_str().unwrap();
                assert!(port.starts_with("127.0.0.1:"), "{name}: {service} publishes {port}");
            }
        }
    }
    // `./dev` picks the images without another compose file.
    assert_eq!(dev["x-kn-image"]["image"], "${KN_IMAGE:-kelta-next/kn:dev}");
    assert_eq!(
        dev["services"]["kn-shell"]["image"],
        "${KN_SHELL_IMAGE:-kelta-next/kn-shell:dev}"
    );
}

/// Spec ops/dev-quickstart R18, C6: no other file sets the local password, the test overlay takes
/// it out of the stack it starts from, and the split stack, which installs copy, names neither
/// variable.
#[test]
fn only_the_dev_stack_sets_the_local_password() {
    for name in compose_files() {
        let set = settings_of(&load(&name), LOCAL_PASSWORD);
        let here = format!("services.kn-bootstrap.environment.{LOCAL_PASSWORD}");
        let expected = match name.as_str() {
            "compose.yaml" => vec![(here, "true".to_owned())],
            "compose/overlays/test.yaml" | "compose/overlays/gate.yaml" => vec![(here, LEFT_OUT.to_owned())],
            _ => Vec::new(),
        };
        assert_eq!(set, expected, "{name}");
    }
    assert_eq!(settings_of(&load("compose.split.yaml"), APP_URL), Vec::new());
}

/// Spec ops/dev-quickstart C6: a gate may run an older pinned `kn`, which exits `78` on a name it
/// does not know, so the gate overlay leaves both new names out. A name without a value is not
/// `!reset`: Compose ignores a reset of one name once two files have merged the `environment`.
#[test]
fn the_gate_overlay_resets_the_bootstrap_names() {
    let gate = load("compose/overlays/gate.yaml");
    let environment = gate["services"]["kn-bootstrap"]["environment"].as_object().unwrap();
    for name in [LOCAL_PASSWORD, APP_URL] {
        assert!(environment.get(name).is_some_and(Value::is_null), "{name}");
    }
    let text = std::fs::read_to_string(root().join("compose/overlays/gate.yaml")).unwrap();
    for line in text.lines().filter(|line| line.contains("KN_BOOTSTRAP_")) {
        assert!(line.trim_end().ends_with(':'), "{line}");
    }
}

/// Exactly one first credential per stack (spec p1/09b Q9, X10): each test override runs
/// `kn bootstrap --claim-link-out <path>` with the password variable empty (unset: with a
/// password, bootstrap stores it and writes no link), so the setup step can redeem the link with
/// the suites' password; the dev stacks keep their dev password (the split one's is changed at the
/// first sign-in) and mint no link.
#[test]
fn the_test_stacks_give_first_access_by_claim_link() {
    for (dev_name, test_name) in [
        ("compose.yaml", "compose/overlays/test.yaml"),
        ("compose.split.yaml", "compose/overlays/split.test.yaml"),
    ] {
        let test = load(test_name);
        let args = command(&test, "kn-bootstrap");
        assert_eq!(
            args.first().map(String::as_str),
            Some("bootstrap"),
            "{test_name}: {args:?}"
        );
        let flag = args.iter().position(|a| a == CLAIM_LINK_OUT);
        let path = flag.and_then(|i| args.get(i + 1));
        assert!(
            path.is_some_and(|p| p.starts_with('/')),
            "{test_name}'s kn-bootstrap runs `bootstrap {CLAIM_LINK_OUT} <absolute path>`: {args:?}"
        );
        assert_eq!(
            env(&test, "kn-bootstrap", BOOTSTRAP_PASSWORD),
            "",
            "{test_name}'s kn-bootstrap must unset {BOOTSTRAP_PASSWORD}, or no link is written"
        );
        let elsewhere: Vec<_> = settings_of(&test, BOOTSTRAP_PASSWORD)
            .into_iter()
            .filter(|(path, _)| path != &format!("services.kn-bootstrap.environment.{BOOTSTRAP_PASSWORD}"))
            .collect();
        assert!(
            elsewhere.is_empty(),
            "{test_name} sets {BOOTSTRAP_PASSWORD} elsewhere: {elsewhere:?}"
        );

        let dev = load(dev_name);
        assert_eq!(
            command(&dev, "kn-bootstrap"),
            vec!["bootstrap".to_owned()],
            "{dev_name}"
        );
        assert!(
            !env(&dev, "kn-bootstrap", BOOTSTRAP_PASSWORD).is_empty(),
            "{dev_name}: the dev stack's admin signs in with its dev password"
        );
    }
}

/// The names of a file's services.
fn services(file: &Value) -> Vec<String> {
    let mut names: Vec<String> = file["services"]
        .as_object()
        .map(|services| services.keys().cloned().collect())
        .unwrap_or_default();
    names.sort();
    names
}

/// The settings of `name` under `services.`, without the anchors' own `x-…` definitions.
fn service_settings(file: &Value, name: &str) -> Vec<(String, String)> {
    settings_of(file, name)
        .into_iter()
        .filter(|(path, _)| path.starts_with("services."))
        .collect()
}

/// The service names a setting is set on, in order.
fn set_on(found: &[(String, String)]) -> Vec<String> {
    let mut names: Vec<String> = found
        .iter()
        .map(|(path, _)| path.split('.').nth(1).unwrap().to_owned())
        .collect();
    names.sort();
    names
}

/// Spec p1/12 → The split topology: postgres, nats and their volumes are compose/infra.yaml's,
/// which both topologies include, so the gate runs both on one database and NATS definition.
#[test]
fn both_topologies_include_one_infrastructure() {
    let infra = load("compose/infra.yaml");
    assert_eq!(services(&infra), ["nats", "postgres"]);
    for name in ["compose.yaml", "compose.split.yaml"] {
        let file = load(name);
        assert_eq!(
            file["include"]
                .as_array()
                .map(|i| i.iter().filter_map(Value::as_str).collect::<Vec<_>>()),
            Some(vec!["compose/infra.yaml"]),
            "{name} includes compose/infra.yaml"
        );
        for own in ["postgres", "nats"] {
            assert!(file["services"].get(own).is_none(), "{name} defines {own} itself");
        }
        assert!(file.get("volumes").is_none(), "{name} defines volumes itself");
    }
    for (_, image) in infra["services"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(n, s)| (n, &s["image"]))
    {
        let image = image.as_str().unwrap();
        assert!(image.contains("@sha256:"), "{image}: infrastructure runs by digest");
    }
    let script = infra["configs"]["kn-postgres-init"]["file"].as_str().unwrap();
    assert!(
        root().join("compose").join(script).is_file(),
        "{script}: the role init script"
    );
}

/// Kn-dev spec p2/48 R8: the database init script creates `btree_gist` in the application
/// database, which a range key's exclusion constraint needs.
#[test]
fn the_init_script_creates_btree_gist_in_the_app_database() {
    let script = std::fs::read_to_string(root().join("compose/postgres/10-kelta-next.sh")).unwrap();
    let create = script
        .find("CREATE EXTENSION IF NOT EXISTS btree_gist")
        .expect("the init script creates btree_gist");
    let connect = script[..create]
        .rfind("--dbname \"$APP_DATABASE\"")
        .expect("in the application database");
    assert!(
        script.find("CREATE DATABASE").unwrap() < connect,
        "after the database exists"
    );
}

/// Spec p1/12 → Keys: in the split stack the edge signs with the dev stack's key file, and core
/// and identity trust its public half, written out (no `kn serve` derives it there), and nothing
/// else. The overrides change no key.
#[test]
fn the_split_stack_trusts_the_dev_edge_key_alone() {
    let dev = load("compose.yaml");
    let split = load("compose.split.yaml");
    let path = env(&split, "kn-edge", SIGNING_KEY_FILE);
    let secret = path
        .strip_prefix("/run/secrets/")
        .unwrap_or_else(|| panic!("{SIGNING_KEY_FILE} is not a compose secret: {path}"));
    assert!(
        split["services"]["kn-edge"]["secrets"]
            .as_array()
            .is_some_and(|s| s.iter().any(|v| v.as_str() == Some(secret))),
        "kn-edge does not mount the secret {secret}"
    );
    let file = split["secrets"][secret]["file"].as_str().unwrap();
    assert_eq!(
        Some(file),
        dev["secrets"]["kn_edge_assertion_signing_key"]["file"].as_str(),
        "the split edge signs with the dev stack's key file"
    );
    let pem = std::fs::read_to_string(root().join(file)).unwrap();
    let public = p256::SecretKey::from_pkcs8_pem(&pem).unwrap().public_key();

    let trusted = service_settings(&split, PUBLIC_KEYS);
    assert_eq!(set_on(&trusted), ["kn-core", "kn-identity"], "{trusted:?}");
    for (path, text) in &trusted {
        let key = p256::PublicKey::from_public_key_pem(text.trim())
            .unwrap_or_else(|e| panic!("{path}: one PEM public key: {e}"));
        assert_eq!(key, public, "{path} is not the public half of {file}");
    }
    assert_eq!(set_on(&service_settings(&split, SIGNING_KEY_FILE)), ["kn-edge"]);
    assert!(service_settings(&split, SIGNING_KEY).is_empty());
    for name in [
        "compose/overlays/split.test.yaml",
        "compose/overlays/split.gate.yaml",
        "compose/overlays/gate.yaml",
    ] {
        for variable in [PUBLIC_KEYS, SIGNING_KEY, SIGNING_KEY_FILE] {
            let set = settings_of(&load(name), variable);
            assert!(set.is_empty(), "{name} sets {variable}: {set:?}");
        }
    }
}

/// Spec p1/12 → Values: the edge, core and identity share the dev stack's internal token, and
/// identity's signing key, hash key and the encryption key are the dev stack's values.
#[test]
fn the_split_stack_runs_the_dev_stacks_values() {
    let dev = load("compose.yaml");
    let split = load("compose.split.yaml");
    for (name, on) in [
        (INTERNAL_TOKEN, &["kn-core", "kn-edge", "kn-identity"][..]),
        (JWK_SET, &["kn-identity"][..]),
        (HASH_KEY, &["kn-bootstrap", "kn-identity"][..]),
        (ENCRYPTION_KEY, &["kn-core", "kn-identity"][..]),
    ] {
        let expected = env(&dev, "kn", name);
        let found = service_settings(&split, name);
        assert_eq!(set_on(&found), on, "{name}: {found:?}");
        for (path, value) in found {
            assert_eq!(value, expected, "{path} is not compose.yaml's value");
        }
    }
    for name in ["compose/overlays/split.test.yaml", "compose/overlays/split.gate.yaml"] {
        for variable in [INTERNAL_TOKEN, JWK_SET, HASH_KEY, ENCRYPTION_KEY, ISSUER] {
            let set = settings_of(&load(name), variable);
            assert!(set.is_empty(), "{name} sets {variable}: {set:?}");
        }
    }
}

/// Spec p1/12 D2: the split stack serves the app on `app.localhost` and the issuer base on its
/// own origin, `auth.app.localhost`, both on the edge's one published port; every service that
/// names the issuer names this one. The test override adds no service.
#[test]
fn the_split_stack_has_two_loopback_origins_on_one_port() {
    let split = load("compose.split.yaml");
    let issuers = service_settings(&split, ISSUER);
    assert_eq!(
        set_on(&issuers),
        [
            "kn-bootstrap",
            "kn-core",
            "kn-core-migrate",
            "kn-edge",
            "kn-identity",
            "kn-shell"
        ]
    );
    for (path, issuer) in issuers {
        assert_eq!(issuer, "http://auth.app.localhost:${KN_DEV_HTTP_PORT:-8080}", "{path}");
    }
    let published: Vec<String> = services(&split)
        .into_iter()
        .filter(|s| split["services"][s].get("ports").is_some())
        .collect();
    assert_eq!(published, ["kn-edge"], "only the edge is published");
    assert_eq!(
        split["services"]["kn-edge"]["ports"][0].as_str(),
        Some("127.0.0.1:${KN_DEV_HTTP_PORT:-8080}:8080")
    );
    assert_eq!(env(&split, "kn-edge", "KN_SHELL_URL"), "http://kn-shell:8080");

    let test = load("compose/overlays/split.test.yaml");
    assert_eq!(
        services(&test),
        ["kn-bootstrap", "kn-identity"],
        "the test override adds a service"
    );
}

/// The image variables `scripts/distribution.py env` exports: one per `distribution.yaml` image
/// and module.
fn pinned_image_variables() -> Vec<String> {
    let distribution = load("distribution.yaml");
    ["images", "modules"]
        .into_iter()
        .flat_map(|section| {
            distribution[section]
                .as_object()
                .unwrap_or_else(|| panic!("distribution.yaml has no {section} map"))
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        })
        .map(|name| {
            let upper: String = name
                .to_uppercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            format!("{upper}_IMAGE")
        })
        .collect()
}

/// The variable a `${NAME:?…}` image names, if that is all the image is.
fn image_variable(image: &str) -> Option<&str> {
    let inner = image.strip_prefix("${")?.strip_suffix('}')?;
    let (name, rest) = inner.split_once(":?")?;
    (!rest.is_empty()).then_some(name)
}

/// Spec p1/12 R12: the gate builds nothing. The split stack names only `distribution.yaml`'s
/// image variables (required: an unset one refuses to start), and the all-in-one gate override
/// replaces every build of compose.yaml with one; the infrastructure runs by digest (above).
#[test]
fn the_gate_stacks_run_only_pinned_images() {
    let pinned = pinned_image_variables();
    let check = |file: &str, service: &str, image: &Value| {
        let image = image
            .as_str()
            .unwrap_or_else(|| panic!("{file}: {service} names no image"));
        let variable = image_variable(image)
            .unwrap_or_else(|| panic!("{file}: {service}'s image {image} is not a required variable"));
        assert!(
            pinned.iter().any(|p| p == variable),
            "{file}: {service}'s {variable} is not one of distribution.yaml's {pinned:?}"
        );
    };

    let split = load("compose.split.yaml");
    for service in services(&split) {
        let definition = &split["services"][&service];
        assert!(definition.get("build").is_none(), "compose.split.yaml builds {service}");
        check("compose.split.yaml", &service, &definition["image"]);
    }

    let dev = load("compose.yaml");
    let gate = load("compose/overlays/gate.yaml");
    for service in services(&dev) {
        if dev["services"][&service].get("build").is_none() {
            continue;
        }
        let definition = &gate["services"][&service];
        assert_eq!(
            definition.get("build"),
            Some(&Value::Null),
            "compose/overlays/gate.yaml does not reset {service}'s build"
        );
        check("compose/overlays/gate.yaml", &service, &definition["image"]);
    }
    for secret in ["github_token", "GIT_AUTH_TOKEN"] {
        assert_eq!(
            gate["secrets"].get(secret),
            Some(&Value::Null),
            "the build secret {secret}"
        );
    }
    let split_gate = load("compose/overlays/split.gate.yaml");
    for service in services(&split_gate) {
        let definition = &split_gate["services"][&service];
        assert!(
            definition.get("image").is_none() && definition.get("build").is_none(),
            "{service}"
        );
    }
}

/// Spec p1/12 R13: a gate stack publishes no host port, so gate stacks and developers' stacks on
/// one Docker daemon never collide (the runner reaches the edge on the stack's network), and it
/// hands the role init script and the edge's key over by content: a CI runner's daemon cannot
/// see the checkout a bind mount or a file source would name.
#[test]
fn the_gate_stacks_publish_no_port_and_mount_no_file() {
    let infra = load("compose/infra.yaml");
    for (base_name, gate_name) in [
        ("compose.yaml", "compose/overlays/gate.yaml"),
        ("compose.split.yaml", "compose/overlays/split.gate.yaml"),
    ] {
        let base = load(base_name);
        let gate = load(gate_name);
        for file in [&infra, &base] {
            for service in services(file) {
                if file["services"][&service].get("ports").is_none() {
                    continue;
                }
                assert_eq!(
                    gate["services"][&service]["ports"],
                    Value::Array(Vec::new()),
                    "{gate_name} does not reset {service}'s ports"
                );
            }
        }
        for service in services(&base).iter().chain(services(&infra).iter()) {
            for definition in [&base["services"][service], &infra["services"][service]] {
                let mounts = definition["volumes"].as_array().cloned().unwrap_or_default();
                let binds: Vec<_> = mounts
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|m| m.starts_with('.') || m.starts_with('/'))
                    .collect();
                assert!(binds.is_empty(), "{base_name}: {service} bind-mounts {binds:?}");
            }
        }
        assert_eq!(
            gate["configs"]["kn-postgres-init"],
            serde_json::json!({ "environment": "KN_GATE_POSTGRES_INIT" }),
            "{gate_name}"
        );
        assert_eq!(
            gate["secrets"]["kn_edge_assertion_signing_key"],
            serde_json::json!({ "environment": "KN_GATE_EDGE_SIGNING_KEY" }),
            "{gate_name}"
        );
    }
}

/// Spec p1/12 D3: every case runs against more than one process holding the registries: `kn`
/// twice in the all-in-one gate stack, `kn-core` twice in the split stack.
#[test]
fn the_registries_run_twice() {
    assert_eq!(
        load("compose/overlays/gate.yaml")["services"]["kn"]["deploy"]["replicas"],
        2
    );
    assert_eq!(
        load("compose.split.yaml")["services"]["kn-core"]["deploy"]["replicas"],
        2
    );
    for name in FILES {
        let file = load(name);
        for service in services(&file) {
            assert!(
                file["services"][&service].get("container_name").is_none(),
                "{name}: {service} has a container_name, which replicas and parallel stacks refuse"
            );
        }
    }
}

/// The new modules are explicit Phase 2 overlays; released Phase 1 stacks retain their pins.
#[test]
fn phase_two_notify_and_mailpit_overlays_are_explicit_and_gate_ports_are_closed() {
    let common = load("compose/overlays/p2.yaml");
    let split = load("compose/overlays/split.p2.yaml");
    let gate = load("compose/overlays/p2.gate.yaml");
    for file in [&common, &split, &gate] {
        assert_eq!(file["x-kn-phase"], serde_json::json!(2));
    }
    assert_eq!(services(&common), ["kn-rate-admission", "mailpit", "postgres"]);
    assert!(
        common["services"]["postgres"]["image"]
            .as_str()
            .unwrap()
            .contains("kn-postgres-clock:")
    );
    assert_eq!(
        common["services"]["kn-rate-admission"]["command"],
        serde_json::json!(["rate-admission", "install"])
    );
    assert!(
        common["services"]["mailpit"]["image"]
            .as_str()
            .unwrap()
            .contains("@sha256:")
    );
    assert_eq!(
        common["services"]["mailpit"]["ports"][0],
        "127.0.0.1:${KN_DEV_MAILPIT_PORT:-8025}:8025"
    );
    assert_eq!(gate["services"]["mailpit"]["ports"], serde_json::json!([]));
    assert_eq!(
        services(&split),
        ["kn-edge", "kn-identity", "kn-notify", "kn-notify-migrate"]
    );
    // Identity requires Notify's private intake in the split topology (it exits 78 without it).
    assert_eq!(
        split["services"]["kn-identity"]["environment"]["KN_NOTIFY_INTERNAL_URL"],
        "http://kn-notify:8081"
    );
    assert_eq!(
        split["services"]["kn-identity"]["depends_on"]["kn-notify"]["condition"],
        "service_healthy"
    );
    for name in ["kn-notify", "kn-notify-migrate"] {
        let service = &split["services"][name];
        assert_eq!(
            image_variable(service["image"].as_str().unwrap()),
            Some("KN_NOTIFY_IMAGE")
        );
        assert!(service.get("build").is_none());
        assert!(service.get("ports").is_none());
    }
    assert_eq!(
        split["services"]["kn-notify"]["environment"]["KN_NOTIFY_INTERNAL_PORT"],
        "8081"
    );
    assert_eq!(
        split["services"]["kn-notify-migrate"]["depends_on"]["kn-identity-migrate"]["condition"],
        "service_completed_successfully"
    );
    assert_eq!(
        split["services"]["kn-edge"]["environment"]["KN_NOTIFY_URL"],
        "http://kn-notify:8080"
    );
    assert_eq!(
        split["services"]["kn-edge"]["depends_on"]["kn-notify"]["condition"],
        "service_healthy"
    );
    let released = load("compose.split.yaml");
    for key in [
        "DATABASE_URL",
        "DATABASE_PASSWORD",
        "NATS_URL",
        INTERNAL_TOKEN,
        ENCRYPTION_KEY,
        PUBLIC_KEYS,
    ] {
        assert_eq!(
            split["services"]["kn-notify"]["environment"][key], released["services"]["kn-core"]["environment"][key],
            "Notify's dev trust/database differs for {key}"
        );
    }
}

/// Spec p3/05 C17: split core reaches kn-notify's internal listener for `smtp-login` tests. The
/// value is a Phase 3 overlay, since a released Phase 2 kn-core refuses the unknown name.
#[test]
fn phase_three_split_core_reaches_notify_internal_listener() {
    let three = load("compose/overlays/split.p3.yaml");
    assert_eq!(three["x-kn-phase"], serde_json::json!(3));
    assert_eq!(services(&three), ["kn-core"]);
    assert_eq!(
        three["services"]["kn-core"]["environment"]["KN_NOTIFY_INTERNAL_URL"],
        load("compose/overlays/split.p2.yaml")["services"]["kn-identity"]["environment"]["KN_NOTIFY_INTERNAL_URL"],
        "core and identity call the same Notify intake"
    );
    for name in ["compose.split.yaml", "compose/overlays/split.p2.yaml"] {
        assert!(
            load(name)["services"]["kn-core"]["environment"]
                .get("KN_NOTIFY_INTERNAL_URL")
                .is_none(),
            "{name}: released Phase 1/2 kn-core images refuse KN_NOTIFY_INTERNAL_URL"
        );
    }
}

/// Spec p4/02 C22: split core sends principal-token grants to kn-identity's internal listener,
/// the address the edge reads its JWKS from. The value is a Phase 4 overlay, since a released
/// Phase 3 kn-core refuses the unknown name.
#[test]
fn phase_four_split_core_reaches_identity_internal_listener() {
    let four = load("compose/overlays/split.p4.yaml");
    assert_eq!(four["x-kn-phase"], serde_json::json!(4));
    assert_eq!(services(&four), ["kn-bootstrap", "kn-core", "kn-identity"]);
    assert_eq!(
        four["services"]["kn-core"]["environment"]["KN_IDENTITY_INTERNAL_URL"],
        load("compose.split.yaml")["services"]["kn-edge"]["environment"]["KN_IDENTITY_INTERNAL_URL"],
        "core and the edge call the same identity internal listener"
    );
    for name in [
        "compose.split.yaml",
        "compose/overlays/split.p2.yaml",
        "compose/overlays/split.p3.yaml",
    ] {
        assert!(
            load(name)["services"]["kn-core"]["environment"]
                .get("KN_IDENTITY_INTERNAL_URL")
                .is_none(),
            "{name}: released Phase 1 to 3 kn-core images refuse KN_IDENTITY_INTERNAL_URL"
        );
    }
}

/// Spec p4/07 C16, C25, D7: Phase 4's split kn-core and kn-identity refuse `KN_NOTIFY_INTERNAL_URL`,
/// which the Phase 2 and 3 overlays set. `compose/overlays/split.p4.yaml` restates both services'
/// `environment` with `!override` (compose cannot drop one key): every value is
/// `compose.split.yaml`'s, kn-core adds only `KN_IDENTITY_INTERNAL_URL` and the native addresses
/// of kn-notify and kn-identity on their internal listeners, and no service of the Phase 4 split stack sets
/// `KN_NOTIFY_INTERNAL_URL`. The values the override drops from the test overlays before it come
/// back in `compose/overlays/split.p4.test.yaml`. Core starts once kn-notify's migrate registered its
/// version, since core reads the registry's distribution versions at startup only.
#[test]
fn phase_four_split_stack_reaches_notify_natively_and_sets_no_notify_internal_url() {
    const NOTIFY_INTERNAL_URL: &str = "KN_NOTIFY_INTERNAL_URL";
    const NATIVE_MODULE_URLS: &str = "KN_NATIVE_MODULE_URLS";
    let released = load("compose.split.yaml");
    let two = load("compose/overlays/split.p2.yaml");
    let four = load("compose/overlays/split.p4.yaml");
    let text = std::fs::read_to_string(root().join("compose/overlays/split.p4.yaml")).unwrap();
    for (service, added) in [
        ("kn-core", vec!["KN_IDENTITY_INTERNAL_URL", NATIVE_MODULE_URLS]),
        ("kn-identity", Vec::new()),
    ] {
        let base = released["services"][service]["environment"].as_object().unwrap();
        let mut restated = four["services"][service]["environment"].as_object().unwrap().clone();
        for name in &added {
            assert!(restated.remove(*name).is_some(), "{service}: {name} is Phase 4's");
        }
        assert_eq!(
            &restated, base,
            "{service}: compose/overlays/split.p4.yaml restates compose.split.yaml's environment, no more"
        );
    }
    assert_eq!(
        text.matches("    environment: !override\n").count(),
        2,
        "kn-core's and kn-identity's environment are each an !override"
    );
    assert_eq!(
        four["services"]["kn-core"]["environment"][NATIVE_MODULE_URLS],
        format!(
            "kn-notify=http://kn-notify:{}/modules/kn-notify,kn-identity=http://kn-identity:{}/modules/kn-identity",
            two["services"]["kn-notify"]["environment"]["KN_NOTIFY_INTERNAL_PORT"]
                .as_str()
                .unwrap(),
            released["services"]["kn-identity"]["environment"]["KN_IDENTITY_INTERNAL_PORT"]
                .as_str()
                .unwrap()
        ),
        "core calls kn-notify's and kn-identity's (kn-dev spec p5/08 C24) module routes on their \
         internal listeners"
    );
    assert_eq!(
        four["services"]["kn-core"]["depends_on"]["kn-notify-migrate"]["condition"], "service_completed_successfully",
        "D7: core starts after kn-notify registered its version"
    );
    // kn-notify's migrate installs kn-notify into every tenant (spec p4/07 C27), which moves the
    // admin's subject generation: run after the bootstrap, it revokes the admin's claim link.
    assert_eq!(
        four["services"]["kn-bootstrap"]["depends_on"]["kn-notify-migrate"]["condition"],
        "service_completed_successfully",
        "the bootstrap mints the admin's claim link after kn-notify's migrate"
    );
    // The test overlay restores what the override drops from compose/overlays/split.test.yaml.
    let test = load("compose/overlays/split.test.yaml");
    let four_test = load("compose/overlays/split.p4.test.yaml");
    assert_eq!(
        four_test["services"]["kn-identity"]["environment"], test["services"]["kn-identity"]["environment"],
        "compose/overlays/split.p4.test.yaml sets kn-identity's test values again, no more"
    );
    // No Phase 4 file layered after compose/overlays/split.p4.yaml sets the name again, and only the
    // Phase 2 and 3 overlays before it set it.
    for name in compose_files() {
        let set = settings_of(&load(&name), NOTIFY_INTERNAL_URL);
        let expected: &[&str] = match name.as_str() {
            "compose/overlays/split.p2.yaml" => &["services.kn-identity.environment.KN_NOTIFY_INTERNAL_URL"],
            "compose/overlays/split.p3.yaml" => &["services.kn-core.environment.KN_NOTIFY_INTERNAL_URL"],
            _ => &[],
        };
        assert_eq!(
            set.iter().map(|(path, _)| path.as_str()).collect::<Vec<_>>(),
            expected,
            "{name} sets {NOTIFY_INTERNAL_URL}"
        );
        if !matches!(
            name.as_str(),
            "compose/overlays/split.p4.yaml" | "compose/overlays/split.p5.yaml"
        ) {
            assert!(
                settings_of(&load(&name), NATIVE_MODULE_URLS).is_empty(),
                "{name}: only the Phase 4 and 5 split overlays set {NATIVE_MODULE_URLS}; kn serve \
                 refuses it"
            );
        }
    }
}

/// Kn-dev spec p5/23 C5: the Phase 5 split stack runs kn-mcp and kn-observability from their pinned
/// images, each with a migrate one-shot that registers its version after kn-notify's (as `kn
/// migrate` orders them), before core and the bootstrap start. Both serve their module calls on
/// 8080 and their health on the probe listener 8081; kn-mcp reaches the platform API at the edge.
#[test]
fn the_phase_five_split_stack_serves_kn_mcp_and_kn_observability_by_image() {
    let five = load("compose/overlays/split.p5.yaml");
    assert_eq!(five["x-kn-phase"], serde_json::json!(5));
    for (service, variable, after) in [
        ("kn-observability", "KN_OBSERVABILITY_IMAGE", "kn-notify-migrate"),
        ("kn-mcp", "KN_MCP_IMAGE", "kn-observability-migrate"),
    ] {
        let migrate = format!("{service}-migrate");
        for name in [service, migrate.as_str()] {
            let image = five["services"][name]["image"].as_str().unwrap();
            assert!(image.starts_with(&format!("${{{variable}:?")), "{name}: {image}");
            assert!(five["services"][name].get("build").is_none(), "{name} builds nothing");
            assert!(
                five["services"][name].get("ports").is_none(),
                "{name} publishes no port"
            );
        }
        assert_eq!(command(&five, &migrate), ["migrate"]);
        assert_eq!(command(&five, service), ["serve"]);
        assert_eq!(
            five["services"][&migrate]["depends_on"][after]["condition"], "service_completed_successfully",
            "{migrate} runs after {after}"
        );
        for waits in ["kn-core", "kn-bootstrap"] {
            assert_eq!(
                five["services"][waits]["depends_on"][&migrate]["condition"], "service_completed_successfully",
                "{waits} starts after {migrate} (spec p4/07 D7)"
            );
        }
        assert_eq!(env(&five, service, "KN_CORE_INTERNAL_URL"), "http://kn-core:8080");
        assert_eq!(
            env(&five, service, "KN_MODULE_ISSUER"),
            "http://app.localhost:${KN_DEV_HTTP_PORT:-8080}/api/modules"
        );
        assert!(
            five["services"][service]["healthcheck"]["test"]
                .to_string()
                .contains("http://127.0.0.1:8081/actuator/health/readiness"),
            "{service}: health on the probe listener"
        );
    }
    assert_eq!(env(&five, "kn-mcp", "KN_MODULE_API_BASE"), "http://kn-edge:8080");
    assert!(
        five["services"]["kn-observability"]["environment"]
            .get("KN_MODULE_API_BASE")
            .is_none(),
        "kn-observability calls no platform API"
    );
}

/// Kn-dev spec p5/23 C5, p6/04 C17: the split stack's kn-core replicas serve the same native
/// modules as `kn` (`kn/src/serve.rs`), each under the same base path, from Phase 5 (kn-mcp's
/// consent names kn-files' permission and routes, spec p8/05 C10, so both topologies run every
/// native module from there), Phase 5's value extends Phase 4's, and no Phase 5 or 6 file sets
/// `KN_NOTIFY_INTERNAL_URL`.
#[test]
fn both_topologies_serve_the_same_native_modules() {
    let five = load("compose/overlays/split.p5.yaml");
    let value = env(&five, "kn-core", "KN_NATIVE_MODULE_URLS");
    let split: Vec<(String, String)> = value
        .split(',')
        .map(|entry| {
            let (id, url) = entry.split_once('=').unwrap();
            let url = url::Url::parse(url).unwrap();
            (id.to_owned(), url.path().to_owned())
        })
        .collect();
    let all_in_one = [
        (kn_notify::package::MODULE_ID, kn_notify::module_calls::BASE_PATH),
        (kn_identity::BUILD.name, kn_identity::retention::BASE_PATH),
        (
            kn_observability::package::MODULE_ID,
            kn_observability::wiring::BASE_PATH,
        ),
        (kn_mcp::package::MODULE_ID, kn_mcp::wiring::BASE_PATH),
        (kn_files::package::MODULE_ID, kn_files::wiring::BASE_PATH),
    ]
    .map(|(id, path)| (id.to_owned(), path.to_owned()));
    assert_eq!(
        split, all_in_one,
        "the split value names kn's native modules, in its order"
    );
    // Each one is a service of the split stack, on the port it serves module calls on.
    let four = load("compose/overlays/split.p4.yaml");
    let four_value = env(&four, "kn-core", "KN_NATIVE_MODULE_URLS");
    assert!(
        value.starts_with(&format!("{four_value},")),
        "Phase 5 extends Phase 4's value"
    );
    for (id, port, file, name) in [
        ("kn-observability", 8080, &five, "compose/overlays/split.p5.yaml"),
        ("kn-mcp", 8080, &five, "compose/overlays/split.p5.yaml"),
        ("kn-files", 8080, &five, "compose/overlays/split.p5.yaml"),
    ] {
        assert!(value.contains(&format!("{id}=http://{id}:{port}/modules/{id}")), "{id}");
        assert!(file["services"].get(id).is_some(), "{id} runs in {name}");
    }
    for name in compose_files() {
        let file = load(&name);
        if file["x-kn-phase"] == serde_json::json!(5) || file["x-kn-phase"] == serde_json::json!(6) {
            assert!(
                settings_of(&file, "KN_NOTIFY_INTERNAL_URL").is_empty(),
                "{name} sets KN_NOTIFY_INTERNAL_URL"
            );
        }
    }
}

/// Kn-dev spec p6/04 C1, C17: the split stack runs kn-files from its pinned image from Phase 5, as
/// `kn serve` composes it at every phase (kn-mcp's consent names its permission, spec p8/05 C10),
/// with a migrate one-shot after kn-mcp's (as `kn migrate` orders them), before core and the
/// bootstrap start; it serves module calls on 8080 and health on the probe listener 8081. Only the
/// Phase 6 test overlays run the store, MinIO, and only by digest.
#[test]
fn the_split_stack_serves_kn_files_by_image() {
    let six = load("compose/overlays/split.p5.yaml");
    assert_eq!(six["x-kn-phase"], serde_json::json!(5));
    for name in ["kn-files", "kn-files-migrate"] {
        let image = six["services"][name]["image"].as_str().unwrap();
        assert!(image.starts_with("${KN_FILES_IMAGE:?"), "{name}: {image}");
        assert!(six["services"][name].get("build").is_none(), "{name} builds nothing");
        assert!(six["services"][name].get("ports").is_none(), "{name} publishes no port");
    }
    assert_eq!(command(&six, "kn-files-migrate"), ["migrate"]);
    assert_eq!(command(&six, "kn-files"), ["serve"]);
    assert_eq!(
        six["services"]["kn-files-migrate"]["depends_on"]["kn-mcp-migrate"]["condition"],
        "service_completed_successfully"
    );
    for waits in ["kn-core", "kn-bootstrap"] {
        assert_eq!(
            six["services"][waits]["depends_on"]["kn-files-migrate"]["condition"], "service_completed_successfully",
            "{waits} starts after kn-files-migrate"
        );
    }
    assert_eq!(env(&six, "kn-files", "KN_CORE_INTERNAL_URL"), "http://kn-core:8080");
    assert!(
        six["services"]["kn-files"]["healthcheck"]["test"]
            .to_string()
            .contains("http://127.0.0.1:8081/actuator/health/readiness"),
        "kn-files: health on the probe listener"
    );
    for name in compose_files() {
        let file = load(&name);
        // The Phase 6 gate overlays only reset MinIO's ports (spec p6/11 C5): a file runs it when it
        // names its image.
        let runs_store = file["services"]["minio"].get("image").is_some();
        if runs_store {
            assert_eq!(
                name, "compose/minio.yaml",
                "{name} runs MinIO: only compose/minio.yaml does"
            );
            for service in ["minio", "minio-init"] {
                let image = file["services"][service]["image"].as_str().unwrap();
                assert!(image.contains("@sha256:"), "{service} is pinned by digest: {image}");
            }
        }
    }
    for name in PHASE_SIX_TEST_OVERLAYS {
        let file = load(name);
        assert_eq!(file["include"], serde_json::json!([MINIO_FILE, PUSH_FILE]), "{name}");
        // Spec p6/10 C20: the echo API's names resolve to the GitHub stand-in.
        assert_eq!(
            file["services"]["github-stand-in"]["networks"]["default"]["aliases"],
            serde_json::json!(ECHO_ALIASES),
            "{name}"
        );
    }
}

/// Kn-dev spec p5/23 C5 (spec p5/12 D13): the split stack's kn-notify trusts the bundle of
/// test-only CAs, which holds the relay stand-in's, and the split test overlay runs the stand-in.
#[test]
fn split_kn_notify_mounts_the_test_ca_bundle() {
    const OVERLAY: &str = "compose/overlays/split.p5.test.yaml";
    let file = load(OVERLAY);
    assert_eq!(stand_in_ca_config(OVERLAY, &file, "kn-notify"), "test-ca-bundle");
    assert!(
        includes(&file).contains(&RELAY_FILE.to_owned()),
        "{OVERLAY} runs the relay"
    );
    assert!(
        mentions_of(&file, SNS_HOST).is_empty(),
        "{OVERLAY}: the gate's runner is sns-fixture"
    );
}

/// Fault observers extend the Phase1 file, so Phase2 bootstrap additions must be explicit.
/// Compare every environment key rather than only the URL whose absence caused exit78.
#[test]
fn fault_observers_keep_the_complete_phase_two_edge_bootstrap() {
    let base = load("compose.split.yaml");
    let phase_two = load("compose/overlays/split.p2.yaml");
    let faults = load("compose/overlays/split.authz-faults.yaml");
    let base_env = base["services"]["kn-edge"]["environment"].as_object().unwrap();
    let mut expected = base_env.clone();
    expected.extend(
        phase_two["services"]["kn-edge"]["environment"]
            .as_object()
            .unwrap()
            .clone(),
    );
    expected.remove("KN_CORE_URL");
    for (service, core) in [
        ("kn-authz-edge-a", "KN_AUTHZ_CORE_A_URL"),
        ("kn-authz-edge-b", "KN_AUTHZ_CORE_B_URL"),
    ] {
        let observer = &faults["services"][service];
        assert_eq!(observer["extends"]["file"], "compose.split.yaml");
        assert_eq!(observer["extends"]["service"], "kn-edge");
        let mut effective = base_env.clone();
        effective.extend(observer["environment"].as_object().unwrap().clone());
        let selected = effective.remove("KN_CORE_URL").unwrap();
        assert!(selected.as_str().unwrap().starts_with(&format!("${{{core}:?")));
        assert_eq!(
            effective, expected,
            "{service}: bootstrap differs from the Phase2 Edge apart from its explicit Core replica"
        );
    }
}

/// Every compose file `scripts/distribution.py` reads: `compose*.yaml` at the repo root and every
/// `*.yaml` under `compose/`, as paths relative to the root, sorted.
fn compose_files() -> Vec<String> {
    fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, found);
            } else if path.extension().is_some_and(|e| e == "yaml") {
                found.push(path);
            }
        }
    }
    let root = root();
    let mut found: Vec<PathBuf> = std::fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("compose") && n.ends_with(".yaml"))
        })
        .collect();
    walk(&root.join("compose"), &mut found);
    let mut names: Vec<String> = found
        .iter()
        .map(|path| path.strip_prefix(&root).unwrap().to_str().unwrap().replace('\\', "/"))
        .collect();
    names.sort();
    names
}

/// P10.12 R38 and P10.17 R34: test fixtures are explicit opt-ins, with no published
/// provider HTTPS or standby ports. The operator's monitor URL exists only on the replica overlay.
#[test]
fn phase_ten_llm_and_replica_fixtures_are_test_only() {
    let llm = "compose/overlays/llm.yaml";
    let replica = "compose/overlays/analytics-replica.yaml";
    let provider = load(llm);
    assert_eq!(
        provider["services"]["llm-stand-in"]["networks"]["default"]["aliases"],
        serde_json::json!(["llm.stand-in.test"])
    );
    let ports = provider["services"]["llm-stand-in"]["ports"].as_array().unwrap();
    assert_eq!(ports.len(), 1);
    assert!(ports[0].as_str().unwrap().starts_with("127.0.0.1:"));
    assert!(ports[0].as_str().unwrap().ends_with(":8080"));
    let standby = load(replica);
    assert!(standby["services"]["postgres-analytics-replica"].get("ports").is_none());
    let monitor = standby["services"]["kn"]["environment"]["KN_ANALYTICS_REPLICA_URL"]
        .as_str()
        .unwrap();
    assert!(monitor.starts_with("postgres://kn_test_analytics_monitor:"));
    assert!(monitor.contains("@postgres-analytics-replica:5432/"));
    for name in compose_files() {
        let file = load(&name);
        if name != llm {
            assert!(file["services"].get("llm-stand-in").is_none(), "{name}");
            assert!(
                !includes(&file).iter().any(|entry| entry.ends_with("llm.yaml")),
                "{name}"
            );
        }
        if name != replica {
            assert!(file["services"].get("postgres-analytics-replica").is_none(), "{name}");
            assert!(service_settings(&file, "KN_ANALYTICS_REPLICA_URL").is_empty(), "{name}");
        }
    }
}

/// Kn-dev spec p6/14 R16: the push stand-in runs only on the Phase 6 test stacks and the gate stacks
/// over them, by digest, with no public port. Both services that hold a provider list there have
/// it as their whole list, on a stack whose issuer is a test host, and no other file sets
/// `KN_WEB_PUSH_STANDIN`. The gate hands its files over by content.
#[test]
fn the_push_stand_in_is_test_only() {
    let stand_in = load(PUSH_FILE);
    let service = &stand_in["services"]["push-stand-in"];
    assert!(service["image"].as_str().unwrap().contains("@sha256:"));
    assert_eq!(
        service["networks"]["default"]["aliases"],
        serde_json::json!(["push.stand-in.test"])
    );
    let ports = service["ports"].as_array().unwrap();
    assert_eq!(ports.len(), 1, "only the admin API is published");
    assert!(ports[0].as_str().unwrap().starts_with("127.0.0.1:"));
    assert!(ports[0].as_str().unwrap().ends_with(":8080"));
    for name in compose_files() {
        let file = load(&name);
        let overlay = PUSH_OVERLAYS.iter().find(|(overlay, _)| *overlay == name);
        assert_eq!(
            includes(&file).contains(&PUSH_FILE.to_owned()),
            overlay.is_some(),
            "{name}: only the Phase 6 test overlays include {PUSH_FILE}"
        );
        if name != PUSH_FILE {
            assert!(
                file["services"]["push-stand-in"].get("image").is_none(),
                "{name} runs the push stand-in: {PUSH_FILE} is its one definition"
            );
        }
        let set = service_settings(&file, "KN_WEB_PUSH_STANDIN");
        let Some((_, services)) = overlay else {
            assert!(set.is_empty(), "{name} sets KN_WEB_PUSH_STANDIN: {set:?}");
            continue;
        };
        assert_eq!(set_on(&set), *services, "{name}");
        for service in *services {
            assert_eq!(env(&file, service, "KN_WEB_PUSH_STANDIN"), PUSH_STANDIN, "{name}");
            assert_eq!(
                file["services"][service]["configs"],
                serde_json::json!([{
                    "source": "push-stand-in-root",
                    "target": "/etc/kn/web-push-stand-in.pem",
                    "mode": 444.0
                }]),
                "{name}: {service}"
            );
        }
    }
    let gate = |name: &str| format!("KN_GATE_PUSH_STAND_IN_{name}");
    for (gate_name, _) in PHASE_SIX_GATE_OVERLAYS {
        let file = load(gate_name);
        for part in ["SERVER", "CERT", "KEY", "ROOT"] {
            assert_eq!(
                file["configs"][format!("push-stand-in-{}", part.to_lowercase())],
                serde_json::json!({ "environment": gate(part) }),
                "{gate_name}"
            );
        }
    }
    let script = std::fs::read_to_string(root().join("scripts/gate.sh")).unwrap();
    for part in ["SERVER", "CERT", "KEY", "ROOT"] {
        assert!(
            script.contains(&format!("{}=compose/push-stand-in/", gate(part))),
            "{part}"
        );
    }
    let root_pem = std::fs::read_to_string(root().join("compose/push-stand-in/certs/root.test-only.pem")).unwrap();
    assert!(!root_pem.contains("PRIVATE KEY"), "no root key is committed");
}

/// Every in-tree image builds with the repo root as its context and names its Dockerfile (spec
/// ops/monorepo D10): a directory context reads that directory's `Cargo.toml` as the workspace
/// root, and the build fails with "failed to find a workspace root". A git context is a module's.
#[test]
fn in_tree_builds_use_the_repo_root_as_context() {
    let mut wrong = Vec::new();
    for name in compose_files() {
        let file = load(&name);
        for service in services(&file) {
            let build = &file["services"][service.as_str()]["build"];
            let (context, dockerfile) = match build {
                Value::Null => continue,
                Value::String(context) => (context.as_str(), None),
                _ => (build["context"].as_str().unwrap_or("."), build["dockerfile"].as_str()),
            };
            if context.starts_with("https://") {
                continue;
            }
            if context != "." || dockerfile.is_none() {
                wrong.push(format!(
                    "{name}: {service}: context {context:?}, dockerfile {dockerfile:?}"
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "in-tree builds not from the repo root:\n{}",
        wrong.join("\n")
    );
}

/// Every string in `value` that contains `needle`, as `(dotted path, string)`.
fn mentions(value: &Value, needle: &str, path: &str, found: &mut Vec<(String, String)>) {
    let join = |key: &str| {
        if path.is_empty() {
            key.to_owned()
        } else {
            format!("{path}.{key}")
        }
    };
    match value {
        Value::String(text) if text.contains(needle) => found.push((path.to_owned(), text.clone())),
        Value::Object(mapping) => {
            for (key, item) in mapping {
                mentions(item, needle, &join(key), found);
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                mentions(item, needle, &join(&index.to_string()), found);
            }
        }
        _ => {}
    }
}

fn mentions_of(value: &Value, needle: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    mentions(value, needle, "", &mut found);
    found
}

/// A compose `include` list, as strings.
fn includes(file: &Value) -> Vec<String> {
    file["include"]
        .as_array()
        .map(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default()
}

/// Spec p3/15 C17, C18: the GitHub stand-in is one shared definition, pinned by digest, healthy
/// when its admin API answers, with only the admin port published on loopback
/// (`KN_DEV_GITHUB_PORT`). Each Phase 3 test overlay includes it and gives core's service the
/// stand-in's CA as a compose config, with `KN_TLS_EXTRA_CA_FILE` naming the mounted file.
#[test]
fn phase_three_test_overlays_run_the_stand_in_and_core_trusts_its_ca() {
    let shared = load(STAND_IN_FILE);
    assert_eq!(
        shared["x-kn-phase"],
        serde_json::json!(3),
        "{STAND_IN_FILE}: distribution.py reads compose/, so a Phase 1 or 2 distribution must leave it out"
    );
    assert_eq!(services(&shared), ["github-stand-in"]);
    let stand_in = &shared["services"]["github-stand-in"];
    assert!(stand_in.get("build").is_none(), "the stand-in runs the published image");
    let image = stand_in["image"].as_str().unwrap();
    let (name, digest) = image
        .split_once("@sha256:")
        .unwrap_or_else(|| panic!("{image}: the stand-in runs by digest"));
    assert!(
        name == "ghcr.io/kelta-io/kn-github-stand-in" || name.starts_with("ghcr.io/kelta-io/kn-github-stand-in:"),
        "{image}: the github-stand-in workflow's image"
    );
    assert!(
        digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "{image}: a sha256 digest"
    );
    // The image runs as `node`, which binds 443 only with this sysctl.
    let sysctl = &stand_in["sysctls"]["net.ipv4.ip_unprivileged_port_start"];
    assert!(
        sysctl == &serde_json::json!(0) || sysctl == &serde_json::json!("0"),
        "the stand-in binds 443 as node: {sysctl}"
    );
    assert_eq!(
        stand_in["ports"],
        serde_json::json!(["127.0.0.1:${KN_DEV_GITHUB_PORT:-8027}:8080"]),
        "only the admin API is published, on loopback; the API port 443 is not"
    );
    let health: Vec<&str> = stand_in["healthcheck"]["test"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(health.first(), Some(&"CMD"), "{health:?}");
    assert!(health.contains(&"wget"), "{health:?}");
    assert_eq!(
        health.last(),
        Some(&"http://127.0.0.1:8080/_admin/health"),
        "healthy when the admin API answers"
    );
    assert!(stand_in.get("environment").is_none(), "the stand-in holds no secret");

    let ca = std::fs::read_to_string(root().join(STAND_IN_CA)).unwrap();
    assert!(
        ca.starts_with("-----BEGIN CERTIFICATE-----"),
        "{STAND_IN_CA}: a PEM certificate"
    );
    assert!(
        !ca.contains("PRIVATE KEY"),
        "{STAND_IN_CA}: the CA's key is never committed"
    );

    for (overlay, core) in PHASE_THREE_TEST_OVERLAYS {
        assert!(overlay.ends_with(".test.yaml"), "{overlay} is a test overlay");
        let file = load(overlay);
        assert_eq!(file["x-kn-phase"], serde_json::json!(3), "{overlay}");
        assert_eq!(
            includes(&file),
            [STAND_IN_FILE],
            "{overlay} includes the shared stand-in"
        );
        assert_eq!(services(&file), [core], "{overlay} changes only {core}");

        let target = env(&file, core, EXTRA_CA_FILE);
        assert_eq!(
            set_on(&service_settings(&file, EXTRA_CA_FILE)),
            [core],
            "{overlay}: {EXTRA_CA_FILE} on {core} alone"
        );
        let mounts = file["services"][core]["configs"].as_array().unwrap();
        let mount = mounts
            .iter()
            .find(|m| m["target"].as_str() == Some(target))
            .unwrap_or_else(|| panic!("{overlay}: {core} mounts no config at {target}"));
        let source = mount["source"].as_str().unwrap();
        let ca_file = file["configs"][source]["file"]
            .as_str()
            .unwrap_or_else(|| panic!("{overlay}: the config {source} is not a file"));
        assert_eq!(
            ca_file.trim_start_matches("./"),
            STAND_IN_CA,
            "{overlay}: {core} trusts the stand-in's CA"
        );
        assert!(
            file["services"][core].get("volumes").is_none(),
            "{overlay}: the CA is a config, which a gate overlay can hand over by content"
        );
    }
}

/// Spec p3/15 C18: a dev stack used with a real token never trusts a test CA. No compose file but
/// the Phase 3 test overlays (and the Phase 4 ones, which trust a bundle that holds it, spec p4/01
/// C24) sets `KN_TLS_EXTRA_CA_FILE`, names the stand-in's CA (a config, a volume or a secret),
/// includes the stand-in or defines it: not `compose.yaml`,
/// `compose.split.yaml`, the Phase 1 and 2 test overlays, nor any gate or phase overlay (the
/// Phase 3 gate overlay only closes the stand-in's port, spec p3/16 C4).
#[test]
fn only_the_phase_three_test_overlays_trust_the_stand_ins_ca() {
    let files = compose_files();
    for expected in ["compose.yaml", "compose.split.yaml", STAND_IN_FILE] {
        assert!(
            files.iter().any(|f| f == expected),
            "{expected} is not found: {files:?}"
        );
    }
    for name in &files {
        let file = load(name);
        let test_overlay = PHASE_THREE_TEST_OVERLAYS.iter().find(|(overlay, _)| overlay == name);
        let ca = service_settings(&file, EXTRA_CA_FILE);
        if let Some((_, core)) = PHASE_FOUR_TEST_OVERLAYS.iter().find(|(overlay, _)| overlay == name) {
            // Spec p4/01 C24: a Phase 4 test overlay trusts the bundle that holds the stand-in's
            // CA (phase_four_test_overlays_trust_the_bundle_and_resolve_the_fixture); the Phase 3
            // test overlay it follows runs the stand-in.
            assert_eq!(set_on(&ca), [*core], "{name}");
            assert!(!includes(&file).contains(&STAND_IN_FILE.to_owned()), "{name}");
            continue;
        }
        if let Some((_, trusting)) = PHASE_FIVE_TEST_OVERLAYS.iter().find(|(overlay, _)| overlay == name) {
            // Spec p5/06: the same bundle, for the services the Phase 4 overlays leave out
            // (phase_five_test_overlays_trust_the_bundle_and_include_keycloak).
            assert_eq!(set_on(&ca), *trusting, "{name}");
            assert!(!includes(&file).contains(&STAND_IN_FILE.to_owned()), "{name}");
            continue;
        }
        if name == MODULES_FILE {
            // Spec p6/05 C27: kn-support trusts the test bundle (for the SNS fixture's CA), the
            // one module service that sets it.
            assert_eq!(set_on(&ca), ["kn-support"], "{name}");
            assert!(!includes(&file).contains(&STAND_IN_FILE.to_owned()), "{name}");
            continue;
        }
        let named = mentions_of(&file, STAND_IN_CA)
            .into_iter()
            .chain(mentions_of(&file, "ca.test-only.pem"))
            .collect::<Vec<_>>();
        let included = includes(&file).contains(&STAND_IN_FILE.to_owned());
        match test_overlay {
            Some((_, core)) => {
                assert_eq!(set_on(&ca), [*core], "{name}");
                assert!(included, "{name}");
            }
            None => {
                assert!(
                    settings_of(&file, EXTRA_CA_FILE).is_empty(),
                    "{name} sets {EXTRA_CA_FILE}: {ca:?}"
                );
                assert!(named.is_empty(), "{name} names the stand-in's CA: {named:?}");
                assert!(
                    !included,
                    "{name} includes {STAND_IN_FILE}: only test overlays run the stand-in"
                );
                if name == PHASE_THREE_GATE_OVERLAY {
                    // It only closes the stand-in's port (spec p3/16 C4).
                    assert_eq!(
                        file["services"]["github-stand-in"],
                        serde_json::json!({ "ports": [] }),
                        "{name} changes only the stand-in's ports"
                    );
                } else if PHASE_SIX_TEST_OVERLAYS.contains(&name.as_str()) {
                    // Spec p6/10 C20: only the echo API's names on the stack's network.
                    assert_eq!(
                        file["services"]["github-stand-in"],
                        serde_json::json!({ "networks": { "default": { "aliases": ECHO_ALIASES } } }),
                        "{name} gives the stand-in the echo API's names and changes nothing else"
                    );
                } else if name != STAND_IN_FILE {
                    assert!(
                        file["services"].get("github-stand-in").is_none(),
                        "{name} defines the stand-in: {STAND_IN_FILE} is its one definition"
                    );
                }
            }
        }
    }
}

/// The compose config a Phase 3 test overlay mounts on `core` at the file `KN_TLS_EXTRA_CA_FILE`
/// names.
fn stand_in_ca_config(overlay: &str, file: &Value, core: &str) -> String {
    let target = env(file, core, EXTRA_CA_FILE);
    file["services"][core]["configs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["target"].as_str() == Some(target))
        .and_then(|m| m["source"].as_str())
        .unwrap_or_else(|| panic!("{overlay}: {core} mounts no config at {target}"))
        .to_owned()
}

/// Spec p3/16 C4: the Phase 3 gate overlay, which both topologies' gate stacks layer after the
/// phase's test overlay, publishes no port of what the test overlays add (the stand-in's admin
/// API) and hands the CA core trusts over by content, from `KN_GATE_GITHUB_STAND_IN_CA`, as
/// `compose/overlays/gate.yaml` hands over the role script: a CI runner's daemon cannot see the checkout.
/// It changes nothing else, so one file serves both topologies. Only test and gate stacks run the
/// stand-in.
#[test]
fn the_phase_three_gate_overlay_publishes_nothing_and_passes_the_ca_by_content() {
    let gate = load(PHASE_THREE_GATE_OVERLAY);
    assert_eq!(gate["x-kn-phase"], serde_json::json!(3), "{PHASE_THREE_GATE_OVERLAY}");
    assert!(
        includes(&gate).is_empty(),
        "{PHASE_THREE_GATE_OVERLAY} includes nothing"
    );

    let mut added = vec![load(STAND_IN_FILE)];
    added.extend(PHASE_THREE_TEST_OVERLAYS.iter().map(|(overlay, _)| load(overlay)));
    let mut published = Vec::new();
    for file in &added {
        for service in services(file) {
            if file["services"][&service].get("ports").is_some() {
                assert_eq!(
                    gate["services"][&service]["ports"],
                    Value::Array(Vec::new()),
                    "{PHASE_THREE_GATE_OVERLAY} does not reset {service}'s ports"
                );
                published.push(service);
            }
        }
    }
    assert_eq!(
        published,
        ["github-stand-in"],
        "the stand-in's admin API is the one port the Phase 3 test overlays publish"
    );
    assert_eq!(
        gate["services"],
        serde_json::json!({ "github-stand-in": { "ports": [] } }),
        "{PHASE_THREE_GATE_OVERLAY} changes only the stand-in's ports"
    );

    for (overlay, core) in PHASE_THREE_TEST_OVERLAYS {
        let source = stand_in_ca_config(overlay, &load(overlay), core);
        assert_eq!(
            gate["configs"][&source],
            serde_json::json!({ "environment": STAND_IN_CA_CONTENT }),
            "{PHASE_THREE_GATE_OVERLAY}: the CA {overlay} gives {core} comes by content"
        );
    }
    assert_eq!(
        gate["configs"].as_object().map(serde_json::Map::len),
        Some(1),
        "{PHASE_THREE_GATE_OVERLAY} hands over the stand-in's CA alone"
    );
    for key in ["secrets", "volumes", "networks"] {
        assert!(gate.get(key).is_none(), "{PHASE_THREE_GATE_OVERLAY} has {key}");
    }

    for name in compose_files() {
        let file = load(&name);
        let runs =
            includes(&file).contains(&STAND_IN_FILE.to_owned()) || file["services"].get("github-stand-in").is_some();
        if runs && name != STAND_IN_FILE {
            assert!(
                name.ends_with(".test.yaml") || name.ends_with(".gate.yaml"),
                "{name} runs the stand-in: only test and gate stacks do"
            );
        }
    }
}

/// Spec p4/01 C24: each Phase 4 test overlay gives core's service the bundle of the two test-only
/// CAs as a compose config, with `KN_TLS_EXTRA_CA_FILE` naming the mounted file, and resolves the
/// module fixture's one host to this machine. The bundle is exactly the stand-in's CA, then the
/// fixture's, each permitting one name; neither key is committed.
#[test]
fn phase_four_test_overlays_trust_the_bundle_and_resolve_the_fixture() {
    let stand_in = std::fs::read_to_string(root().join(STAND_IN_CA)).unwrap();
    let fixture = std::fs::read_to_string(root().join(FIXTURE_CA)).unwrap();
    let relay = std::fs::read_to_string(root().join(RELAY_CA)).unwrap();
    let sns = std::fs::read_to_string(root().join(SNS_CA)).unwrap();
    let keycloak = std::fs::read_to_string(root().join(KEYCLOAK_CA)).unwrap();
    let client_docs = std::fs::read_to_string(root().join(CLIENT_DOCS_CA)).unwrap();
    let vendor = std::fs::read_to_string(root().join(VENDOR_CA)).unwrap();
    let llm = std::fs::read_to_string(root().join(LLM_CA)).unwrap();
    let bundle = std::fs::read_to_string(root().join(TEST_CA_BUNDLE)).unwrap();
    assert_eq!(
        bundle,
        format!("{stand_in}{fixture}{relay}{sns}{keycloak}{client_docs}{vendor}{llm}"),
        "{TEST_CA_BUNDLE} is {STAND_IN_CA}, {FIXTURE_CA}, {RELAY_CA}, {SNS_CA}, {KEYCLOAK_CA}, {CLIENT_DOCS_CA}, {VENDOR_CA}, then {LLM_CA} (compose/overlays/p4.test.yaml says how to rebuild it)"
    );
    assert_eq!(
        bundle.matches("-----BEGIN CERTIFICATE-----").count(),
        8,
        "{TEST_CA_BUNDLE}"
    );
    assert!(
        !bundle.contains("PRIVATE KEY"),
        "{TEST_CA_BUNDLE}: no CA key is committed"
    );

    for (overlay, core) in PHASE_FOUR_TEST_OVERLAYS {
        let file = load(overlay);
        assert_eq!(file["x-kn-phase"], serde_json::json!(4), "{overlay}");
        assert_eq!(
            includes(&file),
            [MODULES_FILE],
            "{overlay} includes the module services alone"
        );
        // compose/overlays/split.p4.yaml's `!override` of kn-identity's environment drops the split test
        // overlay's direct login, which compose/overlays/split.p4.test.yaml sets again (spec p4/07 C16).
        let expected: &[&str] = if core == "kn" {
            &["kn"]
        } else {
            &["kn-core", "kn-identity"]
        };
        assert_eq!(services(&file), expected, "{overlay} changes only {expected:?}");
        let target = env(&file, core, EXTRA_CA_FILE);
        let source = stand_in_ca_config(overlay, &file, core);
        assert_eq!(
            file["configs"][&source]["file"]
                .as_str()
                .map(|f| f.trim_start_matches("./")),
            Some(TEST_CA_BUNDLE),
            "{overlay}: {core} trusts the bundle at {target}"
        );
        assert_eq!(
            file["services"][core]["extra_hosts"],
            serde_json::json!([FIXTURE_HOST_ENTRY]),
            "{overlay}: {core} resolves {FIXTURE_HOST} to this machine"
        );
        assert!(
            file["services"][core].get("volumes").is_none(),
            "{overlay}: the bundle is a config, which a gate overlay can hand over by content"
        );
    }
}

/// Spec p5/12 → The relay stand-in: one Phase 5 definition, the platform sink's Mailpit by digest,
/// SMTP on 587 with STARTTLS and AUTH required (its committed test-only leaf and login), its API
/// published on loopback only. Only the Phase 5 test overlays include it (spec p5/23 C5 adds the
/// split one), and no other file runs it; its CA permits `mailpit-relay` alone and no key is committed.
#[test]
fn only_phase_five_test_stacks_run_the_relay_stand_in() {
    const SERVICE: &str = "mailpit-relay";
    let shared = load(RELAY_FILE);
    assert_eq!(shared["x-kn-phase"], serde_json::json!(5), "{RELAY_FILE}");
    assert_eq!(services(&shared), [SERVICE]);
    let relay = &shared["services"][SERVICE];
    assert_eq!(
        relay["image"],
        load("compose/overlays/p2.yaml")["services"]["mailpit"]["image"],
        "{RELAY_FILE}: the platform sink's image"
    );
    assert!(relay["image"].as_str().unwrap().contains("@sha256:"), "by digest");
    assert_eq!(env(&shared, SERVICE, "MP_SMTP_BIND_ADDR"), "0.0.0.0:587");
    assert_eq!(env(&shared, SERVICE, "MP_SMTP_REQUIRE_STARTTLS"), "true");
    for variable in ["MP_SMTP_TLS_CERT", "MP_SMTP_TLS_KEY", "MP_SMTP_AUTH_FILE"] {
        assert!(!env(&shared, SERVICE, variable).is_empty(), "{variable}");
    }
    assert_eq!(
        relay["ports"],
        serde_json::json!(["127.0.0.1:${KN_DEV_MAILPIT_RELAY_PORT:-8026}:8025"]),
        "{RELAY_FILE}: only the API, on loopback"
    );
    let ca = std::fs::read_to_string(root().join(RELAY_CA)).unwrap();
    assert!(!ca.contains("PRIVATE KEY"), "{RELAY_CA}: no CA key is committed");
    let dir = root().join("compose/mailpit-relay/certs");
    let mut files: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(
        files,
        [
            "ca.test-only.pem",
            "mailpit-relay-key.test-only.pem",
            "mailpit-relay.test-only.pem"
        ],
        "the CA's key is never written there (gen-certs.sh)"
    );

    for name in compose_files() {
        let file = load(&name);
        let runs = includes(&file).contains(&RELAY_FILE.to_owned()) || file["services"].get(SERVICE).is_some();
        // The Phase 5 gate overlays only close its port (checked below).
        if name == RELAY_FILE || PHASE_FIVE_GATE_OVERLAYS.iter().any(|(gate, _)| *gate == name) {
            continue;
        }
        assert_eq!(
            runs,
            PHASE_FIVE_TEST_OVERLAYS.iter().any(|(overlay, _)| *overlay == name),
            "{name}: only the Phase 5 test overlays run {SERVICE}"
        );
    }
}

/// Spec p5/13 Annex B: only the all-in-one Phase 5 test overlay resolves `sns-fixture`, on `kn`
/// (whose kn-notify fetches from it), and compose/modules.yaml's kn-support (spec p6/05 C27), and
/// no file names it otherwise; its CA permits that one
/// name, and no CA key is committed beside it.
#[test]
fn only_the_phase_five_test_overlay_resolves_the_sns_fixture() {
    const OVERLAY: &str = "compose/overlays/p5.test.yaml";
    for name in compose_files() {
        let named = mentions_of(&load(&name), SNS_HOST);
        if name == OVERLAY {
            assert_eq!(
                named,
                [("services.kn.extra_hosts.0".to_owned(), SNS_HOST_ENTRY.to_owned())],
                "{name}"
            );
        } else if name == MODULES_FILE {
            // Spec p6/05 C27: kn-support fetches the fixture's certificate as `kn` does, so its
            // test configuration names the fixture's host, subject and host entry, and nothing else
            // in the file does.
            assert_eq!(
                named,
                [
                    (
                        "services.kn-support.environment.KN_SUPPORT_SNS_CERT_HOSTS".to_owned(),
                        "sns-fixture:8444".to_owned()
                    ),
                    (
                        "services.kn-support.environment.KN_SUPPORT_SNS_CERT_SUBJECTS".to_owned(),
                        "sns-fixture".to_owned()
                    ),
                    (
                        "services.kn-support.environment.KN_SUPPORT_EGRESS_ALLOWED_HOSTS".to_owned(),
                        "minio:9000,store.localhost:${KN_DEV_MINIO_PORT:-9000},sns-fixture:8444".to_owned()
                    ),
                    (
                        "services.kn-support.extra_hosts.0".to_owned(),
                        SNS_HOST_ENTRY.to_owned()
                    ),
                ],
                "{name}"
            );
        } else {
            assert!(named.is_empty(), "{name} names the SNS fixture: {named:?}");
        }
    }
    let dir = root().join(SNS_CA);
    let mut files: Vec<String> = std::fs::read_dir(dir.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(
        files,
        [
            "ca.test-only.pem",
            "sns-fixture-key.test-only.pem",
            "sns-fixture.test-only.pem",
            "sns-signing-key.test-only.pem",
            "sns-signing.test-only.pem"
        ],
        "the CA's key is never written there (gen-certs.sh)"
    );
    assert!(!std::fs::read_to_string(dir).unwrap().contains("PRIVATE KEY"));
}

/// Spec p5/06 → The test IdP: each Phase 5 test overlay includes Keycloak's one definition, and the
/// services that call it trust the bundle that holds its CA. `kn` (all-in-one) and the split
/// stack's kn-core replicas already trust the bundle from the Phase 4 test overlays; the split
/// overlay gives it to kn-identity, through the config the Phase 4 overlay defines and does not
/// redefine (so compose/overlays/split.p4.gate.yaml's by-content source stays). Keycloak itself: Phase 5,
/// `quay.io/keycloak/keycloak:26.x` by digest, `start-dev`, HTTPS on 8443 with the committed
/// test-only leaf, one fixed hostname `https://keycloak:8443`, health on the management port and
/// only 8443 published, on loopback. Its CA is the bundle's fifth, and no CA key is committed.
#[test]
fn phase_five_test_overlays_trust_the_bundle_and_include_keycloak() {
    for (overlay, trusting) in PHASE_FIVE_TEST_OVERLAYS {
        let file = load(overlay);
        assert_eq!(file["x-kn-phase"], serde_json::json!(5), "{overlay}");
        assert!(
            includes(&file).contains(&KEYCLOAK_FILE.to_owned()),
            "{overlay} includes {KEYCLOAK_FILE}"
        );
        assert!(
            file["services"].get(KEYCLOAK).is_none(),
            "{overlay} defines {KEYCLOAK}: {KEYCLOAK_FILE} is its one definition"
        );
        assert!(
            file.get("configs").and_then(|c| c.get("test-ca-bundle")).is_none(),
            "{overlay} redefines the bundle's config: the Phase 4 test overlay defines it"
        );
        for service in trusting.iter() {
            let target = env(&file, service, EXTRA_CA_FILE);
            assert_eq!(
                stand_in_ca_config(overlay, &file, service),
                "test-ca-bundle",
                "{overlay}: {service} trusts the bundle at {target}"
            );
        }
    }
    // The Phase 4 test overlay before the split one gives both kn-core replicas the bundle.
    let split_four = load("compose/overlays/split.p4.test.yaml");
    assert_eq!(
        stand_in_ca_config("compose/overlays/split.p4.test.yaml", &split_four, "kn-core"),
        "test-ca-bundle"
    );
    assert_eq!(
        split_four["configs"]["test-ca-bundle"]["file"]
            .as_str()
            .map(|f| f.trim_start_matches("./")),
        Some(TEST_CA_BUNDLE)
    );
    let all_in_one_four = load("compose/overlays/p4.test.yaml");
    assert_eq!(
        stand_in_ca_config("compose/overlays/p4.test.yaml", &all_in_one_four, "kn"),
        "test-ca-bundle"
    );

    let shared = load(KEYCLOAK_FILE);
    assert_eq!(shared["x-kn-phase"], serde_json::json!(5), "{KEYCLOAK_FILE}");
    assert_eq!(services(&shared), [KEYCLOAK]);
    let keycloak = &shared["services"][KEYCLOAK];
    let image = keycloak["image"].as_str().unwrap();
    assert!(
        image.starts_with("quay.io/keycloak/keycloak:26.") && image.contains("@sha256:"),
        "{KEYCLOAK_FILE}: Keycloak 26 by digest, not {image}"
    );
    assert!(keycloak.get("build").is_none(), "{KEYCLOAK_FILE} builds nothing");
    assert_eq!(command(&shared, KEYCLOAK), ["start-dev"]);
    assert_eq!(env(&shared, KEYCLOAK, "KC_HOSTNAME"), "https://keycloak:8443");
    assert_eq!(env(&shared, KEYCLOAK, "KC_HTTPS_PORT"), "8443");
    assert_eq!(env(&shared, KEYCLOAK, "KC_HTTP_ENABLED"), "false");
    assert_eq!(env(&shared, KEYCLOAK, "KC_HEALTH_ENABLED"), "true");
    for variable in ["KC_BOOTSTRAP_ADMIN_USERNAME", "KC_BOOTSTRAP_ADMIN_PASSWORD"] {
        assert!(!env(&shared, KEYCLOAK, variable).is_empty(), "{variable}");
    }
    let mounted: Vec<(String, String)> = keycloak["configs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            let source = m["source"].as_str().unwrap();
            let file = shared["configs"][source]["file"].as_str().unwrap();
            (m["target"].as_str().unwrap().to_owned(), file.to_owned())
        })
        .collect();
    assert_eq!(
        mounted,
        [
            (
                env(&shared, KEYCLOAK, "KC_HTTPS_CERTIFICATE_FILE").to_owned(),
                "./keycloak/certs/keycloak.test-only.pem".to_owned()
            ),
            (
                env(&shared, KEYCLOAK, "KC_HTTPS_CERTIFICATE_KEY_FILE").to_owned(),
                "./keycloak/certs/keycloak-key.test-only.pem".to_owned()
            ),
        ],
        "{KEYCLOAK_FILE}: the committed test-only leaf, as configs"
    );
    assert!(
        keycloak.get("volumes").is_none(),
        "{KEYCLOAK_FILE}: configs, not bind mounts"
    );
    assert_eq!(
        keycloak["ports"],
        serde_json::json!(["127.0.0.1:${KN_DEV_KEYCLOAK_PORT:-8443}:8443"]),
        "{KEYCLOAK_FILE}: only HTTPS, on loopback"
    );
    assert!(
        mentions_of(&keycloak["healthcheck"], "/health/ready").len() == 1
            && mentions_of(&keycloak["healthcheck"], "9000").len() == 1,
        "{KEYCLOAK_FILE}: healthy once the management port's readiness answers"
    );

    let bundle = std::fs::read_to_string(root().join(TEST_CA_BUNDLE)).unwrap();
    let ca = std::fs::read_to_string(root().join(KEYCLOAK_CA)).unwrap();
    let client_docs = std::fs::read_to_string(root().join(CLIENT_DOCS_CA)).unwrap();
    let vendor = std::fs::read_to_string(root().join(VENDOR_CA)).unwrap();
    let llm = std::fs::read_to_string(root().join(LLM_CA)).unwrap();
    assert!(
        bundle.ends_with(&format!("{ca}{client_docs}{vendor}{llm}")),
        "{TEST_CA_BUNDLE}: Keycloak's CA is the fifth, before the client document host's and the two Phase 10 stand-ins'"
    );
    assert!(!ca.contains("PRIVATE KEY"), "{KEYCLOAK_CA}: no CA key is committed");
    let dir = root().join("compose/keycloak/certs");
    let mut files: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(
        files,
        [
            "ca.test-only.pem",
            "keycloak-key.test-only.pem",
            "keycloak.test-only.pem"
        ],
        "the CA's key is never written there (gen-certs.sh)"
    );
}

/// Spec p5/06: no dev, install or gate stack runs the test IdP. Only the Phase 5 test overlays
/// include compose/keycloak.yaml, and no other file defines `keycloak`, names its file or its CA;
/// the Phase 5 gate overlays only close its port and hand its files over by content (below).
#[test]
fn no_install_includes_keycloak() {
    let files = compose_files();
    assert!(files.iter().any(|f| f == KEYCLOAK_FILE), "{KEYCLOAK_FILE}: {files:?}");
    for name in files {
        if name == KEYCLOAK_FILE {
            continue;
        }
        let file = load(&name);
        let included = includes(&file).contains(&KEYCLOAK_FILE.to_owned());
        let test_overlay = PHASE_FIVE_TEST_OVERLAYS.iter().any(|(overlay, _)| *overlay == name);
        assert_eq!(
            included, test_overlay,
            "{name}: only the Phase 5 test overlays include {KEYCLOAK_FILE}"
        );
        let gate = PHASE_FIVE_GATE_OVERLAYS.iter().any(|(overlay, _)| *overlay == name);
        assert!(
            gate || file["services"].get(KEYCLOAK).is_none(),
            "{name} defines {KEYCLOAK}: {KEYCLOAK_FILE} is its one definition"
        );
        let named = mentions_of(&file, "keycloak/");
        assert!(named.is_empty(), "{name} names Keycloak's files: {named:?}");
    }
}

/// Spec p8/07 §6: the client document host is one definition, `x-kn-phase: 8`, that only each
/// topology's Phase 8 test overlay includes: the suite-pinned nginx of the OpenID conformance suite
/// (scripts/distribution.py SHARED_IMAGES), HTTPS on 443 as `client-docs.test` on the stack's
/// network, no published port, no build. Its CA permits that one name, is the bundle's sixth and
/// has no committed key; no other file defines the service. It serves every committed document, each a
/// config, so the gate overlay can hand each of its files over by content (`scripts/gate.sh` reads
/// each variable from the file the definition names) and changes nothing else.
#[test]
fn only_the_phase_eight_test_overlays_run_the_client_document_host() {
    let shared = load(CLIENT_DOCS_FILE);
    assert_eq!(shared["x-kn-phase"], serde_json::json!(8), "{CLIENT_DOCS_FILE}");
    let service = &shared["services"][CLIENT_DOCS];
    let oidf = load("compose/oidf.yaml");
    assert_eq!(
        service["image"], oidf["services"]["oidf-nginx"]["image"],
        "{CLIENT_DOCS_FILE}: the conformance suite's pinned nginx"
    );
    assert!(service.get("build").is_none(), "{CLIENT_DOCS_FILE} builds nothing");
    assert!(service.get("ports").is_none(), "{CLIENT_DOCS_FILE} publishes no port");
    assert_eq!(
        service["networks"]["default"]["aliases"],
        serde_json::json!([CLIENT_DOCS_HOST]),
        "{CLIENT_DOCS_FILE}: reached as {CLIENT_DOCS_HOST}"
    );
    assert!(
        service.get("volumes").is_none(),
        "{CLIENT_DOCS_FILE} mounts configs only"
    );
    for name in CLIENT_DOCS_OVERLAYS {
        let overlay = load(name);
        assert_eq!(overlay["x-kn-phase"], serde_json::json!(8), "{name}");
        assert_eq!(includes(&overlay), [CLIENT_DOCS_FILE], "{name}");
        assert!(overlay.get("services").is_none(), "{name} changes no platform service");
    }
    let mut documents: Vec<String> = std::fs::read_dir(root().join("acceptance/auth/fixtures/client-docs"))
        .unwrap()
        .map(|entry| format!("/srv/client-docs/{}", entry.unwrap().file_name().into_string().unwrap()))
        .collect();
    documents.sort();
    let mut served: Vec<&str> = service["configs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|config| config["target"].as_str())
        .filter(|target| target.starts_with("/srv/"))
        .collect();
    served.sort_unstable();
    assert_eq!(served, documents, "{CLIENT_DOCS_FILE} serves every committed document");
    let gate_sh = std::fs::read_to_string(root().join("scripts/gate.sh")).unwrap();
    let mut by_content = serde_json::Map::new();
    for (config, definition) in shared["configs"].as_object().unwrap() {
        let variable = format!("KN_GATE_{}", config.to_uppercase().replace('-', "_"));
        let file = definition["file"].as_str().unwrap();
        let path = file
            .strip_prefix("../")
            .map_or_else(|| file.replacen("./", "compose/", 1), str::to_owned);
        assert!(
            gate_sh.contains(&format!("{variable}={path}")),
            "scripts/gate.sh reads {variable} from {path}"
        );
        by_content.insert(config.clone(), serde_json::json!({ "environment": variable }));
    }
    assert_eq!(
        load(CLIENT_DOCS_GATE_OVERLAY),
        serde_json::json!({ "x-kn-phase": 8, "configs": by_content }),
        "{CLIENT_DOCS_GATE_OVERLAY}: every file by content, and nothing else"
    );
    for name in compose_files() {
        if name == CLIENT_DOCS_FILE {
            continue;
        }
        let file = load(&name);
        assert_eq!(
            includes(&file).contains(&CLIENT_DOCS_FILE.to_owned()),
            CLIENT_DOCS_OVERLAYS.contains(&name.as_str()),
            "{name}: only {CLIENT_DOCS_OVERLAYS:?} include {CLIENT_DOCS_FILE}"
        );
        assert!(
            file["services"].get(CLIENT_DOCS).is_none(),
            "{name} defines {CLIENT_DOCS}: {CLIENT_DOCS_FILE} is its one definition"
        );
    }
    let ca = std::fs::read_to_string(root().join(CLIENT_DOCS_CA)).unwrap();
    assert!(!ca.contains("PRIVATE KEY"), "{CLIENT_DOCS_CA}: no CA key is committed");
    let mut files: Vec<String> = std::fs::read_dir(root().join("compose/client-docs/certs"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(
        files,
        [
            "ca.test-only.pem",
            "client-docs.test-key.test-only.pem",
            "client-docs.test.test-only.pem"
        ],
        "the CA's key is never written there (gen-certs.sh)"
    );
}

/// Spec p4/01 C24: no install resolves the module fixture or trusts the bundle. Only the Phase 4
/// test overlays name `module-fixture` or the bundle; the Phase 4 gate overlays only reset the
/// host entry and hand the bundle over by content. P6.16 additionally permits the exact Stripe
/// recorder URL in the Phase 6 gate overlays.
#[test]
fn only_the_phase_four_test_overlays_add_the_module_fixture() {
    for name in compose_files() {
        let file = load(&name);
        let named: Vec<_> = mentions_of(&file, FIXTURE_HOST)
            .into_iter()
            .chain(mentions_of(&file, "test-ca-bundle.test-only.pem"))
            .collect();
        if PHASE_FOUR_TEST_OVERLAYS.iter().any(|(overlay, _)| *overlay == name) {
            assert!(!named.is_empty(), "{name}");
        } else if PHASE_FIVE_TEST_OVERLAYS.iter().any(|(overlay, _)| *overlay == name) {
            // Spec p5/06: a Phase 5 test overlay mounts the bundle the Phase 4 one defines
            // (phase_five_test_overlays_trust_the_bundle_and_include_keycloak), never the fixture.
            assert!(
                mentions_of(&file, FIXTURE_HOST).is_empty(),
                "{name} names the module fixture"
            );
        } else if PHASE_SIX_GATE_OVERLAYS.iter().any(|(overlay, _)| *overlay == name) {
            // P6.16's Stripe recorder runs in the gate's module-fixture runner. Only this
            // provider-test URL may name it here; no other host entry or CA is permitted.
            assert_eq!(
                named,
                [(
                    "services.kn-billing.environment.KN_BILLING_STRIPE_API_BASE".to_owned(),
                    "http://module-fixture:12112".to_owned()
                )],
                "{name}"
            );
        } else if name == MODULES_FILE {
            // An installed module's base URL is the fixture's proxied prefix (spec p4/12 C25,
            // p4/15 C4, p6/01 C15): a name it is called by, never a host entry or a CA it trusts.
            assert_eq!(
                named,
                [
                    (
                        "services.kn-billing.environment.KN_MODULE_BASE_URL".to_owned(),
                        "https://module-fixture:8443/kn-billing".to_owned()
                    ),
                    (
                        "services.kn-alerting.environment.KN_MODULE_BASE_URL".to_owned(),
                        "https://module-fixture:8443/kn-alerting".to_owned()
                    ),
                    // Spec p6/11 D5: kn-alerting's previous version, for the upgrade case.
                    (
                        "services.kn-alerting-previous.environment.KN_MODULE_BASE_URL".to_owned(),
                        "https://module-fixture:8443/kn-alerting-previous".to_owned()
                    ),
                    (
                        "services.kn-support.environment.KN_MODULE_BASE_URL".to_owned(),
                        "https://module-fixture:8443/kn-support".to_owned()
                    ),
                    (
                        "services.kn-campaigns.environment.KN_MODULE_BASE_URL".to_owned(),
                        "https://module-fixture:8443/kn-campaigns".to_owned()
                    ),
                    (
                        "services.kn-module-stub.environment.KN_MODULE_BASE_URL".to_owned(),
                        "https://module-fixture:8443/conformance-stub".to_owned()
                    ),
                    // Spec p6/05 C27: kn-support alone trusts the bundle, for the SNS fixture's
                    // CA in it; no module resolves the fixture.
                    (
                        "services.kn-support.environment.KN_TLS_EXTRA_CA_FILE".to_owned(),
                        "/etc/kn/test-ca-bundle.test-only.pem".to_owned()
                    ),
                    (
                        "services.kn-support.configs.0.target".to_owned(),
                        "/etc/kn/test-ca-bundle.test-only.pem".to_owned()
                    ),
                    (
                        "configs.support-test-ca-bundle.file".to_owned(),
                        "./test-ca-bundle.test-only.pem".to_owned()
                    )
                ],
                "{name}"
            );
        } else {
            assert!(
                named.is_empty(),
                "{name} names the module fixture or the bundle: {named:?}"
            );
        }
    }
}

/// The `${NAME:?…}` image of a gate overlay's service: `NAME`, or a panic naming the file.
fn required_image<'a>(file: &'a Value, file_name: &str, service: &str) -> &'a str {
    let image = file["services"][service]["image"].as_str().unwrap_or_default();
    image_variable(image)
        .unwrap_or_else(|| panic!("{file_name}: {service}'s image {image:?} is not a required variable"))
}

/// Spec p4/01 C24: in the gate the runner container is `module-fixture` on the stack's network, so
/// each topology's Phase 4 gate overlay resets core's host entry and takes the bundle by content
/// from `KN_GATE_TEST_CA_BUNDLE`. Spec p4/15 C4, C5: it runs the module services by their pinned
/// image variables, builds none (the build secrets are reset), publishes no port, and starts all
/// but the kit with `up`, each installed module once the edge is healthy. On split the installed
/// modules verify and call through `kn-edge` on the split origin's issuer. It changes nothing else.
/// The split stack layers its own in place of the all-in-one's (`distribution.py stack-files`).
#[test]
fn the_phase_four_gate_overlays_reset_the_fixture_name_and_pass_the_bundle_by_content() {
    let edges = ["kn", "kn-edge"];
    for (((gate_name, core), (overlay, test_core)), edge) in PHASE_FOUR_GATE_OVERLAYS
        .into_iter()
        .zip(PHASE_FOUR_TEST_OVERLAYS)
        .zip(edges)
    {
        assert_eq!(core, test_core);
        let gate = load(gate_name);
        assert_eq!(gate["x-kn-phase"], serde_json::json!(4), "{gate_name}");
        assert!(includes(&gate).is_empty(), "{gate_name} includes nothing");
        let mut expected = serde_json::json!({
            core: { "extra_hosts": [] },
            STRIPE_MOCK: { "profiles": [] },
        });
        for (service, variable, _) in INSTALLED_MODULES {
            assert_eq!(
                required_image(&gate, gate_name, service),
                variable,
                "{gate_name}: {service}"
            );
            let mut definition = serde_json::json!({
                "image": gate["services"][service]["image"],
                "build": null,
                "profiles": [],
                "ports": [],
                "depends_on": { edge: { "condition": "service_healthy" } },
            });
            if edge == "kn-edge" {
                definition["environment"] = serde_json::json!({
                    "KN_MODULE_ISSUER": "http://app.localhost:${KN_DEV_HTTP_PORT:-8080}/api/modules",
                    "KN_MODULE_JWKS_URL": "http://kn-edge:8080/api/modules/.well-known/jwks.json",
                    "KN_MODULE_API_BASE": "http://kn-edge:8080",
                });
            }
            expected[service] = definition;
        }
        for (service, variable) in CONFORMANCE_MODULES {
            assert_eq!(
                required_image(&gate, gate_name, service),
                variable,
                "{gate_name}: {service}"
            );
            expected[service] = serde_json::json!({
                "image": gate["services"][service]["image"], "build": null, "profiles": [],
            });
        }
        assert_eq!(required_image(&gate, gate_name, KIT.0), KIT.1, "{gate_name}: the kit");
        expected[KIT.0] = serde_json::json!({ "image": gate["services"][KIT.0]["image"], "build": null });
        // Spec p6/11 C6: the Phase 6 twins stay in their profile and only lose their builds, whose
        // secrets this overlay resets, so `config` with the `conformance` profile (conformance.sh
        // `stack_config`) accepts the project (gate pair 45286621949, split conformance-notify).
        for (service, _) in PHASE_SIX_TWINS {
            expected[service] = serde_json::json!({ "build": null });
        }
        // The split overlay also runs kn-notify's conformance replica (C6), checked below.
        let mut services_here = gate["services"].clone();
        if edge == "kn-edge" {
            for service in NOTIFY_REPLICA {
                services_here.as_object_mut().unwrap().remove(service);
            }
        }
        assert_eq!(services_here, expected, "{gate_name}");
        let source = stand_in_ca_config(overlay, &load(overlay), core);
        assert_eq!(
            gate["configs"],
            serde_json::json!({ source: { "environment": TEST_CA_BUNDLE_CONTENT } }),
            "{gate_name}: the bundle {overlay} gives {core} comes by content, and nothing else"
        );
        assert_eq!(
            gate["secrets"],
            serde_json::json!({ "github_token": null, "GIT_AUTH_TOKEN": null }),
            "{gate_name}: the module services' build secrets are reset, and nothing else"
        );
        for key in ["volumes", "networks"] {
            assert!(gate.get(key).is_none(), "{gate_name} has {key}");
        }
    }
}

/// Spec p4/12 C25, p4/15 C4, C7: `stripe-mock`, the module services and kn-billing's plain-HTTP
/// flag exist in one file, `compose/modules.yaml`, which only the Phase 4 test overlays include. No
/// other compose file sets the flag or names the mock, so no install calls a Stripe stand-in or
/// lowers kn-billing's transport; only the Phase 4 and Phase 6 gate overlays touch a module service
/// (above and below).
/// The mock is pinned by digest and publishes no port. The installed modules and the mock start
/// only in the profile `modules`, each module's own port on loopback; the conformance probe's
/// modules only in `conformance`, publishing nothing, trusting the kit and naming no service of the
/// stack; the kit only in `kit`.
#[test]
fn only_the_p4_test_overlays_run_the_module_services() {
    let modules = load(MODULES_FILE);
    assert_eq!(modules["x-kn-phase"], serde_json::json!(4), "{MODULES_FILE}");
    assert!(includes(&modules).is_empty(), "{MODULES_FILE} includes nothing");
    assert_eq!(
        services(&modules),
        [
            "kn-alerting",
            "kn-alerting-conformance",
            "kn-alerting-previous",
            "kn-billing",
            "kn-billing-conformance",
            "kn-campaigns",
            "kn-campaigns-conformance",
            "kn-conformance",
            "kn-module-stub",
            "kn-module-stub-conformance",
            "kn-support",
            "kn-support-conformance",
            STRIPE_MOCK
        ],
        "{MODULES_FILE}"
    );
    let profiles = |service: &str| modules["services"][service]["profiles"].clone();
    // `docker compose up --wait` refuses a service whose healthcheck is disabled (gate run
    // 43626310595), and the gate starts every one of these but the kit with it.
    for service in services(&modules) {
        assert_ne!(
            modules["services"][&service]["healthcheck"]["disable"],
            serde_json::json!(true),
            "{MODULES_FILE}: {service} disables its healthcheck"
        );
        // A module's `/readyz` answers 503 until its first call fetches the platform's keys
        // (spec p4/10 C8), so no healthcheck that `up --wait` waits on may read it (gate run
        // 43631074481).
        let test = modules["services"][&service]["healthcheck"]["test"].to_string();
        assert!(
            !test.contains("/readyz"),
            "{MODULES_FILE}: {service}'s healthcheck reads /readyz, which waits on a first call"
        );
    }

    let mock = &modules["services"][STRIPE_MOCK];
    let image = mock["image"].as_str().unwrap_or_default();
    assert!(
        image.starts_with("stripe/stripe-mock@sha256:") && !image.contains("${"),
        "{MODULES_FILE}: {STRIPE_MOCK} is pinned by digest, got {image}"
    );
    assert!(
        mock.get("ports").is_none(),
        "{MODULES_FILE}: {STRIPE_MOCK} publishes no port"
    );
    assert!(
        mock.get("build").is_none(),
        "{MODULES_FILE}: {STRIPE_MOCK} builds nothing"
    );
    assert_eq!(
        profiles(STRIPE_MOCK),
        serde_json::json!(["modules"]),
        "{MODULES_FILE}: {STRIPE_MOCK}"
    );

    for (service, _, port) in INSTALLED_MODULES {
        assert_eq!(
            profiles(service),
            serde_json::json!(["modules"]),
            "{MODULES_FILE}: {service}"
        );
        assert_eq!(
            modules["services"][service]["ports"],
            serde_json::json!([port]),
            "{MODULES_FILE}: {service}'s own port is on loopback"
        );
    }
    assert_eq!(
        set_on(&service_settings(&modules, BILLING_INSECURE_HTTP)),
        ["kn-billing"]
    );
    assert_eq!(env(&modules, "kn-billing", BILLING_INSECURE_HTTP), "true");
    assert_eq!(
        env(&modules, "kn-billing", "KN_BILLING_STRIPE_API_BASE"),
        "http://stripe-mock:12111",
        "{MODULES_FILE}: kn-billing calls the mock on the stack's network"
    );

    for (service, _) in CONFORMANCE_MODULES {
        let definition = &modules["services"][service];
        assert_eq!(
            profiles(service),
            serde_json::json!(["conformance"]),
            "{MODULES_FILE}: {service}"
        );
        assert!(
            definition.get("ports").is_none(),
            "{MODULES_FILE}: {service} publishes a port"
        );
        assert_eq!(
            env(&modules, service, "KN_MODULE_ISSUER"),
            KIT_ISSUER,
            "{MODULES_FILE}: {service}"
        );
        for name in ["KN_MODULE_JWKS_URL", "KN_MODULE_API_BASE"] {
            assert!(
                definition["environment"].get(name).is_none(),
                "{MODULES_FILE}: {service} sets {name}: the kit serves both below its issuer"
            );
        }
        for stack in [STRIPE_MOCK, "http://kn:", "kn-edge", "module-fixture"] {
            let named = mentions_of(definition, stack);
            assert!(named.is_empty(), "{MODULES_FILE}: {service} names {stack}: {named:?}");
        }
    }
    assert_eq!(profiles(KIT.0), serde_json::json!(["kit"]), "{MODULES_FILE}: the kit");
    // Spec p6/01 C15: the Phase 6 tenant modules start only in their own profile, so no Phase 4
    // gate overlay (which runs the `modules` services by digest) starts one; each publishes its
    // own port on loopback.
    assert_eq!(
        profiles(ALERTING.0),
        serde_json::json!(["tenant-modules"]),
        "{MODULES_FILE}: {}",
        ALERTING.0
    );
    assert_eq!(
        modules["services"][ALERTING.0]["ports"],
        serde_json::json!([ALERTING.1]),
        "{MODULES_FILE}: kn-alerting's own port is on loopback"
    );
    assert_eq!(
        env(&modules, ALERTING.0, "KN_MODULE_BASE_URL"),
        "https://module-fixture:8443/kn-alerting",
        "{MODULES_FILE}: the stack reaches kn-alerting through the fixture's proxy"
    );
    assert_eq!(
        profiles(SUPPORT.0),
        serde_json::json!(["tenant-modules"]),
        "{MODULES_FILE}: {}",
        SUPPORT.0
    );
    assert_eq!(
        modules["services"][SUPPORT.0]["ports"],
        serde_json::json!([SUPPORT.1]),
        "{MODULES_FILE}: kn-support's own port is on loopback"
    );
    assert_eq!(
        env(&modules, SUPPORT.0, "KN_MODULE_BASE_URL"),
        "https://module-fixture:8443/kn-support",
        "{MODULES_FILE}: the stack reaches kn-support through the fixture's proxy"
    );
    // Its test configuration (spec p6/05 C27): MinIO's plain HTTP, the SNS fixture's certificate
    // host and subject, and the test CA bundle that trusts it.
    for (name, value) in [
        ("KN_SUPPORT_INSECURE_HTTP", "true"),
        ("KN_SUPPORT_S3_HOSTS", "minio:9000"),
        ("KN_SUPPORT_SNS_CERT_HOSTS", "sns-fixture:8444"),
        ("KN_SUPPORT_SNS_CERT_SUBJECTS", "sns-fixture"),
        ("KN_TLS_EXTRA_CA_FILE", "/etc/kn/test-ca-bundle.test-only.pem"),
    ] {
        assert_eq!(
            env(&modules, SUPPORT.0, name),
            value,
            "{MODULES_FILE}: kn-support {name}"
        );
    }
    assert_eq!(
        modules["configs"]["support-test-ca-bundle"]["file"],
        serde_json::json!("./test-ca-bundle.test-only.pem"),
        "{MODULES_FILE}: kn-support trusts the test CA bundle"
    );
    assert_eq!(
        modules["services"][SUPPORT.0]["extra_hosts"],
        serde_json::json!(["sns-fixture:host-gateway"]),
        "{MODULES_FILE}: kn-support reaches the SNS fixture on this machine"
    );
    // Kn-dev spec p6/08 C23: kn-campaigns calls only the platform, so it has no test host, CA or
    // egress entry.
    assert_eq!(
        profiles(CAMPAIGNS.0),
        serde_json::json!(["tenant-modules"]),
        "{MODULES_FILE}: {}",
        CAMPAIGNS.0
    );
    assert_eq!(
        modules["services"][CAMPAIGNS.0]["ports"],
        serde_json::json!([CAMPAIGNS.1]),
        "{MODULES_FILE}: kn-campaigns' own port is on loopback"
    );
    assert_eq!(
        env(&modules, CAMPAIGNS.0, "KN_MODULE_BASE_URL"),
        "https://module-fixture:8443/kn-campaigns",
        "{MODULES_FILE}: the stack reaches kn-campaigns through the fixture's proxy"
    );
    for key in ["extra_hosts", "configs"] {
        assert!(
            modules["services"][CAMPAIGNS.0].get(key).is_none(),
            "{MODULES_FILE}: kn-campaigns has {key}"
        );
    }
    assert!(
        modules["services"][KIT.0].get("ports").is_none(),
        "{MODULES_FILE}: the kit publishes a port"
    );

    // Spec p6/11 C5: the Phase 6 gate overlays run the tenant modules and their twins by digest.
    let gates: Vec<&str> = PHASE_FOUR_GATE_OVERLAYS
        .iter()
        .chain(PHASE_SIX_GATE_OVERLAYS.iter())
        .map(|(name, _)| *name)
        .collect();
    for name in compose_files() {
        let file = load(&name);
        let overlay = PHASE_FOUR_TEST_OVERLAYS.iter().any(|(overlay, _)| *overlay == name);
        assert_eq!(
            includes(&file).contains(&MODULES_FILE.to_owned()),
            overlay,
            "{name}: only the Phase 4 test overlays include {MODULES_FILE}"
        );
        if name == MODULES_FILE {
            continue;
        }
        let mut flags = Vec::new();
        settings(&file, BILLING_INSECURE_HTTP, "", &mut flags);
        assert!(flags.is_empty(), "{name} sets {BILLING_INSECURE_HTTP}: {flags:?}");
        let mocks = mentions_of(&file, STRIPE_MOCK);
        assert!(mocks.is_empty(), "{name} names {STRIPE_MOCK}: {mocks:?}");
        // P6.16's Stripe request recorder is only the runner in the Phase 6+ gate stack (the
        // Phase 6 overlays are cumulative). It forwards to the same mock, never to Stripe.
        let phase_six = PHASE_SIX_GATE_OVERLAYS.iter().any(|(overlay, _)| *overlay == name);
        let capture = mentions_of(&file, "module-fixture:12112");
        if phase_six {
            assert_eq!(
                env(&file, "kn-billing", "KN_BILLING_STRIPE_API_BASE"),
                "http://module-fixture:12112",
                "{name}: billing reaches the gate-only Stripe recorder"
            );
        } else {
            assert!(
                capture.is_empty(),
                "{name} names the gate-only Stripe recorder: {capture:?}"
            );
        }

        if gates.contains(&name.as_str()) {
            continue;
        }
        for service in services(&modules) {
            assert!(
                file["services"].get(&service).is_none(),
                "{name} defines {service}, a service of {MODULES_FILE}"
            );
        }
    }
}

/// Spec p4/15 C6: kn-notify's conformance replica runs in the split gate overlay alone, and only
/// it trusts the kit's keys (`KN_NOTIFY_MODULE_CALL_JWKS_URL`, which no other compose file sets).
/// It shares no state with the platform: every service it runs on uses its own database
/// `kn_notify_conformance` and its own NATS, it names neither the platform's database nor its
/// NATS, and `mailpit` resolves to loopback in it, so no mail it accepts reaches the platform's
/// sink. Its images are the pinned kn-core and kn-notify ones and the infrastructure's digests.
#[test]
fn the_notify_conformance_replica_shares_no_state_with_the_platform() {
    let gate_name = "compose/overlays/split.p4.gate.yaml";
    let gate = load(gate_name);
    let infra = load("compose/infra.yaml");
    for service in NOTIFY_REPLICA {
        let definition = &gate["services"][service];
        assert!(definition.is_object(), "{gate_name} runs no {service}");
        for (needle, what) in [
            ("/kelta_next", "the platform's database"),
            ("nats://nats:", "the platform's NATS"),
        ] {
            let named = mentions_of(definition, needle);
            assert!(named.is_empty(), "{gate_name}: {service} names {what}: {named:?}");
        }
        assert!(
            definition.get("ports").is_none(),
            "{gate_name}: {service} publishes a port"
        );
    }
    for service in [
        "kn-notify-conformance",
        "kn-notify-conformance-core-migrate",
        "kn-notify-conformance-migrate",
    ] {
        assert_eq!(
            env(&gate, service, "DATABASE_URL"),
            NOTIFY_DATABASE,
            "{gate_name}: {service}"
        );
        assert_eq!(env(&gate, service, "NATS_URL"), NOTIFY_NATS, "{gate_name}: {service}");
    }
    assert_eq!(
        required_image(&gate, gate_name, "kn-notify-conformance-core-migrate"),
        "KN_CORE_IMAGE"
    );
    for service in ["kn-notify-conformance", "kn-notify-conformance-migrate"] {
        assert_eq!(
            required_image(&gate, gate_name, service),
            "KN_NOTIFY_IMAGE",
            "{gate_name}: {service}"
        );
    }
    assert_eq!(
        gate["services"]["nats-conformance"]["image"],
        infra["services"]["nats"]["image"]
    );
    assert_eq!(
        gate["services"]["kn-notify-conformance-db"]["image"],
        infra["services"]["postgres"]["image"]
    );
    let replica = &gate["services"]["kn-notify-conformance"];
    assert_eq!(
        replica["extra_hosts"],
        serde_json::json!(["mailpit:127.0.0.1"]),
        "{gate_name}: mailpit resolves to loopback in the replica"
    );
    assert_eq!(
        env(&gate, "kn-notify-conformance", NOTIFY_JWKS_URL),
        "http://kn-conformance:9000/internal/modules/module-call-jwks"
    );

    for name in compose_files() {
        let file = load(&name);
        let found = set_on(&service_settings(&file, NOTIFY_JWKS_URL));
        if name == gate_name {
            assert_eq!(
                found,
                ["kn-notify-conformance"],
                "{name}: only the replica trusts the kit"
            );
        } else {
            assert!(found.is_empty(), "{name} sets {NOTIFY_JWKS_URL} on {found:?}");
            for service in NOTIFY_REPLICA {
                assert!(file["services"].get(service).is_none(), "{name} defines {service}");
            }
        }
    }
}

/// Spec p5/17 C32, C33: the telemetry backends are one Phase 5 definition, the LGTM image by
/// digest (distribution.yaml `infrastructure.lgtm`), publishing no port. Only the Phase 5 test
/// overlays include it, and only they set `OTEL_EXPORTER_OTLP_ENDPOINT`, to it, on platform
/// services alone: no dev or install stack exports telemetry, and nothing else writes to it.
/// Spec p5/18 C2, C19, C23: its Tempo runs `compose/lgtm/tempo.yaml`'s span metrics, and its
/// Prometheus is in the healthcheck.
#[test]
fn lgtm_and_the_otlp_endpoint_only_in_phase_5_test_overlays() {
    const FILE: &str = "compose/lgtm.yaml";
    const SERVICE: &str = "lgtm";
    const ENDPOINT: &str = "OTEL_EXPORTER_OTLP_ENDPOINT";
    const OVERLAYS: [(&str, &[&str]); 2] = [
        ("compose/overlays/p5.test.yaml", &["kn"]),
        (
            "compose/overlays/split.p5.test.yaml",
            &[
                "kn-core",
                "kn-edge",
                "kn-identity",
                "kn-mcp",
                "kn-notify",
                "kn-observability",
            ],
        ),
    ];
    let shared = load(FILE);
    assert_eq!(shared["x-kn-phase"], serde_json::json!(5), "{FILE}");
    assert_eq!(services(&shared), [SERVICE]);
    let image = shared["services"][SERVICE]["image"].as_str().unwrap();
    assert!(image.contains("@sha256:"), "{FILE}: by digest");
    let distribution = load("distribution.yaml");
    assert_eq!(
        distribution["infrastructure"][SERVICE].as_str(),
        Some(image),
        "distribution.yaml pins it"
    );
    assert!(
        shared["services"][SERVICE].get("ports").is_none(),
        "{FILE}: no published port"
    );
    // Spec p5/18 C2, C19: Tempo runs the stack's span metrics config, and Prometheus is ready.
    let health = shared["services"][SERVICE]["healthcheck"]["test"].to_string();
    for ready in ["127.0.0.1:3200/ready", "127.0.0.1:3100/ready", "127.0.0.1:9090/-/ready"] {
        assert!(health.contains(ready), "{FILE}: {ready} in the healthcheck: {health}");
    }
    let mounted = shared["services"][SERVICE]["configs"].as_array().unwrap();
    assert_eq!(mounted.len(), 1, "{FILE}");
    assert_eq!(mounted[0]["target"], "/otel-lgtm/tempo-config.yaml", "{FILE}");
    let source = mounted[0]["source"].as_str().unwrap();
    assert_eq!(shared["configs"][source]["file"], "./lgtm/tempo.yaml", "{FILE}");
    let tempo = load("compose/lgtm/tempo.yaml");
    let spans = &tempo["metrics_generator"]["processor"]["span_metrics"];
    assert_eq!(
        spans["dimensions"],
        serde_json::json!([
            kn_telemetry::tenant::ATTRIBUTE,
            kn_telemetry::tenant::ENTRY_ATTRIBUTE,
            "kn.route",
            "http.request.method",
            "http.response.status_code"
        ]),
        "exactly C2's dimensions"
    );
    assert!(
        spans
            .get("dimension_mappings")
            .is_none_or(|m| m.as_array().is_some_and(Vec::is_empty)),
        "no dimension mappings"
    );
    let intrinsic = spans["intrinsic_dimensions"].as_object().unwrap();
    for name in ["service", "span_name", "span_kind", "status_code", "status_message"] {
        assert_eq!(
            intrinsic.get(name),
            Some(&serde_json::json!(false)),
            "intrinsic {name} off"
        );
    }
    assert_eq!(
        spans["filter_policies"],
        serde_json::json!([{"include": {"match_type": "strict", "attributes": [{"key": "span.kn.entry", "value": true}]}}]),
        "entry spans only"
    );
    assert_eq!(
        spans["histogram_buckets"].as_array().map(Vec::len),
        Some(8),
        "8 latency buckets"
    );
    assert_eq!(
        tempo["overrides"]["defaults"]["metrics_generator"]["processors"],
        serde_json::json!(["span-metrics"])
    );
    assert!(
        tempo["overrides"]["defaults"]["metrics_generator"]["max_active_series"].is_u64(),
        "the generator's series are bounded"
    );

    for name in compose_files() {
        if name == FILE {
            continue;
        }
        let file = load(&name);
        let overlay = OVERLAYS.iter().find(|(overlay, _)| *overlay == name);
        let runs = includes(&file).contains(&FILE.to_owned()) || file["services"].get(SERVICE).is_some();
        assert_eq!(
            runs,
            overlay.is_some(),
            "{name}: only the Phase 5 test overlays run {SERVICE}"
        );
        let set: Vec<(String, String)> = settings_of(&file, ENDPOINT);
        match overlay {
            None => assert!(set.is_empty(), "{name} sets {ENDPOINT}: {set:?}"),
            Some((_, platform)) => {
                assert_eq!(file["x-kn-phase"], serde_json::json!(5), "{name}");
                let mut on: Vec<String> = set
                    .iter()
                    .map(|(path, value)| {
                        assert_eq!(value, "http://lgtm:4318", "{name}: {path}");
                        path.strip_prefix("services.")
                            .and_then(|rest| rest.split('.').next())
                            .unwrap()
                            .to_owned()
                    })
                    .collect();
                on.sort();
                assert_eq!(on, *platform, "{name}: the platform's own processes only");
            }
        }
    }
}

/// Kn-dev spec p5/23 C6: each topology's Phase 5 gate overlay, layered last, closes the published
/// ports of the Phase 5 test stand-ins, takes every committed test-only file they mount by content
/// from its `KN_GATE_*` variable (a CI runner's daemon cannot see the checkout), and on all-in-one
/// resets `kn`'s `sns-fixture` host entry (the gate runner is `sns-fixture` on the stack's network,
/// spec C4). It builds nothing and changes nothing else. Every config it overrides is one a Phase 5
/// test overlay mounts from a file, and every file config of the Phase 5 stand-ins is overridden.
#[test]
fn the_phase_five_gate_overlays_close_the_stand_ins_ports_and_pass_their_files_by_content() {
    for (gate_name, core) in PHASE_FIVE_GATE_OVERLAYS {
        let gate = load(gate_name);
        assert_eq!(gate["x-kn-phase"], serde_json::json!(5), "{gate_name}");
        assert_eq!(includes(&gate), [OIDF_FILE], "{gate_name} includes the OIDF suite only");
        let mut expected = serde_json::json!({
            KEYCLOAK: { "ports": [] },
            "mailpit-relay": { "ports": [] },
        });
        if core == "kn" {
            expected[core] = serde_json::json!({ "extra_hosts": [] });
        }
        // The split overlay also runs the Phase 5 conformance twins (spec C9), checked below.
        let mut services_here = gate["services"].clone();
        let mut configs_here = gate["configs"].clone();
        if core == "kn-core" {
            for (twin, _) in PHASE_FIVE_TWINS {
                services_here.as_object_mut().unwrap().remove(twin);
            }
            configs_here.as_object_mut().unwrap().remove(TWIN_TOKEN_CONFIG);
        }
        assert_eq!(services_here, expected, "{gate_name}");
        let mut configs = serde_json::Map::new();
        for (config, variable) in PHASE_FIVE_GATE_CONTENT {
            configs.insert(config.to_owned(), serde_json::json!({ "environment": variable }));
        }
        assert_eq!(configs_here, Value::Object(configs), "{gate_name}");
        for key in ["volumes", "networks", "secrets"] {
            assert!(gate.get(key).is_none(), "{gate_name} has {key}");
        }
    }
    // The stand-ins' files come from the files the Phase 5 test overlays include.
    let mut file_configs: Vec<String> = Vec::new();
    for source in [KEYCLOAK_FILE, RELAY_FILE, "compose/lgtm.yaml"] {
        let file = load(source);
        if let Some(configs) = file["configs"].as_object() {
            for (name, definition) in configs {
                if definition.get("file").is_some() {
                    file_configs.push(name.clone());
                }
            }
        }
    }
    file_configs.sort();
    let mut overridden: Vec<String> = PHASE_FIVE_GATE_CONTENT.iter().map(|(c, _)| (*c).to_owned()).collect();
    overridden.sort();
    assert_eq!(
        file_configs, overridden,
        "every stand-in file config reaches the gate by content"
    );
}

/// Kn-dev spec p5/23 C9: the split Phase 5 gate overlay runs kn-mcp's and kn-observability's
/// conformance twins by their pinned images, in the profile `conformance` (the probe starts each),
/// as native modules that trust the kit's issuer and its native JWKS route behind the stack's
/// internal token, mounted from a content config. They read core's internal API (settings, tenant
/// check), which is why they are split only; kn-mcp calls the kit's platform API. They build
/// nothing, publish no port and send no telemetry.
#[test]
fn the_phase_five_conformance_twins_trust_the_kit() {
    let gate_name = "compose/overlays/split.p5.gate.yaml";
    let gate = load(gate_name);
    let token = env(&load("compose/overlays/split.p5.yaml"), "kn-mcp", INTERNAL_TOKEN).to_owned();
    assert_eq!(
        gate["configs"][TWIN_TOKEN_CONFIG],
        serde_json::json!({ "content": token }),
        "the token file holds the stack's test-only internal token"
    );
    for (twin, variable) in PHASE_FIVE_TWINS {
        assert_eq!(required_image(&gate, gate_name, twin), variable, "{twin}");
        let definition = &gate["services"][twin];
        assert_eq!(definition["profiles"], serde_json::json!(["conformance"]), "{twin}");
        assert_eq!(definition["command"], serde_json::json!(["serve"]), "{twin}");
        for key in ["build", "ports", "extra_hosts", "volumes"] {
            assert!(definition.get(key).is_none(), "{twin} has {key}");
        }
        assert_eq!(env(&gate, twin, INTERNAL_TOKEN), token, "{twin}");
        assert_eq!(
            env(&gate, twin, "KN_CORE_INTERNAL_URL"),
            "http://kn-core:8080",
            "{twin}"
        );
        assert_eq!(env(&gate, twin, "KN_MODULE_ISSUER"), KIT_ISSUER, "{twin}");
        assert_eq!(
            env(&gate, twin, "KN_MODULE_JWKS_URL"),
            "http://kn-conformance:9000/internal/modules/module-call-jwks",
            "{twin}"
        );
        assert_eq!(
            definition["configs"],
            serde_json::json!([{ "source": TWIN_TOKEN_CONFIG, "target": env(&gate, twin, "KN_MODULE_JWKS_TOKEN_FILE") }]),
            "{twin}"
        );
        let api_base = definition["environment"].get("KN_MODULE_API_BASE");
        if twin == "kn-mcp-conformance" {
            assert_eq!(
                api_base,
                Some(&serde_json::json!("http://kn-conformance:9000")),
                "{twin}"
            );
        } else {
            assert!(api_base.is_none(), "{twin} calls no platform API");
        }
        assert!(
            definition["environment"].get("OTEL_EXPORTER_OTLP_ENDPOINT").is_none(),
            "{twin}"
        );
    }
    assert!(
        load("compose/overlays/p5.gate.yaml")["services"]
            .as_object()
            .unwrap()
            .keys()
            .all(|service| !service.ends_with("-conformance")),
        "the all-in-one overlay runs no twin"
    );
}

/// Kn-dev spec p5/23 C8: the OpenID conformance suite (`compose/oidf.yaml`) runs in the Phase 5
/// gate stacks only: only their two overlays include it. Its services are in the profile `oidf`
/// (acceptance/identity/oidf.sh starts them, so `up` never does), share the gate runner's network
/// namespace (the runner container gate.sh names), are pinned by digest, publish no port and build
/// nothing.
#[test]
fn only_the_phase_five_gate_overlays_run_the_openid_conformance_suite() {
    let oidf = load(OIDF_FILE);
    assert_eq!(oidf["x-kn-phase"], serde_json::json!(5));
    let names = services(&oidf);
    assert_eq!(names, ["oidf-front", "oidf-mongo", "oidf-nginx", "oidf-server"]);
    // Spec D2: the front is the suite's own pinned nginx, terminating TLS for the https issuer's
    // host on the runner's 127.0.0.3:443 with the test-only leaf passed by content, and proxying
    // only to the probe's twin of the edge (`<runner>-oidf-op`, oidf.sh), on the stack's network.
    let front = &oidf["services"]["oidf-front"];
    assert_eq!(
        front["image"], oidf["services"]["oidf-nginx"]["image"],
        "the front is the suite's nginx"
    );
    assert_eq!(
        front["configs"],
        serde_json::json!([
            { "source": "oidf-front-conf", "target": "/etc/nginx/nginx.conf" },
            { "source": "oidf-front-cert", "target": "/etc/kn-oidf/op.pem" },
            { "source": "oidf-front-key", "target": "/etc/kn-oidf/op-key.pem" },
        ])
    );
    for (config, variable) in [
        ("oidf-front-cert", "KN_GATE_OIDF_CERT"),
        ("oidf-front-key", "KN_GATE_OIDF_KEY"),
    ] {
        let content = oidf["configs"][config]["content"].as_str().unwrap_or_default();
        assert!(
            content.starts_with(&format!("${{{variable}:?")),
            "{config} comes by content from {variable}"
        );
    }
    let conf = oidf["configs"]["oidf-front-conf"]["content"].as_str().unwrap();
    for line in [
        "listen 127.0.0.3:443 ssl;",
        "server_name op.conformance.test;",
        "set $$op http://${KN_GATE_RUNNER_CONTAINER}-oidf-op:8080;",
        "proxy_pass $$op;",
    ] {
        assert!(conf.contains(line), "the front's nginx.conf has {line}");
    }
    assert_eq!(
        conf.matches("proxy_pass").count(),
        1,
        "the front proxies to the twin only"
    );
    assert_eq!(
        oidf["configs"].as_object().unwrap().keys().collect::<Vec<_>>(),
        ["oidf-front-cert", "oidf-front-key", "oidf-front-conf"]
    );
    for name in &names {
        let service = &oidf["services"][name.as_str()];
        assert_eq!(service["profiles"], serde_json::json!(["oidf"]), "{name}");
        assert_eq!(
            service["network_mode"],
            serde_json::json!(
                "container:${KN_GATE_RUNNER_CONTAINER:?scripts/gate.sh sets the gate runner container's name}"
            ),
            "{name}"
        );
        assert!(
            service["image"].as_str().unwrap().contains("@sha256:"),
            "{name}: by digest"
        );
        for key in ["build", "ports", "networks"] {
            assert!(service.get(key).is_none(), "{name} has {key}");
        }
    }
    for name in compose_files() {
        if name == OIDF_FILE {
            continue;
        }
        let included = includes(&load(&name)).contains(&OIDF_FILE.to_owned());
        assert_eq!(
            included,
            PHASE_FIVE_GATE_OVERLAYS.iter().any(|(gate, _)| *gate == name),
            "{name}: only the Phase 5 gate overlays include {OIDF_FILE}"
        );
    }
}

/// The edge's module variables on split (`compose/overlays/split.p4.gate.yaml`'s): the platform's issuer on
/// the split origin, and its JWKS and API at `kn-edge` on the stack's network.
fn split_module_environment() -> Value {
    serde_json::json!({
        "KN_MODULE_ISSUER": "http://app.localhost:${KN_DEV_HTTP_PORT:-8080}/api/modules",
        "KN_MODULE_JWKS_URL": "http://kn-edge:8080/api/modules/.well-known/jwks.json",
        "KN_MODULE_API_BASE": "http://kn-edge:8080",
    })
}

/// Kn-dev spec p6/11 C5, R6: each Phase 6 gate overlay (the split one in place of the all-in-one
/// one, `distribution.py stack-files`) publishes no port of what the Phase 6 test overlays add
/// (MinIO, its one-shot, the tenant modules), builds nothing (every module service of the phase
/// and every twin has `build: null`, and the build secrets are reset), and hands over by content,
/// the file-sourced configs the phase adds: kn-support's copy of the test CA bundle
/// (`KN_GATE_TEST_CA_BUNDLE`) and the push stand-in's files. A CI runner's daemon cannot see the checkout a file source names. It
/// includes nothing and changes no volume or network.
#[test]
fn the_phase_six_gate_overlays_publish_no_port_build_nothing_and_read_configs_by_content() {
    let modules = load(MODULES_FILE);
    let minio = load(MINIO_FILE);
    let push = load(PUSH_FILE);
    // The file-sourced configs the Phase 6 stacks read: kn-support's bundle, the push stand-in's
    // files, and nothing of MinIO.
    let mut file_configs = Vec::new();
    for file in [&modules, &minio, &push] {
        if let Some(configs) = file["configs"].as_object() {
            for (name, definition) in configs {
                if definition.get("file").is_some() {
                    file_configs.push(name.clone());
                }
            }
        }
    }
    file_configs.sort();
    assert_eq!(
        file_configs,
        [
            "push-stand-in-cert",
            "push-stand-in-key",
            "push-stand-in-root",
            "push-stand-in-server",
            "support-test-ca-bundle"
        ]
    );
    for (gate_name, _) in PHASE_SIX_GATE_OVERLAYS {
        let gate = load(gate_name);
        assert_eq!(gate["x-kn-phase"], serde_json::json!(6), "{gate_name}");
        assert!(includes(&gate).is_empty(), "{gate_name} includes nothing");
        for service in services(&minio).into_iter().chain(services(&push)) {
            assert_eq!(
                gate["services"][&service]["ports"],
                serde_json::json!([]),
                "{gate_name}: {service} publishes no port"
            );
        }
        for service in services(&gate) {
            let definition = &gate["services"][&service];
            if let Some(ports) = definition.get("ports") {
                assert_eq!(
                    ports,
                    &serde_json::json!([]),
                    "{gate_name}: {service} publishes {ports}"
                );
            }
            if let Some(build) = definition.get("build") {
                assert_eq!(build, &Value::Null, "{gate_name}: {service} builds");
            }
            if modules["services"].get(&service).is_some() {
                assert_eq!(
                    definition["build"],
                    Value::Null,
                    "{gate_name}: {service}'s build is reset"
                );
                assert_eq!(
                    definition["profiles"],
                    serde_json::json!([]),
                    "{gate_name}: {service} starts with `up`"
                );
            }
        }
        for (service, _) in TENANT_MODULES.iter().chain(PHASE_SIX_TWINS.iter()) {
            assert!(gate["services"].get(*service).is_some(), "{gate_name} runs {service}");
        }
        let mut by_content = serde_json::Map::new();
        for name in &file_configs {
            let variable = match name.strip_prefix("push-stand-in-") {
                Some(part) => format!("KN_GATE_PUSH_STAND_IN_{}", part.to_uppercase()),
                None => TEST_CA_BUNDLE_CONTENT.to_owned(),
            };
            by_content.insert(name.clone(), serde_json::json!({ "environment": variable }));
        }
        assert_eq!(
            gate["configs"],
            Value::Object(by_content),
            "{gate_name}: configs by content, and nothing else"
        );
        assert_eq!(
            gate["secrets"],
            serde_json::json!({ "github_token": null, "GIT_AUTH_TOKEN": null }),
            "{gate_name}: the module services' build secrets are reset, and nothing else"
        );
        for key in ["volumes", "networks"] {
            assert!(gate.get(key).is_none(), "{gate_name} has {key}");
        }
    }
}

/// Kn-dev spec p6/11 C5, C7, R5: on both topologies the tenant modules run from their pinned image
/// variables, built from nothing, started by `up` once the platform's edge is healthy, publishing
/// no port; on split they verify and call through `kn-edge` on the split origin's issuer, as
/// kn-billing does. kn-alerting-previous is kn-alerting at the tag before the pinned one, behind
/// the module fixture's proxy at `/kn-alerting-previous` (D5). Once `distribution.yaml` is at
/// phase 6 it pins every variable named here.
#[test]
fn the_tenant_modules_run_by_digest_on_both_topologies() {
    let modules = load(MODULES_FILE);
    for (gate_name, edge) in PHASE_SIX_GATE_OVERLAYS {
        let gate = load(gate_name);
        for (service, variable) in TENANT_MODULES {
            assert_eq!(
                required_image(&gate, gate_name, service),
                variable,
                "{gate_name}: {service}"
            );
            let definition = &gate["services"][service];
            for (key, value) in [
                ("build", Value::Null),
                ("profiles", serde_json::json!([])),
                ("ports", serde_json::json!([])),
                (
                    "depends_on",
                    serde_json::json!({ edge: { "condition": "service_healthy" } }),
                ),
            ] {
                assert_eq!(definition[key], value, "{gate_name}: {service}.{key}");
            }
            if edge == "kn-edge" {
                assert_eq!(
                    definition["environment"],
                    split_module_environment(),
                    "{gate_name}: {service}"
                );
            } else {
                assert!(
                    definition.get("environment").is_none(),
                    "{gate_name}: {service} keeps the all-in-one defaults"
                );
            }
        }
    }
    let previous = &modules["services"]["kn-alerting-previous"];
    assert_eq!(previous["profiles"], serde_json::json!(["tenant-modules"]));
    assert_eq!(
        env(&modules, "kn-alerting-previous", "KN_MODULE_BASE_URL"),
        "https://module-fixture:8443/kn-alerting-previous"
    );
    assert!(
        previous["build"]["context"]
            .as_str()
            .unwrap_or_default()
            .starts_with("https://github.com/kelta-io/kn-alerting.git#${KN_DEV_ALERTING_PREVIOUS_REF:-v0.1.0}"),
        "kn-alerting-previous builds kn-alerting's previous tag locally: {}",
        previous["build"]
    );
    assert_eq!(
        previous["healthcheck"], modules["services"]["kn-alerting"]["healthcheck"],
        "kn-alerting-previous is healthy as kn-alerting is"
    );
    let distribution = load("distribution.yaml");
    if distribution["phase"].as_i64().unwrap_or_default() >= 6 {
        let pinned = pinned_image_variables();
        for (_, variable) in TENANT_MODULES.iter().chain([FILES_TWIN].iter()) {
            assert!(
                pinned.iter().any(|p| p == variable),
                "distribution.yaml pins no {variable}"
            );
        }
    }
}

/// Kn-dev spec p6/11 C5 (spec p5/23 C4): in the gate the runner container is `sns-fixture` on the
/// stack's network, so kn-support loses the test stack's host entry on both topologies, and no
/// Phase 6 gate overlay names the SNS fixture or the host gateway.
#[test]
fn kn_support_has_no_host_entry_in_the_gate() {
    assert_eq!(
        load(MODULES_FILE)["services"][SUPPORT.0]["extra_hosts"],
        serde_json::json!([SNS_HOST_ENTRY]),
        "the local test stack resolves the fixture on this machine"
    );
    for (gate_name, _) in PHASE_SIX_GATE_OVERLAYS {
        let gate = load(gate_name);
        assert_eq!(
            gate["services"][SUPPORT.0]["extra_hosts"],
            serde_json::json!([]),
            "{gate_name}"
        );
        for needle in [SNS_HOST, "host-gateway"] {
            let named = mentions_of(&gate, needle);
            assert!(named.is_empty(), "{gate_name} names {needle}: {named:?}");
        }
        for service in services(&gate) {
            if service != SUPPORT.0 {
                assert!(
                    gate["services"][&service].get("extra_hosts").is_none(),
                    "{gate_name}: {service}"
                );
            }
        }
    }
}

/// Kn-dev spec p6/11 C6: the Phase 6 conformance twins trust the kit's issuer, declare the kit's
/// base URL and name no service of the stack, as kn-billing's does: the kit plays the platform.
/// kn-support's twin gets no S3, SNS or egress host, no plain HTTP and no CA: the kit's records
/// API holds no mailbox, so every inbound call is `404` before any fetch; its required files host
/// is the filler kn-support's own conformance.yml uses. They are in the profile `conformance`
/// locally and run by digest in the gate. kn-files' twin is split only (core's internal API), in
/// `compose/overlays/split.p6.gate.yaml`, by its pinned image, trusting the kit's issuer and its native
/// JWKS route behind the stack's internal token, as kn-mcp's twin does.
#[test]
fn the_phase_6_conformance_twins_name_no_stack_service() {
    let modules = load(MODULES_FILE);
    for (twin, _) in PHASE_SIX_TWINS {
        let definition = &modules["services"][twin];
        assert_eq!(definition["profiles"], serde_json::json!(["conformance"]), "{twin}");
        assert!(definition.get("ports").is_none(), "{twin} publishes a port");
        assert!(definition.get("extra_hosts").is_none(), "{twin} has a host entry");
        assert!(definition.get("configs").is_none(), "{twin} mounts a config");
        assert_eq!(env(&modules, twin, "KN_MODULE_ISSUER"), KIT_ISSUER, "{twin}");
        assert_eq!(env(&modules, twin, "KN_MODULE_BASE_URL"), KIT_BASE, "{twin}");
        for name in ["KN_MODULE_JWKS_URL", "KN_MODULE_API_BASE"] {
            assert!(definition["environment"].get(name).is_none(), "{twin} sets {name}");
        }
        for stack in [
            STRIPE_MOCK,
            "http://kn:",
            "kn-edge",
            FIXTURE_HOST,
            SNS_HOST,
            "minio",
            "store.localhost",
        ] {
            let named = mentions_of(definition, stack);
            assert!(named.is_empty(), "{twin} names {stack}: {named:?}");
        }
    }
    let support = &modules["services"]["kn-support-conformance"]["environment"];
    for name in [
        "KN_SUPPORT_S3_HOSTS",
        "KN_SUPPORT_SNS_CERT_HOSTS",
        "KN_SUPPORT_SNS_CERT_SUBJECTS",
        "KN_SUPPORT_EGRESS_ALLOWED_HOSTS",
        "KN_SUPPORT_INSECURE_HTTP",
        EXTRA_CA_FILE,
    ] {
        assert!(support.get(name).is_none(), "kn-support-conformance sets {name}");
    }
    assert_eq!(support["KN_SUPPORT_FILES_HOSTS"], "files.example.com:443");

    for (gate_name, _) in PHASE_SIX_GATE_OVERLAYS {
        let gate = load(gate_name);
        for (twin, variable) in PHASE_SIX_TWINS {
            assert_eq!(required_image(&gate, gate_name, twin), variable, "{gate_name}: {twin}");
            assert_eq!(
                gate["services"][twin],
                serde_json::json!({ "image": gate["services"][twin]["image"], "build": null, "profiles": [] }),
                "{gate_name}: {twin} runs by digest and changes nothing else"
            );
        }
    }
    assert!(
        load("compose/overlays/p6.gate.yaml")["services"]
            .get(FILES_TWIN.0)
            .is_none(),
        "the all-in-one overlay runs no kn-files twin"
    );
    let gate_name = "compose/overlays/split.p6.gate.yaml";
    let gate = load(gate_name);
    let (twin, variable) = FILES_TWIN;
    assert_eq!(required_image(&gate, gate_name, twin), variable);
    let definition = &gate["services"][twin];
    assert_eq!(definition["profiles"], serde_json::json!(["conformance"]));
    assert_eq!(definition["command"], serde_json::json!(["serve"]));
    for key in ["build", "ports", "extra_hosts", "volumes"] {
        assert!(definition.get(key).is_none(), "{twin} has {key}");
    }
    let token = env(&load("compose/overlays/split.p5.yaml"), "kn-mcp", INTERNAL_TOKEN).to_owned();
    assert_eq!(env(&gate, twin, INTERNAL_TOKEN), token);
    assert_eq!(
        load("compose/overlays/split.p5.gate.yaml")["configs"][TWIN_TOKEN_CONFIG],
        serde_json::json!({ "content": token }),
        "the token file the twin mounts is compose/overlays/split.p5.gate.yaml's, layered before this one"
    );
    assert_eq!(env(&gate, twin, "KN_CORE_INTERNAL_URL"), "http://kn-core:8080");
    assert_eq!(env(&gate, twin, "KN_MODULE_ISSUER"), KIT_ISSUER);
    assert_eq!(
        env(&gate, twin, "KN_MODULE_JWKS_URL"),
        "http://kn-conformance:9000/internal/modules/module-call-jwks"
    );
    assert_eq!(
        definition["configs"],
        serde_json::json!([{ "source": TWIN_TOKEN_CONFIG, "target": env(&gate, twin, "KN_MODULE_JWKS_TOKEN_FILE") }])
    );
    assert!(
        definition["environment"].get("KN_MODULE_API_BASE").is_none(),
        "{twin} calls no platform API"
    );
    for stack in ["minio", "store.localhost", "kn-edge", FIXTURE_HOST, SNS_HOST] {
        let named = mentions_of(definition, stack);
        assert!(named.is_empty(), "{twin} names {stack}: {named:?}");
    }
}

// --- Phase 9: Pebble, the DNS stand-in and the edge's TLS listener in the gate (kn-dev spec p9/14 C5)

const PEBBLE_FILE: &str = "compose/pebble.yaml";
const PEBBLE_CA: &str = "compose/pebble/pebble-minica-root.test-only.pem";
const PEBBLE_CA_CONTENT: &str = "KN_GATE_PEBBLE_CA";
const DOMAINS_OVERLAY: &str = "compose/overlays/domains.yaml";
const EDGE_TLS_FRONT: &str = "edge-tls-front";
/// The phase 9 test overlay of each topology, its core service (which trusts Pebble's directory
/// CA) and the service whose TLS listener the front passes to.
const PHASE_NINE_TEST_OVERLAYS: [(&str, &str, &str); 2] = [
    ("compose/overlays/p9.test.yaml", "kn", "kn"),
    ("compose/overlays/split.p9.test.yaml", "kn-core", "kn-edge"),
];
/// Each topology's phase 9 gate overlay and the edge service whose port it resets.
const PHASE_NINE_GATE_OVERLAYS: [(&str, &str); 2] = [
    ("compose/overlays/p9.gate.yaml", "kn"),
    ("compose/overlays/split.p9.gate.yaml", "kn-edge"),
];

/// `scripts/distribution.py`'s `gate_stack_files`: one topology's gate stack at `phase`, in order.
fn gate_stack(topology: &str, phase: u32) -> Vec<String> {
    let (base, prefix) = if topology == "all-in-one" {
        ("compose.yaml", "")
    } else {
        ("compose.split.yaml", "split.")
    };
    let overlays = "compose/overlays";
    let mut files = vec![
        base.to_owned(),
        format!("{overlays}/{prefix}test.yaml"),
        format!("{overlays}/{prefix}gate.yaml"),
    ];
    for m in 2..=phase {
        let mut names = vec![format!("{overlays}/p{m}.yaml")];
        if topology == "split" {
            names.push(format!("{overlays}/split.p{m}.yaml"));
        }
        if m >= 3 {
            names.push(format!("{overlays}/{prefix}p{m}.test.yaml"));
        }
        let split_gate = format!("{overlays}/split.p{m}.gate.yaml");
        names.push(if topology == "split" && m >= 3 && root().join(&split_gate).is_file() {
            split_gate
        } else {
            format!("{overlays}/p{m}.gate.yaml")
        });
        files.extend(names.into_iter().filter(|name| root().join(name).is_file()));
    }
    files
}

/// A stack's files with their includes, each include before the file that names it, as
/// `(path, its directory)`: a `file:` source resolves against the directory of the file it is in.
fn with_includes(files: &[String]) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    for name in files {
        let file = load(name);
        for include in includes(&file) {
            out.extend(with_includes(&[include]));
        }
        out.push((name.clone(), file));
    }
    out
}

/// Kn-dev spec p9/14 C5, R5: each topology's Phase 9 gate overlay publishes no port of what the
/// Phase 9 test overlays add (Pebble, the DNS stand-in, the edge's TLS listener), builds nothing,
/// and hands core Pebble's directory CA by content from `KN_GATE_PEBBLE_CA`. Pebble, the stand-in
/// and the TLS front run their images by digest.
#[test]
fn the_phase_nine_gate_overlays_publish_no_port_build_nothing_and_pin_by_digest() {
    let pebble = load(PEBBLE_FILE);
    assert_eq!(pebble["x-kn-phase"], serde_json::json!(9), "{PEBBLE_FILE}");
    for ((test_name, _, _), (gate_name, edge)) in PHASE_NINE_TEST_OVERLAYS.iter().zip(PHASE_NINE_GATE_OVERLAYS) {
        let test = load(test_name);
        let gate = load(gate_name);
        assert_eq!(gate["x-kn-phase"], serde_json::json!(9), "{gate_name}");
        assert!(includes(&gate).is_empty(), "{gate_name} includes nothing");
        // Every service of the phase that publishes a port, and the edge's TLS port, is reset.
        let mut published: Vec<String> = Vec::new();
        for file in [&pebble, &test] {
            for service in services(file) {
                let definition = &file["services"][&service];
                assert!(definition.get("build").is_none(), "{service} builds");
                if definition.get("ports").is_some() {
                    published.push(service);
                }
            }
        }
        published.sort();
        published.dedup();
        assert!(
            published.contains(&edge.to_owned()),
            "{test_name} publishes {edge}'s TLS port"
        );
        for service in &published {
            assert_eq!(
                gate["services"][service]["ports"],
                serde_json::json!([]),
                "{gate_name}: {service} publishes no port"
            );
        }
        // The split gate stack also moves its `domains` network and the addresses on it
        // (`the_two_gate_topologies_take_different_domains_subnets`).
        let moves = gate_name == PHASE_NINE_GATE_OVERLAYS[1].0;
        for service in services(&gate) {
            let definition = &gate["services"][&service];
            let mut keys: Vec<String> = definition
                .as_object()
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
            keys.retain(|k| !(moves && (k == "command" || k == "networks")));
            assert!(
                keys.iter().all(|k| k == "ports"),
                "{gate_name}: {service} changes only its ports: {keys:?}"
            );
        }
        assert_eq!(
            gate["configs"],
            serde_json::json!({ "pebble-minica": { "environment": PEBBLE_CA_CONTENT } }),
            "{gate_name}: Pebble's CA by content, and nothing else"
        );
        for key in ["volumes", "networks", "secrets"] {
            assert!(
                gate.get(key).is_none() || (moves && key == "networks"),
                "{gate_name} has {key}"
            );
        }
        if moves {
            let networks: Vec<_> = gate["networks"]
                .as_object()
                .into_iter()
                .flat_map(|n| n.keys())
                .collect();
            assert_eq!(networks, ["domains"], "{gate_name}");
        }
        let front = &test["services"][EDGE_TLS_FRONT]["image"];
        let nginx = &load("compose/oidf.yaml")["services"]["oidf-nginx"]["image"];
        assert_eq!(
            front, nginx,
            "{test_name}: the front is the pinned nginx (SHARED_IMAGES)"
        );
    }
    for service in services(&pebble) {
        let image = pebble["services"][&service]["image"].as_str().unwrap_or_default();
        assert!(
            image.contains("@sha256:") && image.rsplit('@').next().is_some_and(|d| d.len() == 71),
            "{PEBBLE_FILE}: {service}'s {image} is not pinned by digest"
        );
    }
}

/// Kn-dev spec p9/14 C5, R6: both topologies' test stacks run Pebble and the DNS stand-in from one
/// definition (`compose/pebble.yaml`, which the local domains overlay includes as well), core joins
/// the domains network, and the edge's TLS listener is reached at the fixed address the stand-in
/// answers for every name, through a pass-through front (two replicas hold no one address).
#[test]
fn pebble_and_the_dns_stand_in_join_both_topologies() {
    let pebble = load(PEBBLE_FILE);
    assert_eq!(services(&pebble), ["dns-stand-in", "pebble"]);
    // The pinned pebble-challtestsrv serves DNS with `-dnsserver`; it has no `-dns01` and exits on it.
    let command = pebble["services"]["dns-stand-in"]["command"].to_string();
    assert!(
        command.contains(r#""-dnsserver",":8053""#) && !command.contains("-dns01"),
        "{command}"
    );
    assert_eq!(
        pebble["services"]["dns-stand-in"]["networks"]["domains"]["ipv4_address"],
        serde_json::json!("10.254.53.53")
    );
    assert_eq!(
        pebble["networks"]["domains"]["ipam"]["config"][0]["subnet"],
        serde_json::json!("10.254.53.0/24")
    );
    assert_eq!(includes(&load(DOMAINS_OVERLAY)), [PEBBLE_FILE], "{DOMAINS_OVERLAY}");
    for (name, core, edge) in PHASE_NINE_TEST_OVERLAYS {
        let test = load(name);
        assert_eq!(test["x-kn-phase"], serde_json::json!(9), "{name}");
        assert_eq!(includes(&test), [PEBBLE_FILE], "{name}");
        let networks = test["services"][core]["networks"].as_object().map(|n| {
            let mut keys: Vec<_> = n.keys().cloned().collect();
            keys.sort();
            keys
        });
        assert_eq!(
            networks,
            Some(vec!["default".to_owned(), "domains".to_owned()]),
            "{name}: {core} on both networks"
        );
        assert!(
            test["services"][core]["networks"]["domains"]
                .get("ipv4_address")
                .is_none(),
            "{name}: {core} holds no fixed address"
        );
        assert_eq!(
            env(&test, edge, "KN_EDGE_TLS_PORT"),
            "8443",
            "{name}: {edge}'s TLS listener"
        );
        let front = &test["services"][EDGE_TLS_FRONT];
        assert_eq!(
            front["networks"]["domains"]["ipv4_address"],
            serde_json::json!("10.254.53.10"),
            "{name}"
        );
        let conf = test["configs"]["edge-tls-front-conf"]["content"]
            .as_str()
            .unwrap_or_default();
        assert!(
            conf.contains("stream {") && conf.contains(&format!("default {edge}:8443;")),
            "{name}: the front passes TCP to {edge}:8443: {conf}"
        );
        assert!(!conf.contains("ssl_certificate"), "{name}: the front terminates no TLS");
    }
}

/// Kn-dev spec p9/14 C5, R6: the two topology jobs run at once and can share one Docker daemon,
/// which refuses a second network on a subnet in use. The split gate stack moves `domains` to
/// 10.254.54.0/24, every address on it included.
#[test]
fn the_two_gate_topologies_take_different_domains_subnets() {
    let pebble = load(PEBBLE_FILE);
    let gate = load(PHASE_NINE_GATE_OVERLAYS[1].0);
    let moved = |v: &Value| v.to_string().replace("10.254.53.", "10.254.54.");
    assert_eq!(
        gate["networks"]["domains"]["ipam"]["config"].to_string(),
        moved(&pebble["networks"]["domains"]["ipam"]["config"])
    );
    for service in ["dns-stand-in", "pebble"] {
        assert_eq!(
            gate["services"][service]["command"].to_string(),
            moved(&pebble["services"][service]["command"]),
            "{service}"
        );
    }
    assert_eq!(
        gate["services"]["dns-stand-in"]["networks"]["domains"]["ipv4_address"],
        serde_json::json!("10.254.54.53")
    );
    assert_eq!(
        gate["services"][EDGE_TLS_FRONT]["networks"]["domains"]["ipv4_address"],
        serde_json::json!("10.254.54.10")
    );
}

/// Kn-dev spec p9/14 C5, R5: a gate stack's daemon cannot see the runner's checkout, so no
/// service the Phase 9 gate stack starts, on either topology, reads a checkout file: no `file:`
/// config and no bind mount. Both run `client-docs` (spec p8/07), its files by content.
#[test]
fn the_phase_nine_gate_stack_reads_no_checkout_file() {
    for topology in ["all-in-one", "split"] {
        let stack = gate_stack(topology, 9);
        for name in [
            "compose/overlays/p8.gate.yaml",
            PHASE_NINE_GATE_OVERLAYS[usize::from(topology == "split")].0,
        ] {
            assert!(
                stack.iter().any(|f| f == name),
                "{topology}: the stack layers {name}: {stack:?}"
            );
        }
        let mut configs = serde_json::Map::new();
        let mut started: std::collections::BTreeMap<String, Vec<Value>> = std::collections::BTreeMap::new();
        let mut profiles: std::collections::BTreeMap<String, Value> = std::collections::BTreeMap::new();
        for (name, file) in with_includes(&stack) {
            if let Some(defined) = file["configs"].as_object() {
                for (key, definition) in defined {
                    configs.insert(
                        key.clone(),
                        serde_json::json!({ "from": name, "definition": definition }),
                    );
                }
            }
            for service in services(&file) {
                let definition = &file["services"][&service];
                let uses = started.entry(service.clone()).or_default();
                for list in ["configs", "volumes"] {
                    if let Some(items) = definition[list].as_array() {
                        uses.extend(items.iter().map(|item| serde_json::json!({ list: item, "from": name })));
                    }
                }
                if let Some(p) = definition.get("profiles") {
                    profiles.insert(service.clone(), p.clone());
                }
            }
        }
        let mut reads = Vec::new();
        for (service, uses) in &started {
            if profiles
                .get(service)
                .and_then(Value::as_array)
                .is_some_and(|p| !p.is_empty())
            {
                continue;
            }
            for used in uses {
                if let Some(config) = used.get("configs") {
                    let source = config
                        .as_str()
                        .or_else(|| config["source"].as_str())
                        .unwrap_or_default();
                    if configs[source]["definition"].get("file").is_some() {
                        reads.push(format!("{service}: config {source} from {}", configs[source]["from"]));
                    }
                }
                if let Some(volume) = used.get("volumes") {
                    let bind = volume
                        .as_str()
                        .is_some_and(|v| v.starts_with('.') || v.starts_with('/'))
                        || volume["type"] == serde_json::json!("bind");
                    if bind {
                        reads.push(format!("{service}: bind mount {volume} from {}", used["from"]));
                    }
                }
            }
        }
        assert!(
            reads.is_empty(),
            "{topology}: the phase 9 gate stack reads checkout files: {reads:#?}"
        );
        assert!(
            started.contains_key(CLIENT_DOCS) && !profiles.contains_key(CLIENT_DOCS),
            "{topology}: {CLIENT_DOCS} starts with `up`"
        );
    }
}

/// Kn-dev spec p9/14 C5 (spec p9/10 §8): core trusts Pebble's directory CA, the committed test
/// root, by content: a compose config mounted read-only where `KN_DOMAINS_ACME_CA_FILE` names it,
/// on both topologies' core and on the local domains overlay alike. The gate hands the same root
/// over from `KN_GATE_PEBBLE_CA` (scripts/gate.sh reads it from the file).
#[test]
fn kn_core_trusts_pebbles_directory_ca_by_content() {
    let pebble = load(PEBBLE_FILE);
    assert_eq!(
        pebble["configs"]["pebble-minica"]["file"],
        serde_json::json!("./pebble/pebble-minica-root.test-only.pem")
    );
    let ca = std::fs::read_to_string(root().join(PEBBLE_CA)).unwrap();
    assert!(
        ca.contains("BEGIN CERTIFICATE") && !ca.contains("PRIVATE KEY"),
        "{PEBBLE_CA}: a certificate, no key"
    );
    let check = |name: &str, file: &Value, core: &str| {
        let target = env(file, core, "KN_DOMAINS_ACME_CA_FILE");
        let mounted = file["services"][core]["configs"]
            .as_array()
            .unwrap_or_else(|| panic!("{name}: {core} mounts no config"))
            .iter()
            .find(|c| c["source"] == serde_json::json!("pebble-minica"))
            .unwrap_or_else(|| panic!("{name}: {core} does not mount pebble-minica"));
        assert_eq!(mounted["target"], serde_json::json!(target), "{name}: {core}");
        // `0444` as the files write it: compose reads it as octal, this parser as a number.
        assert_eq!(
            mounted["mode"].as_f64(),
            Some(444.0),
            "{name}: {core} mounts it read-only (0444)"
        );
    };
    for (name, core, _) in PHASE_NINE_TEST_OVERLAYS {
        check(name, &load(name), core);
    }
    check(DOMAINS_OVERLAY, &load(DOMAINS_OVERLAY), "kn");
    for (gate_name, _) in PHASE_NINE_GATE_OVERLAYS {
        assert_eq!(
            load(gate_name)["configs"]["pebble-minica"],
            serde_json::json!({ "environment": PEBBLE_CA_CONTENT }),
            "{gate_name}"
        );
    }
    let gate_sh = std::fs::read_to_string(root().join("scripts/gate.sh")).unwrap();
    assert!(
        gate_sh.contains(&format!("{PEBBLE_CA_CONTENT}=\"$(cat \"$ROOT/{PEBBLE_CA}\")\"")),
        "scripts/gate.sh reads {PEBBLE_CA_CONTENT} from {PEBBLE_CA}"
    );
}
