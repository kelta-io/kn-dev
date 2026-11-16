-- P2/17: durable credential capabilities and sealed delivery. Core never writes these rows.
-- A credential epoch survives replacement, force-change-only reset and credential absence;
-- attempt counters/rehashing do not advance it. Every writer holds the existing user lock.
CREATE TABLE identity.credential_security (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    epoch bigint NOT NULL DEFAULT 1 CHECK (epoch > 0),
    last_mutation_tx bigint NOT NULL DEFAULT 0 CHECK (last_mutation_tx >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, user_id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES public.platform_user (tenant_id, id) ON DELETE RESTRICT
);
INSERT INTO identity.credential_security (id, tenant_id, user_id, updated_at)
    SELECT id, tenant_id, user_id, clock_timestamp() FROM identity.password_credential;

ALTER TABLE identity.claim_link ADD UNIQUE (tenant_id, user_id, id);
ALTER TABLE identity.claim_link
    ADD COLUMN purpose text NOT NULL DEFAULT 'FIRST_PASSWORD'
        CHECK (purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET')),
    ADD COLUMN subject_generation text CHECK (subject_generation ~ '^[A-Za-z0-9_-]{130}$'),
    ADD COLUMN credential_epoch bigint CHECK (credential_epoch > 0);
-- Existing links have no provable monotone subject generation. Never bless them by assigning
-- today's generation; the offline/bootstrap writer creates a newly fenced capability instead.
UPDATE identity.claim_link SET revoked_at = clock_timestamp(), revoke_reason = 'credential-reset',
    updated_at = clock_timestamp() WHERE redeemed_at IS NULL AND revoked_at IS NULL;
ALTER TABLE identity.claim_link ADD CONSTRAINT claim_link_live_security_fence CHECK (
    (subject_generation IS NULL) = (credential_epoch IS NULL)
    AND (revoked_at IS NOT NULL OR redeemed_at IS NOT NULL
         OR (subject_generation IS NOT NULL AND credential_epoch IS NOT NULL))
);


ALTER TABLE identity.grant DROP CONSTRAINT grant_revoke_reason_check;
ALTER TABLE identity.grant ADD CONSTRAINT grant_revoke_reason_check CHECK (
    revoke_reason IN ('sign-out', 'refresh-reuse', 'code-reuse', 'client-revoke', 'password-change',
                     'user-inactive', 'tenant-inactive', 'admin-reset'));

CREATE TABLE identity.delivery_work (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    expected_generation text NOT NULL CHECK (expected_generation ~ '^[A-Za-z0-9_-]{130}$'),
    decided_generation text CHECK (decided_generation ~ '^[A-Za-z0-9_-]{130}$'),
    origin text NOT NULL CHECK (origin IN ('RUNTIME_USER', 'RUNTIME_FIRST_ADMIN')),
    credential_kind text NOT NULL CHECK (credential_kind IN ('OIDC', 'PAT', 'TRUSTED_PROVISIONER')),
    actor_tenant_id uuid,
    actor_user_id uuid,
    producer text,
    decision text NOT NULL DEFAULT 'PENDING' CHECK (decision IN
        ('PENDING', 'SUPPRESSED_AUTO_DISABLED', 'SUPPRESSED_INELIGIBLE', 'SUPERSEDED', 'INTENT_COMMITTED')),
    reason text CHECK (reason IN ('AUTO_DISABLED','PAT_ORIGIN','TARGET_INELIGIBLE','GENERATION_CHANGED','ALREADY_CLAIMED','PROTECTED_TARGET','EXPIRED')),
    policy_observation jsonb,
    intent_id uuid,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision BETWEEN 1 AND 9007199254740991),
    protected_at_creation boolean NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, user_id, expected_generation),
    UNIQUE (tenant_id, user_id, id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES public.identity_user_security (tenant_id, user_id) ON DELETE RESTRICT,
    CHECK ((credential_kind IN ('OIDC', 'PAT') AND actor_tenant_id IS NOT NULL AND actor_user_id IS NOT NULL AND producer IS NULL)
        OR (credential_kind = 'TRUSTED_PROVISIONER' AND actor_tenant_id IS NULL AND actor_user_id IS NULL AND producer = 'runtime-provisioner')),
    CHECK ((decision = 'INTENT_COMMITTED') = (intent_id IS NOT NULL)),
    CHECK ((decision = 'PENDING' AND decided_generation IS NULL)
        OR decision = 'SUPERSEDED'
        OR (decision NOT IN ('PENDING', 'SUPERSEDED') AND decided_generation IS NOT NULL))
);

CREATE TABLE identity.delivery_intent (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    work_id uuid,
    link_id uuid,
    purpose text NOT NULL CHECK (purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET', 'PASSWORD_CHANGED', 'ACCOUNT_LOCKED')),
    template_key text NOT NULL,
    source text NOT NULL CHECK (source = 'kn-identity'),
    subject_generation text NOT NULL CHECK (subject_generation ~ '^[A-Za-z0-9_-]{130}$'),
    credential_epoch bigint NOT NULL CHECK (credential_epoch > 0),
    protected_at_creation boolean NOT NULL,
    sealed_request bytea CHECK (sealed_request IS NULL OR octet_length(sealed_request) >= 33),
    state text NOT NULL DEFAULT 'PENDING' CHECK (state IN ('PENDING', 'RETRYING', 'ACCEPTED', 'CANCELED', 'EXPIRED')),
    message_id uuid,
    fault text CHECK (fault IN ('NOTIFY_UNAVAILABLE', 'DEPENDENCY_UNAVAILABLE', 'DECRYPTION_FAILED')),
    acceptance_unknown boolean NOT NULL DEFAULT false,
    attempts bigint NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    next_attempt_at timestamptz NOT NULL,
    expires_at timestamptz,
    CHECK ((purpose IN ('FIRST_PASSWORD','ADMIN_RESET')) = (expires_at IS NOT NULL)),
    CHECK (state <> 'EXPIRED' OR expires_at IS NOT NULL),
    accepted_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, work_id),
    UNIQUE (tenant_id, user_id, id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES public.platform_user (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, user_id, work_id) REFERENCES identity.delivery_work (tenant_id, user_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, user_id, link_id) REFERENCES identity.claim_link (tenant_id, user_id, id) ON DELETE RESTRICT,
    CHECK ((purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET')) = (link_id IS NOT NULL)),
    CHECK (work_id IS NULL OR purpose = 'FIRST_PASSWORD'),
    CHECK ((purpose = 'FIRST_PASSWORD' AND template_key = 'user.invite')
        OR (purpose = 'ADMIN_RESET' AND template_key = 'user.password_reset')
        OR (purpose = 'PASSWORD_CHANGED' AND template_key = 'user.password_changed')
        OR (purpose = 'ACCOUNT_LOCKED' AND template_key = 'user.account_locked')),
    CHECK (state <> 'ACCEPTED' OR message_id IS NOT NULL),
    CHECK ((message_id IS NOT NULL) = (accepted_at IS NOT NULL)),
    CHECK (state NOT IN ('PENDING', 'RETRYING') OR sealed_request IS NOT NULL),
    CHECK (state NOT IN ('CANCELED', 'EXPIRED') OR sealed_request IS NULL)
);
ALTER TABLE identity.delivery_work ADD FOREIGN KEY (tenant_id, user_id, intent_id)
    REFERENCES identity.delivery_intent (tenant_id, user_id, id) ON DELETE RESTRICT;
CREATE INDEX delivery_intent_due ON identity.delivery_intent (tenant_id, next_attempt_at)
    WHERE state IN ('PENDING', 'RETRYING');

-- Freeze authenticated envelope identity and confirmed acceptance. A retry may update only
-- lifecycle/projection columns, not move a recipient/capability under an accepted key.
CREATE FUNCTION identity.immutable_delivery_identity() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF ROW(NEW.id, NEW.tenant_id, NEW.user_id, NEW.work_id, NEW.link_id, NEW.purpose, NEW.template_key,
           NEW.source, NEW.subject_generation, NEW.credential_epoch, NEW.protected_at_creation, NEW.expires_at)
       IS DISTINCT FROM
       ROW(OLD.id, OLD.tenant_id, OLD.user_id, OLD.work_id, OLD.link_id, OLD.purpose, OLD.template_key,
           OLD.source, OLD.subject_generation, OLD.credential_epoch, OLD.protected_at_creation, OLD.expires_at)
       OR (OLD.message_id IS NOT NULL AND ROW(NEW.message_id, NEW.accepted_at, NEW.state)
           IS DISTINCT FROM ROW(OLD.message_id, OLD.accepted_at, OLD.state))
       OR (NEW.sealed_request IS NOT NULL AND NEW.sealed_request IS DISTINCT FROM OLD.sealed_request)
    THEN RAISE EXCEPTION 'immutable identity delivery state' USING ERRCODE = '23514'; END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER immutable_delivery_identity BEFORE UPDATE ON identity.delivery_intent
    FOR EACH ROW EXECUTE FUNCTION identity.immutable_delivery_identity();

CREATE FUNCTION identity.immutable_delivery_work() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF ROW(NEW.id, NEW.tenant_id, NEW.user_id, NEW.expected_generation, NEW.origin, NEW.credential_kind,
           NEW.actor_tenant_id, NEW.actor_user_id, NEW.producer, NEW.protected_at_creation)
       IS DISTINCT FROM
       ROW(OLD.id, OLD.tenant_id, OLD.user_id, OLD.expected_generation, OLD.origin, OLD.credential_kind,
           OLD.actor_tenant_id, OLD.actor_user_id, OLD.producer, OLD.protected_at_creation)
       OR (OLD.decision <> 'PENDING' AND ROW(NEW.decision, NEW.decided_generation, NEW.intent_id, NEW.policy_observation, NEW.reason)
           IS DISTINCT FROM ROW(OLD.decision, OLD.decided_generation, OLD.intent_id, OLD.policy_observation, OLD.reason))
       OR NEW.revision < OLD.revision
    THEN RAISE EXCEPTION 'immutable identity delivery work' USING ERRCODE = '23514'; END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER immutable_delivery_work BEFORE UPDATE ON identity.delivery_work
    FOR EACH ROW EXECUTE FUNCTION identity.immutable_delivery_work();

CREATE FUNCTION identity.delivery_projection_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.work_id IS NOT NULL AND ROW(NEW.state, NEW.message_id) IS DISTINCT FROM ROW(OLD.state, OLD.message_id) THEN
        UPDATE identity.delivery_work SET revision = revision + 1, updated_at = clock_timestamp()
            WHERE tenant_id = NEW.tenant_id AND id = NEW.work_id;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER delivery_projection_changed AFTER UPDATE ON identity.delivery_intent
    FOR EACH ROW EXECUTE FUNCTION identity.delivery_projection_changed();

DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['credential_security', 'delivery_work', 'delivery_intent'] LOOP
        EXECUTE format('ALTER TABLE identity.%I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY identity.%I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format('CREATE POLICY tenant_isolation ON identity.%I FOR ALL '
            'USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid)) '
            'WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid))', t);
    END LOOP;
END $$;
