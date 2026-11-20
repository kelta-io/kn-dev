//! Sandboxes (kn-dev spec p6/03 → Isolation): the parent's `sandbox` rows as the sandbox routes
//! and runs read them, and the typed capabilities that let a step act on a sandbox tenant.
//!
//! Every read here runs in the parent's `TenantTx`: the `sandbox` table is the parent's. Only this
//! module constructs a [`SandboxRequest`] (the one input of
//! [`crate::Provisioner::provision_sandbox`]) and a [`SandboxTarget`] (what the limits and
//! lifecycle writers and the owner evidence take), each from a row read in that transaction, so no
//! HTTP body and no other tenant's id reaches them. There is no "run as platform" helper: each step
//! still opens its own transaction (CLAUDE.md rule 4).

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use kn_db::{DbError, PlatformTx, TableTenancy, TenantId, TenantTx};
use serde_json::Value;
use uuid::Uuid;

use crate::{Tenant, TenantRegistry};

/// The label of the provisioning `PlatformTx` of a sandbox.
pub const SANDBOX_PROVISION_TX: &str = "sandbox-provision";

/// The label of the `PlatformTx` that reads the flagged setting definitions.
pub const SANDBOX_INHERIT_TX: &str = "sandbox-inherit";

/// The `sandboxes` collection (the parent's rows).
pub const SANDBOXES: &str = "sandboxes";

/// The slug separator of a sandbox's slug (C3, C20).
pub use crate::provision::SANDBOX_SEPARATOR;

/// The status of a sandbox row (→ Lifecycle).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SandboxStatus {
    /// Created; the provision run has not finished.
    Provisioning,
    /// Provisioned, and its last copy committed.
    Active,
    /// The last create step or copy did not commit.
    Failed,
    /// Archived; the archive run has not finished.
    Archiving,
    /// Archived: the sandbox tenant is decommissioned (terminal).
    Archived,
}

impl SandboxStatus {
    /// The stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Provisioning => "PROVISIONING",
            Self::Active => "ACTIVE",
            Self::Failed => "FAILED",
            Self::Archiving => "ARCHIVING",
            Self::Archived => "ARCHIVED",
        }
    }

    /// A stored value, or `None`.
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "PROVISIONING" => Self::Provisioning,
            "ACTIVE" => Self::Active,
            "FAILED" => Self::Failed,
            "ARCHIVING" => Self::Archiving,
            "ARCHIVED" => Self::Archived,
            _ => return None,
        })
    }
}

/// A run's token (B5): 256 random bits, base64url. Server-only: no `Serialize`, and `Debug`
/// never prints it (rule 5).
#[derive(Clone, PartialEq, Eq)]
pub struct RunToken(String);

impl RunToken {
    /// A new token.
    pub fn generate() -> Result<Self, getrandom::Error> {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes)?;
        Ok(Self(URL_SAFE_NO_PAD.encode(bytes)))
    }

    /// A token a run's parameters carry.
    pub fn from_parameter(value: &str) -> Self {
        Self(value.to_owned())
    }

    /// The value, for the row write and the run's parameters only.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for RunToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RunToken(…)")
    }
}

/// A sandbox row, without its server-only fields.
#[derive(Clone, Debug, PartialEq)]
pub struct SandboxRow {
    /// The row id.
    pub id: Uuid,
    /// The slug suffix.
    pub name: String,
    /// The free text.
    pub description: Option<String>,
    /// `<parent slug>--<name>`.
    pub slug: String,
    /// The sandbox tenant.
    pub sandbox_tenant_id: TenantId,
    /// Whether the create copies the parent's tree (C9).
    pub copy_config: bool,
    /// The status.
    pub status: SandboxStatus,
    /// The last failed step.
    pub failure: Option<Value>,
    /// The owner's parent user.
    pub requested_by: Uuid,
    /// The owner's sandbox user, once provisioning committed.
    pub admin_user_id: Option<Uuid>,
    /// The sandbox's `config-applies` id of the last committed copy.
    pub last_apply_id: Option<Uuid>,
}

/// The columns of a [`SandboxRow`], in [`Raw`]'s order.
macro_rules! columns {
    () => {
        "id, name, description, slug, sandbox_tenant_id, copy_config, status, failure, requested_by_id, \
         admin_user_id, last_apply_id"
    };
}

type Raw = (
    Uuid,
    String,
    Option<String>,
    String,
    String,
    bool,
    String,
    Option<Value>,
    Uuid,
    Option<String>,
    Option<String>,
);

fn row_of(raw: Raw) -> Result<SandboxRow, DbError> {
    let broken = |what: &str| DbError::from(sqlx::Error::Decode(format!("sandbox row {}: {what}", raw.0).into()));
    let sandbox_tenant_id = Uuid::parse_str(&raw.4).map_err(|_| broken("sandbox_tenant_id"))?;
    let status = SandboxStatus::parse(&raw.6).ok_or_else(|| broken("status"))?;
    let uuid = |value: &Option<String>, what: &str| match value {
        None => Ok(None),
        Some(text) => Uuid::parse_str(text).map(Some).map_err(|_| broken(what)),
    };
    Ok(SandboxRow {
        id: raw.0,
        name: raw.1.clone(),
        description: raw.2.clone(),
        slug: raw.3.clone(),
        sandbox_tenant_id: TenantId::from_uuid(sandbox_tenant_id)?,
        copy_config: raw.5,
        status,
        failure: raw.7.clone(),
        requested_by: raw.8,
        admin_user_id: uuid(&raw.9, "admin_user_id")?,
        last_apply_id: uuid(&raw.10, "last_apply_id")?,
    })
}

/// One row of the transaction's tenant, locked `FOR UPDATE` when `lock`.
pub async fn read(tx: &mut TenantTx<'_>, id: Uuid, lock: bool) -> Result<Option<SandboxRow>, DbError> {
    let sql = if lock {
        concat!(
            "SELECT ",
            columns!(),
            " FROM sandbox WHERE tenant_id = $1 AND id = $2 FOR UPDATE"
        )
    } else {
        concat!("SELECT ", columns!(), " FROM sandbox WHERE tenant_id = $1 AND id = $2")
    };
    let raw: Option<Raw> = sqlx::query_as(sql)
        .bind(tx.tenant_predicate(TableTenancy::Tenant).value())
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    raw.map(row_of).transpose()
}

/// The row of the transaction's tenant with this name, any status (R7).
pub async fn by_name(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<SandboxRow>, DbError> {
    let sql = concat!(
        "SELECT ",
        columns!(),
        " FROM sandbox WHERE tenant_id = $1 AND name = $2"
    );
    let raw: Option<Raw> = sqlx::query_as(sql)
        .bind(tx.tenant_predicate(TableTenancy::Tenant).value())
        .bind(name)
        .fetch_optional(tx.conn())
        .await?;
    raw.map(row_of).transpose()
}

/// The row a run may act on (B5, C15): in `status`, holding `token`, locked `FOR UPDATE`.
/// `None` for any other row: the run does nothing.
pub async fn read_run(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    status: SandboxStatus,
    token: &RunToken,
) -> Result<Option<SandboxRow>, DbError> {
    let sql = concat!(
        "SELECT ",
        columns!(),
        " FROM sandbox WHERE tenant_id = $1 AND id = $2 AND status = $3 AND run_token IS NOT NULL \
         AND run_token = $4 FOR UPDATE"
    );
    let raw: Option<Raw> = sqlx::query_as(sql)
        .bind(tx.tenant_predicate(TableTenancy::Tenant).value())
        .bind(id)
        .bind(status.as_str())
        .bind(token.expose())
        .fetch_optional(tx.conn())
        .await?;
    raw.map(row_of).transpose()
}

/// The create's verified initiator (spec p2/17), server-only.
pub async fn initiator(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Value>, DbError> {
    let value: Option<Option<Value>> =
        sqlx::query_scalar("SELECT initiator FROM sandbox WHERE tenant_id = $1 AND id = $2")
            .bind(tx.tenant_predicate(TableTenancy::Tenant).value())
            .bind(id)
            .fetch_optional(tx.conn())
            .await?;
    Ok(value.flatten())
}

/// The keys of every setting definition flagged `sandboxInherit` (C4), read in a `PlatformTx`
/// labelled [`SANDBOX_INHERIT_TX`]: `setting_definition` is a platform table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InheritKeys(BTreeSet<String>);

impl InheritKeys {
    /// Reads the flagged keys.
    pub async fn read(tx: &mut PlatformTx<'_>) -> Result<Self, DbError> {
        let keys: Vec<String> =
            sqlx::query_scalar("SELECT key FROM setting_definition WHERE sandbox_inherit ORDER BY key")
                .fetch_all(tx.conn())
                .await?;
        Ok(Self(keys.into_iter().collect()))
    }

    /// The keys.
    pub fn keys(&self) -> &BTreeSet<String> {
        &self.0
    }
}

/// The parent's tier and its tenant-scope values of the flagged definitions (C4, R8), read in
/// the parent's `TenantTx`.
#[derive(Clone, Debug, PartialEq)]
pub struct Inherited {
    edition: String,
    values: Vec<(String, Value)>,
}

impl Inherited {
    /// Reads them in the parent's transaction.
    pub async fn read(tx: &mut TenantTx<'_>, keys: &InheritKeys) -> Result<Self, DbError> {
        let edition: String = sqlx::query_scalar("SELECT edition FROM tenant WHERE id = $1")
            .bind(tx.tenant_predicate(TableTenancy::SelfScoped).value())
            .fetch_one(tx.conn())
            .await?;
        let wanted: Vec<String> = keys.0.iter().cloned().collect();
        let values: Vec<(String, Value)> = sqlx::query_as(
            "SELECT key, value FROM setting_value WHERE tenant_id = $1 AND scope = 'tenant' \
             AND key = ANY($2) ORDER BY key",
        )
        .bind(tx.tenant_predicate(TableTenancy::Tenant).value())
        .bind(&wanted)
        .fetch_all(tx.conn())
        .await?;
        Ok(Self { edition, values })
    }

    /// The parent's tier code.
    pub fn edition(&self) -> &str {
        &self.edition
    }

    /// The flagged keys' values the parent holds, by key.
    pub fn values(&self) -> &[(String, Value)] {
        &self.values
    }
}

/// What [`crate::Provisioner::provision_sandbox`] creates (→ Isolation). Private fields; the only
/// constructor reads a committed `PROVISIONING` row holding the run's token in the parent's
/// `TenantTx`.
#[derive(Clone, Debug)]
pub struct SandboxRequest {
    row: Uuid,
    parent: TenantId,
    sandbox: TenantId,
    slug: String,
    name: String,
    edition: String,
    requested_by: Uuid,
    admin_email: String,
    admin_first_name: Option<String>,
    admin_last_name: Option<String>,
    inherited: Vec<(String, Value)>,
    initiator: Option<Value>,
}

/// Why no [`SandboxRequest`] could be read.
#[derive(Debug, PartialEq, Eq)]
pub enum RequestRefusal {
    /// No `PROVISIONING` row holds the token: the run does nothing (B5).
    NotThisRun,
    /// The parent is a sandbox (R4).
    ParentIsSandbox,
    /// The requester is not an `ACTIVE` user of the parent.
    RequesterGone,
}

impl SandboxRequest {
    /// Reads the request in the parent's `tx`: the row (`PROVISIONING`, holding `token`), the
    /// parent's name and slug, the requester's email and names, and `inherited`.
    pub async fn read(
        tx: &mut TenantTx<'_>,
        id: Uuid,
        token: &RunToken,
        inherited: &Inherited,
    ) -> Result<Result<Self, RequestRefusal>, DbError> {
        let Some(row) = read_run(tx, id, SandboxStatus::Provisioning, token).await? else {
            return Ok(Err(RequestRefusal::NotThisRun));
        };
        let (parent_name, parent_of_parent): (String, Option<Uuid>) =
            sqlx::query_as("SELECT name, parent_tenant_id FROM tenant WHERE id = $1")
                .bind(tx.tenant_predicate(TableTenancy::SelfScoped).value())
                .fetch_one(tx.conn())
                .await?;
        if parent_of_parent.is_some() {
            return Ok(Err(RequestRefusal::ParentIsSandbox));
        }
        let requester: Option<(String, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT email, first_name, last_name FROM platform_user WHERE tenant_id = $1 AND id = $2 \
             AND status = 'ACTIVE' AND user_type = 'INTERNAL'",
        )
        .bind(tx.tenant_predicate(TableTenancy::Tenant).value())
        .bind(row.requested_by)
        .fetch_optional(tx.conn())
        .await?;
        let Some((admin_email, admin_first_name, admin_last_name)) = requester else {
            return Ok(Err(RequestRefusal::RequesterGone));
        };
        let initiator = initiator(tx, id).await?;
        Ok(Ok(Self {
            row: row.id,
            parent: tx.tenant(),
            sandbox: row.sandbox_tenant_id,
            name: sandbox_tenant_name(&parent_name, &row.name),
            slug: row.slug,
            edition: inherited.edition.clone(),
            requested_by: row.requested_by,
            admin_email,
            admin_first_name,
            admin_last_name,
            inherited: inherited.values.clone(),
            initiator,
        }))
    }

    /// The parent's row.
    pub fn row(&self) -> Uuid {
        self.row
    }

    /// The parent.
    pub fn parent(&self) -> TenantId {
        self.parent
    }

    /// The sandbox tenant to create.
    pub fn sandbox(&self) -> TenantId {
        self.sandbox
    }

    /// Its slug.
    pub fn slug(&self) -> &str {
        &self.slug
    }

    /// Its display name: `<parent name> (<sandbox name>)`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Its tier: the parent's.
    pub fn edition(&self) -> &str {
        &self.edition
    }

    /// The owner's parent user.
    pub fn requested_by(&self) -> Uuid {
        self.requested_by
    }

    /// The first admin's email: the requester's.
    pub fn admin_email(&self) -> &str {
        &self.admin_email
    }

    /// The first admin's given name.
    pub fn admin_first_name(&self) -> Option<&str> {
        self.admin_first_name.as_deref()
    }

    /// The first admin's family name.
    pub fn admin_last_name(&self) -> Option<&str> {
        self.admin_last_name.as_deref()
    }

    /// The inherited tenant-scope values.
    pub fn inherited(&self) -> &[(String, Value)] {
        &self.inherited
    }

    /// The create's verified initiator (spec p2/17).
    pub fn initiator(&self) -> Option<&Value> {
        self.initiator.as_ref()
    }
}

/// The sandbox tenant's display name, within the tenant name's 200 characters.
fn sandbox_tenant_name(parent: &str, name: &str) -> String {
    let suffix = format!(" ({name})");
    let room = 200usize.saturating_sub(suffix.chars().count());
    let head: String = parent.chars().take(room).collect();
    format!("{head}{suffix}")
}

/// A sandbox tenant a step may act on (→ Isolation): read from a row of the parent's `TenantTx`
/// whose tenant's registry entry names this parent. The limits and lifecycle writers and the
/// owner evidence take one, so no code points them at a tenant that is not this parent's sandbox.
#[derive(Clone, Debug)]
pub struct SandboxTarget {
    parent: TenantId,
    row: SandboxRow,
    sandbox: Arc<Tenant>,
}

impl SandboxTarget {
    /// The target of `row`, read in the parent's `tx`; `None` while the registry has no sandbox
    /// tenant naming this parent (not provisioned yet).
    pub fn of(tx: &TenantTx<'_>, registry: &TenantRegistry, row: &SandboxRow) -> Option<Self> {
        let sandbox = registry.get(row.sandbox_tenant_id)?;
        (sandbox.parent_tenant_id() == Some(tx.tenant())).then(|| Self {
            parent: tx.tenant(),
            row: row.clone(),
            sandbox,
        })
    }

    /// The parent.
    pub fn parent(&self) -> TenantId {
        self.parent
    }

    /// The sandbox tenant, as the registry read it.
    pub fn tenant(&self) -> &Arc<Tenant> {
        &self.sandbox
    }

    /// The parent's row.
    pub fn row(&self) -> &SandboxRow {
        &self.row
    }

    /// The owner, for the parent user `caller` (C6): `None` unless `caller` is the row's
    /// `requestedBy` and provisioning set `adminUserId`.
    pub fn owner(&self, caller: Uuid) -> Option<SandboxOwner> {
        let admin_user = self.row.admin_user_id?;
        (caller == self.row.requested_by).then(|| SandboxOwner {
            target: self.clone(),
            caller,
            admin_user,
        })
    }
}

/// The owner of a sandbox, proven by the parent caller's user id (C6): the input of the owner
/// evidence core-authz builds (→ Owner). Only [`SandboxTarget::owner`] makes one.
#[derive(Clone, Debug)]
pub struct SandboxOwner {
    target: SandboxTarget,
    caller: Uuid,
    admin_user: Uuid,
}

impl SandboxOwner {
    /// The sandbox target.
    pub fn target(&self) -> &SandboxTarget {
        &self.target
    }

    /// The owner's parent user: the caller.
    pub fn parent_user(&self) -> Uuid {
        self.caller
    }

    /// The owner's sandbox user (`adminUserId`).
    pub fn sandbox_user(&self) -> Uuid {
        self.admin_user
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_round_trips() {
        for status in [
            SandboxStatus::Provisioning,
            SandboxStatus::Active,
            SandboxStatus::Failed,
            SandboxStatus::Archiving,
            SandboxStatus::Archived,
        ] {
            assert_eq!(SandboxStatus::parse(status.as_str()), Some(status));
        }
        assert_eq!(SandboxStatus::parse("active"), None);
    }

    #[test]
    fn a_run_token_is_43_characters_and_never_printed() {
        let token = RunToken::generate().unwrap();
        assert_eq!(token.expose().len(), 43);
        assert!(!format!("{token:?}").contains(token.expose()));
    }

    #[test]
    fn the_tenant_name_fits() {
        assert_eq!(sandbox_tenant_name("Acme", "dev"), "Acme (dev)");
        let long = "x".repeat(300);
        let name = sandbox_tenant_name(&long, "dev");
        assert_eq!(name.chars().count(), 200);
        assert!(name.ends_with(" (dev)"));
    }
}
