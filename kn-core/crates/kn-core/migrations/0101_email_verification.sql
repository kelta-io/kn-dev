-- Kelta Next core schema 0101 (kn-dev spec p5/03 C9): `users.emailVerifiedAt`, when the user's
-- current email address was verified. System-maintained: only core's internal stamp
-- (`POST /internal/users/{userId}/email-verifications`, kn-identity's after a mailed link's
-- redemption) and JIT provisioning (when the ID token said `email_verified: true`) write it.
ALTER TABLE platform_user ADD COLUMN email_verified_at timestamptz;

-- A verification is a fact about an address: any write that changes `email`, whatever its path,
-- clears it (as `status_changed_at` follows every status change, spec p1/09b X17).
CREATE FUNCTION kn_email_verification_cleared() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NEW.email IS DISTINCT FROM OLD.email THEN
        NEW.email_verified_at := NULL;
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER platform_user_email_verification_cleared BEFORE UPDATE OF email ON platform_user
    FOR EACH ROW EXECUTE FUNCTION kn_email_verification_cleared();
