//! Who writes (spec p1/03 → Write-pipeline contract; spec p1/06 review 2026-11-01). Every
//! pipeline write takes an [`Actor`]; there is no write without one.

use crate::error::WriteError;
use futures::future::BoxFuture;
use kn_db::{TenantId, TenantTx};
use uuid::Uuid;

use crate::history::ChangeSource;

/// The `ui.views.*` ceilings a view write's fixed observation read (spec p2/29 annex §3).
pub type ViewCeilings = std::collections::BTreeMap<String, u64>;

/// Who a request's evidence names (spec p2/25 → Caller and principal).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthSubject {
    /// A signed-in user.
    User(Uuid),
    /// An anonymous visitor of the tenant.
    Guest,
}

/// How the caller signed in, from the assertion's `amr` (spec p2/31 R32, R49).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Amr {
    /// A signed-in session.
    Oidc,
    /// A personal access token, or a caller whose assertion named no method: `amr` fails closed.
    Pat,
    /// A module's service principal token (spec p4/02 C18, C23). Every rule that refuses or
    /// limits [`Amr::Pat`] binds it too: write each check as `amr != Amr::Oidc`.
    Service,
    /// A delegated token (kn-dev spec p5/01 C12): a module acting for the caller. Every rule
    /// that refuses or limits [`Amr::Pat`] binds it too.
    Delegated,
    /// A user's token issued to a connected app by the code flow (kn-dev spec p5/08 C17): a
    /// person acts through an app. Every rule that refuses or limits [`Amr::Pat`] binds it too.
    App,
    /// A staff impersonation token (kn-dev spec p10/14 R41): a staff user acting as the caller,
    /// read and write. Every rule that refuses or limits [`Amr::Pat`] binds it too.
    Impersonation,
    /// A `read-only` staff impersonation (kn-dev spec p10/14 R46): the write pipeline refuses
    /// every write of it, whatever the route. Never an assertion value: [`Amr::Impersonation`]
    /// with `ro`.
    ImpersonationReadOnly,
}

impl Amr {
    /// The assertion's `amr` claim values (kn-protocol `kn-assertion.v1`): the audit actor's kind is
    /// a function of one of them (kn-dev spec p10/19 R1).
    pub const NAMES: [&'static str; 6] = ["oidc", "pat", "service", "delegated", "app", "impersonation"];

    /// The method of an `amr` claim value; `None` for one the schema does not list.
    pub fn of_name(name: &str) -> Option<Self> {
        match name {
            "oidc" => Some(Self::Oidc),
            "pat" => Some(Self::Pat),
            "service" => Some(Self::Service),
            "delegated" => Some(Self::Delegated),
            "app" => Some(Self::App),
            "impersonation" => Some(Self::Impersonation),
            _ => None,
        }
    }
}

/// Immutable evidence bound by the verified HTTP caller to its request's pipeline clone.
/// Not serialized, persisted, parsed from caller JSON or used to choose a trusted actor.
/// Implementations belong to the authentication gate; hooks must verify tenant/user binding.
pub trait UserAuthorization: std::any::Any + std::fmt::Debug + Send + Sync {
    /// The authenticated user's tenant.
    fn tenant(&self) -> TenantId;
    /// Who the evidence is for.
    fn user(&self) -> AuthSubject;
    /// The separately verified effective platform-admin fact, read before the TenantTx.
    fn platform_admin(&self) -> bool;
    /// Complete authorization/served-metadata version current when the gate bound this evidence.
    fn authorization_version(&self) -> core_model::AuthorizationVersion;
    /// How the caller signed in. Fails closed: evidence that does not know is a PAT.
    fn amr(&self) -> Amr {
        Amr::Pat
    }
    /// The system permissions pinned when the caller was admitted; `None` when the evidence
    /// pinned none. Under an apply these decide, not a read in the transaction (spec p2/31 R37).
    fn pinned_permissions(&self) -> Option<&std::collections::BTreeSet<String>> {
        None
    }
    /// The ceilings of a view write's preparation; `None` on every other write.
    fn view_ceilings(&self) -> Option<&ViewCeilings> {
        None
    }
    /// A prepared security write may not expand to an undeclared metadata/user footprint.
    fn permits_security_write(&self, _collection: &str, _id: Option<Uuid>) -> bool {
        true
    }
    /// Verify the complete prospective semantic result on the same narrowed connection,
    /// after all effects and before commit. Runtime implementations may not acquire pools.
    fn check_security_commit<'a, 'db>(&'a self, _tx: &'a mut TenantTx<'db>) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async { Ok(()) })
    }
}

/// One platform write purpose. Private: [`PlatformWriter`]'s constants are the only values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Purpose {
    Definitions,
    GrantCleanup,
    Bootstrap,
    Migrate,
    PackageInstall,
    Converter,
    UiReset,
    Approvals,
    ModuleHost,
    NativeModule,
    ConnectedApps,
    OidcDiscovery,
    Federation,
    PortalSignup,
    Sandboxes,
    SandboxProvision,
    SandboxLimits,
    SandboxLifecycle,
    ApiTools,
    BulkJobs,
    OrgInvitations,
    OrgNodeProvision,
    OrgNodePurge,
    Erasure,
    PublicMediaCompensation,
    LlmCalls,
    #[cfg(any(test, feature = "testing"))]
    Testing,
}

/// A platform write purpose (spec p2/24 → Writer ownership). A closed set: it has no
/// `Deserialize`, and no crate can invent a purpose. Which crate may use which constant is
/// pinned by `platform_writer_is_used_only_by_its_owners`. Every purpose still runs storage,
/// coercion, validation, history and outbox.
///
/// ```compile_fail
/// use core_metadata::actor::PlatformWriter;
/// fn serialize(value: &PlatformWriter) { let _ = serde_json::to_value(value); }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlatformWriter(Purpose);

/// The definition writers' maintained fields (`collections`, `fields`).
const DEFINITION_FIELDS: &[(&str, &str)] = &[
    ("fields", "columnName"),
    ("collections", "path"),
    ("collections", "currentVersion"),
    ("collections", "systemCollection"),
];

/// The approvals writer's maintained fields of its own collections (kn-dev spec p3/11 C18): what
/// submit, a decision, a recall and a cancel write onto a request and its assignments.
const APPROVAL_FIELDS: &[(&str, &str)] = &[
    ("approval-requests", "collection"),
    ("approval-requests", "record"),
    ("approval-requests", "process"),
    ("approval-requests", "submittedBy"),
    ("approval-requests", "completedBy"),
    ("approval-requests", "currentStep"),
    ("approval-requests", "submittedAt"),
    ("approval-requests", "completedAt"),
    ("approval-requests", "pinned"),
    ("approval-requests", "recordEditability"),
    ("approval-assignments", "request"),
    ("approval-assignments", "approver"),
    ("approval-assignments", "step"),
    ("approval-assignments", "stepIndex"),
    ("approval-assignments", "collection"),
    ("approval-assignments", "record"),
    ("approval-assignments", "submittedBy"),
    ("approval-assignments", "decidedAt"),
];

/// The module host's maintained fields (kn-dev spec p4/02 C15, C16): a principal's retirement and
/// its profile's flags (kn-dev spec p5/01 C6: `delegation`).
const MODULE_HOST_FIELDS: &[(&str, &str)] = &[
    ("users", "retiredAt"),
    ("profiles", "servicePrincipal"),
    ("profiles", "delegation"),
    // Kn-dev spec p5/14 C5.
    ("profiles", "delegatedUserCollections"),
    // Kn-dev spec p5/16 C6.
    ("profiles", "delegatedDirectActions"),
    // Kn-dev spec p8/06 R3.
    ("profiles", "delegatedReadOnlySystem"),
];

/// The connected apps' maintained fields (kn-dev spec p5/08 C14): a principal's retirement, its
/// profile's flag and the app's `principalId`.
const CONNECTED_APPS_FIELDS: &[(&str, &str)] = &[
    ("users", "retiredAt"),
    ("profiles", "servicePrincipal"),
    ("connected-apps", "principalId"),
];

/// JIT provisioning's maintained field (kn-dev spec p5/03 C9): a created user's `emailVerifiedAt`,
/// set only when the ID token said `email_verified: true`.
const FEDERATION_FIELDS: &[(&str, &str)] = &[("users", "emailVerifiedAt")];

/// Self-signup's maintained fields (kn-dev spec p5/11 → Self-signup): a signup user's pending end,
/// and the verification its activation stamps.
const PORTAL_SIGNUP_FIELDS: &[(&str, &str)] = &[("users", "emailVerifiedAt"), ("users", "signupPendingUntil")];

/// The sandbox routes' and jobs' maintained fields of `sandboxes` (kn-dev spec p6/03 → The
/// `sandboxes` collection): everything but `name`, `description` and `copyConfig`.
/// What `LLM_CALLS` maintains (kn-dev spec p10/12 R17): every field of a call row.
const LLM_CALL_FIELDS: &[(&str, &str)] = &[
    ("llm-calls", "status"),
    ("llm-calls", "purpose"),
    ("llm-calls", "attempt"),
    ("llm-calls", "promptName"),
    ("llm-calls", "promptVersion"),
    ("llm-calls", "model"),
    ("llm-calls", "providerModel"),
    ("llm-calls", "protocol"),
    ("llm-calls", "requestHash"),
    ("llm-calls", "responseHash"),
    ("llm-calls", "inputTokens"),
    ("llm-calls", "outputTokens"),
    ("llm-calls", "usageEstimated"),
    ("llm-calls", "cost"),
    ("llm-calls", "currency"),
    ("llm-calls", "latencyMs"),
    ("llm-calls", "finishReason"),
    ("llm-calls", "errorName"),
    ("llm-calls", "errorCode"),
    ("llm-calls", "providerRequestId"),
    ("llm-calls", "replayed"),
    ("llm-calls", "queuedAt"),
    ("llm-calls", "finishedAt"),
    ("llm-calls", "input"),
    ("llm-calls", "output"),
    ("llm-calls", "step"),
    ("llm-calls", "run"),
    ("llm-calls", "flow"),
    ("llm-calls", "actor"),
    ("llm-calls", "review"),
];

/// What `BULK_JOBS` maintains (kn-dev spec p6/09 C9, C11, C14): a job's progress.
const BULK_JOB_FIELDS: &[(&str, &str)] = &[
    ("bulk-jobs", "errorCode"),
    ("bulk-jobs", "rowsProcessed"),
    ("bulk-jobs", "rowsSucceeded"),
    ("bulk-jobs", "rowsFailed"),
    ("bulk-jobs", "startedAt"),
    ("bulk-jobs", "finishedAt"),
];

const SANDBOX_FIELDS: &[(&str, &str)] = &[
    ("sandboxes", "slug"),
    ("sandboxes", "sandboxTenantId"),
    ("sandboxes", "status"),
    ("sandboxes", "failure"),
    ("sandboxes", "requestedBy"),
    ("sandboxes", "adminUserId"),
    ("sandboxes", "lastAppliedAt"),
    ("sandboxes", "lastApplyId"),
    ("sandboxes", "archivedAt"),
    ("sandboxes", "archivedBy"),
    ("sandboxes", "runToken"),
    ("sandboxes", "initiator"),
];

/// Discovery's maintained fields of `oidc-providers` (kn-dev spec p5/06 C4): the outcome and the
/// endpoints of the current issuer's discovery document.
pub const OIDC_DISCOVERY_FIELDS: &[(&str, &str)] = &[
    ("oidc-providers", "discoveryStatus"),
    ("oidc-providers", "discoveryError"),
    ("oidc-providers", "discoveredAt"),
    ("oidc-providers", "authorizationEndpoint"),
    ("oidc-providers", "tokenEndpoint"),
    ("oidc-providers", "jwksUri"),
    ("oidc-providers", "tokenEndpointAuthMethod"),
    ("oidc-providers", "idTokenSigningAlgs"),
    ("oidc-providers", "issParameterSupported"),
    // Kn-dev spec p10/14: the back-channel logout support the document announces.
    ("oidc-providers", "backchannelLogoutSupported"),
    ("oidc-providers", "backchannelLogoutSessionSupported"),
];

/// A package's maintained fields: the definition fields and `profiles.isSystem`.
const PACKAGE_FIELDS: &[(&str, &str)] = &[
    ("field-types", "platformDerived"),
    ("fields", "columnName"),
    ("collections", "path"),
    ("collections", "currentVersion"),
    ("collections", "systemCollection"),
    ("profiles", "isSystem"),
];

impl PlatformWriter {
    /// Audit field rows and reference deletes of a definition write (core-metadata).
    pub const DEFINITIONS: Self = Self(Purpose::Definitions);
    /// The grants a deleted profile, collection or field leaves (core-authz).
    pub const GRANT_CLEANUP: Self = Self(Purpose::GrantCleanup);
    /// The first platform admin (core-authz).
    pub const BOOTSTRAP: Self = Self(Purpose::Bootstrap);
    /// `migrate` (core-metadata).
    pub const MIGRATE: Self = Self(Purpose::Migrate);
    /// A package install outside `migrate` (core-metadata).
    pub const PACKAGE_INSTALL: Self = Self(Purpose::PackageInstall);
    /// The Phase 7 converter's import.
    pub const CONVERTER: Self = Self(Purpose::Converter);
    /// `kn ui reset`: a package row back to its packaged content (spec p2/41 R22, core-metadata).
    pub const UI_RESET: Self = Self(Purpose::UiReset);
    /// Approval requests, their assignments and the field updates of their outcomes, with the
    /// acting user's attribution (kn-dev spec p3/11 C9, C18; core-approvals). Its record writes take
    /// [`crate::Request::approval_outcome`].
    pub const APPROVALS: Self = Self(Purpose::Approvals);
    /// A module install's service principal: its `SERVICE` user, its service profile and that
    /// profile's grants (kn-dev spec p4/02 C14–C16; core-modules). The only writer of them.
    pub const MODULE_HOST: Self = Self(Purpose::ModuleHost);
    /// A native distribution module's record writes through core's internal module-record routes
    /// (kn-dev spec p5/13 C24; kn-core): only a collection core's package marks `nativeWrite`, and
    /// only its listed fields, which it may supply even when `systemMaintained`
    /// ([`crate::Request`]'s maintained-field check reads them from the collection).
    pub const NATIVE_MODULE: Self = Self(Purpose::NativeModule);
    /// A connected app's service principal: its `SERVICE` user, its service profile, that
    /// profile's grants, and the app's `principalId` and pruned `permissions` (kn-dev spec p5/08
    /// C13, C14; core-modules). The only writer of an app's principal.
    pub const CONNECTED_APPS: Self = Self(Purpose::ConnectedApps);
    /// An OIDC provider's discovery result: its outcome and endpoints (kn-dev spec p5/06 C4;
    /// kn-core's federation job). The only writer of them, and it writes nothing else.
    pub const OIDC_DISCOVERY: Self = Self(Purpose::OidcDiscovery);
    /// Just-in-time provisioning of a federated sign-in's user (kn-dev spec p5/07; kn-core's
    /// federated-users route): `users` rows only, and only the members that route sends (`email`,
    /// `userType` and `status` at create; `profileId`, `firstName`, `lastName`, `locale`,
    /// `timezone`; and `emailVerifiedAt` at create when the ID token said `email_verified: true`,
    /// kn-dev spec p5/03 C9). Every other stage of the `users` pipeline runs.
    pub const FEDERATION: Self = Self(Purpose::Federation);
    /// Self-signup's portal users (kn-dev spec p5/11 → Self-signup; kn-core's internal
    /// portal-signup routes): `users` rows only. It creates a signup user, resets a repeat, activates
    /// it and anonymizes an expired one; it alone writes `signupPendingUntil`. Every other stage of
    /// the `users` pipeline runs.
    pub const PORTAL_SIGNUP: Self = Self(Purpose::PortalSignup);
    /// The parent's `sandboxes` rows (kn-dev spec p6/03; kn-core's sandbox routes and their two
    /// job handlers): the collection is read-only to the records API, so its every write is this
    /// one. It runs the quota stage, so a create counts `quota.max-sandboxes` (C8).
    pub const SANDBOXES: Self = Self(Purpose::Sandboxes);
    /// A sandbox's provisioning transaction (kn-dev spec p6/03 → Isolation): the new tenant's row,
    /// its package, its first admin and its inherited values, in the `PlatformTx` labelled
    /// `sandbox-provision`. Only core-tenancy's `provision_sandbox` holds it.
    pub const SANDBOX_PROVISION: Self = Self(Purpose::SandboxProvision);
    /// A sandbox's tier and inherited setting values at a refresh (kn-dev spec p6/03 C4), in the
    /// sandbox's `TenantTx`: `setting-values` of `sandboxInherit` definitions only.
    pub const SANDBOX_LIMITS: Self = Self(Purpose::SandboxLimits);
    /// A sandbox tenant's decommission at archive (kn-dev spec p6/03 → Archive): its status to
    /// `DECOMMISSIONED` only.
    pub const SANDBOX_LIFECYCLE: Self = Self(Purpose::SandboxLifecycle);
    /// An `apis` item's derived `flow-tools` rows (kn-dev spec p6/10 C3; core-metadata's `apis`
    /// effect): rows of kind `api-operation` only, written with their item in its transaction.
    /// The only writer of them; a cascade of the item's delete removes them as `DEFINITIONS`.
    pub const API_TOOLS: Self = Self(Purpose::ApiTools);
    /// A bulk record job's own progress (kn-dev spec p6/09 C9, C11): its status, counters and
    /// timestamps, once per batch, in the batch's `TenantTx`. Only kn-core's `bulk_jobs` holds it;
    /// it writes `bulk-jobs` rows only, never a row the job's file names (those are the owner's).
    pub const BULK_JOBS: Self = Self(Purpose::BulkJobs);
    /// The LLM step's call rows and recordings (kn-dev spec p10/12 R17, R31): the `llm-calls` row
    /// written `STARTED` before a provider is called and settled with the step, and a recording in
    /// `record` mode. Only kn-core's `llm` module holds it; it writes those two collections only
    /// (the pipeline's `llm_calls_scope`).
    pub const LLM_CALLS: Self = Self(Purpose::LlmCalls);
    /// A node invitation's user and assignment (kn-dev spec p9/07 R20; core-authz's
    /// `org_invitations`): an invited email's new `users` row (`email`, the given names, locale,
    /// timezone, `userType`, status `PENDING_ACTIVATION`) and the invitation's `org-assignments`
    /// row, after the route judged the inviter's binding (R3, R4, R6) itself. Only those two
    /// collections; the quota stage runs, so a new user takes a seat (R21).
    pub const ORG_INVITATIONS: Self = Self(Purpose::OrgInvitations);
    /// A provision's node values (kn-dev spec p9/12 R10; kn-core's `org_lifecycle::provision`): the
    /// template's `settings`, created as `setting-values` rows of scope `org-node` at the new node
    /// in the provision's transaction. The template is their authority (its author's write access
    /// was checked at save, R3), so the provisioning caller's own is not asked. Only creates of
    /// `setting-values`; every value check of the collection runs.
    pub const ORG_NODE_PROVISION: Self = Self(Purpose::OrgNodeProvision);
    /// A purge's anonymization of the accounts only the purged subtree held (kn-dev spec p9/12
    /// R49; kn-core's `org_lifecycle::purge`): `users` updates only, setting `status`
    /// `ANONYMIZED` and nulling the personal fields. Every other stage of the `users` pipeline runs.
    pub const ORG_NODE_PURGE: Self = Self(Purpose::OrgNodePurge);
    /// The erase operation's own writes (kn-dev spec p10/08 R11; kn-core's erasure and retention
    /// jobs): the anonymizing update, the delete and their tombstone of one user-collection record,
    /// through `Pipeline::erase`, which is the only code that takes it.
    pub const ERASURE: Self = Self(Purpose::Erasure);
    // Used only by Pipeline::delete_public_media_pristine, never a generic caller.
    pub(crate) const PUBLIC_MEDIA_COMPENSATION: Self = Self(Purpose::PublicMediaCompensation);
    /// A test's platform writes.
    #[cfg(any(test, feature = "testing"))]
    pub const TESTING: Self = Self(Purpose::Testing);

    /// The purpose's label, for logs.
    pub fn label(self) -> &'static str {
        match self.0 {
            Purpose::Definitions => "definitions",
            Purpose::GrantCleanup => "profile-grants",
            Purpose::Bootstrap => "bootstrap",
            Purpose::Migrate => "migrate",
            Purpose::PackageInstall => "package-install",
            Purpose::Converter => "converter",
            Purpose::UiReset => "ui-reset",
            Purpose::Approvals => "approvals",
            Purpose::ModuleHost => "module-host",
            Purpose::NativeModule => "native-module",
            Purpose::ConnectedApps => "connected-apps",
            Purpose::OidcDiscovery => "oidc-discovery",
            Purpose::Federation => "federation",
            Purpose::PortalSignup => "portal-signup",
            Purpose::Sandboxes => "sandboxes",
            Purpose::SandboxProvision => "sandbox-provision",
            Purpose::SandboxLimits => "sandbox-limits",
            Purpose::SandboxLifecycle => "sandbox-lifecycle",
            Purpose::ApiTools => "api-tools",
            Purpose::BulkJobs => "bulk-jobs",
            Purpose::OrgInvitations => "org-invitations",
            Purpose::OrgNodeProvision => "org-node-provision",
            Purpose::OrgNodePurge => "org-node-purge",
            Purpose::Erasure => "erasure",
            Purpose::PublicMediaCompensation => "public-media-compensation",
            Purpose::LlmCalls => "llm-calls",
            #[cfg(any(test, feature = "testing"))]
            Purpose::Testing => "testing",
        }
    }

    /// The purpose as a `'static` actor, for [`crate::Request::platform`].
    pub(crate) fn actor(self) -> &'static Actor {
        match self.0 {
            Purpose::Definitions => &Actor::Platform(Self::DEFINITIONS),
            Purpose::GrantCleanup => &Actor::Platform(Self::GRANT_CLEANUP),
            Purpose::Bootstrap => &Actor::Platform(Self::BOOTSTRAP),
            Purpose::Migrate => &Actor::Platform(Self::MIGRATE),
            Purpose::PackageInstall => &Actor::Platform(Self::PACKAGE_INSTALL),
            Purpose::Converter => &Actor::Platform(Self::CONVERTER),
            Purpose::UiReset => &Actor::Platform(Self::UI_RESET),
            Purpose::Approvals => &Actor::Platform(Self::APPROVALS),
            Purpose::ModuleHost => &Actor::Platform(Self::MODULE_HOST),
            Purpose::NativeModule => &Actor::Platform(Self::NATIVE_MODULE),
            Purpose::ConnectedApps => &Actor::Platform(Self::CONNECTED_APPS),
            Purpose::OidcDiscovery => &Actor::Platform(Self::OIDC_DISCOVERY),
            Purpose::Federation => &Actor::Platform(Self::FEDERATION),
            Purpose::PortalSignup => &Actor::Platform(Self::PORTAL_SIGNUP),
            Purpose::Sandboxes => &Actor::Platform(Self::SANDBOXES),
            Purpose::SandboxProvision => &Actor::Platform(Self::SANDBOX_PROVISION),
            Purpose::SandboxLimits => &Actor::Platform(Self::SANDBOX_LIMITS),
            Purpose::SandboxLifecycle => &Actor::Platform(Self::SANDBOX_LIFECYCLE),
            Purpose::ApiTools => &Actor::Platform(Self::API_TOOLS),
            Purpose::BulkJobs => &Actor::Platform(Self::BULK_JOBS),
            Purpose::OrgInvitations => &Actor::Platform(Self::ORG_INVITATIONS),
            Purpose::OrgNodeProvision => &Actor::Platform(Self::ORG_NODE_PROVISION),
            Purpose::OrgNodePurge => &Actor::Platform(Self::ORG_NODE_PURGE),
            Purpose::Erasure => &Actor::Platform(Self::ERASURE),
            Purpose::PublicMediaCompensation => &Actor::Platform(Self::PUBLIC_MEDIA_COMPENSATION),
            Purpose::LlmCalls => &Actor::Platform(Self::LLM_CALLS),
            #[cfg(any(test, feature = "testing"))]
            Purpose::Testing => &Actor::Platform(Self::TESTING),
        }
    }

    /// Every purpose, for a test that must classify each one.
    pub fn all() -> Vec<Self> {
        vec![
            Self::DEFINITIONS,
            Self::GRANT_CLEANUP,
            Self::BOOTSTRAP,
            Self::MIGRATE,
            Self::PACKAGE_INSTALL,
            Self::CONVERTER,
            Self::UI_RESET,
            Self::APPROVALS,
            Self::MODULE_HOST,
            Self::NATIVE_MODULE,
            Self::CONNECTED_APPS,
            Self::OIDC_DISCOVERY,
            Self::FEDERATION,
            Self::PORTAL_SIGNUP,
            Self::SANDBOXES,
            Self::SANDBOX_PROVISION,
            Self::SANDBOX_LIMITS,
            Self::SANDBOX_LIFECYCLE,
            Self::API_TOOLS,
            Self::BULK_JOBS,
            Self::LLM_CALLS,
            Self::ORG_INVITATIONS,
            Self::ORG_NODE_PROVISION,
            Self::ORG_NODE_PURGE,
            Self::PUBLIC_MEDIA_COMPENSATION,
            #[cfg(any(test, feature = "testing"))]
            Self::TESTING,
        ]
    }

    /// Whether this purpose's record writes run module bindings (kn-dev spec p4/11 C16): only an
    /// approval's outcome, written for its acting user. The match is exhaustive, so a new purpose
    /// does not compile until it is classified.
    pub fn runs_bindings(self) -> bool {
        match self.0 {
            Purpose::Approvals => true,
            Purpose::Definitions
            | Purpose::GrantCleanup
            | Purpose::Bootstrap
            | Purpose::Migrate
            | Purpose::PackageInstall
            | Purpose::Converter
            | Purpose::UiReset
            | Purpose::ModuleHost
            | Purpose::NativeModule
            | Purpose::ConnectedApps
            | Purpose::OidcDiscovery
            | Purpose::Federation
            | Purpose::PortalSignup
            | Purpose::Sandboxes
            | Purpose::SandboxProvision
            | Purpose::SandboxLimits
            | Purpose::SandboxLifecycle
            | Purpose::ApiTools
            | Purpose::BulkJobs
            | Purpose::OrgInvitations
            | Purpose::OrgNodeProvision
            | Purpose::OrgNodePurge
            | Purpose::Erasure
            | Purpose::PublicMediaCompensation
            | Purpose::LlmCalls => false,
            #[cfg(any(test, feature = "testing"))]
            Purpose::Testing => false,
        }
    }

    /// Whether this purpose's writes run the quota stage (8b, spec p2/06): self-signup's, whose
    /// portal users take seats like an admin's (kn-dev spec p5/11 → Self-signup step 4), JIT
    /// provisioning's, whose created users do too (kn-dev spec p5/07 C12: `quota.max-users`), and
    /// the sandboxes'. Every other platform writer is trusted past it. Exhaustive, as
    /// [`Self::runs_bindings`].
    pub fn runs_quota(self) -> bool {
        match self.0 {
            Purpose::PortalSignup | Purpose::Sandboxes | Purpose::Federation | Purpose::OrgInvitations => true,
            Purpose::Definitions
            | Purpose::GrantCleanup
            | Purpose::Bootstrap
            | Purpose::Migrate
            | Purpose::PackageInstall
            | Purpose::Converter
            | Purpose::UiReset
            | Purpose::Approvals
            | Purpose::ModuleHost
            | Purpose::NativeModule
            | Purpose::ConnectedApps
            | Purpose::OidcDiscovery
            | Purpose::SandboxProvision
            | Purpose::SandboxLimits
            | Purpose::SandboxLifecycle
            | Purpose::ApiTools
            | Purpose::BulkJobs
            | Purpose::OrgNodeProvision
            | Purpose::OrgNodePurge
            | Purpose::Erasure
            | Purpose::PublicMediaCompensation
            | Purpose::LlmCalls => false,
            #[cfg(any(test, feature = "testing"))]
            Purpose::Testing => false,
        }
    }

    /// Whether this purpose declares system-maintained `field` of `collection`.
    pub fn maintains(self, collection: &str, field: &str) -> bool {
        let declared: &[(&str, &str)] = match self.0 {
            Purpose::Definitions => DEFINITION_FIELDS,
            Purpose::Migrate | Purpose::PackageInstall => PACKAGE_FIELDS,
            Purpose::GrantCleanup | Purpose::Bootstrap | Purpose::UiReset => &[],
            // A user collection's fields are `Request::approval_outcome`'s (C9).
            Purpose::Approvals => APPROVAL_FIELDS,
            Purpose::ModuleHost => MODULE_HOST_FIELDS,
            // A collection's `nativeWrite.fields` (kn-dev spec p5/13 C24): the pipeline's check
            // reads them from the collection, which this name-only check does not hold.
            Purpose::NativeModule => &[],
            Purpose::ConnectedApps => CONNECTED_APPS_FIELDS,
            Purpose::OidcDiscovery => OIDC_DISCOVERY_FIELDS,
            // Only the verification of an ID token that said `email_verified: true` (kn-dev spec
            // p5/03 C9); every other field it writes an admin writes too.
            Purpose::Federation => FEDERATION_FIELDS,
            Purpose::PortalSignup => PORTAL_SIGNUP_FIELDS,
            Purpose::Sandboxes => SANDBOX_FIELDS,
            Purpose::SandboxProvision | Purpose::SandboxLimits | Purpose::SandboxLifecycle => &[],
            // A derived row has no system-maintained field: every field is the item's.
            Purpose::ApiTools => &[],
            Purpose::BulkJobs => BULK_JOB_FIELDS,
            // Every field it writes an admin writes too.
            Purpose::OrgInvitations => &[],
            // A node value has no system-maintained field.
            Purpose::OrgNodeProvision => &[],
            // It writes only fields an admin writes too.
            Purpose::OrgNodePurge | Purpose::Erasure | Purpose::PublicMediaCompensation => &[],
            Purpose::LlmCalls => LLM_CALL_FIELDS,
            // The converter's own validated set lands with it (Phase 7).
            Purpose::Converter => &[],
            #[cfg(any(test, feature = "testing"))]
            Purpose::Testing => return true,
        };
        declared.contains(&(collection, field))
    }
}

/// The caller of a write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Actor {
    /// A tenant user, through the API.
    User {
        /// The user's tenant.
        tenant_id: TenantId,
        /// The user.
        user_id: Uuid,
        /// The module install's service principal the user acted through (kn-dev spec p5/01
        /// C17): set only by core-authz from a verified `act` claim (or a run a delegated request
        /// started, C21), never from a body. The write stays the user's: `createdBy`, `updatedBy`
        /// and a default owner are `user_id`; history and the record event name both.
        via: Option<Uuid>,
        /// How the credential was verified (kn-dev spec p10/19 R1): the audit event's
        /// `actor.kind` is a function of it and `via`. Set from the verified assertion's `amr`
        /// where the caller is a request; `None` for work no credential drives (read as a person).
        credential: Option<Amr>,
    },
    /// An anonymous visitor of a tenant with guest grants (spec p2/25): an API caller, judged by
    /// the same hooks as a user, who stamps nothing and owns nothing.
    Guest {
        /// The tenant the URL named.
        tenant_id: TenantId,
    },
    /// A platform administrator acting on a tenant, through the API. Never stamped into the
    /// tenant's audit columns; slice p1/06 records it in its platform audit.
    PlatformAdmin {
        /// The administrator.
        user_id: Uuid,
        /// The administrator's own tenant.
        home_tenant_id: TenantId,
    },
    /// A typed platform writer (spec p2/24 → Writer ownership): no HTTP body can mint one.
    Platform(PlatformWriter),
}

impl Actor {
    /// `migrate`'s writes.
    pub const MIGRATE: Actor = Actor::Platform(PlatformWriter::MIGRATE);
    /// A package install outside `migrate` (provisioning, Phase 6 modules).
    pub const PACKAGE_INSTALL: Actor = Actor::Platform(PlatformWriter::PACKAGE_INSTALL);

    /// The user id stamped into `createdBy`, `updatedBy` and `changed_by`, and set as the
    /// envelope's `userId`: only a [`Actor::User`] of `tenant` itself. Every other actor stamps
    /// `NULL` (C27), so a foreign user id never lands in another tenant's rows.
    pub fn stamp(&self, tenant: TenantId) -> Option<Uuid> {
        match self {
            Actor::User { tenant_id, user_id, .. } if *tenant_id == tenant => Some(*user_id),
            _ => None,
        }
    }

    /// Whether this actor is a `read-only` staff impersonation (kn-dev spec p10/14 R46): the
    /// write pipeline refuses every write of it.
    pub fn is_read_only_impersonation(&self) -> bool {
        matches!(
            self,
            Actor::User {
                credential: Some(Amr::ImpersonationReadOnly),
                ..
            }
        )
    }

    /// The service principal stamped into `changed_via` and set as the envelope's `via` (kn-dev
    /// spec p5/01 C17): only beside a user [`Actor::stamp`] stamps, so it is never a foreign id.
    pub fn stamp_via(&self, tenant: TenantId) -> Option<Uuid> {
        match self {
            Actor::User { tenant_id, via, .. } if *tenant_id == tenant => *via,
            _ => None,
        }
    }

    /// An API caller (spec p1/06 Terms, Q2): read-only collections, server-only fields and the
    /// system-definition guards apply to it (R4–R6, C23). A trusted writer (`PlatformAdmin` on the
    /// platform tenant API, a platform writer) may write them; every other stage still runs.
    /// System-maintained fields bind every actor but a platform writer holding the field
    /// ([`Actor::may_maintain`]).
    pub fn is_api_caller(&self) -> bool {
        matches!(self, Actor::User { .. } | Actor::Guest { .. })
    }

    /// Whether this actor may supply a value of system-maintained `field` of `collection`
    /// (spec p2/24 Q3): only a platform writer that declares it.
    pub fn may_maintain(&self, collection: &str, field: &str) -> bool {
        matches!(self, Actor::Platform(writer) if writer.maintains(collection, field))
    }

    /// The history's `change_source`: `API` for a user or a guest, `IMPORT` for the converter, `SYSTEM`
    /// for every other actor.
    pub fn change_source(&self) -> ChangeSource {
        match self {
            Actor::User { .. } | Actor::Guest { .. } => ChangeSource::Api,
            Actor::Platform(PlatformWriter::CONVERTER) => ChangeSource::Import,
            _ => ChangeSource::System,
        }
    }

    /// A record version's `change_source` (spec p2/30 C6): every caller over HTTP is `API`, a
    /// platform writer `SYSTEM`, the converter `IMPORT`.
    pub fn data_change_source(&self) -> ChangeSource {
        match self {
            Actor::Platform(PlatformWriter::CONVERTER) => ChangeSource::Import,
            Actor::Platform(_) => ChangeSource::System,
            _ => ChangeSource::Api,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kn-dev spec p10/12 R17: the writer is named `llm-calls` and maintains every system field
    /// of the collection (a column the collection adds must be listed).
    #[test]
    fn llm_writer_is_scan_pinned() {
        let writer = PlatformWriter::LLM_CALLS;
        assert_eq!(writer.label(), "llm-calls");
        assert!(writer.maintains("llm-calls", "status"));
        assert!(!writer.maintains("llm-calls", "nothing"));
        assert!(!writer.maintains("users", "status"));
        assert!(!writer.runs_bindings() && !writer.runs_quota());
    }

    #[test]
    fn only_a_user_of_the_tenant_is_stamped() {
        let tenant = TenantId::generate();
        let other = TenantId::generate();
        let user_id = Uuid::now_v7();
        let user = Actor::User {
            tenant_id: tenant,
            user_id,
            via: None,
            credential: Default::default(),
        };
        assert_eq!(user.stamp(tenant), Some(user_id));
        assert_eq!(
            user.stamp(other),
            None,
            "a foreign user id never lands in another tenant"
        );
        let admin = Actor::PlatformAdmin {
            user_id,
            home_tenant_id: tenant,
        };
        assert_eq!(admin.stamp(tenant), None);
        assert_eq!(Actor::MIGRATE.stamp(tenant), None);
        assert_eq!(user.change_source(), ChangeSource::Api);
        assert_eq!(admin.change_source(), ChangeSource::System);
        assert_eq!(Actor::MIGRATE.change_source(), ChangeSource::System);
        assert_eq!(
            Actor::Platform(PlatformWriter::CONVERTER).change_source(),
            ChangeSource::Import
        );
        assert!(user.is_api_caller() && !admin.is_api_caller() && !Actor::MIGRATE.is_api_caller());
    }

    /// Kn-dev spec p5/01 C17: `via` is stamped only beside the user it acted for, in that user's
    /// tenant, and the write stays the user's (`API`). No body can set it: `Actor` has no
    /// `Deserialize`, and core-authz sets `via` only from a verified `act` claim.
    #[test]
    fn via_only_from_a_verified_act() {
        let tenant = TenantId::generate();
        let (user_id, principal) = (Uuid::now_v7(), Uuid::now_v7());
        let delegated = Actor::User {
            tenant_id: tenant,
            user_id,
            via: Some(principal),
            credential: Default::default(),
        };
        assert_eq!(delegated.stamp(tenant), Some(user_id), "the write is the caller's");
        assert_eq!(delegated.stamp_via(tenant), Some(principal));
        assert_eq!(delegated.stamp_via(TenantId::generate()), None);
        assert_eq!(delegated.data_change_source(), ChangeSource::Api);
        let own = Actor::User {
            tenant_id: tenant,
            user_id,
            via: None,
            credential: Default::default(),
        };
        assert_eq!(own.stamp_via(tenant), None);
        assert_eq!(Actor::MIGRATE.stamp_via(tenant), None);
        assert_eq!(Actor::Guest { tenant_id: tenant }.stamp_via(tenant), None);
    }

    /// Spec p2/25 C3: a guest is an API caller, so every hook that judges callers judges it.
    #[test]
    fn guest_is_an_api_caller() {
        let guest = Actor::Guest {
            tenant_id: TenantId::generate(),
        };
        assert!(guest.is_api_caller());
    }

    /// Spec p2/25 C3: a guest's change is an API change, and it stamps no user.
    #[test]
    fn guest_change_source_is_api() {
        let tenant_id = TenantId::generate();
        let guest = Actor::Guest { tenant_id };
        assert_eq!(guest.change_source(), ChangeSource::Api);
        assert_eq!(guest.stamp(tenant_id), None);
    }
}
