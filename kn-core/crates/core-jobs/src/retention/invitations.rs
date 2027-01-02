//! `core.org-node-invitations.retention` (kn-dev spec p9/07 R23): deletes `org_node_invitation`
//! rows written longer ago than `org-tree.invitations.retention.max-age-days` (default 30). A row
//! is an invitation's id, kn-identity's delivery receipt (R22) and one count of the inviter's
//! hourly limit (R23); the window's minimum, a day, keeps every row that limit counts. No table
//! holds a foreign key to a row; the audit event `org-node-invitation.sent` names it by id. The
//! select goes through `org_node_invitation_created`.

use super::{Keys, Log, Table};

/// The type's key.
pub const KEY: &str = "core.org-node-invitations.retention";
/// The window.
pub const MAX_AGE_KEY: &str = "org-tree.invitations.retention.max-age-days";
/// Dry-run.
pub const DRY_RUN_KEY: &str = "org-tree.invitations.retention.dry-run";

/// Invitations written before the cutoff.
macro_rules! select {
    () => {
        "SELECT (extract(epoch FROM i.created_at) * 1000000)::bigint, i.id \
         FROM org_node_invitation i \
         WHERE i.tenant_id = $1 \
           AND i.created_at < timestamptz 'epoch' + $2::bigint * interval '1 microsecond' \
           AND (i.created_at, i.id) > (timestamptz 'epoch' + $3::bigint * interval '1 microsecond', $4) \
         ORDER BY i.created_at, i.id LIMIT $5"
    };
}

const TABLES: &[Table] = &[Table {
    name: "org_node_invitation",
    select: select!(),
    select_locked: concat!(select!(), " FOR UPDATE OF i SKIP LOCKED"),
    delete: "DELETE FROM org_node_invitation WHERE tenant_id = $1 AND id = ANY($2) RETURNING id",
    extra: false,
}];

/// Old org node invitations.
#[derive(Clone, Copy, Debug, Default)]
pub struct Invitations;

impl Log for Invitations {
    fn key(&self) -> &'static str {
        KEY
    }

    fn keys(&self) -> Keys {
        Keys {
            max_age: MAX_AGE_KEY,
            max_age_default: 30,
            max_age_min: 1,
            dry_run: Some(DRY_RUN_KEY),
        }
    }

    fn tables(&self) -> &[Table] {
        TABLES
    }
}
