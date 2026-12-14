//! The email domains' walk of the job `core.domain-checks` (R9): the same per-tenant run checks
//! both collections ([`crate::domains::jobs::DomainChecks::sweep`] calls [`sweep`]), each in the
//! tenant's own `TenantTx`s (rule 4, R10). Pending checks, pending expiry, re-checks, the lapse
//! grace, lapsed re-checks and retention are p9/10's clocks (`proof::due`).

use core_outbox::Emitter;
use core_tenancy::domains::proof::{self, Due};
use jiff::Timestamp;
use kn_audit::details::OrgNodeEmailDomainExpired;
use kn_db::TenantScope;

use super::check::{self, CheckError, audit_event};
use super::store;
use crate::domains::Domains;

/// The rows one run reads per page.
const PAGE: i64 = 200;
/// The pages one run walks.
const PAGES: usize = 50;

/// One tenant's walk of its email domains: `(checked, expired)`. The caller has already skipped
/// a tenant that is not routable (p9/10 R37).
pub async fn sweep(domains: &Domains, emitter: &Emitter, scope: &TenantScope) -> Result<(u64, u64), CheckError> {
    let (mut checked, mut expired) = (0_u64, 0_u64);
    let db = domains.db().ok_or("the email domain checks need the database")?;
    let clocks = domains.clocks();
    let mut after = None;
    for _ in 0..PAGES {
        let mut tx = db
            .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:email-domains/jobs"))
            .await?;
        let rows = store::page(&mut tx, after, PAGE).await?;
        tx.commit().await?;
        let Some(last) = rows.last() else { break };
        after = Some(last.id);
        let full = i64::try_from(rows.len()).unwrap_or(0) >= PAGE;
        for row in rows {
            match proof::due(&row.clock(), Timestamp::now(), &clocks) {
                Due::Wait => {}
                Due::Expire => {
                    if expire(domains, emitter, scope, &row).await? {
                        expired += 1;
                    }
                }
                Due::Check => {
                    if check::run(domains, emitter, scope, row.id, None).await?.is_some() {
                        checked += 1;
                    }
                }
            }
        }
        if !full {
            break;
        }
    }
    Ok((checked, expired))
}

/// An old `PENDING` or `LAPSED` row goes, audited once (R9, R32).
async fn expire(
    domains: &Domains,
    emitter: &Emitter,
    scope: &TenantScope,
    row: &store::Row,
) -> Result<bool, CheckError> {
    let db = domains.db().ok_or("the email domain checks need the database")?;
    let mut tx = db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:email-domains/jobs"))
        .await?;
    let mut pending = Vec::new();
    let deleted = store::delete(&mut tx, row.id).await?;
    if deleted {
        let details = OrgNodeEmailDomainExpired {
            domain: row.domain.clone(),
            status: row.status.clone(),
        };
        pending.push(
            audit_event(
                emitter,
                &mut tx,
                "org-node-email-domain.expired",
                row.id,
                &row.domain,
                &details,
            )
            .await?,
        );
    }
    emitter.outbox().commit(tx, pending).await?;
    Ok(deleted)
}
