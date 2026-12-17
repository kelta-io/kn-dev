-- Kn-dev spec p10/15 → G1, G3, G4: the options of a customer app, as data on its `connected-apps`
-- item: the native options of the platform's client (`firstParty`, `requireDpop`,
-- `browserSessionBound`), per-app refresh limits (shortened only), the realtime socket, and a
-- per-app budget.
ALTER TABLE connected_app
    ADD COLUMN first_party boolean NOT NULL DEFAULT false,
    ADD COLUMN require_dpop boolean NOT NULL DEFAULT false,
    ADD COLUMN browser_session_bound boolean NOT NULL DEFAULT true,
    ADD COLUMN refresh_idle_timeout_seconds integer CHECK (refresh_idle_timeout_seconds BETWEEN 300 AND 31536000),
    ADD COLUMN refresh_max_age_seconds integer CHECK (refresh_max_age_seconds BETWEEN 300 AND 31536000),
    ADD COLUMN realtime boolean NOT NULL DEFAULT false,
    ADD COLUMN rate_limit_per_minute integer CHECK (rate_limit_per_minute BETWEEN 1 AND 1000000);
