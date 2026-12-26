//! Read-only preflight of identity and legacy authentication material. Queries return aggregate
//! predicates only; passwords, token digests and client secret verifiers never leave Postgres.

use sqlx::{Postgres, Transaction};

use crate::report::{Blocker, Report};

/// These are input compatibility checks for the planned mappers. They do not imply that a
/// resource can already be imported or that the corresponding identity will authenticate.
pub(super) async fn validate(
    tx: &mut Transaction<'_, Postgres>,
    tenant: &str,
    report: &mut Report,
) -> Result<(), Blocker> {
    let checks = [
        (
            "PASSWORD_POLICY_SHAPE_UNSUPPORTED",
            "SELECT (SELECT count(*) FROM public.password_policy WHERE tenant_id=$1)>1 OR EXISTS (SELECT 1 FROM public.password_policy WHERE tenant_id=$1 AND (id='' OR octet_length(id)>36 OR NOT isfinite(created_at) OR NOT isfinite(updated_at) OR created_at>updated_at))",
        ),
        (
            "PASSWORD_POLICY_MFA_UNSUPPORTED",
            "SELECT EXISTS (SELECT 1 FROM public.password_policy WHERE tenant_id=$1 AND mfa_required IS TRUE)",
        ),
        (
            "PASSWORD_POLICY_VALUE_UNSUPPORTED",
            "SELECT EXISTS (SELECT 1 FROM public.password_policy WHERE tenant_id=$1 AND (min_length NOT BETWEEN 8 AND 64 OR max_length NOT BETWEEN 64 AND 128 OR min_length>max_length OR history_count NOT BETWEEN 1 AND 24 OR lockout_threshold NOT BETWEEN 3 AND 10 OR lockout_duration_minutes::bigint*60 NOT BETWEEN 600 AND 86400 OR (max_age_days IS NOT NULL AND max_age_days NOT BETWEEN 1 AND 3650)))",
        ),
        (
            "IDENTITY_EMAIL_COLLISION",
            "SELECT EXISTS (SELECT 1 FROM public.platform_user WHERE tenant_id = $1 GROUP BY lower(btrim(email)) HAVING count(*) > 1)",
        ),
        (
            "IDENTITY_USERNAME_COLLISION",
            "SELECT EXISTS (SELECT 1 FROM public.platform_user WHERE tenant_id = $1 AND username IS NOT NULL AND btrim(username) <> '' GROUP BY lower(btrim(username)) HAVING count(*) > 1)",
        ),
        (
            "IDENTITY_LOGIN_COLLISION",
            "SELECT EXISTS (SELECT 1 FROM public.platform_user u JOIN public.platform_user v ON v.tenant_id=u.tenant_id AND v.id<>u.id WHERE u.tenant_id=$1 AND u.username IS NOT NULL AND lower(btrim(u.username))=lower(btrim(v.email)))",
        ),
        (
            "IDENTITY_USERNAME_UNSUPPORTED",
            "SELECT EXISTS (SELECT 1 FROM public.platform_user WHERE tenant_id=$1 AND username IS NOT NULL AND btrim(username)<>'' AND btrim(username) !~ '^[A-Za-z0-9._@+-]+$')",
        ),
        (
            "IDENTITY_MFA_REENROLLMENT_REQUIRED",
            "SELECT EXISTS (SELECT 1 FROM public.platform_user u WHERE u.tenant_id = $1 AND (u.mfa_enabled IS TRUE OR EXISTS (SELECT 1 FROM public.user_totp_secret t WHERE t.user_id=u.id AND t.verified IS TRUE)))",
        ),
        (
            "PAT_HASH_UNSUPPORTED",
            "SELECT EXISTS (SELECT 1 FROM public.user_api_token t WHERE t.tenant_id = $1 AND t.revoked IS DISTINCT FROM true AND t.expires_at > now() AND t.token_hash !~ '^[0-9a-fA-F]{64}$')",
        ),
        (
            "PAT_DIGEST_COLLISION",
            "SELECT EXISTS (SELECT 1 FROM public.user_api_token WHERE tenant_id = $1 AND token_hash ~ '^[0-9a-fA-F]{64}$' GROUP BY lower(token_hash) HAVING count(*) > 1)",
        ),
        (
            "PASSWORD_ENROLLMENT_REQUIRED",
            "SELECT EXISTS (SELECT 1 FROM public.user_credential c JOIN public.platform_user u ON u.id=c.user_id WHERE u.tenant_id = $1 AND u.status='ACTIVE' AND c.password_hash='')",
        ),
        (
            "PASSWORD_CLOCK_UNRESOLVED",
            "SELECT EXISTS (SELECT 1 FROM public.user_credential c JOIN public.platform_user u ON u.id=c.user_id WHERE u.tenant_id=$1 AND c.password_hash<>'' AND c.password_changed_at IS NULL)",
        ),
        // V204 documents this literal as the obsolete public default verifier. It is not a
        // tenant secret. Refuse it even if its force-change bit was independently modified.
        (
            "PASSWORD_DEFAULT_VERIFIER",
            "SELECT EXISTS (SELECT 1 FROM public.user_credential c JOIN public.platform_user u ON u.id=c.user_id WHERE u.tenant_id = $1 AND regexp_replace(c.password_hash, '^\\{bcrypt\\}', '') = '$2a$10$zAQaSHX1XSR1bwUL3pz9EOzecplsxInVizZc9HwLf7xPluSiE1EP6')",
        ),
        // Exact parsing and bounds checking happen in the credential mapper; this conservative
        // format preflight catches unknown schemes, malformed bcrypt and unsupported prefixes.
        (
            "PASSWORD_VERIFIER_UNSUPPORTED",
            "SELECT EXISTS (SELECT 1 FROM (SELECT c.password_hash FROM public.user_credential c JOIN public.platform_user u ON u.id=c.user_id WHERE u.tenant_id = $1 AND c.password_hash<>'' UNION ALL SELECT h.password_hash FROM public.password_history h JOIN public.platform_user u ON u.id=h.user_id WHERE u.tenant_id = $1) hashes WHERE password_hash !~ '^(\\{bcrypt\\})?\\$2[aby]\\$(0[4-9]|1[0-4])\\$[./A-Za-z0-9]{53}$' AND password_hash !~ '^\\{argon2\\}\\$argon2id\\$v=19\\$m=[0-9]+,t=[0-9]+,p=[0-9]+\\$[A-Za-z0-9+/]+\\$[A-Za-z0-9+/]+$')",
        ),
        (
            "CONNECTED_APP_SECRET_ROTATION_REQUIRED",
            "SELECT EXISTS (SELECT 1 FROM public.connected_app a WHERE a.tenant_id = $1 AND a.active IS TRUE AND a.grant_types ? 'client_credentials' AND a.client_secret_hash !~ '^(\\{bcrypt\\})?\\$2[aby]\\$(0[4-9]|1[0-4])\\$[./A-Za-z0-9]{53}$')",
        ),
    ];
    for (code, query) in checks {
        let blocked: bool = sqlx::query_scalar(query)
            .bind(tenant)
            .fetch_one(&mut **tx)
            .await
            .map_err(|_| Blocker::new("SOURCE_MAPPING_CHECK_FAILED"))?;
        if blocked {
            report.block(Blocker::new(code));
        }
    }
    Ok(())
}
