use std::collections::BTreeMap;

use serde::Deserialize;
use sqlx::{Postgres, Row, Transaction};

use crate::report::Blocker;

const HISTORY: &str = include_str!("../../contracts/target-history-phase9.json");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Release {
    pub(crate) platform_commit: String,
    pub(crate) distribution_sha256: String,
    repositories: BTreeMap<String, Vec<Migration>>,
}

#[derive(Deserialize, PartialEq, Eq)]
struct Migration {
    version: i64,
    description: String,
    checksum: String,
    success: bool,
}

impl Release {
    pub(crate) fn load() -> Result<Self, Blocker> {
        serde_json::from_str(HISTORY).map_err(|_| Blocker::new("TARGET_INVALID"))
    }

    pub(super) async fn verify(&self, tx: &mut Transaction<'_, Postgres>) -> Result<(), Blocker> {
        let code = "TARGET_INVALID";
        for (repo, expected) in &self.repositories {
            // These SQL strings are deliberately static. The manifest cannot select an arbitrary
            // database table and an unknown future repository is a blocked target contract.
            let sql = match repo.as_str() {
                "core" => {
                    "SELECT version,description,encode(checksum,'hex') AS checksum,success FROM public._kn_migrations_core ORDER BY version"
                }
                "identity" => {
                    "SELECT version,description,encode(checksum,'hex') AS checksum,success FROM public._kn_migrations_identity ORDER BY version"
                }
                "files" => {
                    "SELECT version,description,encode(checksum,'hex') AS checksum,success FROM public._kn_migrations_files ORDER BY version"
                }
                "notify" => {
                    "SELECT version,description,encode(checksum,'hex') AS checksum,success FROM public._kn_migrations_notify ORDER BY version"
                }
                _ => return Err(Blocker::new(code)),
            };
            let rows = sqlx::query(sql)
                .fetch_all(&mut **tx)
                .await
                .map_err(|_| Blocker::new(code))?;
            let mut installed = Vec::with_capacity(rows.len());
            for row in rows {
                installed.push(Migration {
                    version: row.try_get("version").map_err(|_| Blocker::new(code))?,
                    description: row.try_get("description").map_err(|_| Blocker::new(code))?,
                    checksum: row.try_get("checksum").map_err(|_| Blocker::new(code))?,
                    success: row.try_get("success").map_err(|_| Blocker::new(code))?,
                });
            }
            if installed != *expected {
                return Err(Blocker::new(code));
            }
        }
        Ok(())
    }
}
