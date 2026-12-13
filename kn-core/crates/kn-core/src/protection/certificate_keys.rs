//! `kn-core protection` on the custom hosts' keys (kn-dev spec p9/10 R15). **Security path**
//! (the keys of `crate::certificates`).
//!
//! The ACME account keys (`acme_account`) and the certificate keys (`custom_host_key`) are
//! sealed with the vault's platform envelope, each under its own slot
//! ([`crate::certificates::store`]). They join the vault's commands as the module signing keys
//! do:
//!
//! - `status`: one `scope: vault` line per key id with `purpose: acme-account` or
//!   `custom-host-tls`, counted only when no tenant is named (the keys are the platform's).
//! - `rewrap`: every key off the current field key is opened under its slot and sealed again
//!   under it, in one labelled `PlatformTx` that locks the rows. The key itself never changes,
//!   so no certificate is reissued and kn-edge reads nothing new.
//!
//! A key that does not open is reported and kept: the next order makes a new certificate key,
//! and a new account key replaces an unreadable one only by an operator's choice. Output holds
//! row ids, key ids and counts, never a key or an envelope.

use std::io::Write;

use core_protection::{FieldKeys, KeyId};
use kn_db::Db;
use kn_service::BoxError;

use super::vault::VaultStatusLine;
use crate::certificates::store;

/// The platform transaction's label.
const TX: &str = "protection: custom-host keys";

/// `status`'s lines: the keys per vault key id and purpose.
pub async fn status_lines(db: &Db, keys: &FieldKeys) -> Result<Vec<VaultStatusLine>, BoxError> {
    let mut tx = db.begin_platform(TX).await?;
    let counts = store::kid_counts(&mut tx).await?;
    tx.commit().await?;
    Ok(counts
        .into_iter()
        .map(|(purpose, key_id, rows)| VaultStatusLine {
            scope: "vault",
            tenant_id: None,
            purpose: Some(purpose),
            known: KeyId::parse(&key_id).is_some_and(|kid| keys.knows(kid)),
            key_id,
            rows,
        })
        .collect())
}

/// `rewrap`'s custom-host keys: the keys still off the current field key afterwards.
pub async fn rewrap(db: &Db, keys: &FieldKeys, out: &mut impl Write) -> Result<i64, BoxError> {
    let current = keys.current();
    let mut remaining = 0_i64;
    let mut tx = db.begin_platform(TX).await?;
    for key in store::off_current(&mut tx, &current.0).await? {
        match key.open(keys) {
            Ok(secret) => {
                let envelope = key.seal(keys, &secret).map_err(|e| BoxError::from(e.to_string()))?;
                drop(secret);
                store::reseal(&mut tx, &key, &envelope).await?;
            }
            Err(failure) => {
                writeln!(
                    out,
                    "unreadable: {} key {} reason {}",
                    key.purpose,
                    key.id,
                    failure.reason()
                )?;
                remaining += 1;
            }
        }
    }
    tx.commit().await?;
    Ok(remaining)
}
