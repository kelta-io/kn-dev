//! Strict p2/17 observations. Only the private bounded HTTP client can turn an exact
//! response into caller authority; arbitrary JSON/principal defaults cannot do so.

use std::time::Duration;

use jiff::Timestamp;
use kn_service::assertion::Amr;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::Instant;
use uuid::Uuid;

use super::HttpCore;
use crate::web::TenantCtx;

// Translate a fresh DB-clock expiry conservatively: the monotonic anchor precedes the
// database clock query, so query/CPU stalls shorten the usable lease instead of extending it.
fn lease_deadline(
    expires: Timestamp,
    original: Instant,
    now: Timestamp,
    clock_started: Instant,
) -> Result<Instant, Error> {
    let micros = expires
        .as_microsecond()
        .checked_sub(now.as_microsecond())
        .filter(|remaining| *remaining > 0)
        .ok_or(Error::Unavailable)?;
    let remaining = Duration::from_micros(u64::try_from(micros).map_err(|_| Error::Unavailable)?);
    let deadline = original.min(clock_started.checked_add(remaining).ok_or(Error::Unavailable)?);
    if Instant::now() >= deadline {
        return Err(Error::Unavailable);
    }
    Ok(deadline)
}
fn bind_lease(
    tx: &mut kn_db::TenantTx<'_>,
    expires: Timestamp,
    original: Instant,
    now: Timestamp,
    clock_started: Instant,
) -> Result<(), Error> {
    tx.bound_security_deadline(lease_deadline(expires, original, now, clock_started)?)
        .map_err(|_| Error::Unavailable)
}

/// Hard protocol ceiling; catalog settings may shorten an individual decision deadline.
pub const MAX_OBSERVATION_TTL: Duration = Duration::from_secs(30);
const MAX_OBSERVATION_BYTES: usize = 65536;
/// Core's strict current-caller admission route.
pub const ADMISSIONS: &str = "/internal/identity-security/admissions";
/// Core's strict protected-target observation route.
pub const SUBJECTS: &str = "/internal/identity-security/subjects";
/// Core's authoritative automatic invitation policy route.
pub const AUTOMATIC_POLICY: &str = "/internal/identity-security/automatic-policy";
/// Core's authoritative target password policy route.
pub const PASSWORD_POLICY: &str = "/internal/identity-security/password-policy";
/// Authoritative durable source-creation receipt; ordinary subject facts are not authority.
pub const CREATION_RECEIPTS: &str = "/internal/identity-security/creation-receipts";
/// Kn-dev spec p9/07 R22: an org node invitation, the receipt of a `NODE_INVITATION` trigger.
pub const NODE_INVITATIONS: &str = "/internal/tenants/{tenantId}/org-node-invitations/{id}";

/// Closed, value-free failure vocabulary for the security seam.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Missing/inactive authenticated caller.
    #[error("authentication required")]
    Unauthorized,
    /// Current caller lacks the required permission.
    #[error("permission denied")]
    Forbidden,
    /// Authorized target does not exist.
    #[error("target not found")]
    NotFound,
    /// Missing/stale/malformed facts or an unavailable dependency.
    #[error("identity security observation unavailable")]
    Unavailable,
}

/// One server-selected logical operation; never read from command attributes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Action {
    /// Invite/reinvite a user with no credential.
    InviteFirstPassword,
    /// Force change, revoke sessions and mail a reset link.
    AdminReset,
    /// Existing explicit secret handoff, through the same security boundary.
    ClaimFirstPassword,
    /// Read one opaque durable work item.
    ViewDeliveryWork,
    /// Clear a user's lockout (kn-dev spec p5/04 C10).
    AccountUnlock,
    /// Mail a verification link (kn-dev spec p5/03 C11): the caller itself, or a user the
    /// caller manages in its own tenant.
    EmailVerification,
    /// Reset a user's second factor (kn-dev spec p5/05 C11).
    MfaReset,
    /// List or end another user's device sessions, or sign them out everywhere (kn-dev spec
    /// p8/03 R21–R23).
    DeviceSessions,
    /// List or unlink another user's federated identities (kn-dev spec p9/07 R24).
    FederatedIdentity,
}

/// Typed request target. A work UUID is never interpreted as a user UUID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Resource {
    /// A target user.
    #[serde(rename = "USER")]
    User {
        /// The exact authorized user UUID.
        #[serde(rename = "userId")]
        user_id: Uuid,
    },
    /// A canonical creation work identity.
    #[serde(rename = "DELIVERY_WORK")]
    DeliveryWork {
        /// The exact authorized work UUID.
        #[serde(rename = "workId")]
        work_id: Uuid,
        /// The work's user (kn-dev spec p9/07 R24): core judges a binding below the root by it.
        /// Sent only for such a binding; a root binding's request is unchanged.
        #[serde(rename = "userId", default, skip_serializing_if = "Option::is_none")]
        user_id: Option<Uuid>,
    },
    /// Coarse authorization exclusively for malformed-path unconditional404/no lookup.
    /// This never authorizes a valid work resource read or any credential issuance.
    #[serde(rename = "DELIVERY_WORK_COLLECTION")]
    DeliveryWorkCollection {},
}

impl Resource {
    fn id(self) -> Option<Uuid> {
        match self {
            Self::User { user_id } => Some(user_id),
            Self::DeliveryWork { work_id, .. } => Some(work_id),
            Self::DeliveryWorkCollection {} => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Actor {
    tenant_id: Uuid,
    user_id: Uuid,
    /// The assignment the credential is bound to (the assertion's `aid`, kn-dev spec p9/07
    /// R24): core judges its profile and node.
    org_assignment_id: Uuid,
    credential_kind: Kind,
}
/// The caller's credential: an OIDC session or a PAT, each bound to an assignment (R24).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Kind {
    #[serde(rename = "OIDC")]
    Oidc,
    #[serde(rename = "PAT")]
    Pat,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Target {
    tenant_id: Uuid,
    resource: Resource,
}

/// A closed request minted only from the verified issuer context and a private operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionRequest {
    schema_version: u8,
    request_id: Uuid,
    actor: Actor,
    action: Action,
    target: Target,
}

impl AdmissionRequest {
    /// The caller asks for its own verification mail (kn-dev spec p5/03 C11): the same tenant and
    /// the same user, so no `MANAGE_USERS` is needed.
    /// The admitted action.
    pub fn action(&self) -> Action {
        self.action
    }

    /// Kn-dev spec p9/07 R24 (1): the own branch, admitted at every binding without
    /// `MANAGE_USERS`: the caller's own verification mail and its own sessions.
    pub(crate) fn is_own(&self) -> bool {
        matches!(self.action, Action::EmailVerification | Action::DeviceSessions) && self.is_own_target()
    }

    fn is_own_target(&self) -> bool {
        self.actor.tenant_id == self.target.tenant_id
            && self.target.resource
                == Resource::User {
                    user_id: self.actor.user_id,
                }
    }
    /// A session (`amr` `oidc`) or a PAT (`amr` `pat`), with the assignment its assertion binds
    /// (kn-dev spec p9/07 R24); every other credential, and an assertion without a binding, is
    /// refused locally, before privileged lookup. `amr`, not the optional WebSocket credential
    /// claims, establishes authenticated credential provenance.
    pub fn for_context(ctx: &TenantCtx, action: Action, tenant: Uuid, resource: Resource) -> Result<Self, Error> {
        let user = ctx.assertion.subject.ok_or(Error::Unauthorized)?;
        let kind = match ctx.assertion.amr {
            Some(Amr::Oidc) => Kind::Oidc,
            Some(Amr::Pat) => Kind::Pat,
            _ => return Err(Error::Forbidden),
        };
        let binding = ctx.assertion.binding.ok_or(Error::Unauthorized)?;
        if user.is_nil()
            || ctx.id().is_nil()
            || tenant.is_nil()
            || resource.id().is_some_and(|id| id.is_nil())
            || (action == Action::ViewDeliveryWork)
                != matches!(
                    resource,
                    Resource::DeliveryWork { .. } | Resource::DeliveryWorkCollection {}
                )
        {
            return Err(Error::Unavailable);
        }
        Ok(Self {
            schema_version: 1,
            request_id: Uuid::new_v4(),
            actor: Actor {
                tenant_id: ctx.id(),
                user_id: user,
                org_assignment_id: binding.assignment,
                credential_kind: kind,
            },
            action,
            target: Target {
                tenant_id: tenant,
                resource,
            },
        })
    }
    /// A delegated read of delivery work (kn-dev spec p8/06 R5(c)): only `VIEW_DELIVERY_WORK` of
    /// the URL's tenant, for a request whose `amr` is `delegated` with its `act`, after the caller
    /// passed the two-sided check on the via-keyed principal (`delivery::work`). The actor is the
    /// caller, so core's admission decides the caller's own side; the install's side was decided
    /// before. The admission's `credentialKind` stays `OIDC`: the contract
    /// (`identity-security.v1`) has no other kind, and a delegated token acts for that same user.
    pub fn for_delegated_read(
        ctx: &TenantCtx,
        action: Action,
        tenant: Uuid,
        resource: Resource,
    ) -> Result<Self, Error> {
        let user = ctx.assertion.subject.ok_or(Error::Unauthorized)?;
        let binding = ctx.assertion.binding.ok_or(Error::Unauthorized)?;
        if ctx.assertion.amr != Some(Amr::Delegated)
            || ctx.assertion.actor.is_none()
            || action != Action::ViewDeliveryWork
            || tenant != ctx.id()
        {
            return Err(Error::Forbidden);
        }
        if user.is_nil()
            || ctx.id().is_nil()
            || resource.id().is_some_and(|id| id.is_nil())
            || !matches!(
                resource,
                Resource::DeliveryWork { .. } | Resource::DeliveryWorkCollection {}
            )
        {
            return Err(Error::Unavailable);
        }
        Ok(Self {
            schema_version: 1,
            request_id: Uuid::new_v4(),
            actor: Actor {
                tenant_id: ctx.id(),
                user_id: user,
                org_assignment_id: binding.assignment,
                credential_kind: Kind::Oidc,
            },
            action,
            target: Target {
                tenant_id: tenant,
                resource,
            },
        })
    }
    /// Whether the request's binding is the tenant's root: a binding below it is judged by core
    /// on the target (kn-dev spec p9/07 R24).
    pub fn root_binding(ctx: &TenantCtx) -> bool {
        ctx.assertion.binding.is_some_and(|b| b.is_root(ctx.id()))
    }
    /// The target tenant; it cannot be rebound after A.
    pub fn tenant(&self) -> Uuid {
        self.target.tenant_id
    }
    /// The exact resource A covers.
    pub fn resource(&self) -> Resource {
        self.target.resource
    }
}

/// A coordination observation, not an independently usable grant.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Coordination {
    /// Nonreusable authority incarnation.
    pub incarnation: Uuid,
    /// Canonical positive signed-bigint revision.
    pub revision: String,
}
impl Coordination {
    fn valid(&self) -> bool {
        !self.incarnation.is_nil() && decimal(&self.revision, i64::MAX as u64, false).is_some()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Authorization {
    revision: String,
    input_hash: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Caller {
    tenant_active: bool,
    user_active_internal: bool,
    profile_id: Uuid,
    manage_users: bool,
    platform_admin: bool,
    coordination: Coordination,
    authorization: Authorization,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawAdmission {
    schema_version: u8,
    request_id: Uuid,
    actor: Actor,
    action: Action,
    target: Target,
    admission_id: Uuid,
    admitted_at: String,
    expires_at: String,
    caller: Caller,
}

/// Nonserializable caller authority bound to one exact request, resource and finite deadline.
#[derive(Debug)]
pub struct CallerAdmission {
    request: AdmissionRequest,
    id: Uuid,
    platform_admin: bool,
    expires_at: Timestamp,
    deadline: Instant,
}
impl CallerAdmission {
    /// One effective monotonic deadline for the ENTIRE remaining operation, including remote
    /// session purges. Its anchor must precede the supplied fresh database-clock query.
    pub fn effective_deadline(&self, now: Timestamp, clock_started: Instant) -> Result<Instant, Error> {
        lease_deadline(self.expires_at, self.deadline, now, clock_started)
    }

    /// Narrows the actual SQL transaction/commit budget to both this Core lease and the
    /// original request deadline. `clock_started` must precede the supplied fresh DB-clock read.
    pub fn bind_deadline(
        &self,
        tx: &mut kn_db::TenantTx<'_>,
        now: Timestamp,
        clock_started: Instant,
    ) -> Result<(), Error> {
        bind_lease(tx, self.expires_at, self.deadline, now, clock_started)
    }

    /// The admitted platform fact, never inferred from profile permissions.
    pub fn platform_admin(&self) -> bool {
        self.platform_admin
    }
    /// The verified initiating tenant/user, for immutable minter provenance.
    pub fn actor(&self) -> (Uuid, Uuid) {
        (self.request.actor.tenant_id, self.request.actor.user_id)
    }
    /// Admission remains usable only for its original exact action/target and deadline.
    pub fn current(&self, action: Action, tenant: Uuid, resource: Resource, now: Timestamp) -> bool {
        self.request.action == action
            && self.request.target.tenant_id == tenant
            && self.request.target.resource == resource
            && !self.id.is_nil()
            && now < self.expires_at
            && Instant::now() < self.deadline
    }
    /// Protected targets require this separately admitted platform fact.
    pub fn permits_protection(&self, protected: bool) -> bool {
        !protected || self.platform_admin
    }
}

fn decimal(text: &str, maximum: u64, zero: bool) -> Option<u64> {
    if text.is_empty() || (text.len() > 1 && text.starts_with('0')) || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<u64>()
        .ok()
        .filter(|value| *value <= maximum && (zero || *value > 0))
}
fn hash(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn times(start: &str, end: &str) -> Result<(Timestamp, Timestamp), Error> {
    if start.len() > 64 || end.len() > 64 || !start.ends_with('Z') || !end.ends_with('Z') {
        return Err(Error::Unavailable);
    }
    let start: Timestamp = start.parse().map_err(|_| Error::Unavailable)?;
    let end: Timestamp = end.parse().map_err(|_| Error::Unavailable)?;
    if end <= start || end > start + MAX_OBSERVATION_TTL {
        return Err(Error::Unavailable);
    }
    Ok((start, end))
}
fn admission(bytes: &[u8], request: AdmissionRequest, deadline: Instant) -> Result<CallerAdmission, Error> {
    let raw: RawAdmission = serde_json::from_slice(bytes).map_err(|_| Error::Unavailable)?;
    if raw.schema_version != 1
        || raw.request_id != request.request_id
        || raw.actor != request.actor
        || raw.action != request.action
        || raw.target != request.target
        || raw.admission_id.is_nil()
        || !raw.caller.tenant_active
        || !raw.caller.user_active_internal
        || raw.caller.profile_id.is_nil()
        || !raw.caller.coordination.valid()
        || decimal(&raw.caller.authorization.revision, 9007199254740991, true).is_none()
        || !hash(&raw.caller.authorization.input_hash)
        || (!raw.caller.platform_admin
            && !request.is_own()
            && (request.actor.tenant_id != request.target.tenant_id || !raw.caller.manage_users))
        || (request.action == Action::EmailVerification && request.actor.tenant_id != request.target.tenant_id)
        || Instant::now() >= deadline
    {
        return Err(Error::Unavailable);
    }
    let (_, expires_at) = times(&raw.admitted_at, &raw.expires_at)?;
    Ok(CallerAdmission {
        request,
        id: raw.admission_id,
        platform_admin: raw.caller.platform_admin,
        expires_at,
        deadline,
    })
}

/// Exact canonical v1 subject tuple. This is version identity, never caller authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Generation {
    encoded: String,
    tenant: Uuid,
    user: Uuid,
    profile: Option<Uuid>,
}
impl Generation {
    /// Validates all97 bytes, canonical base64url and positive epochs; absent profile is
    /// represented exclusively by the paired nil profile UUID/zero profile epoch.
    pub fn parse(encoded: &str, tenant: Uuid, user: Uuid) -> Result<Self, Error> {
        let bytes = crate::util::b64url_decode(encoded).ok_or(Error::Unavailable)?;
        if bytes.len() != 97 || bytes[0] != 1 || crate::util::b64url(&bytes) != encoded {
            return Err(Error::Unavailable);
        }
        let uuid = |start| Uuid::from_slice(&bytes[start..start + 16]).map_err(|_| Error::Unavailable);
        let incarnation = uuid(1)?;
        let own_tenant = uuid(17)?;
        let own_user = uuid(33)?;
        let profile = uuid(65)?;
        if incarnation.is_nil() || own_tenant.is_nil() || own_user.is_nil() || own_tenant != tenant || own_user != user
        {
            return Err(Error::Unavailable);
        }
        let profile_epoch = u64::from_be_bytes(bytes[81..89].try_into().map_err(|_| Error::Unavailable)?);
        if profile_epoch > i64::MAX as u64 || profile.is_nil() != (profile_epoch == 0) {
            return Err(Error::Unavailable);
        }
        for start in [49, 57, 89] {
            let epoch = u64::from_be_bytes(bytes[start..start + 8].try_into().map_err(|_| Error::Unavailable)?);
            if epoch == 0 || epoch > i64::MAX as u64 {
                return Err(Error::Unavailable);
            }
        }
        Ok(Self {
            encoded: encoded.into(),
            tenant,
            user,
            profile: (!profile.is_nil()).then_some(profile),
        })
    }
    /// Opaque public/reference representation; no authority is inferred from its content.
    pub fn as_str(&self) -> &str {
        &self.encoded
    }
    /// Current profile identity carried by the exact subject tuple.
    pub fn profile(&self) -> Option<Uuid> {
        self.profile
    }
    /// Exact target binding.
    pub fn target(&self) -> (Uuid, Uuid) {
        (self.tenant, self.user)
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SubjectRequest {
    schema_version: u8,
    request_id: Uuid,
    tenant_id: Uuid,
    user_id: Uuid,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawSubject {
    schema_version: u8,
    request_id: Uuid,
    tenant_id: Uuid,
    user_id: Uuid,
    coordination: Coordination,
    subject_generation: String,
    platform_admin: bool,
    observed_at: String,
    expires_at: String,
}
/// A bounded protected-target fact observation, revalidated against same-connection B.
#[derive(Debug)]
pub struct SubjectObservation {
    tenant: Uuid,
    user: Uuid,
    /// Exact epoch bridge.
    coordination: Coordination,
    /// Canonical subject identity.
    generation: Generation,
    /// Privileged grant fact bound to coordination.
    platform_admin: bool,
    expires_at: Timestamp,
    deadline: Instant,
}
impl SubjectObservation {
    /// One effective monotonic deadline for the ENTIRE remaining operation, including remote
    /// session purges. Its anchor must precede the supplied fresh database-clock query.
    pub fn effective_deadline(&self, now: Timestamp, clock_started: Instant) -> Result<Instant, Error> {
        lease_deadline(self.expires_at, self.deadline, now, clock_started)
    }

    /// Narrows the actual SQL transaction/commit budget to both this Core lease and the
    /// original request deadline. `clock_started` must precede the supplied fresh DB-clock read.
    pub fn bind_deadline(
        &self,
        tx: &mut kn_db::TenantTx<'_>,
        now: Timestamp,
        clock_started: Instant,
    ) -> Result<(), Error> {
        bind_lease(tx, self.expires_at, self.deadline, now, clock_started)
    }

    /// The privileged protection fact, bound to the immutable coordination observation.
    pub fn platform_admin(&self) -> bool {
        self.platform_admin
    }
    /// The complete opaque subject generation.
    pub fn generation(&self) -> &Generation {
        &self.generation
    }
    /// The observation bridge to final same-connection target reads.
    pub fn coordination(&self) -> &Coordination {
        &self.coordination
    }

    /// Checks freshness, target and complete same-connection generation/coordination at B.
    pub fn current(
        &self,
        tenant: Uuid,
        user: Uuid,
        coordination: &Coordination,
        generation: &str,
        now: Timestamp,
    ) -> bool {
        self.tenant == tenant
            && self.user == user
            && self.coordination == *coordination
            && self.generation.as_str() == generation
            && now < self.expires_at
            && Instant::now() < self.deadline
    }
}
fn subject(bytes: &[u8], request: &SubjectRequest, deadline: Instant) -> Result<SubjectObservation, Error> {
    let raw: RawSubject = serde_json::from_slice(bytes).map_err(|_| Error::Unavailable)?;
    if raw.schema_version != 1
        || raw.request_id != request.request_id
        || raw.tenant_id != request.tenant_id
        || raw.user_id != request.user_id
        || !raw.coordination.valid()
        || Instant::now() >= deadline
    {
        return Err(Error::Unavailable);
    }
    let (_, expires_at) = times(&raw.observed_at, &raw.expires_at)?;
    let generation = Generation::parse(&raw.subject_generation, raw.tenant_id, raw.user_id)?;
    Ok(SubjectObservation {
        tenant: raw.tenant_id,
        user: raw.user_id,
        coordination: raw.coordination,
        generation,
        platform_admin: raw.platform_admin,
        expires_at,
        deadline,
    })
}

/// Trusted canonical creation origin; offline bootstrap has no runtime trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Origin {
    /// Ordinary runtime user create.
    RuntimeUser,
    /// Runtime tenant's independently invited first administrator.
    RuntimeFirstAdmin,
    /// An invitation to an org node (kn-dev spec p9/07 R22): its receipt is core's
    /// `org_node_invitation` row, and `identity.auto-invite-on-create` does not apply.
    NodeInvitation,
}
impl Origin {
    /// Canonical SQL/protocol name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RuntimeUser => "RUNTIME_USER",
            Self::RuntimeFirstAdmin => "RUNTIME_FIRST_ADMIN",
            Self::NodeInvitation => "NODE_INVITATION",
        }
    }
    /// Parses a stored name.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "RUNTIME_USER" => Some(Self::RuntimeUser),
            "RUNTIME_FIRST_ADMIN" => Some(Self::RuntimeFirstAdmin),
            "NODE_INVITATION" => Some(Self::NodeInvitation),
            _ => None,
        }
    }
}

/// Verified initiating credential provenance recorded in the Core source transaction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "credentialKind", deny_unknown_fields)]
pub enum Initiator {
    /// Interactive OIDC caller; IDs came from Core's verified assertion.
    #[serde(rename = "OIDC")]
    Oidc {
        /// Caller tenant.
        #[serde(rename = "tenantId")]
        tenant_id: Uuid,
        /// Caller user.
        #[serde(rename = "userId")]
        user_id: Uuid,
    },
    /// PAT caller: CRUD is allowed, automatic credential issuance is prohibited.
    #[serde(rename = "PAT")]
    Pat {
        /// Caller tenant.
        #[serde(rename = "tenantId")]
        tenant_id: Uuid,
        /// Caller user.
        #[serde(rename = "userId")]
        user_id: Uuid,
    },
    /// Explicitly authenticated noninteractive provisioning producer.
    #[serde(rename = "TRUSTED_PROVISIONER")]
    Trusted {
        /// Must be the closed runtime-provisioner identity.
        producer: String,
    },
}
impl Initiator {
    /// Checks complete identity and the one explicitly supported trusted producer.
    pub fn valid(&self) -> bool {
        match self {
            Self::Oidc { tenant_id, user_id } | Self::Pat { tenant_id, user_id } => {
                !tenant_id.is_nil() && !user_id.is_nil()
            }
            Self::Trusted { producer } => producer == "runtime-provisioner",
        }
    }
    /// The interactive actor, if this was not the explicit noninteractive producer.
    pub fn actor(&self) -> Option<(Uuid, Uuid)> {
        match self {
            Self::Oidc { tenant_id, user_id } | Self::Pat { tenant_id, user_id } => Some((*tenant_id, *user_id)),
            _ => None,
        }
    }
    /// Closed provenance name for durable work.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Oidc { .. } => "OIDC",
            Self::Pat { .. } => "PAT",
            Self::Trusted { .. } => "TRUSTED_PROVISIONER",
        }
    }
    /// Explicit noninteractive producer, never an absent actor interpreted as privilege.
    pub fn producer(&self) -> Option<&'static str> {
        matches!(self, Self::Trusted { .. }).then_some("runtime-provisioner")
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreationRequest {
    schema_version: u8,
    request_id: Uuid,
    tenant_id: Uuid,
    user_id: Uuid,
    operation_id: Uuid,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawCreation {
    schema_version: u8,
    request_id: Uuid,
    tenant_id: Uuid,
    user_id: Uuid,
    operation_id: Uuid,
    subject_generation: String,
    origin: Origin,
    initiator: Initiator,
    observed_at: String,
    expires_at: String,
}
/// Immutable causal proof read from Core's durable source receipt over its authenticated
/// private client. A claimed broker producer/header or ordinary subject RPC cannot make one.
#[derive(Debug)]
pub struct CreationReceipt {
    tenant: Uuid,
    user: Uuid,
    operation: Uuid,
    generation: Generation,
    origin: Origin,
    initiator: Initiator,
    expires_at: Timestamp,
    deadline: Instant,
    /// The invited node's name, on a `NODE_INVITATION` receipt only.
    node_name: Option<String>,
    /// The invited node, on a `NODE_INVITATION` receipt only.
    node: Option<Uuid>,
    /// Whether the invitation created its user (`existingUser: false`), on a `NODE_INVITATION`
    /// receipt only.
    created_user: bool,
}
impl CreationReceipt {
    /// The invited node's display name (kn-dev spec p9/07 R22), on a node invitation's receipt.
    pub fn node_name(&self) -> Option<&str> {
        self.node_name.as_deref()
    }

    /// The invited node a mail is branded at (kn-dev spec p9/07 R22, p9/08 R17): `None` on any
    /// other receipt and for the tenant's root, which is never sent.
    pub fn invited_node(&self) -> Option<Uuid> {
        self.node.filter(|node| *node != self.tenant)
    }

    /// Whether a node invitation created its user `PENDING_ACTIVATION` (kn-dev spec p9/07 R22,
    /// decided 2026-12-13): only such an invitation mints a link that activates the user.
    pub fn created_user(&self) -> bool {
        self.created_user
    }

    /// Narrows the actual SQL transaction/commit budget to both this Core lease and the
    /// original request deadline. `clock_started` must precede the supplied fresh DB-clock read.
    pub fn bind_deadline(
        &self,
        tx: &mut kn_db::TenantTx<'_>,
        now: Timestamp,
        clock_started: Instant,
    ) -> Result<(), Error> {
        bind_lease(tx, self.expires_at, self.deadline, now, clock_started)
    }

    /// B must still be inside the original bounded receipt observation.
    pub fn current(&self, now: Timestamp) -> bool {
        now < self.expires_at && Instant::now() < self.deadline
    }
    /// Every event identity/provenance member must equal the actual source-commit receipt.
    pub fn matches(
        &self,
        tenant: Uuid,
        user: Uuid,
        operation: Uuid,
        generation: &str,
        origin: Origin,
        initiator: &Initiator,
    ) -> bool {
        self.tenant == tenant
            && self.user == user
            && self.operation == operation
            && self.generation.as_str() == generation
            && self.origin == origin
            && self.initiator == *initiator
    }
}
fn creation(bytes: &[u8], request: &CreationRequest, deadline: Instant) -> Result<CreationReceipt, Error> {
    let raw: RawCreation = serde_json::from_slice(bytes).map_err(|_| Error::Unavailable)?;
    if raw.schema_version != 1
        || raw.request_id != request.request_id
        || raw.tenant_id != request.tenant_id
        || raw.user_id != request.user_id
        || raw.operation_id != request.operation_id
        || raw.origin == Origin::NodeInvitation
        || !raw.initiator.valid()
        || Instant::now() >= deadline
    {
        return Err(Error::Unavailable);
    }
    let generation = Generation::parse(&raw.subject_generation, raw.tenant_id, raw.user_id)?;
    let (_, expires_at) = times(&raw.observed_at, &raw.expires_at)?;
    Ok(CreationReceipt {
        tenant: raw.tenant_id,
        user: raw.user_id,
        operation: raw.operation_id,
        generation,
        origin: raw.origin,
        initiator: raw.initiator,
        expires_at,
        deadline,
        node_name: None,
        node: None,
        created_user: false,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawInvitation {
    schema_version: u8,
    id: Uuid,
    tenant_id: Uuid,
    user_id: Uuid,
    org_node_id: Uuid,
    org_node_name: String,
    user_type: String,
    existing_user: bool,
    subject_generation: String,
    origin: Origin,
    initiator: Initiator,
    created_at: String,
    observed_at: String,
    expires_at: String,
}
/// Kn-dev spec p9/07 R22: an org node invitation read back as the trigger's receipt. The
/// invitation's id is the operation; its user, generation and initiator are what the trigger must
/// equal ([`CreationReceipt::matches`]); the user is checked there, so a trigger that names
/// another user is a binding mismatch.
pub(crate) fn invitation(
    bytes: &[u8],
    tenant: Uuid,
    operation: Uuid,
    deadline: Instant,
) -> Result<CreationReceipt, Error> {
    let raw: RawInvitation = serde_json::from_slice(bytes).map_err(|_| Error::Unavailable)?;
    if raw.schema_version != 1
        || raw.id != operation
        || raw.tenant_id != tenant
        || raw.user_id.is_nil()
        || raw.org_node_id.is_nil()
        || raw.origin != Origin::NodeInvitation
        || !matches!(raw.user_type.as_str(), "INTERNAL" | "PORTAL")
        || raw.org_node_name.is_empty()
        || raw.org_node_name.chars().count() > 200
        || raw.created_at.parse::<Timestamp>().is_err()
        || !raw.initiator.valid()
        || raw.initiator.producer().is_some()
        || Instant::now() >= deadline
    {
        return Err(Error::Unavailable);
    }
    let generation = Generation::parse(&raw.subject_generation, raw.tenant_id, raw.user_id)?;
    let (_, expires_at) = times(&raw.observed_at, &raw.expires_at)?;
    Ok(CreationReceipt {
        tenant: raw.tenant_id,
        user: raw.user_id,
        operation: raw.id,
        generation,
        origin: raw.origin,
        initiator: raw.initiator,
        expires_at,
        deadline,
        node_name: Some(raw.org_node_name),
        node: Some(raw.org_node_id),
        created_user: !raw.existing_user,
    })
}

/// Strong source identity supplied by the authoritative settings reader, never a cache hash.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "SCREAMING_SNAKE_CASE", deny_unknown_fields)]
pub enum PolicySource {
    /// Tenant override.
    Tenant {
        /// Resource UUID.
        id: Uuid,
        /// Strong ETag.
        etag: String,
    },
    /// Tier override (password rules only).
    Tier {
        /// Resource UUID.
        id: Uuid,
        /// Strong ETag.
        etag: String,
        /// Tier identity.
        #[serde(rename = "scopeId")]
        scope_id: Uuid,
    },
    /// Platform override.
    Platform {
        /// Resource UUID.
        id: Uuid,
        /// Strong ETag.
        etag: String,
    },
    /// Immutable packaged default evidence.
    PackagedDefault {
        /// Definition key.
        key: String,
        /// Package/catalog version.
        #[serde(rename = "catalogVersion")]
        catalog_version: String,
        /// Exact definition hash.
        #[serde(rename = "definitionHash")]
        definition_hash: String,
        /// Admitted value.
        value: Value,
    },
    /// The approved first-admin policy, independent of the ordinary boolean.
    FirstAdminIndependent {
        /// Closed policy version.
        #[serde(rename = "policyVersion")]
        policy_version: u8,
        /// Must be true.
        value: bool,
    },
}
impl PolicySource {
    fn valid(&self, key: &str, value: &Value) -> bool {
        let strong = |id: &Uuid, etag: &str| {
            !id.is_nil()
                && etag.len() <= 256
                && etag.len() >= 3
                && etag.starts_with('"')
                && etag.ends_with('"')
                && !etag[1..etag.len() - 1].contains(['"', '\r', '\n'])
        };
        match self {
            Self::Tenant { id, etag } | Self::Platform { id, etag } => strong(id, etag),
            Self::Tier { id, etag, scope_id } => strong(id, etag) && !scope_id.is_nil(),
            Self::PackagedDefault {
                key: own,
                catalog_version,
                definition_hash,
                value: own_value,
            } => {
                own == key
                    && !catalog_version.is_empty()
                    && catalog_version.len() <= 100
                    && hash(definition_hash)
                    && own_value == value
            }
            Self::FirstAdminIndependent { policy_version, value } => *policy_version == 1 && *value,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PolicyRequest {
    schema_version: u8,
    request_id: Uuid,
    tenant_id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<Origin>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawAutomatic {
    schema_version: u8,
    request_id: Uuid,
    tenant_id: Uuid,
    origin: Origin,
    value: bool,
    source: PolicySource,
    observed_at: String,
    expires_at: String,
}
/// Bounded immutable automatic policy P, including its actual source revision/default identity.
#[derive(Debug)]
pub struct AutomaticPolicy {
    tenant: Uuid,
    origin: Origin,
    /// Actual admitted boolean.
    value: bool,
    /// Actual admitted source.
    source: PolicySource,
    expires_at: Timestamp,
    deadline: Instant,
}
impl AutomaticPolicy {
    /// Narrows the actual SQL transaction/commit budget to both this Core lease and the
    /// original request deadline. `clock_started` must precede the supplied fresh DB-clock read.
    pub fn bind_deadline(
        &self,
        tx: &mut kn_db::TenantTx<'_>,
        now: Timestamp,
        clock_started: Instant,
    ) -> Result<(), Error> {
        bind_lease(tx, self.expires_at, self.deadline, now, clock_started)
    }

    /// The actual admitted value; callers cannot mutate the observation.
    pub fn value(&self) -> bool {
        self.value
    }

    /// Freshness checked at B; later configuration edits do not retroactively change P.
    pub fn current(&self, tenant: Uuid, origin: Origin, now: Timestamp) -> bool {
        self.tenant == tenant && self.origin == origin && now < self.expires_at && Instant::now() < self.deadline
    }
    /// Durable nonsecret evidence of the policy actually admitted.
    pub fn receipt(&self) -> Value {
        serde_json::json!({"value":self.value,"source":self.source})
    }
    /// Public ordinary setting evidence; first-admin independence is retained privately.
    pub fn public_receipt(&self) -> Option<Value> {
        public_automatic_value(self.value, &self.source)
    }
}
fn public_automatic_value(value: bool, source: &PolicySource) -> Option<Value> {
    match source {
        PolicySource::Tenant { id, etag } => {
            Some(serde_json::json!({"scope":"tenant","id":id,"etag":etag,"value":value}))
        }
        PolicySource::Platform { id, etag } => {
            Some(serde_json::json!({"scope":"platform","id":id,"etag":etag,"value":value}))
        }
        PolicySource::PackagedDefault {
            key,
            catalog_version,
            definition_hash,
            ..
        } => Some(
            serde_json::json!({"scope":"default","key":key,"catalogVersion":catalog_version,"definitionHash":definition_hash,"value":value}),
        ),
        _ => None,
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredAutomaticEvidence {
    value: bool,
    source: PolicySource,
}
/// Renders immutable historical P evidence only; it creates NO current policy authority.
/// First-admin independence is private and never fabricated as an ordinary setting source.
pub fn render_automatic_evidence(stored: &Value, origin: Origin) -> Result<Option<Value>, Error> {
    let evidence: StoredAutomaticEvidence = serde_json::from_value(stored.clone()).map_err(|_| Error::Unavailable)?;
    let independent = matches!(evidence.source, PolicySource::FirstAdminIndependent { .. });
    if independent != (origin == Origin::RuntimeFirstAdmin)
        || matches!(evidence.source, PolicySource::Tier { .. })
        || ((independent || matches!(evidence.source, PolicySource::PackagedDefault { .. })) && !evidence.value)
        || !evidence
            .source
            .valid("identity.auto-invite-on-create", &Value::Bool(evidence.value))
    {
        return Err(Error::Unavailable);
    }
    Ok(public_automatic_value(evidence.value, &evidence.source))
}
fn automatic(bytes: &[u8], request: &PolicyRequest, deadline: Instant) -> Result<AutomaticPolicy, Error> {
    let raw: RawAutomatic = serde_json::from_slice(bytes).map_err(|_| Error::Unavailable)?;
    let origin = request.origin.ok_or(Error::Unavailable)?;
    let independent = matches!(raw.source, PolicySource::FirstAdminIndependent { .. });
    if raw.schema_version != 1
        || raw.request_id != request.request_id
        || raw.tenant_id != request.tenant_id
        || raw.origin != origin
        || independent != (origin == Origin::RuntimeFirstAdmin)
        || (independent && !raw.value)
        || matches!(raw.source, PolicySource::Tier { .. })
        || (matches!(raw.source, PolicySource::PackagedDefault { .. }) && !raw.value)
        || !raw
            .source
            .valid("identity.auto-invite-on-create", &Value::Bool(raw.value))
        || Instant::now() >= deadline
    {
        return Err(Error::Unavailable);
    }
    let (_, expires_at) = times(&raw.observed_at, &raw.expires_at)?;
    Ok(AutomaticPolicy {
        tenant: raw.tenant_id,
        origin,
        value: raw.value,
        source: raw.source,
        expires_at,
        deadline,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Costs {
    memory_kib: u32,
    iterations: u32,
    parallelism: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordValues {
    #[serde(rename = "identity.password.min-length")]
    min: u32,
    #[serde(rename = "identity.password.max-length")]
    max: u32,
    #[serde(rename = "identity.password.dictionary-check")]
    dictionary: bool,
    #[serde(rename = "identity.password.personal-data-check")]
    personal: bool,
    #[serde(rename = "identity.password.argon2")]
    costs: Costs,
    #[serde(rename = "identity.password.history-depth")]
    history_depth: u32,
    #[serde(rename = "identity.password.history-refusal-limit")]
    refusal_limit: u32,
    #[serde(rename = "identity.password.required-character-classes")]
    classes: Vec<crate::password::policy::CharacterClass>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordSources {
    #[serde(rename = "identity.password.min-length")]
    min: PolicySource,
    #[serde(rename = "identity.password.max-length")]
    max: PolicySource,
    #[serde(rename = "identity.password.dictionary-check")]
    dictionary: PolicySource,
    #[serde(rename = "identity.password.personal-data-check")]
    personal: PolicySource,
    #[serde(rename = "identity.password.argon2")]
    costs: PolicySource,
    #[serde(rename = "identity.password.history-depth")]
    history_depth: PolicySource,
    #[serde(rename = "identity.password.history-refusal-limit")]
    refusal_limit: PolicySource,
    #[serde(rename = "identity.password.required-character-classes")]
    classes: PolicySource,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawPassword {
    schema_version: u8,
    request_id: Uuid,
    tenant_id: Uuid,
    values: PasswordValues,
    sources: PasswordSources,
    observed_at: String,
    expires_at: String,
}
/// The authoritative target password rules admitted before hashing, with no fallback defaults.
pub struct PasswordPolicy {
    tenant: Uuid,
    values: PasswordValues,
    expires_at: Timestamp,
    deadline: Instant,
    node_depth: Option<u32>,
}
impl PasswordPolicy {
    /// Kn-dev spec p9/09 R29: the policy a person's new password meets: the tenant's tightened by
    /// the `password` policy of each of `live`, the user's live assignments (core combined each
    /// along its node's path): the larger minimum length and history depth, each check when any
    /// asks it, every class any requires. The maximum length, the argon2 work and the refusal
    /// limit stay the tenant's. A user with no live assignment keeps the tenant's.
    #[must_use]
    pub fn for_person(mut self, live: &[crate::core_client::LiveAssignment]) -> Self {
        use crate::password::policy;
        let nodes = policy::node_policies(live);
        let rules = policy::tightened(self.rules(), &nodes);
        self.values.min = u32::try_from(rules.min_length).unwrap_or(u32::MAX);
        self.values.dictionary = rules.dictionary_check;
        self.values.personal = rules.personal_data_check;
        self.values.classes = policy::CharacterClass::ALL
            .into_iter()
            .filter(|class| rules.classes.contains(*class))
            .collect();
        self.values.history_depth = policy::deepest(self.values.history_depth, &nodes);
        self.node_depth = policy::node_depth(self.tenant, live);
        self
    }

    /// Kn-dev spec p9/09 R29: the depth the person's non-root assignments ask, recorded on the
    /// credential at the set so the tenant's history prune keeps it.
    pub fn node_depth(&self) -> Option<u32> {
        self.node_depth
    }

    /// Remaining original/P lease budget for the entire final phase, including remote KV.
    pub fn effective_deadline(&self, now: Timestamp, clock_started: Instant) -> Result<Instant, Error> {
        lease_deadline(self.expires_at, self.deadline, now, clock_started)
    }

    /// Narrows the actual SQL transaction/commit budget to both this Core lease and the
    /// original request deadline. `clock_started` must precede the supplied fresh DB-clock read.
    pub fn bind_deadline(
        &self,
        tx: &mut kn_db::TenantTx<'_>,
        now: Timestamp,
        clock_started: Instant,
    ) -> Result<(), Error> {
        bind_lease(tx, self.expires_at, self.deadline, now, clock_started)
    }

    /// Policy expiry is checked after hashing and lock waits at the final B.
    pub fn current(&self, tenant: Uuid, now: Timestamp) -> bool {
        self.tenant == tenant && now < self.expires_at && Instant::now() < self.deadline
    }
    /// Exact admitted target password rules.
    pub fn rules(&self) -> crate::password::policy::Rules {
        crate::password::policy::Rules {
            min_length: self.values.min as usize,
            max_length: self.values.max as usize,
            dictionary_check: self.values.dictionary,
            personal_data_check: self.values.personal,
            classes: crate::password::policy::Classes::of(&self.values.classes),
        }
    }
    /// `identity.password.history-depth`: the current password and the `depth - 1` before it
    /// are refused (kn-dev spec p5/04 C5).
    pub fn history_depth(&self) -> u32 {
        self.values.history_depth
    }
    /// `identity.password.history-refusal-limit`: history refusals per user per hour (C6).
    pub fn refusal_limit(&self) -> u32 {
        self.values.refusal_limit
    }
    /// Exact admitted Argon2id work parameters.
    pub fn argon2(&self) -> crate::settings::Argon2Params {
        crate::settings::Argon2Params {
            memory_kib: self.values.costs.memory_kib,
            iterations: self.values.costs.iterations,
            parallelism: self.values.costs.parallelism,
        }
    }
}
fn password(bytes: &[u8], request: &PolicyRequest, deadline: Instant) -> Result<PasswordPolicy, Error> {
    let raw: RawPassword = serde_json::from_slice(bytes).map_err(|_| Error::Unavailable)?;
    let values = serde_json::from_slice::<Value>(bytes).map_err(|_| Error::Unavailable)?;
    let keys = [
        "identity.password.min-length",
        "identity.password.max-length",
        "identity.password.dictionary-check",
        "identity.password.personal-data-check",
        "identity.password.argon2",
        "identity.password.history-depth",
        "identity.password.history-refusal-limit",
        "identity.password.required-character-classes",
    ];
    // Version 2 only (kn-dev spec p5/04 C16): an old core that answers 1 fails closed.
    let classes = &raw.values.classes;
    if raw.schema_version != 2
        || raw.request_id != request.request_id
        || raw.tenant_id != request.tenant_id
        || Instant::now() >= deadline
        || !(12..=64).contains(&raw.values.min)
        || !(64..=128).contains(&raw.values.max)
        || !(19456..=1048576).contains(&raw.values.costs.memory_kib)
        || !(2..=10).contains(&raw.values.costs.iterations)
        || !(1..=8).contains(&raw.values.costs.parallelism)
        || !(1..=24).contains(&raw.values.history_depth)
        || !(3..=20).contains(&raw.values.refusal_limit)
        || classes
            .iter()
            .enumerate()
            .any(|(i, class)| classes[..i].contains(class))
    {
        return Err(Error::Unavailable);
    }
    for (key, source) in keys.into_iter().zip([
        &raw.sources.min,
        &raw.sources.max,
        &raw.sources.dictionary,
        &raw.sources.personal,
        &raw.sources.costs,
        &raw.sources.history_depth,
        &raw.sources.refusal_limit,
        &raw.sources.classes,
    ]) {
        if matches!(source, PolicySource::FirstAdminIndependent { .. })
            || (key == keys[4] && matches!(source, PolicySource::Tenant { .. } | PolicySource::Tier { .. }))
            || !source.valid(key, &values["values"][key])
        {
            return Err(Error::Unavailable);
        }
    }
    let (_, expires_at) = times(&raw.observed_at, &raw.expires_at)?;
    Ok(PasswordPolicy {
        tenant: raw.tenant_id,
        values: raw.values,
        expires_at,
        deadline,
        node_depth: None,
    })
}

async fn post(
    core: &HttpCore,
    route: &'static str,
    request: &impl Serialize,
    deadline: Instant,
) -> Result<Vec<u8>, Error> {
    let body = serde_json::to_vec(request).map_err(|_| Error::Unavailable)?;
    let url = core.base.join(route).map_err(|_| Error::Unavailable)?;
    send(
        core,
        core.client
            .post(url)
            .header("content-type", "application/json")
            .body(body),
        deadline,
    )
    .await
}

/// One bounded `GET` of `path` (already built from validated UUIDs).
async fn get(core: &HttpCore, path: &str, deadline: Instant) -> Result<Vec<u8>, Error> {
    let url = core.base.join(path).map_err(|_| Error::Unavailable)?;
    send(core, core.client.get(url), deadline).await
}

async fn send(core: &HttpCore, request: reqwest::RequestBuilder, deadline: Instant) -> Result<Vec<u8>, Error> {
    let timeout = deadline
        .checked_duration_since(Instant::now())
        .ok_or(Error::Unavailable)?
        .min(core.timeout.get());
    let call = async {
        let mut response = request
            .header("authorization", format!("Bearer {}", core.token.expose()))
            .header("cache-control", "no-store")
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        match response.status().as_u16() {
            200 => {}
            401 => return Err(Error::Unauthorized),
            403 => return Err(Error::Forbidden),
            404 => return Err(Error::NotFound),
            _ => return Err(Error::Unavailable),
        }
        if response
            .content_length()
            .is_some_and(|size| size > MAX_OBSERVATION_BYTES as u64)
        {
            return Err(Error::Unavailable);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Unavailable)? {
            if chunk.len() > MAX_OBSERVATION_BYTES.saturating_sub(bytes.len()) {
                return Err(Error::Unavailable);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    };
    tokio::time::timeout(timeout, call)
        .await
        .map_err(|_| Error::Unavailable)?
}

/// Invokes strict current caller admission, outside every target transaction/lock.
pub async fn admit(core: &HttpCore, request: AdmissionRequest, deadline: Instant) -> Result<CallerAdmission, Error> {
    let deadline = deadline.min(Instant::now() + MAX_OBSERVATION_TTL);
    let bytes = post(core, ADMISSIONS, &request, deadline).await?;
    admission(&bytes, request, deadline)
}
/// Invokes protected subject observation before entering final B.
pub async fn observe(
    core: &HttpCore,
    tenant: Uuid,
    user: Uuid,
    deadline: Instant,
) -> Result<SubjectObservation, Error> {
    let deadline = deadline.min(Instant::now() + MAX_OBSERVATION_TTL);
    if tenant.is_nil() || user.is_nil() {
        return Err(Error::Unavailable);
    }
    let request = SubjectRequest {
        schema_version: 1,
        request_id: Uuid::new_v4(),
        tenant_id: tenant,
        user_id: user,
    };
    subject(&post(core, SUBJECTS, &request, deadline).await?, &request, deadline)
}
/// Resolves one current automatic policy P without using Identity's fallback settings cache.
pub async fn automatic_policy(
    core: &HttpCore,
    tenant: Uuid,
    origin: Origin,
    deadline: Instant,
) -> Result<AutomaticPolicy, Error> {
    // A node invitation is the request to send; it has no policy P (kn-dev spec p9/07 R22).
    if origin == Origin::NodeInvitation {
        return Err(Error::Unavailable);
    }
    let deadline = deadline.min(Instant::now() + MAX_OBSERVATION_TTL);
    let request = PolicyRequest {
        schema_version: 1,
        request_id: Uuid::new_v4(),
        tenant_id: tenant,
        origin: Some(origin),
    };
    automatic(
        &post(core, AUTOMATIC_POLICY, &request, deadline).await?,
        &request,
        deadline,
    )
}
/// Resolves the exact target password rules before policy checking/hashing.
pub async fn password_policy(core: &HttpCore, tenant: Uuid, deadline: Instant) -> Result<PasswordPolicy, Error> {
    let deadline = deadline.min(Instant::now() + MAX_OBSERVATION_TTL);
    let request = PolicyRequest {
        schema_version: 2,
        request_id: Uuid::new_v4(),
        tenant_id: tenant,
        origin: None,
    };
    password(
        &post(core, PASSWORD_POLICY, &request, deadline).await?,
        &request,
        deadline,
    )
}

/// Reads the authoritative immutable Core creation receipt outside every target lock.
pub async fn creation_receipt(
    core: &HttpCore,
    tenant: Uuid,
    user: Uuid,
    operation: Uuid,
    deadline: Instant,
) -> Result<CreationReceipt, Error> {
    let deadline = deadline.min(Instant::now() + MAX_OBSERVATION_TTL);
    if tenant.is_nil() || user.is_nil() || operation.is_nil() {
        return Err(Error::Unavailable);
    }
    let request = CreationRequest {
        schema_version: 1,
        request_id: Uuid::new_v4(),
        tenant_id: tenant,
        user_id: user,
        operation_id: operation,
    };
    creation(
        &post(core, CREATION_RECEIPTS, &request, deadline).await?,
        &request,
        deadline,
    )
}

/// Kn-dev spec p9/07 R22: reads core's org node invitation `operation` of `tenant`, the receipt of
/// a `NODE_INVITATION` trigger, outside every target lock.
pub async fn node_invitation(
    core: &HttpCore,
    tenant: Uuid,
    operation: Uuid,
    deadline: Instant,
) -> Result<CreationReceipt, Error> {
    let deadline = deadline.min(Instant::now() + MAX_OBSERVATION_TTL);
    if tenant.is_nil() || operation.is_nil() {
        return Err(Error::Unavailable);
    }
    let path = NODE_INVITATIONS
        .replace("{tenantId}", &tenant.to_string())
        .replace("{id}", &operation.to_string());
    invitation(&get(core, &path, deadline).await?, tenant, operation, deadline)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) fn route_test_admission() -> AdmissionRequest {
    tests::request()
}

#[cfg(test)]
pub(crate) mod testing;
