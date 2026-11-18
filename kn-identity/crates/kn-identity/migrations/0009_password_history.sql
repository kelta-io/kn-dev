-- Password history and the unlock notice (kn-dev spec p5/04 C5, C10).
--
-- One row is a password a user had before: the hash being replaced, as stored (`{argon2}` or
-- `{bcrypt}`), and when it stopped being the current one. A replace inserts it and prunes the
-- user's rows beyond the newest `identity.password.history-depth - 1` in the same transaction as
-- the credential write. No API reads the table; it is never exported, logged or audited.

CREATE TABLE identity.password_history (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    password_hash text NOT NULL CHECK (password_hash <> ''),
    replaced_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES public.platform_user (tenant_id, id) ON DELETE RESTRICT
);
CREATE INDEX password_history_user ON identity.password_history (tenant_id, user_id, replaced_at DESC);

ALTER TABLE identity.password_history ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY identity.password_history FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON identity.password_history FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- C10: the linkless notice an unlock that lifted a lock sends the user.
ALTER TABLE identity.delivery_intent DROP CONSTRAINT delivery_intent_purpose_check;
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_purpose_check
    CHECK (purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET', 'PASSWORD_CHANGED', 'ACCOUNT_LOCKED', 'ACCOUNT_UNLOCKED'));
-- The template check was created unnamed in 0003: find it by its definition.
DO $$
DECLARE c text;
BEGIN
    SELECT conname INTO STRICT c FROM pg_constraint
     WHERE conrelid = 'identity.delivery_intent'::regclass AND contype = 'c'
       AND pg_get_constraintdef(oid) LIKE '%user.account_locked%';
    EXECUTE format('ALTER TABLE identity.delivery_intent DROP CONSTRAINT %I', c);
END
$$;
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_template_check
    CHECK ((purpose = 'FIRST_PASSWORD' AND template_key = 'user.invite')
        OR (purpose = 'ADMIN_RESET' AND template_key = 'user.password_reset')
        OR (purpose = 'PASSWORD_CHANGED' AND template_key = 'user.password_changed')
        OR (purpose = 'ACCOUNT_LOCKED' AND template_key = 'user.account_locked')
        OR (purpose = 'ACCOUNT_UNLOCKED' AND template_key = 'user.account_unlocked'));
