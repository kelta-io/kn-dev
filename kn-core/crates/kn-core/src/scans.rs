//! Scans of kn-core's sources for kn-dev spec p9/02 (C1, C2), p9/03 (R35, R38, R39) and p9/08 (R11).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name == "target") {
                continue;
            }
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// A test source: none of its SQL serves a request.
fn is_test(path: &str) -> bool {
    path.ends_with("_it.rs")
        || path.contains("_it/")
        || path.ends_with("/it.rs")
        || path.contains("/it/")
        || path.ends_with("/tests.rs")
        || path.contains("/tests/")
        || path.contains("scans")
        || path.contains("/testing")
}

/// What a reader of `platform_user.profile_id` means (C2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reads {
    /// "The caller": reads the bound assignment.
    Bound,
    /// "Who holds this profile": reads `org_assignment` at any node.
    Holders,
    /// Tenant-wide authority, or a path only a root binding reaches (the edge admits a non-root
    /// binding only on R28's list): the projection, which is the root assignment's.
    Root,
    /// An isolated legacy database row in a converter artifact; never a KN principal or claim.
    LegacySource,
    /// No read of it: the file names another table's `profile_id`.
    Other,
}

/// Every non-test source that names `platform_user` and `profile_id`, by path under `crates/`,
/// with what its readers mean and why.
const CLASSIFIED: &[(&str, Reads, &str)] = &[
    (
        "core-authz/src/sandboxes.rs",
        Reads::Root,
        "P6/03: the first administrator's immutable creation authority compares root profile and user epochs within the initial sandbox copy",
    ),
    (
        "core-authz/src/principal.rs",
        Reads::Bound,
        "the principal read: the profile is the assignment's",
    ),
    (
        "core-authz/src/records.rs",
        Reads::Bound,
        "the record write's actor reads its bound assignment; the admin counts are tenant-wide (root)",
    ),
    (
        "core-authz/src/config_plan.rs",
        Reads::Bound,
        "the apply's actor reads its bound assignment",
    ),
    (
        "core-authz/src/views.rs",
        Reads::Bound,
        "the view proof and caller facts read the bound assignment; safe mode is root-only",
    ),
    (
        "core-authz/src/author.rs",
        Reads::Root,
        "a view author's grants: ui writes admit only root bindings",
    ),
    (
        "core-authz/src/grant.rs",
        Reads::Root,
        "LAST_PLATFORM_ADMIN counts root profiles (R8)",
    ),
    (
        "core-authz/src/api.rs",
        Reads::Root,
        "platform-admin admission needs the root binding",
    ),
    (
        "core-authz/src/loader.rs",
        Reads::Root,
        "a module's service principal holds only its root assignment",
    ),
    (
        "core-metadata/src/loader.rs",
        Reads::Root,
        "LAST_PLATFORM_ADMIN at a package install (R8)",
    ),
    (
        "core-modules/src/actions.rs",
        Reads::Root,
        "a run's actor acts at the root",
    ),
    (
        "core-identity-data/src/security.rs",
        Reads::Root,
        "kn-identity's tenant-wide security stamp",
    ),
    (
        "core-identity-data/src/signin.rs",
        Reads::Root,
        "the sign-in lookup's root profile; live assignments come beside it (R33)",
    ),
    (
        "core-identity-data/src/assignments.rs",
        Reads::Holders,
        "the assignments themselves",
    ),
    (
        "core-org-tree/src/hop.rs",
        Reads::Bound,
        "the hop check (kn-dev spec p9/06 R3): the work's own assignment's profile, never the projection",
    ),
    (
        "core-org-tree/src/assignments.rs",
        Reads::Holders,
        "R3's write path and the assignment rules",
    ),
    (
        "kn-core/src/federation/impersonation.rs",
        Reads::Bound,
        "kn-dev spec p10/14 R40: the actor's and the target's profile come from their assignments at the stated nodes; platform_user only for the status and the type",
    ),
    (
        "kn-core/src/federation/provision.rs",
        Reads::Root,
        "JIT provisioning writes users.profileId, the root assignment (R3)",
    ),
    (
        "kn-core/src/federation/provision/node.rs",
        Reads::Holders,
        "JIT provisioning at a node reads the assignment at the email domain's node, never the projection (kn-dev spec p9/09 R17)",
    ),
    (
        "kn-core/src/schema.rs",
        Reads::Root,
        "its tests of C2's one writer (`profile_id_has_one_writer`); no production read",
    ),
    (
        "core-authz/src/node_admin.rs",
        Reads::Bound,
        "kn-dev spec p9/07 R2: the node admin's profile is the bound assignment's; it names platform_user only for ownership and status",
    ),
    (
        "core-authz/src/identity_security.rs",
        Reads::Bound,
        "kn-dev spec p9/07 R24: kn-identity's admission judges the bound assignment's profile",
    ),
    (
        "core-authz/src/org_invitations.rs",
        Reads::Holders,
        "kn-dev spec p9/07 R20: the invitation's assignment and its row name the granted profile",
    ),
    (
        "core-metadata/src/flows.rs",
        Reads::Holders,
        "kn-dev spec p9/06 R5, R15, R16: runAs reads its assignments' profiles; platform_user only for the email and status",
    ),
    (
        "core-analytics/src/rules.rs",
        Reads::Root,
        "kn-dev spec p10/17 R42: `analytics-schemas` is a root collection, so the writer is at the root, whose profile is the projection; a delegated write reads no profile",
    ),
    (
        "kn-core/src/migrate/org_tree.rs",
        Reads::Holders,
        "create-root-assignments reads the projection once to create the assignments",
    ),
    (
        "kn-migrate-from-kelta/src/artifact.rs",
        Reads::LegacySource,
        "P7.01 authenticates the legacy source row and checks its profile foreign key against exported profiles; it reads no target authorization projection",
    ),
    (
        "kn-migrate-from-kelta/src/identity_mapper.rs",
        Reads::LegacySource,
        "P7.01 maps authenticated legacy source users and their profile foreign keys; it does not read a target authorization projection or claim",
    ),
    (
        "core-tenancy/src/migration/identity.rs",
        Reads::Root,
        "P7.01 synthetic target readback reconciles the imported user's root profile projection and its independently written root assignment; no live admission",
    ),
    (
        "kn-core/src/reports/extension.rs",
        Reads::Other,
        "p11/02 R6: a share's own `profile_id` is a profile it names; a person's profile is not read",
    ),
    (
        "kn-core/src/reports/rules.rs",
        Reads::Root,
        "p11/02 R13: a share names no service principal's profile, whose one assignment is at the root; the other `profile_id` is a share's",
    ),
    (
        "kn-core/src/reports/grantees.rs",
        Reads::Root,
        "p11/02 R18: a search finds no service principal's profile, whose one assignment is at the root",
    ),
    (
        "kn-core/src/reports/transfers.rs",
        Reads::Holders,
        "p11/02 R14: a new owner holds CREATE_REPORTS under the profile of any of their assignments",
    ),
    (
        "kn-core/src/reports/schedules/recipients.rs",
        Reads::Bound,
        "kn-dev spec p11/06 R12: a recipient's place is an `org_assignment`, and its profile that \
         one's; the projection is read only for who has no place",
    ),
    (
        "kn-core/src/reports/schedules/store.rs",
        Reads::Other,
        "a schedule's recipient may name a profile (`report_schedule_recipient`)",
    ),
];

/// C2: every reader of `platform_user.profile_id` is classified; a new one fails until it is.
#[test]
fn profile_id_readers_are_classified() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let crates = crates.canonicalize().unwrap_or(crates);
    let mut files = Vec::new();
    rust_files(&crates, &mut files);
    assert!(files.len() > 100, "the scan found the crates");
    let found: Vec<String> = files
        .iter()
        .filter_map(|path| {
            let relative = path.strip_prefix(&crates).ok()?.to_string_lossy().replace('\\', "/");
            if is_test(&format!("/{relative}")) {
                return None;
            }
            let text = std::fs::read_to_string(path).ok()?;
            (text.contains("platform_user") && text.contains("profile_id")).then_some(relative)
        })
        .collect();
    let classified: BTreeMap<&str, (Reads, &str)> = CLASSIFIED
        .iter()
        .map(|(path, reads, why)| (*path, (*reads, *why)))
        .collect();
    let unclassified: Vec<&String> = found
        .iter()
        .filter(|path| !classified.contains_key(path.as_str()))
        .collect();
    assert!(
        unclassified.is_empty(),
        "classify these readers of platform_user.profile_id (kn-dev spec p9/02 C2): {unclassified:?}"
    );
    let stale: Vec<&&str> = classified
        .keys()
        .filter(|path| !found.iter().any(|f| f == **path))
        .collect();
    assert!(stale.is_empty(), "these classified files no longer read it: {stale:?}");
}

/// C1: an access token's `profile_id` claim is never read for authorization: no kn-core source
/// reads a claim of that name (the assertion carries none).
#[test]
fn no_reader_of_the_profile_id_claim() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    rust_files(&crates, &mut files);
    assert!(files.len() > 100, "the scan found the crates");
    let needles = [
        ["claims", ".profile_id"].concat(),
        ["get(\"", "profile_id", "\")"].concat(),
        ["[\"", "profile_id", "\"]"].concat(),
    ];
    // A row's column (`row.try_get("profile_id")`, a SQL read) is not a claim.
    let column = ["try_", "get(\"", "profile_id", "\")"].concat();
    let found: Vec<String> = files
        .iter()
        .filter(|path| {
            std::fs::read_to_string(path).is_ok_and(|text| {
                let text = text.replace(column.as_str(), "");
                needles.iter().any(|needle| text.contains(needle.as_str()))
            })
        })
        .map(|path| path.display().to_string())
        .collect();
    assert!(found.is_empty(), "a reader of the profile_id claim: {found:?}");
}

/// Why a transaction binds the root (kn-dev spec p9/03 R38, R39).
const ROUTE: &str = "a route whose operations are `root-only` (`x-kn-tree`): core's tree gate and \
    `Authenticator::tenant` refuse a binding below the root before it reads (kn-dev spec p9/04 \
    R14, R15), so its caller is at the root";
const ENTRY: &str = "a route that serves `self` operations (kn-dev spec p9/04): the caller's own \
    rows in system tables only, which a binding below the root cannot read";
const CONFIG: &str = "a route that serves `self` operations from configuration (collection \
    definitions, views), never a record (kn-dev spec p9/05 R23, R24): its admission filters what a \
    binding below the root is served";
const REACH: &str = "the realtime reach probe (kn-dev spec p9/05 R19): one read of the tree's \
    closure for every binding an event's targets hold, never a record";
const SIGN_IN: &str = "`Authenticator::signed_in`'s own lookup before the `Caller` exists (R38)";
const GATE: &str = "the record gate without a bound user: the guest on a platform host only (§5 \
    Q2; a guest on a custom host binds its node, kn-dev spec p9/10 R33), a run identity, the \
    trait's default (R38); a bound user takes `NodeBinding::node`";
const INTERNAL: &str = "an `/internal/**` route: the token names no one (R38)";
const PUBLIC_MEDIA: &str = "P6/15: the private native Files receipt bridge verifies an exact Guest \
    route, a root-bound member route or the signed sweep job before binding the named tenant. \
    Guest and member record access still passes through the ordinary authorization gate";
const FLOW: &str = "a flow run, its steps and tools, a webhook delivery (R38; slice 06 binds a node)";
const BACKGROUND: &str = "no verified caller: a job, consumer, background task or startup read (R38)";
const SIGNED: &str = "a signed inbound delivery (kn-dev spec p10/16 R3): the signature, not a caller, admits \
    it, and it names no node";
const OPERATOR: &str = "an operator command or a migrate step (R38)";
const DOMAINS: &str = "a custom domain's check, job or registry step (kn-dev spec p9/10): \
    `org-node-domains` is a root collection, so the check route's caller is at the root, and a job \
    a takeover's lapse or a decommission has no caller";
const EMAIL_DOMAINS: &str = "an email domain's check, job or decommission (kn-dev spec p9/09): \
    `org-node-email-domains` is a root collection, so the check route's caller is at the root, and \
    a job or a decommission has no caller";

/// Every `NodeBinding::root` label in kn-core's sources, with why (R38). Test code's label is
/// `test`.
const ROOT_BINDINGS: &[(&str, &str)] = &[
    (
        "core-tenancy:legacy-migration",
        "P7.01: synthetic importer scoped to the frozen PROVISIONING tenant",
    ),
    (
        "core-tenancy:legacy-migration-identity",
        "P7.01: isolated synthetic identity stage scoped to the frozen PROVISIONING tenant",
    ),
    (
        "core-tenancy:legacy-migration-import",
        "P7.03: the data-only import into one suspended tenant: an operator command with no caller, its \
         status re-read under the tenant row's lock in every transaction",
    ),
    ("core-api:formula_checks", ROUTE),
    ("core-api:records", GATE),
    ("core-authz:api", ENTRY),
    ("core-authz:caller", SIGN_IN),
    ("core-authz:collections", CONFIG),
    ("core-authz:config_api", ROUTE),
    ("core-authz:config_audit", ROUTE),
    ("core-authz:config_export", ROUTE),
    ("core-authz:config_plan", ROUTE),
    ("core-authz:config_reset", ROUTE),
    ("core-authz:flow_launch", ENTRY),
    ("core-authz:grant", ROUTE),
    ("core-authz:internal", INTERNAL),
    ("core-authz:internal/sign_in", INTERNAL),
    ("core-authz:internal/org-node-invitations", INTERNAL),
    ("core-authz:loader", BACKGROUND),
    ("core-authz:package_apply", ROUTE),
    ("core-authz:pats", ENTRY),
    ("core-authz:personal", ENTRY),
    ("core-authz:records", GATE),
    ("core-authz:safe_mode", ENTRY),
    ("core-authz:sandboxes", ROUTE),
    ("core-authz:ui_messages", ENTRY),
    ("core-authz:views", CONFIG),
    ("core-flow-runs:job", FLOW),
    ("core-flow-runs:webhook", FLOW),
    ("core-jobs:calendar-rescan", BACKGROUND),
    ("core-jobs:retention", BACKGROUND),
    ("core-jobs:run", BACKGROUND),
    ("core-jobs:scheduler", BACKGROUND),
    ("core-modules:actions", FLOW),
    ("core-modules:api", ROUTE),
    ("core-modules:dead_api", ROUTE),
    ("core-modules:deliveries", BACKGROUND),
    ("core-modules:direct", ROUTE),
    ("core-modules:health", BACKGROUND),
    ("core-modules:health_api", ROUTE),
    ("core-modules:installs/api", ROUTE),
    ("core-modules:installs/notices", BACKGROUND),
    ("core-modules:jobs", BACKGROUND),
    ("core-modules:ports", ROUTE),
    ("core-modules:publish", ROUTE),
    ("core-modules:quotas", ROUTE),
    ("core-modules:store", BACKGROUND),
    ("core-modules:tasks_api", ROUTE),
    ("core-org-tree:node_events", BACKGROUND),
    ("core-search:api", ROUTE),
    ("core-search:consumer", BACKGROUND),
    ("core-search:jobs", BACKGROUND),
    ("core-settings:api", ENTRY),
    ("core-settings:internal", INTERNAL),
    ("core-settings:layers", BACKGROUND),
    ("core-settings:service", BACKGROUND),
    ("core-storage:codec_columns", OPERATOR),
    ("core-storage:reconcile", OPERATOR),
    ("core-storage:registry", BACKGROUND),
    ("kn-core:admission/ledger", FLOW),
    ("kn-core:admission/operator", OPERATOR),
    ("kn-core:api_calls/caller", FLOW),
    ("kn-core:app_registry", BACKGROUND),
    ("kn-core:audit/intake", BACKGROUND),
    ("kn-core:audit/receipts", BACKGROUND),
    ("kn-core:audit_chain/admin", ROUTE),
    ("kn-core:audit_chain/export-expiry", BACKGROUND),
    ("kn-core:audit_chain/port", ROUTE),
    ("kn-core:audit_chain/retention", BACKGROUND),
    ("kn-core:audit_chain/seal", BACKGROUND),
    ("kn-core:audit_chain/verify", BACKGROUND),
    ("kn-core:audit_writer", BACKGROUND),
    ("kn-core:audit_writer/dead", BACKGROUND),
    ("kn-core:bulk_jobs/retention", BACKGROUND),
    ("kn-core:decision-tables", BACKGROUND),
    ("kn:audit-redact", OPERATOR),
    ("kn-core:cli", OPERATOR),
    ("kn-core:collections", OPERATOR),
    ("kn-core:config_git/drift", BACKGROUND),
    ("kn-core:config_git/push", BACKGROUND),
    ("kn-core:config_git/request", ROUTE),
    ("kn-core:connected_apps", INTERNAL),
    ("kn-core:documents/preview", ROUTE),
    ("kn-core:data_snapshots/retention", BACKGROUND),
    ("kn-core:documents/retention", BACKGROUND),
    ("kn-core:form-documents/signer", ROUTE),
    ("kn-core:org_lifecycle/export", BACKGROUND),
    ("kn-core:erasure_jobs", BACKGROUND),
    ("kn-core:erasure_reapply", OPERATOR),
    ("kn-core:record_entries", BACKGROUND),
    ("kn-core:org_lifecycle/erase", BACKGROUND),
    ("offboarding-blockers", BACKGROUND),
    ("org-node-purge", BACKGROUND),
    ("kn-core:federation", ROUTE),
    ("kn-core:federation/job", BACKGROUND),
    ("kn-core:federation/provision", INTERNAL),
    ("kn-core:federation/impersonation", INTERNAL),
    ("kn-core:flow_events", BACKGROUND),
    ("kn-core:flow_records", BACKGROUND),
    ("kn-core:internal/email_verifications", INTERNAL),
    ("kn-core:internal/module_records", INTERNAL),
    ("kn-core:internal/record_access", INTERNAL),
    ("kn-core:internal/portal_signups", INTERNAL),
    ("kn-core:media-approval", PUBLIC_MEDIA),
    ("kn-core:media-cancel", PUBLIC_MEDIA),
    ("kn-core:media-commit", PUBLIC_MEDIA),
    ("kn-core:media-compensate", PUBLIC_MEDIA),
    ("kn-core:media-prepare", PUBLIC_MEDIA),
    ("kn-core:media-public-read", PUBLIC_MEDIA),
    ("kn-core:media-register", PUBLIC_MEDIA),
    ("kn-core:media-reserve", PUBLIC_MEDIA),
    ("kn-core:media-review", PUBLIC_MEDIA),
    ("kn-core:media-revoke", PUBLIC_MEDIA),
    ("kn-core:migrate/org_tree", OPERATOR),
    ("kn-core:module_deliveries", BACKGROUND),
    ("kn-core:module_fanout", BACKGROUND),
    ("kn-core:module_routes", ROUTE),
    ("kn-core:module_routes/streams", BACKGROUND),
    ("kn-core:node_usage", OPERATOR),
    ("kn-core:oauth_resources", INTERNAL),
    ("kn-core:operation_plans/api", ENTRY),
    ("kn-core:operation_plans/consume", ENTRY),
    ("kn-core:certificates", DOMAINS),
    ("kn-core:domains/api", ROUTE),
    ("kn-core:domains/check", DOMAINS),
    ("kn-core:domains/decommission", DOMAINS),
    ("kn-core:domains/jobs", DOMAINS),
    ("kn-core:domains/released", DOMAINS),
    ("kn-core:email-domains/api", ROUTE),
    ("kn-core:email-domains/check", EMAIL_DOMAINS),
    ("kn-core:email-domains/decommission", EMAIL_DOMAINS),
    ("kn-core:email-domains/jobs", EMAIL_DOMAINS),
    ("kn-core:operation_plans/sweep", BACKGROUND),
    ("kn-core:protection", OPERATOR),
    ("kn-core:protection/vault", OPERATOR),
    ("kn-core:protection/web-push", OPERATOR),
    ("kn-core:record_tools", FLOW),
    ("kn-core:reports/schedules", BACKGROUND),
    ("kn-core:settings", BACKGROUND),
    ("kn-core:tenancy", BACKGROUND),
    ("kn-core:vault/api_operation", FLOW),
    ("kn-core:vault/config_git", BACKGROUND),
    ("kn-core:vault/credential_test", ROUTE),
    ("kn-core:vault/module_read", ROUTE),
    ("kn-core:vault/oidc_client", INTERNAL),
    ("kn-core:vault/relay", INTERNAL),
    ("kn-core:vault/web-push", INTERNAL),
    ("kn-core:vault/web-enrollment-cleanup", BACKGROUND),
    ("kn-core:vault/webhook", FLOW),
    ("kn-core:webhooks", FLOW),
    ("realtime-reach", REACH),
    ("core-analytics:reconcile", BACKGROUND),
    ("core-modules:pure-action", FLOW),
    ("kn-core:analytics/grants", BACKGROUND),
    ("kn-core:analytics/health", BACKGROUND),
    ("kn-core:analytics/index", BACKGROUND),
    ("kn-core:analytics/jobs", BACKGROUND),
    ("kn-core:calculations/admission", BACKGROUND),
    ("kn-core:calculations/retention", BACKGROUND),
    ("kn-core:calculations/wasm_engine", FLOW),
    ("kn-core:llm", FLOW),
    ("kn-core:connectors/doors", FLOW),
    ("kn-core:connectors/flow-tool", FLOW),
    ("kn-core:connectors/follow-up", BACKGROUND),
    ("kn-core:connectors/inbound", SIGNED),
    ("kn-core:connectors/load", BACKGROUND),
    ("kn-core:connectors/oauth2", FLOW),
    ("kn-core:connectors/refused-audit", SIGNED),
    ("kn-core:connectors/registry", BACKGROUND),
    ("kn-core:connectors/retention", BACKGROUND),
    ("kn-core:connectors/self-test", ROUTE),
    ("kn-core:connectors/sender", BACKGROUND),
    ("kn-core:connectors/store", BACKGROUND),
    ("kn-core:vault/connector-inbound", SIGNED),
    ("kn-core:vault/oauth2", FLOW),
];

/// Every source that calls `NodeBinding::node`, with why (R39).
const NODE_BINDINGS: &[(&str, &str)] = &[
    (
        "core-authz/src/caller.rs",
        "`Caller::node_binding`: the verified caller's bound node",
    ),
    (
        "core-authz/src/records.rs",
        "the record gate's binding of a bound user (R34, R39), and of a guest on a custom host at \
         the host's node (kn-dev spec p9/10 R33)",
    ),
    (
        "kn-core/src/vault/web_enrollment.rs",
        "browser enrollment binds the node of the edge's own signed assertion, whose assignment it \
         reads live in the same transaction (kn-dev spec p6/14 A3)",
    ),
];

/// Every non-test source under `crates/`, by relative path, with its text.
fn sources() -> Vec<(String, String)> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let crates = crates.canonicalize().unwrap_or(crates);
    let mut files = Vec::new();
    rust_files(&crates, &mut files);
    assert!(files.len() > 100, "the scan found the crates");
    files
        .iter()
        .filter_map(|path| {
            let relative = path.strip_prefix(&crates).ok()?.to_string_lossy().replace('\\', "/");
            if is_test(&format!("/{relative}")) {
                return None;
            }
            Some((relative, std::fs::read_to_string(path).ok()?))
        })
        .collect()
}

/// R38: every root binding's label is listed with its reason, and none is stale.
#[test]
fn root_bindings() {
    let needle = ["NodeBinding::", "root(\""].concat();
    let mut found = BTreeSet::new();
    for (_, text) in sources() {
        for (at, _) in text.match_indices(needle.as_str()) {
            let rest = &text[at + needle.len()..];
            if let Some(end) = rest.find('"') {
                found.insert(rest[..end].to_owned());
            }
        }
    }
    found.remove("test");
    let listed: BTreeMap<&str, &str> = ROOT_BINDINGS.iter().copied().collect();
    let unlisted: Vec<&String> = found.iter().filter(|l| !listed.contains_key(l.as_str())).collect();
    assert!(
        unlisted.is_empty(),
        "list these root bindings with a reason (kn-dev spec p9/03 R38): {unlisted:?}"
    );
    let stale: Vec<&&str> = listed.keys().filter(|l| !found.contains(**l)).collect();
    assert!(
        stale.is_empty(),
        "these listed root bindings no longer exist: {stale:?}"
    );
}

/// R39: a request with a verified caller binds its node; only the listed sources make a node
/// binding, and every other request handler's root binding is one of [`ROOT_BINDINGS`]' reasons.
#[test]
fn request_handlers_bind_the_caller() {
    // `assigned(`: a node with the caller's assignment (kn-dev spec p9/06 R56).
    let needles = [
        ["NodeBinding::", "node("].concat(),
        ["NodeBinding::", "assigned("].concat(),
    ];
    let found: BTreeSet<String> = sources()
        .into_iter()
        .filter(|(_, text)| needles.iter().any(|needle| text.contains(needle.as_str())))
        .map(|(path, _)| path)
        .collect();
    let listed: BTreeSet<String> = NODE_BINDINGS.iter().map(|(path, _)| (*path).to_owned()).collect();
    assert_eq!(found, listed, "the node bindings (kn-dev spec p9/03 R39)");
    assert!(
        ROOT_BINDINGS.iter().filter(|(_, why)| *why == ROUTE).count() > 0,
        "request handlers that refuse below the root are classified"
    );
}

/// Kn-dev spec p8/25 R14: `record-entries` is written and read by the generic record routes
/// alone; no declared route names it.
#[test]
fn record_entries_have_no_route() {
    let routes = include_str!("../../../metadata/system/routes.json");
    assert!(!routes.contains("record-entries"), "a route of its own");
}

/// Kn-dev spec p9/12 R38: an export's parts are read only by its job (which writes them and
/// digests them) and its routes; the lifecycle and the erasure only delete them.
#[test]
fn export_parts_are_read_only_by_their_routes() {
    const READERS: &[&str] = &[
        "kn-core/src/org_lifecycle/download.rs",
        "kn-core/src/org_lifecycle/export.rs",
        // The purge's check that the manifest exists (R39, R57): never a part's bytes.
        "kn-core/src/org_lifecycle/purge.rs",
    ];
    let needle = ["FROM ", "org_node_export_part"].concat();
    let delete = ["DELETE FROM ", "org_node_export_part"].concat();
    let mut found: Vec<String> = sources()
        .into_iter()
        .filter(|(_, text)| text.replace(delete.as_str(), "").contains(needle.as_str()))
        .map(|(path, _)| path)
        .collect();
    found.sort();
    assert_eq!(found, READERS, "the export parts' readers (kn-dev spec p9/12 R38)");
}

/// Kn-dev spec p10/19 R36: an audit export's parts are read only by its routes and its job (which
/// sums the tenant's held bytes); the erasure only deletes them.
#[test]
fn audit_export_parts_are_read_only_by_their_routes() {
    const READERS: &[&str] = &["kn-core/src/audit_chain/api.rs", "kn-core/src/audit_chain/export.rs"];
    let needle = ["FROM ", "audit_export_part"].concat();
    let delete = ["DELETE FROM ", "audit_export_part"].concat();
    let mut found: Vec<String> = sources()
        .into_iter()
        .filter(|(_, text)| text.replace(delete.as_str(), "").contains(needle.as_str()))
        .map(|(path, _)| path)
        .collect();
    found.sort();
    assert_eq!(
        found, READERS,
        "the audit export parts' readers (kn-dev spec p10/19 R36)"
    );
}

/// Kn-dev spec p9/08 R11: every SQL reader of `ui_message` names the set it reads, and the
/// readers are the ones the spec lists; the metric labels read through the engine and keep the
/// base catalog.
#[test]
fn ui_message_readers_name_the_set() {
    const READERS: &[&str] = &[
        "core-authz/src/internal/sign_in.rs",
        "core-authz/src/ui_messages.rs",
        "kn-core/src/config_git.rs",
        // Kn-dev spec p11/05 R2: the words of a report's file, the base set's, as the page has them.
        "kn-core/src/reports/contents.rs",
    ];
    let mut found: Vec<String> = sources()
        .into_iter()
        .filter(|(_, text)| text.contains("FROM ui_message"))
        .map(|(relative, text)| {
            assert!(
                text.contains("message_set"),
                "{relative} reads ui_message without naming the set"
            );
            relative
        })
        .collect();
    found.sort();
    assert_eq!(
        found, READERS,
        "a new reader of ui_message names its set and joins R11's list"
    );
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let metrics = std::fs::read_to_string(crates.join("kn-core/src/metric_definitions.rs")).unwrap();
    assert!(
        metrics.contains("messageSet"),
        "the metric labels keep the base catalog"
    );
}

/// Kn-dev spec p11/01 R20: one function judges a report's definition, and it has one caller, which
/// both routes and a saved report (p11/02) go through.
#[test]
fn one_report_checker() {
    let calls = |needle: &str| -> Vec<String> {
        let mut found: Vec<String> = sources()
            .into_iter()
            .flat_map(|(path, text)| vec![path; text.matches(needle).count()])
            .collect();
        found.sort();
        found
    };
    assert_eq!(
        calls(&["core_reporting::", "check("].concat()),
        ["kn-core/src/reports/facts.rs"]
    );
    // The check and the preview, a saved report's save, page, runs and drills, a question's
    // proposals (p11/03) and the comparison that says what moved a figure, the reports that take a
    // record (p11/07 R7) and a package's plan (p11/07 R19): each as the caller.
    assert_eq!(
        calls(&["facts::", "check("].concat()),
        [
            "kn-core/src/reports.rs",
            "kn-core/src/reports.rs",
            "kn-core/src/reports/drafting.rs",
            "kn-core/src/reports/drafting.rs",
            "kn-core/src/reports/drafting.rs",
            "kn-core/src/reports/drivers.rs",
            "kn-core/src/reports/extension.rs",
            "kn-core/src/reports/extension.rs",
            "kn-core/src/reports/extension.rs",
            "kn-core/src/reports/packaged.rs",
        ]
    );
    // Nothing else makes a checked definition.
    assert_eq!(
        calls(&["pub fn ", "check(definition: &Value"].concat()),
        ["core-reporting/src/check.rs"]
    );
}

/// Kn-dev spec p11/03 R11: one client calls a model, for flows and for reports, so each call is
/// limited, counted and audited the same way.
#[test]
fn one_model_client() {
    let calls = |needle: &str| -> Vec<String> {
        let mut found: Vec<String> = sources()
            .into_iter()
            .flat_map(|(path, text)| vec![path; text.matches(needle).count()])
            .collect();
        found.sort();
        found
    };
    // The one that makes a provider's request, and the one that opens a model's credential.
    for needle in [["protocols::", "build("].concat(), [".open_llm", "("].concat()] {
        let mut found = calls(&needle);
        // The replay of the question set hashes requests and sends none.
        found.retain(|path| path != "core-reporting/src/ask/quality.rs");
        assert_eq!(found, ["kn-core/src/llm/client.rs"], "{needle}");
    }
}

/// Kn-dev spec p11/01 R48: the report engine reaches records only through its `Reads` trait: it
/// names no database, network, file, clock or environment.
#[test]
fn core_reporting_has_no_io() {
    let mut files = 0;
    for (path, text) in sources() {
        if !path.starts_with("core-reporting/src/") || path.starts_with("core-reporting/src/testing") {
            continue;
        }
        // The scored question set is a test: it reads its recordings and writes new ones.
        if path == "core-reporting/src/ask/quality.rs" {
            continue;
        }
        files += 1;
        for word in [
            "sqlx",
            "sea_query",
            "kn_db",
            "reqwest",
            "tokio",
            "std::fs",
            "std::net",
            "std::env",
            "std::time",
            "Timestamp::now",
            "Zoned::now",
        ] {
            assert!(!text.contains(word), "{path} names {word}");
        }
    }
    assert!(files > 10, "the scan found the crate");
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core-reporting/Cargo.toml");
    let manifest = std::fs::read_to_string(manifest).unwrap();
    for word in ["sqlx", "kn-db", "tokio", "reqwest", "sea-query"] {
        assert!(!manifest.contains(word), "core-reporting depends on {word}");
    }
}

/// Kn-dev spec p9/10 R12, C4: `core_tenancy::domains::claim` is the one writer of `custom_host`
/// (the claim, its release, move and contender writes, each in its labelled `PlatformTx`); every
/// other source reads it.
#[test]
fn claim_is_the_only_path_to_custom_host() {
    let writes = [
        "insert into custom_host",
        "update custom_host",
        "delete from custom_host",
    ];
    let mut writers = BTreeSet::new();
    for (path, text) in sources() {
        let lower = text.to_ascii_lowercase();
        for write in writes {
            for (at, _) in lower.match_indices(write) {
                let next = lower[at + write.len()..].chars().next();
                if !next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                    writers.insert(path.clone());
                }
            }
        }
    }
    assert_eq!(
        writers,
        BTreeSet::from(["core-tenancy/src/domains/claim.rs".to_owned()]),
        "only the claim writes custom_host"
    );
    use core_tenancy::domains::claim;
    assert_eq!(
        [
            claim::CLAIM,
            claim::RELEASE,
            claim::MOVE,
            claim::REGISTRY,
            claim::CERTIFICATE
        ],
        [
            "domain claim",
            "custom-host release",
            "custom-host move",
            "custom-host registry",
            "custom-host certificate"
        ],
        "the labelled PlatformTxs of custom_host"
    );
}

/// Kn-dev spec p9/11 R9, R34: the counters `org_node_usage` and `member_quota_usage` are kept by
/// the database (the triggers of migration 0150 and the ones kn-db's `DdlOp::AddNodeMeter`
/// renders) and rebuilt by kn-db's `RebuildNodeMeter` and `RebuildSeatMeters`; no kn-core source
/// writes them, so a count cannot drift from a write path that forgot the trigger's rule.
#[test]
fn org_node_usage_has_no_rust_writer() {
    let mut writers = BTreeSet::new();
    for (path, text) in sources() {
        let lower = text.to_ascii_lowercase();
        for table in ["org_node_usage", "member_quota_usage"] {
            for write in ["insert into ", "update ", "delete from "] {
                let needle = format!("{write}{table}");
                for (at, _) in lower.match_indices(needle.as_str()) {
                    let next = lower[at + needle.len()..].chars().next();
                    if !next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                        writers.insert(path.clone());
                    }
                }
            }
        }
    }
    assert!(
        writers.is_empty(),
        "only the database writes the node counters: {writers:?}"
    );
}

/// Kn-dev spec p10/09 R6: every `Uuid::parse_str` and `Uuid::try_parse` in the record API's crates
/// that does not read a request's id. A request's id (a path, a body linkage, a query value) goes
/// through `kn-wire-id` by way of `core_model::Prefixes`; a call that stays is listed with its
/// reason and the number of calls, and a new one fails here.
const ID_PARSES: &[(&str, usize, &str)] = &[
    (
        "core-api/src/formula_checks.rs",
        3,
        "a stored record id the check's own reads returned",
    ),
    ("core-api/src/formulas.rs", 1, "a stored id of a resolved record"),
    (
        "core-api/src/body.rs",
        1,
        "a flow tool parameter that explicitly accepts a stored UUID or a wire id",
    ),
    ("core-api/src/atomic/ledger.rs", 2, "a stored id of a ledger entry"),
    (
        "core-api/src/records.rs",
        9,
        "stored ids: the written record, the actor, a locked row; never the request's",
    ),
    (
        "core-api/src/related.rs",
        1,
        "a stored reference id of a resolved record",
    ),
    ("core-query/src/cascade.rs", 1, "a stored id of a row the cascade read"),
    ("core-query/src/cursor.rs", 1, "the cursor's own stored key"),
    (
        "core-query/src/eval.rs",
        3,
        "an in-memory record's stored id and a filter operand already typed",
    ),
    (
        "core-query/src/get.rs",
        2,
        "the id shapes R25 distinguishes: bare UUID (refused by R26) and wire id",
    ),
    ("core-query/src/running.rs", 1, "a stored id"),
    (
        "core-query/src/include.rs",
        1,
        "a stored parent id of a row the level read",
    ),
    (
        "core-query/src/grammar.rs",
        1,
        "a plain UUID field's value (R16: not an id of a collection)",
    ),
    (
        "core-query/src/engine.rs",
        2,
        "a stored id of a record the engine wrote or read",
    ),
];

#[test]
fn no_ad_hoc_id_parsing() {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for (path, text) in sources() {
        if !(path.starts_with("core-api/src/") || path.starts_with("core-query/src/")) {
            continue;
        }
        let n = text.matches("Uuid::parse_str(").count() + text.matches("Uuid::try_parse(").count();
        if n > 0 {
            seen.insert(path, n);
        }
    }
    let listed: BTreeMap<&str, usize> = ID_PARSES.iter().map(|(p, n, _)| (*p, *n)).collect();
    for (path, n) in &seen {
        let allowed = listed.get(path.as_str()).copied().unwrap_or(0);
        assert!(
            *n <= allowed,
            "{path} parses {n} ids with Uuid::parse_str/try_parse, {allowed} are listed: route a request's id through kn-wire-id (core_model::Prefixes) or list the call with its reason"
        );
    }
    for (path, _, _) in ID_PARSES {
        assert!(
            seen.contains_key(*path),
            "{path} no longer parses an id: drop it from ID_PARSES"
        );
    }
}

/// Kn-dev spec p6/17 R27: only the sandboxed renderer (its own workspace) links a PDF reader; a
/// tenant's PDF is never parsed in this process.
#[test]
fn no_crate_links_a_pdf_reader() {
    let lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../Cargo.lock");
    let lock = std::fs::read_to_string(lock).unwrap();
    let readers: Vec<&str> = lock
        .lines()
        .filter_map(|line| line.strip_prefix("name = \"")?.strip_suffix('"'))
        .filter(|name| name.contains("pdf") || name.starts_with("hayro"))
        .collect();
    assert!(
        readers.is_empty(),
        "a PDF is read only in documents-render: {readers:?}"
    );
}

/// Kn-dev spec p6/18 R18: once a form is started, nothing branches on where its page came from. Only
/// the save, the preview and the start's copy name a layout.
#[test]
fn form_paths_do_not_read_layout() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let named = |directory: &str| -> Vec<String> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(root.join(directory))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
            .collect();
        files.sort();
        files
            .iter()
            .filter(|path| {
                let source = std::fs::read_to_string(path).unwrap();
                source
                    .lines()
                    .filter(|line| !line.trim_start().starts_with("//"))
                    .any(|line| line.contains("layout"))
            })
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    };
    // `render` lays one out for the save and the preview; `store` keeps the save's drawing.
    assert_eq!(
        named("src/form_documents"),
        ["layouts.rs", "render.rs", "setup.rs", "start.rs", "store.rs"]
    );
    assert_eq!(named("../core-documents/src/forms"), ["hook.rs", "layout.rs"]);
}
