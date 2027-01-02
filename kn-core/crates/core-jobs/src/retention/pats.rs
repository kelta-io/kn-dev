//! `core.pats.retention` (spec p3/04 C12; spec p2/01 D9): deletes personal access tokens whose
//! end, the earlier of `revoked_at` and `expires_at`, is before `pat.retention.max-age-days`. The
//! cutoff is in the past, so a live token (not revoked, not expired) is never selected. No table
//! holds a foreign key to a token; the audit log names it by id, which stays readable as data.
//! The select goes through `personal_access_token_ended`.

use super::{Keys, Log, Table};

/// The type's key.
pub const KEY: &str = "core.pats.retention";
/// The window.
pub const MAX_AGE_KEY: &str = "pat.retention.max-age-days";
/// Dry-run.
pub const DRY_RUN_KEY: &str = "pat.retention.dry-run";

/// Tokens that ended before the cutoff.
macro_rules! select {
    () => {
        "SELECT (extract(epoch FROM least(t.revoked_at, t.expires_at)) * 1000000)::bigint, t.id \
         FROM personal_access_token t \
         WHERE t.tenant_id = $1 \
           AND least(t.revoked_at, t.expires_at) < timestamptz 'epoch' + $2::bigint * interval '1 microsecond' \
           AND (least(t.revoked_at, t.expires_at), t.id) \
               > (timestamptz 'epoch' + $3::bigint * interval '1 microsecond', $4) \
         ORDER BY least(t.revoked_at, t.expires_at), t.id LIMIT $5"
    };
}

const TABLES: &[Table] = &[Table {
    name: "personal_access_token",
    select: select!(),
    select_locked: concat!(select!(), " FOR UPDATE OF t SKIP LOCKED"),
    delete: "DELETE FROM personal_access_token WHERE tenant_id = $1 AND id = ANY($2) RETURNING id",
    extra: false,
}];

/// Ended personal access tokens.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pats;

impl Log for Pats {
    fn key(&self) -> &'static str {
        KEY
    }

    fn keys(&self) -> Keys {
        Keys {
            max_age: MAX_AGE_KEY,
            max_age_default: 90,
            max_age_min: 1,
            dry_run: Some(DRY_RUN_KEY),
        }
    }

    fn tables(&self) -> &[Table] {
        TABLES
    }
}
