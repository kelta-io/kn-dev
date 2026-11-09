//! The connection (spec p3/15 C1, C4): the six local settings and the `github-token` they name,
//! read in a `TenantTx` from the rows, never from a cached view (no replica's view decides a
//! push), and the copy a push keeps and runs with alone.

use core_config_git::Connection;
use kn_db::TenantTx;
use kn_settings::Settings;
use serde_json::Value;
use uuid::Uuid;

use crate::vault::config_git::{GITHUB_TOKEN, binding};

/// `config.git.credential`: the `github-token` credential's name, or null.
pub const CREDENTIAL: &str = "config.git.credential";
/// `config.git.branch`: the base branch, empty for the repository's default branch.
pub const BRANCH: &str = "config.git.branch";
/// `config.git.path`: the tree's directory in the repository.
pub const PATH: &str = "config.git.path";
/// `config.git.environment`: the overlay label and the save branch's last part.
pub const ENVIRONMENT: &str = "config.git.environment";
/// `config.git.branch-prefix`: the save branch's prefix.
pub const BRANCH_PREFIX: &str = "config.git.branch-prefix";
/// `config.git.allow-public-repository`.
pub const ALLOW_PUBLIC: &str = "config.git.allow-public-repository";
/// The six, in that order.
pub const KEYS: [&str; 6] = [CREDENTIAL, BRANCH, PATH, ENVIRONMENT, BRANCH_PREFIX, ALLOW_PUBLIC];

/// The six values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Values {
    /// The credential's name; `None`: not connected.
    pub credential: Option<String>,
    /// The other five.
    pub connection: Connection,
}

/// The copy of C4: the credential's id, name and normalized binding, and the other five values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copy {
    /// The credential's id.
    pub credential_id: Uuid,
    /// Its name.
    pub credential_name: String,
    /// Its normalized `apiBaseUrl`.
    pub api_base_url: String,
    /// Its normalized `repository`, `owner/name`.
    pub repository: String,
    /// The other five settings.
    pub connection: Connection,
}

/// The tenant's values of the six settings, in `tx`; a key without a value has its definition's
/// default (a local setting has no tier or platform value).
pub async fn values(tx: &mut TenantTx<'_>, settings: &Settings) -> Result<Values, sqlx::Error> {
    let keys: Vec<String> = KEYS.iter().map(|key| (*key).to_owned()).collect();
    let rows: Vec<(String, Value)> = sqlx::query_as(
        "SELECT key, value FROM setting_value WHERE tenant_id = $1 AND scope = 'tenant' AND key = ANY($2)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(&keys)
    .fetch_all(tx.conn())
    .await?;
    let registry = settings.registry();
    let value = |key: &str| {
        rows.iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .or_else(|| registry.definition(key).map(|d| d.default.clone()))
            .unwrap_or(Value::Null)
    };
    let text = |key: &str| value(key).as_str().map(str::to_owned).unwrap_or_default();
    Ok(Values {
        credential: value(CREDENTIAL)
            .as_str()
            .filter(|name| !name.is_empty())
            .map(str::to_owned),
        connection: Connection {
            branch: text(BRANCH),
            path: text(PATH),
            environment: text(ENVIRONMENT),
            branch_prefix: text(BRANCH_PREFIX),
            allow_public_repository: value(ALLOW_PUBLIC).as_bool().unwrap_or(false),
        },
    })
}

/// The connection of `tx`'s tenant as a push would copy it: `None` when `config.git.credential`
/// is unset or names no `github-token` whose binding normalizes. The credential row is read
/// `FOR SHARE`, so a delete or a binding change waits for the copy's transaction.
pub async fn current(tx: &mut TenantTx<'_>, settings: &Settings) -> Result<Option<Copy>, sqlx::Error> {
    let Values { credential, connection } = values(tx, settings).await?;
    let Some(name) = credential else {
        return Ok(None);
    };
    let row: Option<(Uuid, String, String, Value)> = sqlx::query_as(
        "SELECT id, name, credential_type, properties FROM credential WHERE tenant_id = $1 AND name = $2 FOR SHARE",
    )
    .bind(tx.tenant().as_uuid())
    .bind(&name)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.and_then(|(id, name, kind, properties)| {
        let (api_base_url, repository) = binding(&properties).filter(|_| kind == GITHUB_TOKEN)?;
        Some(Copy {
            credential_id: id,
            credential_name: name,
            api_base_url,
            repository,
            connection: connection.clone(),
        })
    }))
}
