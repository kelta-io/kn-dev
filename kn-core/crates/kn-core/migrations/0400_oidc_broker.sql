-- Kelta Next core schema 0400 (kn-dev spec p10/14): one upstream OIDC broker.
--
-- `oidc_provider` gains the members of the broker job: `activate_pending` (R1: a first sign-in
-- activates the one invited user whose email matches), `acr_values` (R15: sent as `acr_values` at
-- every start), `backchannel_logout` (R18) and the two discovered flags it reads
-- (`PlatformWriter::OIDC_DISCOVERY` writes them), `session_max_age_seconds` (R28: the provider's
-- cap on a session and its refresh family). A provider's `provisioning.placement` is a member of
-- the existing `provisioning` jsonb and needs no column.
ALTER TABLE oidc_provider
    ADD COLUMN activate_pending boolean NOT NULL DEFAULT false,
    ADD COLUMN acr_values jsonb NOT NULL DEFAULT '[]'::jsonb,
    ADD COLUMN backchannel_logout boolean NOT NULL DEFAULT false,
    ADD COLUMN backchannel_logout_supported boolean NOT NULL DEFAULT false,
    ADD COLUMN backchannel_logout_session_supported boolean NOT NULL DEFAULT false,
    ADD COLUMN session_max_age_seconds integer
        CHECK (session_max_age_seconds BETWEEN 300 AND 31536000);
