//! `kn audit …` (kn-dev spec p10/19 R37, R42): `verify` runs the offline verifier over an export
//! with no database and no network; `redact` is the tenant-scope operator command that removes a
//! user's personal members from stored audit rows through `audit_redact`, leaving every leaf and
//! block valid. **Security path.**

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use kn_audit::verify::verify_export;
use uuid::Uuid;

/// `kn audit …`.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum AuditCommand {
    /// Verify an audit export (a directory of its files, or the files): exit 0 verified, 1 failed
    /// (names the first failure), 78 unreadable. Needs nothing from the platform.
    Verify {
        /// The export's directory, or its files.
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Remove a user's personal members (login, address, user agent, target name) from a tenant's
    /// stored audit rows; every leaf and block still verifies (R41, R42).
    Redact {
        /// The tenant, by slug.
        #[arg(long)]
        tenant: String,
        /// The user whose rows (as actor or subject) are redacted.
        #[arg(long)]
        user: Uuid,
        /// The user's login, for rows that carry it as the actor's login.
        #[arg(long)]
        login: Option<String>,
    },
}

/// The files of `paths` by name: a directory contributes its files.
fn read_files(paths: &[PathBuf]) -> std::io::Result<BTreeMap<String, Vec<u8>>> {
    let mut files = BTreeMap::new();
    let mut add = |path: &Path| -> std::io::Result<()> {
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            files.insert(name.to_owned(), std::fs::read(path)?);
        }
        Ok(())
    };
    for path in paths {
        if path.is_dir() {
            for entry in std::fs::read_dir(path)? {
                let entry = entry?;
                if entry.path().is_file() {
                    add(&entry.path())?;
                }
            }
        } else {
            add(path)?;
        }
    }
    Ok(files)
}

/// `verify`: exit `0` verified, `1` failed, `78` (config error) when the bundle cannot be read.
pub fn verify(paths: &[PathBuf], out: &mut dyn std::io::Write) -> ExitCode {
    let unreadable = ExitCode::from(78);
    let Ok(mut files) = read_files(paths) else {
        let _ = writeln!(out, "the export cannot be read");
        return unreadable;
    };
    let Some(manifest) = files.remove("manifest.json") else {
        let _ = writeln!(out, "the export has no manifest.json");
        return unreadable;
    };
    match verify_export(&manifest, &files) {
        Err(e) => {
            let _ = writeln!(out, "{e}");
            unreadable
        }
        Ok(verdict) => match &verdict.first_failure {
            None => {
                let _ = writeln!(
                    out,
                    "verified: {} blocks, {} rows",
                    verdict.checked_blocks, verdict.checked_rows
                );
                ExitCode::SUCCESS
            }
            Some(failure) => {
                let _ = writeln!(
                    out,
                    "FAILED: {} in class {} at block {}{} (after {} blocks, {} rows)",
                    failure.kind.as_str(),
                    failure.class,
                    failure.block_no,
                    failure.row_id.map(|id| format!(", row {id}")).unwrap_or_default(),
                    verdict.checked_blocks,
                    verdict.checked_rows
                );
                ExitCode::FAILURE
            }
        },
    }
}

const MEMBERS: [&str; 4] = ["actorLogin", "clientIp", "userAgent", "targetName"];
const SUBJECT_ROWS: &str = "SELECT id FROM audit_event WHERE tenant_id = $1 \
     AND (user_id = $2 OR actor_id = $2 OR ($3::text IS NOT NULL AND actor_login = $3)) AND cardinality(redacted) < 4";

/// R42, and kn-dev spec p10/08 R46: redacts the rows of `user` (as actor or subject, or by `login`)
/// of `tenant_id` through `audit_redact`, in `tx`. The rows seen and the members changed.
pub async fn redact_in(
    tx: &mut kn_db::TenantTx<'_>,
    tenant_id: Uuid,
    user: Uuid,
    login: Option<&str>,
) -> Result<(usize, i64), Box<dyn std::error::Error + Send + Sync>> {
    let ids: Vec<Uuid> = sqlx::query_scalar(SUBJECT_ROWS)
        .bind(tenant_id)
        .bind(user)
        .bind(login)
        .fetch_all(tx.conn())
        .await?;
    let members: Vec<String> = MEMBERS.iter().map(|m| (*m).to_owned()).collect();
    let mut changed = 0_i64;
    for id in &ids {
        let n: i32 = sqlx::query_scalar("SELECT audit_redact($1, $2, $3)")
            .bind(tenant_id)
            .bind(id)
            .bind(&members)
            .fetch_one(tx.conn())
            .await?;
        changed += i64::from(n);
    }
    Ok((ids.len(), changed))
}

/// `redact`: the rows of `user` in `slug`'s tenant, redacted through `audit_redact`.
pub async fn redact(
    db: &kn_db::Db,
    slug: &str,
    user: Uuid,
    login: Option<&str>,
    out: &mut dyn std::io::Write,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    let mut lookup = db.begin_platform("audit-redact").await?;
    let tenant = core_tenancy::registry::read_by_slug(&mut lookup, slug).await?;
    lookup.commit().await?;
    let Some(tenant) = tenant else {
        writeln!(out, "no tenant {slug:?}")?;
        return Ok(false);
    };
    let scope = tenant.scope();
    let tenant_id = scope.id().as_uuid();
    let mut tx = db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn:audit-redact"))
        .await?;
    let (rows, changed) = redact_in(&mut tx, tenant_id, user, login).await?;
    let members: Vec<String> = MEMBERS.iter().map(|m| (*m).to_owned()).collect();
    // R42: the redaction is audited (member names and a count, never a value), in the same
    // transaction, so a redaction without its entry cannot commit.
    let queue = crate::audit::queue(crate::audit::outbox());
    let event = kn_audit::AuditEvent::builder("audit-row.redacted")
        .actor(kn_audit::Actor::operator())
        .details(&kn_audit::details::AuditRowRedacted {
            rows: u64::try_from(changed).unwrap_or(0),
            members: members.clone(),
        })
        .build()?;
    let pending = kn_audit::enqueue(&queue, &mut tx, event).await?;
    queue.outbox().commit(tx, vec![pending]).await?;
    super::metrics::redacted(u64::try_from(changed).unwrap_or(0));
    writeln!(
        out,
        "redacted {changed} of {rows} audit rows of user {user} in tenant {slug}"
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R37: an unreadable bundle exits 78 and names why; a bundle that is not an export is 78 too.
    #[test]
    fn audit_verify_command_exit_codes() {
        let dir = std::env::temp_dir().join(format!("kn-audit-verify-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut out = Vec::new();
        assert_eq!(verify(std::slice::from_ref(&dir), &mut out), ExitCode::from(78));
        assert!(String::from_utf8_lossy(&out).contains("no manifest.json"));
        std::fs::write(dir.join("manifest.json"), b"not json").unwrap();
        out.clear();
        assert_eq!(verify(std::slice::from_ref(&dir), &mut out), ExitCode::from(78));
        assert!(String::from_utf8_lossy(&out).contains("unreadable"));
        assert_eq!(verify(&[dir.join("absent")], &mut out), ExitCode::from(78));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
