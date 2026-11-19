-- Kelta Next core schema 0102 (kn-dev spec p5/09 C1): `connected-apps.requireConsent`. The code
-- flow of an app that requires consent asks each user to approve its scopes before the first
-- code and again for a wider scope; kn-identity keeps the consents. On by default, existing apps
-- included: turning it off is a widening that needs a signed-in session (C2).
ALTER TABLE connected_app ADD COLUMN require_consent boolean NOT NULL DEFAULT true;
