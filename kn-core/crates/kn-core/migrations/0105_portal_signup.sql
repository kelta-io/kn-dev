-- Kn-dev spec p5/11 → Self-signup: `users.signupPendingUntil`. Set only by core's internal
-- portal-signup routes (`PlatformWriter::PORTAL_SIGNUP`) on a signup user, the link's end; null on
-- every other user. A signup user whose time is past holds no seat (the seat count, spec p2/06 C3)
-- and is anonymized by the cleanup.
ALTER TABLE platform_user ADD COLUMN signup_pending_until timestamptz;

-- An admin who activates a signup user (status `ACTIVE`) clears the field in the same write: the
-- user is then an ordinary portal user, as `emailVerifiedAt` is cleared on an email change (0101).
CREATE FUNCTION kn_signup_pending_cleared() RETURNS trigger LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
BEGIN
    IF NEW.status = 'ACTIVE' AND NEW.status IS DISTINCT FROM OLD.status THEN
        NEW.signup_pending_until := NULL;
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER platform_user_signup_pending_cleared BEFORE UPDATE OF status ON platform_user
    FOR EACH ROW EXECUTE FUNCTION kn_signup_pending_cleared();

-- The anonymization clears an expired signup's email (spec p5/11 → Cleanup): an `ANONYMIZED`
-- user other than `SERVICE` may have none; `SERVICE` users still never have one (0069).
ALTER TABLE platform_user
    DROP CONSTRAINT platform_user_service_email,
    ADD CONSTRAINT platform_user_service_email CHECK (
        CASE WHEN user_type = 'SERVICE' THEN email IS NULL ELSE email IS NOT NULL OR status = 'ANONYMIZED' END
    );

-- The seat count and the pending cap read a tenant's signup users by their end.
CREATE INDEX ix_platform_user_signup_pending ON platform_user (tenant_id, signup_pending_until)
    WHERE signup_pending_until IS NOT NULL;

-- Kn-dev spec p5/11 → The connected app: the portal fields of `connected-apps`.
ALTER TABLE connected_app
    ADD COLUMN sign_in_links boolean NOT NULL DEFAULT false,
    ADD COLUMN self_signup boolean NOT NULL DEFAULT false,
    ADD COLUMN signup_profile text CHECK (char_length(signup_profile) BETWEEN 1 AND 100),
    ADD COLUMN initiate_login_uri text CHECK (char_length(initiate_login_uri) BETWEEN 1 AND 2000);
