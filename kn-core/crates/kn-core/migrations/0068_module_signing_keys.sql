-- kn-dev spec p4/02 C1–C5: the module signing rings, `module-call` (module calls, published at
-- `GET /api/modules/.well-known/jwks.json`) and `principal-grant` (core's grant requests to
-- kn-identity). Platform tables: RLS enabled and forced with no policy, so only `kn_platform` in a
-- `PlatformTx` reaches them.
--
-- A private key exists only sealed in `envelope` (the vault's platform envelope, type key
-- `kn-core/module-signing-key`, credential id = `id`, binding `{purpose, kid}`), so a copied
-- envelope or a key moved to another purpose or `kid` fails to open. `kn migrate` writes no key:
-- `serve` and the operator commands fill a ring under the purpose's advisory lock.
CREATE TABLE module_signing_key (
    id uuid PRIMARY KEY,
    purpose text NOT NULL CHECK (purpose IN ('module-call', 'principal-grant')),
    -- The RFC 7638 thumbprint: SHA-256, base64url without padding.
    kid text NOT NULL UNIQUE CHECK (kid ~ '^[A-Za-z0-9_-]{43}$'),
    state text NOT NULL CHECK (state IN ('next', 'current', 'previous')),
    public_jwk jsonb NOT NULL CHECK (jsonb_typeof(public_jwk) = 'object'),
    envelope bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    activated_at timestamptz,
    retired_at timestamptz,
    CHECK (state = 'next' OR activated_at IS NOT NULL),
    CHECK (state <> 'previous' OR retired_at IS NOT NULL)
);
-- One key per place in each ring.
CREATE UNIQUE INDEX module_signing_key_one_per_state ON module_signing_key (purpose, state);

-- C5: every rotation, kept. A row refuses edits and deletes.
CREATE TABLE module_signing_key_rotation (
    id uuid PRIMARY KEY,
    purpose text NOT NULL CHECK (purpose IN ('module-call', 'principal-grant')),
    emergency boolean NOT NULL,
    reason text CHECK (char_length(reason) <= 500),
    trigger text NOT NULL CHECK (trigger IN ('schedule', 'admin', 'command')),
    activated_kid text NOT NULL,
    retired_kid text,
    discarded_kids text[] NOT NULL,
    next_kid text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    rotated_by uuid,
    CHECK (emergency OR retired_kid IS NOT NULL)
);
CREATE INDEX module_signing_key_rotation_by_purpose ON module_signing_key_rotation (purpose, created_at DESC);
CREATE INDEX module_signing_key_rotation_by_time ON module_signing_key_rotation (created_at DESC, id DESC);

CREATE FUNCTION module_signing_key_rotation_kept() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'module_signing_key_rotation is append-only' USING ERRCODE = 'restrict_violation';
END
$$;

CREATE TRIGGER module_signing_key_rotation_kept BEFORE UPDATE OR DELETE ON module_signing_key_rotation
    FOR EACH ROW EXECUTE FUNCTION module_signing_key_rotation_kept();
CREATE TRIGGER module_signing_key_rotation_not_truncated BEFORE TRUNCATE ON module_signing_key_rotation
    FOR EACH STATEMENT EXECUTE FUNCTION module_signing_key_rotation_kept();

ALTER TABLE module_signing_key ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY module_signing_key FORCE ROW LEVEL SECURITY;
ALTER TABLE module_signing_key_rotation ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY module_signing_key_rotation FORCE ROW LEVEL SECURITY;
