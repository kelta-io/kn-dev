//! Typed, synthetic-only source identity projection (p7/01, p1/06, p5/04, p2/01).
//! The plan remains private and has no target writer. Only aggregate counts leave verify.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use kn_config::Secret;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::artifact::Record;
use crate::report::Blocker;

const SHAPE: &str = "IDENTITY_PROJECTION_UNSUPPORTED";
const REFERENCE: &str = "IDENTITY_REFERENCE_UNRESOLVED";
const VERIFIER: &str = "PASSWORD_VERIFIER_UNSUPPORTED";
const CLOCK: &str = "PASSWORD_CLOCK_UNRESOLVED";
const DEFAULT_PASSWORD: &str = "$2a$10$zAQaSHX1XSR1bwUL3pz9EOzecplsxInVizZc9HwLf7xPluSiE1EP6";

type ProtectedText = Secret<Zeroizing<String>>;
type ProtectedDigest = Secret<Zeroizing<[u8; 32]>>;

#[derive(Default)]
pub(crate) struct Projection {
    tenant: Option<Uuid>,
    policy: crate::password_policy_mapper::Projection,
    /// For a configured target (kn-dev spec p7/03 R15): the target profile of each source
    /// profile the mapping binds, by name. The target keeps its own profiles and password policy.
    bindings: Option<BTreeMap<String, Uuid>>,
    profiles: BTreeMap<String, RawRow>,
    grants: Vec<RawRow>,
    unsupported_authorization: bool,
    receipts: BTreeMap<Uuid, [u8; 32]>,
    users: BTreeMap<String, RawRow>,
    credentials: Vec<RawRow>,
    histories: Vec<RawRow>,
    pats: Vec<RawRow>,
}

struct RawRow {
    id: Uuid,
    data: Secret<RawData>,
}

struct RawData(Value);

impl Drop for RawData {
    fn drop(&mut self) {
        for field in ["password_hash", "token_hash"] {
            if let Some(Value::String(value)) = self.0.get_mut(field) {
                value.zeroize();
            }
        }
    }
}

// The full typed projection is kept available for a future reviewed target adapter. These
// records deliberately have no Serialize or Debug implementations.
#[allow(dead_code)]
struct Profile {
    artifact_id: Uuid,
    name: String,
    seed: bool,
    description: Option<String>,
}

#[allow(dead_code)]
struct Grant {
    id: Uuid,
    profile: Uuid,
    name: String,
    held: bool,
}

#[allow(dead_code)]
struct User {
    id: Uuid,
    email: String,
    username: Option<String>,
    user_type: String,
    status: String,
    profile: Option<Uuid>,
    manager: Option<Uuid>,
    first_name: Option<String>,
    last_name: Option<String>,
    locale: Option<String>,
    timezone: Option<String>,
    last_login_at: Option<Timestamp>,
    login_count: Option<i64>,
    created_at: Timestamp,
    updated_at: Timestamp,
    created_by: Option<Uuid>,
    updated_by: Option<Uuid>,
}

#[allow(dead_code)]
struct Password {
    id: Uuid,
    user: Uuid,
    hash: ProtectedText,
    password_set_at: Timestamp,
    force_change: bool,
    failed_attempts: i64,
    locked_until: Option<Timestamp>,
    created_at: Timestamp,
    updated_at: Timestamp,
}

#[allow(dead_code)]
struct History {
    id: Uuid,
    user: Uuid,
    hash: ProtectedText,
    replaced_at: Timestamp,
}

#[allow(dead_code)]
struct Pat {
    id: Uuid,
    user: Uuid,
    name: String,
    prefix: String,
    digest: ProtectedDigest,
    created_at: Timestamp,
    expires_at: Timestamp,
    last_used_at: Option<Timestamp>,
    revoked_at: Option<Timestamp>,
}

#[allow(dead_code)]
pub(crate) struct IdentityPlan {
    tenant: Uuid,
    policy: Option<crate::password_policy_mapper::Policy>,
    bound: BTreeSet<Uuid>,
    pub(crate) profile_use: Vec<ProfileUse>,
    profiles: Vec<Profile>,
    grants: Vec<Grant>,
    receipts: BTreeMap<Uuid, [u8; 32]>,
    users: Vec<User>,
    credentials: Vec<Password>,
    histories: Vec<History>,
    pats: Vec<Pat>,
    // Receipt identities for malformed, already revoked/expired PATs explicitly skipped by R12.
    skipped_invalid_pats: Vec<Uuid>,
}

/// How many users a source profile gives to a target profile, for approval (kn-dev spec p7/03
/// R16). The source profile is named by a digest.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProfileUse {
    source_profile: String,
    target_profile: Option<Uuid>,
    users: u64,
}

/// A sanitized count of rows successfully projected, not evidence of target authentication or
/// authorization. No source identifiers, names, hashes, credential timestamps or refs.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Evidence {
    profiles: usize,
    system_grants: usize,
    skipped_system_grants: usize,
    users: usize,
    password_credentials: usize,
    password_histories: usize,
    password_policy_rows: usize,
    password_policy_settings: usize,
    password_policy_min_length_strengthened: bool,
    personal_access_tokens: usize,
    skipped_invalid_personal_access_tokens: usize,
}

impl IdentityPlan {
    pub(crate) fn evidence(&self) -> Evidence {
        Evidence {
            profiles: self.profiles.len(),
            system_grants: self.grants.iter().filter(|grant| grant.held).count(),
            skipped_system_grants: self.grants.iter().filter(|grant| !grant.held).count(),
            users: self.users.len(),
            password_credentials: self.credentials.len(),
            password_histories: self.histories.len(),
            password_policy_rows: self
                .policy
                .as_ref()
                .map_or(0, crate::password_policy_mapper::Policy::rows),
            password_policy_settings: 9,
            password_policy_min_length_strengthened: self
                .policy
                .as_ref()
                .is_some_and(crate::password_policy_mapper::Policy::strengthened),
            personal_access_tokens: self.pats.len(),
            skipped_invalid_personal_access_tokens: self.skipped_invalid_pats.len(),
        }
    }
}

fn string<'a>(row: &'a Value, field: &str) -> Result<&'a str, Blocker> {
    row.get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| Blocker::new(SHAPE))
}

fn optional_string<'a>(row: &'a Value, field: &str) -> Result<Option<&'a str>, Blocker> {
    match row.get(field) {
        Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        _ => Err(Blocker::new(SHAPE)),
    }
}

fn text(row: &Value, field: &str) -> Result<Option<String>, Blocker> {
    Ok(optional_string(row, field)?.map(str::to_owned))
}

fn boolean(row: &Value, field: &str, nullable: bool) -> Result<bool, Blocker> {
    match row.get(field) {
        Some(Value::Bool(value)) => Ok(*value),
        Some(Value::Null) if nullable => Ok(false),
        _ => Err(Blocker::new(SHAPE)),
    }
}

fn integer(row: &Value, field: &str, nullable: bool) -> Result<Option<i64>, Blocker> {
    match row.get(field) {
        Some(Value::Null) if nullable => Ok(None),
        Some(value) => value
            .as_i64()
            .filter(|value| (0..=i64::from(i32::MAX)).contains(value))
            .map(Some)
            .ok_or_else(|| Blocker::new(SHAPE)),
        _ => Err(Blocker::new(SHAPE)),
    }
}

fn timestamp(value: &str) -> Result<Timestamp, Blocker> {
    value.parse::<Timestamp>().map_err(|_| Blocker::new(SHAPE))
}

fn required_time(row: &Value, field: &str) -> Result<Timestamp, Blocker> {
    timestamp(string(row, field)?)
}

fn optional_time(row: &Value, field: &str) -> Result<Option<Timestamp>, Blocker> {
    optional_string(row, field)?.map(timestamp).transpose()
}

fn reference(rows: &BTreeMap<String, RawRow>, value: &str) -> Result<Uuid, Blocker> {
    rows.get(value).map(|row| row.id).ok_or_else(|| Blocker::new(REFERENCE))
}

fn optional_reference(
    rows: &BTreeMap<String, RawRow>,
    data: &Value,
    field: &str,
    actor: bool,
) -> Result<Option<Uuid>, Blocker> {
    match optional_string(data, field)? {
        None => Ok(None),
        Some("system") if actor => Ok(None),
        Some(source) => reference(rows, source).map(Some),
    }
}

fn login_email(value: &str) -> Result<String, Blocker> {
    let normalized = value.trim().to_lowercase();
    // p1/06 permits existing source emails without @ until they are next written.
    if normalized.is_empty() || normalized.chars().any(char::is_control) {
        return Err(Blocker::new(SHAPE));
    }
    Ok(normalized)
}

fn login_username(value: Option<&str>) -> Result<Option<String>, Blocker> {
    let Some(name) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if !name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"._@+-".contains(&byte))
    {
        return Err(Blocker::new("IDENTITY_USERNAME_UNSUPPORTED"));
    }
    Ok(Some(name.to_owned()))
}

fn register_login(logins: &mut BTreeMap<String, Uuid>, name: String, owner: Uuid) -> Result<(), Blocker> {
    if logins.insert(name, owner).is_some_and(|existing| existing != owner) {
        return Err(Blocker::new("IDENTITY_LOGIN_COLLISION"));
    }
    Ok(())
}

fn verifier(value: &str) -> Result<ProtectedText, Blocker> {
    if value.starts_with("{argon2}") {
        return Err(Blocker::new("PASSWORD_ARGON2_REVIEW_REQUIRED"));
    }
    let bcrypt = value.strip_prefix("{bcrypt}").unwrap_or(value);
    if bcrypt == DEFAULT_PASSWORD {
        return Err(Blocker::new("PASSWORD_DEFAULT_VERIFIER"));
    }
    // The legacy verifier's accepted versions and reviewed cost range, plus the actual
    // bcrypt parser used by KN. Argon2 input remains blocked until its bounds are reviewed.
    if bcrypt.len() != 60 || !matches!(bcrypt.get(..4), Some("$2a$" | "$2b$" | "$2y$")) {
        return Err(Blocker::new(VERIFIER));
    }
    let parts = bcrypt
        .parse::<bcrypt::HashParts>()
        .map_err(|_| Blocker::new(VERIFIER))?;
    if !(4..=14).contains(&parts.get_cost()) {
        return Err(Blocker::new(VERIFIER));
    }
    Ok(Secret::new(Zeroizing::new(value.to_owned())))
}

fn digest(value: &str) -> Result<ProtectedDigest, Blocker> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Blocker::new("PAT_HASH_UNSUPPORTED"));
    }
    let mut bytes = Zeroizing::new([0u8; 32]);
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16)
            .map_err(|_| Blocker::new("PAT_HASH_UNSUPPORTED"))?;
    }
    Ok(Secret::new(bytes))
}

fn pat_prefix(value: &str) -> bool {
    value
        .strip_prefix("klt_")
        .is_some_and(|tail| tail.len() == 4 && tail.bytes().all(|byte| byte.is_ascii_alphanumeric()))
}

const SEED_PROFILES: &[&str] = &[
    "System Administrator",
    "Standard User",
    "Read Only",
    "Marketing User",
    "Contract Manager",
    "Solution Manager",
    "Minimum Access",
    "Portal User",
];

/// Target profiles by the artifact id of their source profile, and the report's lines.
type BoundProfiles = (BTreeMap<Uuid, Uuid>, Vec<ProfileUse>);

impl Projection {
    /// The projection for a configured target, whose profiles `bindings` name.
    #[cfg(feature = "configured-target")]
    pub(crate) fn configured(bindings: BTreeMap<String, Uuid>) -> Self {
        Self {
            bindings: Some(bindings),
            ..Self::default()
        }
    }

    /// The target profile of every source profile, and who holds which. A source profile with
    /// users and no binding is refused.
    fn bind_profiles(&self, bindings: &BTreeMap<String, Uuid>) -> Result<BoundProfiles, Blocker> {
        let mut held = BTreeMap::<Uuid, u64>::new();
        for user in self.users.values() {
            if let Some(profile) = optional_reference(&self.profiles, &user.data.expose().0, "profile_id", false)? {
                *held.entry(profile).or_default() += 1;
            }
        }
        let mut bound = BTreeMap::new();
        let mut uses = Vec::new();
        for (legacy, row) in &self.profiles {
            let target = bindings.get(string(&row.data.expose().0, "name")?).copied();
            let users = held.get(&row.id).copied().unwrap_or_default();
            if users > 0 && target.is_none() {
                return Err(Blocker::new("PROFILE_UNBOUND"));
            }
            uses.push(ProfileUse {
                source_profile: Sha256::digest(legacy)
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect(),
                target_profile: target,
                users,
            });
            bound.extend(target.map(|target| (row.id, target)));
        }
        Ok((bound, uses))
    }

    pub(crate) fn accept(&mut self, record: &Record) -> Result<(), Blocker> {
        if self.bindings.is_none() {
            self.policy.accept(record)?;
        }
        if record.dataset == "public.tenant" {
            if self.tenant.replace(record.target_id).is_some() {
                return Err(Blocker::new(SHAPE));
            }
            return Ok(());
        }
        if matches!(
            record.dataset.as_str(),
            "public.profile_object_permission"
                | "public.profile_field_permission"
                | "public.profile_custom_rules"
                | "public.group_membership"
                | "public.user_group"
                | "public.record_share"
                | "public.delegated_admin_scope"
        ) {
            self.unsupported_authorization = true;
            return Ok(());
        }
        if !matches!(
            record.dataset.as_str(),
            "public.profile"
                | "public.profile_system_permission"
                | "public.platform_user"
                | "public.user_credential"
                | "public.password_history"
                | "public.user_api_token"
        ) {
            return Ok(());
        }
        let mut digest = Sha256::new();
        for part in [record.dataset.as_bytes(), record.legacy_id.as_bytes()] {
            digest.update((part.len() as u64).to_be_bytes());
            digest.update(part);
        }
        if self
            .receipts
            .insert(record.target_id, digest.finalize().into())
            .is_some()
        {
            return Err(Blocker::new(SHAPE));
        }
        let row = RawRow {
            id: record.target_id,
            data: Secret::new(RawData(
                serde_json::from_str(&record.row_json).map_err(|_| Blocker::new(SHAPE))?,
            )),
        };
        match record.dataset.as_str() {
            "public.profile" => {
                if self.profiles.insert(record.legacy_id.clone(), row).is_some() {
                    return Err(Blocker::new(SHAPE));
                }
            }
            "public.profile_system_permission" => self.grants.push(row),
            "public.platform_user" => {
                if self.users.insert(record.legacy_id.clone(), row).is_some() {
                    return Err(Blocker::new(SHAPE));
                }
            }
            "public.user_credential" => self.credentials.push(row),
            "public.password_history" => self.histories.push(row),
            "public.user_api_token" => self.pats.push(row),
            _ => return Err(Blocker::new(SHAPE)),
        }
        Ok(())
    }

    pub(crate) fn finish(self, snapshot_time: &str) -> Result<IdentityPlan, Blocker> {
        if self.unsupported_authorization {
            return Err(Blocker::new("IDENTITY_AUTHORIZATION_UNSUPPORTED"));
        }
        let tenant = self.tenant.ok_or_else(|| Blocker::new(SHAPE))?;
        let snapshot = timestamp(snapshot_time)?;
        let configured = self.bindings.is_some();
        let (bound, profile_use) = match &self.bindings {
            Some(bindings) => self.bind_profiles(bindings)?,
            None => Default::default(),
        };
        // An author who is not an imported user becomes null (kn-dev spec p7/03 R11).
        let author = |data: &Value, field: &str| {
            optional_reference(&self.users, data, field, true).or_else(|blocker| match configured {
                true => optional_string(data, field).map(|_| None),
                false => Err(blocker),
            })
        };
        let mut profiles = Vec::new();
        let mut names = BTreeSet::new();
        for row in self.profiles.values().filter(|_| !configured) {
            let data = &row.data.expose().0;
            let name = string(data, "name")?.to_owned();
            let system = boolean(data, "is_system", false)?;
            let seed = SEED_PROFILES.contains(&name.as_str());
            if name.trim().is_empty() || !names.insert(name.clone()) || (system != seed) {
                return Err(Blocker::new("IDENTITY_PROFILE_UNSUPPORTED"));
            }
            // Seed references are provisional: the future package/profile mapper must resolve
            // actual target seed IDs and compare grants before assigning any user.
            profiles.push(Profile {
                artifact_id: row.id,
                name,
                seed,
                description: data.get("description").and_then(Value::as_str).map(str::to_owned),
            });
        }

        let mut grants = Vec::new();
        let mut grant_keys = BTreeSet::new();
        for row in self.grants {
            let data = &row.data.expose().0;
            let profile = reference(&self.profiles, string(data, "profile_id")?)?;
            let name = string(data, "permission_name")?.to_owned();
            if !grant_keys.insert((profile, name.clone())) {
                return Err(Blocker::new("IDENTITY_GRANT_COLLISION"));
            }
            let held = boolean(data, "granted", false)? && name != "MANAGE_TENANTS";
            // API_ACCESS is the narrow supported system permission; it grants no record
            // actions. Any other held permission needs the full authz mapper and decision matrix.
            if held && name != "API_ACCESS" {
                return Err(Blocker::new("IDENTITY_GRANT_UNSUPPORTED"));
            }
            grants.push(Grant {
                id: row.id,
                profile,
                name,
                held,
            });
        }
        let mut logins = BTreeMap::new();
        let mut users = Vec::new();
        for row in self.users.values() {
            let data = &row.data.expose().0;
            let user_type = string(data, "user_type")?;
            if !matches!(user_type, "INTERNAL" | "PORTAL") {
                return Err(Blocker::new("IDENTITY_USER_TYPE_UNSUPPORTED"));
            }
            if boolean(data, "mfa_enabled", true)? {
                return Err(Blocker::new("IDENTITY_MFA_REENROLLMENT_REQUIRED"));
            }
            let status = string(data, "status")?;
            if !matches!(status, "ACTIVE" | "INACTIVE" | "LOCKED" | "PENDING_ACTIVATION") {
                return Err(Blocker::new("IDENTITY_STATUS_UNSUPPORTED"));
            }
            if !matches!(data.get("settings"), Some(Value::Null))
                && !data
                    .get("settings")
                    .and_then(Value::as_object)
                    .is_some_and(|settings| settings.is_empty())
            {
                return Err(Blocker::new("IDENTITY_SETTINGS_UNSUPPORTED"));
            }
            let email = login_email(string(data, "email")?)?;
            let username = login_username(optional_string(data, "username")?)?;
            register_login(&mut logins, email.clone(), row.id)?;
            if let Some(name) = &username {
                register_login(&mut logins, name.to_lowercase(), row.id)?;
            }
            users.push(User {
                id: row.id,
                email,
                username,
                user_type: user_type.to_owned(),
                status: status.to_owned(),
                profile: optional_reference(&self.profiles, data, "profile_id", false)?
                    .map(|id| bound.get(&id).copied().unwrap_or(id)),
                manager: optional_reference(&self.users, data, "manager_id", false)?,
                first_name: text(data, "first_name")?,
                last_name: text(data, "last_name")?,
                locale: text(data, "locale")?,
                timezone: text(data, "timezone")?,
                last_login_at: optional_time(data, "last_login_at")?,
                login_count: integer(data, "login_count", true)?,
                created_at: required_time(data, "created_at")?,
                updated_at: required_time(data, "updated_at")?,
                created_by: author(data, "created_by")?,
                updated_by: author(data, "updated_by")?,
            });
        }

        let mut credential_owners = BTreeSet::new();
        let mut credentials = Vec::new();
        for row in self.credentials {
            let data = &row.data.expose().0;
            let user = reference(&self.users, string(data, "user_id")?)?;
            if !credential_owners.insert(user) {
                return Err(Blocker::new(SHAPE));
            }
            let hash = verifier(string(data, "password_hash")?)?;
            let created_at = required_time(data, "created_at")?;
            let password_set_at = optional_time(data, "password_changed_at")?.ok_or_else(|| Blocker::new(CLOCK))?;
            credentials.push(Password {
                id: row.id,
                user,
                hash,
                created_at,
                password_set_at,
                updated_at: optional_time(data, "updated_at")?.unwrap_or(created_at),
                force_change: boolean(data, "force_change_on_login", false)?,
                failed_attempts: integer(data, "failed_attempts", false)?.ok_or_else(|| Blocker::new(SHAPE))?,
                locked_until: optional_time(data, "locked_until")?,
            });
        }

        let mut histories = Vec::new();
        for row in self.histories {
            let data = &row.data.expose().0;
            histories.push(History {
                id: row.id,
                user: reference(&self.users, string(data, "user_id")?)?,
                hash: verifier(string(data, "password_hash")?)?,
                replaced_at: required_time(data, "created_at")?,
            });
        }

        let mut pats = Vec::<Pat>::new();
        let mut live_names = BTreeSet::new();
        let mut digests = BTreeSet::new();
        let mut skipped_invalid_pats = Vec::new();
        for row in self.pats {
            let data = &row.data.expose().0;
            let user = reference(&self.users, string(data, "user_id")?)?;
            let revoked = boolean(data, "revoked", true)?;
            let recorded_revocation = optional_time(data, "revoked_at")?;
            if !revoked && recorded_revocation.is_some() {
                return Err(Blocker::new("PAT_REVOCATION_UNSUPPORTED"));
            }
            let expires_at = required_time(data, "expires_at")?;
            let digest = match digest(string(data, "token_hash")?) {
                Ok(digest) => digest,
                Err(_) if revoked || expires_at <= snapshot => {
                    skipped_invalid_pats.push(row.id);
                    continue;
                }
                Err(blocker) => return Err(blocker),
            };
            let name = string(data, "name")?.to_owned();
            let prefix = string(data, "token_prefix")?.to_owned();
            if !pat_prefix(&prefix)
                || name.is_empty()
                || name.chars().count() > 200
                || name.chars().any(char::is_control)
            {
                return Err(Blocker::new("PAT_METADATA_UNSUPPORTED"));
            }
            // The hash is already SHA-256 of the bearer, never hash the hex text again.
            // Compare a digest of the protected bytes, so no second plain copy is retained.
            if !digests.insert(<[u8; 32]>::from(Sha256::digest(digest.expose().as_slice()))) {
                return Err(Blocker::new("PAT_DIGEST_COLLISION"));
            }
            let revoked_at = if revoked {
                Some(
                    recorded_revocation
                        .or(optional_time(data, "updated_at")?)
                        .unwrap_or(snapshot),
                )
            } else {
                if !live_names.insert((user, name.clone())) {
                    return Err(Blocker::new("PAT_NAME_COLLISION"));
                }
                None
            };
            pats.push(Pat {
                id: row.id,
                user,
                name,
                prefix,
                digest,
                revoked_at,
                created_at: required_time(data, "created_at")?,
                expires_at,
                last_used_at: optional_time(data, "last_used_at")?,
            });
        }
        Ok(IdentityPlan {
            tenant,
            policy: if configured { None } else { Some(self.policy.finish()?) },
            bound: bound.into_values().collect(),
            profile_use,
            profiles,
            grants,
            receipts: self.receipts,
            users,
            credentials,
            histories,
            pats,
            skipped_invalid_pats,
        })
    }
}

#[cfg(feature = "synthetic-target")]
impl IdentityPlan {
    pub(crate) fn target_plan(
        self,
        run: Uuid,
        manifest_digest: [u8; 32],
        identity_schema_digest: [u8; 32],
    ) -> Result<core_tenancy::migration::identity::Plan, Blocker> {
        use core_tenancy::migration::{MappedId, identity as target};

        // Built-in profile grants must be compared to package provenance and mapped to
        // their actual seed IDs before attaching a user. Do not infer grants from a name.
        if self.profiles.iter().any(|profile| profile.seed) {
            return Err(Blocker::new("IDENTITY_SEED_RECONCILIATION_REQUIRED"));
        }
        let mapped = |id| {
            self.receipts
                .get(&id)
                .copied()
                .map(|source_digest| MappedId {
                    source_digest,
                    target: id,
                })
                .ok_or_else(|| Blocker::new(REFERENCE))
        };
        let profiles = self
            .profiles
            .into_iter()
            .map(|p| {
                Ok(target::ProfilePlan {
                    identity: mapped(p.artifact_id)?,
                    name: p.name,
                    description: p.description,
                })
            })
            .collect::<Result<Vec<_>, Blocker>>()?;
        let grants = self
            .grants
            .into_iter()
            .map(|g| {
                Ok(target::GrantPlan {
                    identity: mapped(g.id)?,
                    profile: g.profile,
                    name: g.name,
                    held: g.held,
                })
            })
            .collect::<Result<Vec<_>, Blocker>>()?;
        let users = self
            .users
            .into_iter()
            .map(|u| {
                Ok(target::UserPlan {
                    identity: mapped(u.id)?,
                    email: u.email,
                    username: u.username,
                    user_type: u.user_type,
                    status: u.status,
                    profile: u.profile,
                    manager: u.manager,
                    first_name: u.first_name,
                    last_name: u.last_name,
                    locale: u.locale,
                    timezone: u.timezone,
                    last_login_at: u.last_login_at.map(|t| t.to_string()),
                    login_count: u.login_count,
                    created_at: u.created_at.to_string(),
                    updated_at: u.updated_at.to_string(),
                    created_by: u.created_by,
                    updated_by: u.updated_by,
                })
            })
            .collect::<Result<Vec<_>, Blocker>>()?;
        let passwords = self
            .credentials
            .into_iter()
            .map(|p| {
                Ok(target::PasswordPlan {
                    identity: mapped(p.id)?,
                    user: p.user,
                    hash: p.hash,
                    password_set_at: p.password_set_at.to_string(),
                    force_change: p.force_change,
                    failed_attempts: p.failed_attempts,
                    locked_until: p.locked_until.map(|t| t.to_string()),
                    created_at: p.created_at.to_string(),
                    updated_at: p.updated_at.to_string(),
                })
            })
            .collect::<Result<Vec<_>, Blocker>>()?;
        let histories = self
            .histories
            .into_iter()
            .map(|h| {
                Ok(target::HistoryPlan {
                    identity: mapped(h.id)?,
                    user: h.user,
                    hash: h.hash,
                    replaced_at: h.replaced_at.to_string(),
                })
            })
            .collect::<Result<Vec<_>, Blocker>>()?;
        let pats = self
            .pats
            .into_iter()
            .map(|p| {
                Ok(target::PatPlan {
                    identity: mapped(p.id)?,
                    user: p.user,
                    name: p.name,
                    prefix: p.prefix,
                    digest: p.digest,
                    created_at: p.created_at.to_string(),
                    expires_at: p.expires_at.to_string(),
                    last_used_at: p.last_used_at.map(|t| t.to_string()),
                    revoked_at: p.revoked_at.map(|t| t.to_string()),
                })
            })
            .collect::<Result<Vec<_>, Blocker>>()?;
        let skipped_pats = self
            .skipped_invalid_pats
            .into_iter()
            .map(mapped)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(target::Plan {
            run,
            tenant: self.tenant,
            manifest_digest,
            identity_schema_digest,
            password_policy: self
                .policy
                .map(|policy| policy.target_plan(run, self.tenant))
                .transpose()?,
            bound_profiles: self.bound,
            profiles,
            grants,
            users,
            passwords,
            histories,
            pats,
            skipped_pats,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use serde_json::json;
    use sha2::{Digest, Sha256};

    const HASH: &str = "$2b$04$wveRMxj2Uyt7FRG/g7h9/uA1IHL0ur/J1Zoq9Y5lFbtcK959lE4ka";
    const NOW: &str = "2026-07-07T03:48:45.738602+00:00";
    const SNAPSHOT: &str = "2026-07-08 03:48:45.738602+00";

    fn row(dataset: &str, id: &str, data: Value) -> Record {
        Record {
            dataset: format!("public.{dataset}"),
            legacy_id: id.into(),
            target_id: Uuid::now_v7(),
            row_json: data.to_string(),
        }
    }

    fn user(email: &str, username: Value, manager: Value) -> Value {
        json!({
            "email": email, "username": username, "manager_id": manager,
            "profile_id": "profile-a", "user_type": "INTERNAL", "status": "ACTIVE",
            "mfa_enabled": false, "settings": {}, "first_name": "Ada", "last_name": "Fixture",
            "locale": "en_US", "timezone": "UTC", "last_login_at": null, "login_count": 3,
            "created_at": NOW, "updated_at": NOW, "created_by": "system", "updated_by": null
        })
    }

    fn base() -> Projection {
        let mut projection = Projection::default();
        projection.accept(&row("tenant", "tenant-a", json!({}))).unwrap();
        projection
            .accept(&row(
                "profile",
                "profile-a",
                json!({"name":"Fixture profile","is_system":false}),
            ))
            .unwrap();
        projection
    }

    fn password(owner: &str, hash: &str, changed_at: Value) -> Value {
        json!({"user_id":owner,"password_hash":hash,"password_changed_at":changed_at,
            "created_at":NOW,"updated_at":null,"force_change_on_login":true,
            "failed_attempts":2,"locked_until":NOW})
    }

    fn pat(owner: &str, digest: &str, revoked: bool) -> Value {
        json!({"user_id":owner,"name":"Fixture PAT","token_prefix":"klt_test","token_hash":digest,
            "created_at":NOW,"expires_at":"2030-01-01T00:00:00Z","last_used_at":NOW,
            "revoked":revoked,"revoked_at":null,"updated_at":null})
    }

    fn code(result: Result<IdentityPlan, Blocker>) -> String {
        match result {
            Ok(_) => panic!("expected a sanitized blocker"),
            Err(blocker) => serde_json::to_value(blocker).unwrap()["code"]
                .as_str()
                .unwrap()
                .to_owned(),
        }
    }

    #[test]
    fn projection_resolves_forward_references_and_preserves_credential_clocks() {
        let mut projection = base();
        let a = row(
            "platform_user",
            "user-a",
            user(" Ada@Example.INVALID ", json!("Ada"), json!("user-b")),
        );
        let b = row(
            "platform_user",
            "user-b",
            user("B@example.invalid", json!("   "), json!(null)),
        );
        projection.accept(&a).unwrap();
        projection.accept(&b).unwrap();
        let credential = row("user_credential", "credential-a", password("user-a", HASH, json!(NOW)));
        projection.accept(&credential).unwrap();
        let wrapped = format!("{{bcrypt}}{HASH}");
        let history = row(
            "password_history",
            "history-a",
            json!({"user_id":"user-a","password_hash":wrapped,"created_at":NOW}),
        );
        projection.accept(&history).unwrap();
        let expected_digest = Sha256::digest(b"klt_test-only-synthetic-fixture-token");
        let digest_hex: String = expected_digest.iter().map(|byte| format!("{byte:02X}")).collect();
        let token = row("user_api_token", "pat-a", pat("user-a", &digest_hex, true));
        projection.accept(&token).unwrap();
        let plan = projection.finish(SNAPSHOT).unwrap();
        assert_eq!(plan.users[0].id, a.target_id);
        assert_eq!(plan.users[0].email, "ada@example.invalid");
        assert_eq!(plan.users[0].username.as_deref(), Some("Ada"));
        assert_eq!(plan.users[0].manager, Some(b.target_id));
        assert_eq!(plan.users[0].profile, Some(plan.profiles[0].artifact_id));
        assert_eq!(plan.users[0].created_by, None);
        assert_eq!(plan.users[1].username, None);
        let credential_plan = &plan.credentials[0];
        assert_eq!(credential_plan.id, credential.target_id);
        assert_eq!(credential_plan.user, a.target_id);
        assert_eq!(credential_plan.hash.expose().as_str(), HASH);
        assert_eq!(credential_plan.password_set_at, timestamp(NOW).unwrap());
        assert_eq!(credential_plan.updated_at, timestamp(NOW).unwrap());
        assert!(credential_plan.force_change);
        assert_eq!(credential_plan.failed_attempts, 2);
        let history_plan = &plan.histories[0];
        assert_eq!(history_plan.id, history.target_id);
        assert_eq!(history_plan.user, a.target_id);
        assert_eq!(history_plan.hash.expose().as_str(), wrapped);
        assert_eq!(history_plan.replaced_at, timestamp(NOW).unwrap());
        let pat_plan = &plan.pats[0];
        assert_eq!(pat_plan.id, token.target_id);
        assert_eq!(pat_plan.user, a.target_id);
        assert_eq!(pat_plan.digest.expose().as_slice(), expected_digest.as_slice());
        assert_eq!(pat_plan.revoked_at, Some(timestamp(SNAPSHOT).unwrap()));
        let evidence = serde_json::to_string(&plan.evidence()).unwrap();
        assert!(!evidence.contains(HASH) && !evidence.contains(&digest_hex) && !evidence.contains("ada@"));
    }

    #[test]
    fn rejects_ambiguous_logins_manager_refs_and_unsupported_identity() {
        let mut projection = base();
        projection
            .accept(&row(
                "platform_user",
                "a",
                user("Ada@example.invalid", json!("Ada"), json!(null)),
            ))
            .unwrap();
        projection
            .accept(&row(
                "platform_user",
                "b",
                user("b@example.invalid", json!("ADA@EXAMPLE.INVALID"), json!(null)),
            ))
            .unwrap();
        assert_eq!(code(projection.finish(SNAPSHOT)), "IDENTITY_LOGIN_COLLISION");

        let mut projection = base();
        projection
            .accept(&row(
                "platform_user",
                "a",
                user("a@example.invalid", json!("a"), json!("absent")),
            ))
            .unwrap();
        assert_eq!(code(projection.finish(SNAPSHOT)), REFERENCE);

        for (field, value, expected) in [
            ("user_type", json!("SERVICE"), "IDENTITY_USER_TYPE_UNSUPPORTED"),
            ("mfa_enabled", json!(true), "IDENTITY_MFA_REENROLLMENT_REQUIRED"),
            ("settings", json!({"unknown":true}), "IDENTITY_SETTINGS_UNSUPPORTED"),
            ("username", json!("bad name"), "IDENTITY_USERNAME_UNSUPPORTED"),
        ] {
            let mut projection = base();
            let mut data = user("a@example.invalid", json!("a"), json!(null));
            data[field] = value;
            projection.accept(&row("platform_user", "a", data)).unwrap();
            assert_eq!(code(projection.finish(SNAPSHOT)), expected);
        }
    }

    #[test]
    fn rejects_unsupported_passwords_clocks_and_pat_digests() {
        for (hash, clock, expected) in [
            ("{noop}fixture", json!(NOW), VERIFIER),
            (DEFAULT_PASSWORD, json!(NOW), "PASSWORD_DEFAULT_VERIFIER"),
            (HASH, json!(null), CLOCK),
            (
                "$2b$99$wveRMxj2Uyt7FRG/g7h9/uA1IHL0ur/J1Zoq9Y5lFbtcK959lE4ka",
                json!(NOW),
                VERIFIER,
            ),
        ] {
            let mut projection = base();
            projection
                .accept(&row(
                    "platform_user",
                    "a",
                    user("a@example.invalid", json!("a"), json!(null)),
                ))
                .unwrap();
            projection
                .accept(&row("user_credential", "c", password("a", hash, clock)))
                .unwrap();
            assert_eq!(code(projection.finish(SNAPSHOT)), expected);
        }
        let mut projection = base();
        projection
            .accept(&row(
                "platform_user",
                "a",
                user("a@example.invalid", json!("a"), json!(null)),
            ))
            .unwrap();
        projection
            .accept(&row("user_api_token", "p", pat("a", "bad digest", false)))
            .unwrap();
        assert_eq!(code(projection.finish(SNAPSHOT)), "PAT_HASH_UNSUPPORTED");
    }
    #[test]
    fn invalid_retired_pat_is_counted_and_valid_digest_collisions_fail_closed() {
        let mut projection = base();
        projection
            .accept(&row(
                "platform_user",
                "a",
                user("a@example.invalid", json!("a"), json!(null)),
            ))
            .unwrap();
        let revoked = row("user_api_token", "revoked", pat("a", "bad digest", true));
        projection.accept(&revoked).unwrap();
        let expired = row("user_api_token", "expired", {
            let mut data = pat("a", "bad expired digest", false);
            data["expires_at"] = json!(NOW);
            data
        });
        projection.accept(&expired).unwrap();
        let plan = projection.finish(SNAPSHOT).unwrap();
        assert!(plan.pats.is_empty());
        assert_eq!(plan.skipped_invalid_pats, [revoked.target_id, expired.target_id]);
        assert_eq!(plan.evidence().skipped_invalid_personal_access_tokens, 2);

        let mut projection = base();
        projection
            .accept(&row(
                "platform_user",
                "a",
                user("a@example.invalid", json!("a"), json!(null)),
            ))
            .unwrap();
        let digest = "ab".repeat(32);
        projection
            .accept(&row("user_api_token", "p1", pat("a", &digest, true)))
            .unwrap();
        projection
            .accept(&row("user_api_token", "p2", pat("a", &digest.to_uppercase(), false)))
            .unwrap();
        assert_eq!(code(projection.finish(SNAPSHOT)), "PAT_DIGEST_COLLISION");
    }
    #[test]
    fn exact_supported_legacy_verifier_matches_known_synthetic_password() {
        let password = "synthetic-credential-fixture";
        let hash = bcrypt::hash(password, 4).unwrap();
        let bare = verifier(&hash).unwrap();
        let prefixed_hash = format!("{{bcrypt}}{hash}");
        let prefixed = verifier(&prefixed_hash).unwrap();
        assert!(bcrypt::verify(password, bare.expose().as_str()).unwrap());
        let stored = prefixed.expose().strip_prefix("{bcrypt}").unwrap();
        assert!(bcrypt::verify(password, stored).unwrap());
        assert!(!bcrypt::verify("incorrect-fixture-password", stored).unwrap());
    }
    #[test]
    fn only_explicit_safe_system_grants_are_held_and_other_authz_blocks() {
        let mut projection = base();
        for (id, name, granted) in [
            ("grant-a", "API_ACCESS", true),
            ("grant-b", "MANAGE_TENANTS", true),
            ("grant-c", "VIEW_ALL_DATA", false),
        ] {
            projection
                .accept(&row(
                    "profile_system_permission",
                    id,
                    json!({"profile_id":"profile-a","permission_name":name,"granted":granted}),
                ))
                .unwrap();
        }
        let plan = projection.finish(SNAPSHOT).unwrap();
        assert_eq!(plan.evidence().system_grants, 1);
        assert_eq!(plan.evidence().skipped_system_grants, 2);
        assert_eq!(plan.grants.iter().find(|g| g.held).unwrap().name, "API_ACCESS");
        // Kn-dev spec p11/02 R22: today's `MANAGE_REPORTS` shares its name with Kelta Next's and means
        // something else, so it stays out as any other grant does.
        for name in ["MODIFY_ALL_DATA", "MANAGE_REPORTS"] {
            let mut projection = base();
            projection
                .accept(&row(
                    "profile_system_permission",
                    "grant",
                    json!({"profile_id":"profile-a","permission_name":name,"granted":true}),
                ))
                .unwrap();
            assert_eq!(
                code(projection.finish(SNAPSHOT)),
                "IDENTITY_GRANT_UNSUPPORTED",
                "{name}"
            );
        }
        let mut projection = base();
        projection
            .accept(&row("profile_custom_rules", "rule", json!({})))
            .unwrap();
        assert_eq!(code(projection.finish(SNAPSHOT)), "IDENTITY_AUTHORIZATION_UNSUPPORTED");
    }
}
