-- Kn-dev spec p9/07 R22 (decided 2026-12-13): a user an org node invitation creates starts
-- PENDING_ACTIVATION, and redeeming the invitation's link activates it. Only such a link carries
-- activates_user: a FIRST_PASSWORD or PORTAL_INVITE link minted by the node invitation that
-- created the user. The flag is written with the link and never changes.

ALTER TABLE identity.claim_link ADD COLUMN activates_user boolean NOT NULL DEFAULT false;
ALTER TABLE identity.claim_link ADD CONSTRAINT claim_link_activates_user_purpose
    CHECK (NOT activates_user OR purpose IN ('FIRST_PASSWORD', 'PORTAL_INVITE'));

CREATE FUNCTION identity.claim_link_activates_user_frozen() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.activates_user IS DISTINCT FROM OLD.activates_user THEN
        RAISE EXCEPTION 'claim_link.activates_user is written with the link and never changes'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER claim_link_activates_user_frozen BEFORE UPDATE OF activates_user ON identity.claim_link
    FOR EACH ROW EXECUTE FUNCTION identity.claim_link_activates_user_frozen();
