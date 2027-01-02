-- Kn-dev spec ops/dev-quickstart C1, C2: a password that counts only on this computer's own address.
-- `kn bootstrap` sets the mark for the well-known dev password (KN_BOOTSTRAP_LOCAL_PASSWORD); every
-- password check refuses a marked credential unless the issuer is a loopback address and the request
-- came to that same address. Setting a password in any way clears it.
ALTER TABLE identity.password_credential
    ADD COLUMN loopback_only boolean NOT NULL DEFAULT false;
