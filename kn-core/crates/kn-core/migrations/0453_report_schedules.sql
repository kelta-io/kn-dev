-- Kn-dev spec p11/06: what sends a report by itself. A schedule is its owner's alone (R1), so it is
-- no collection: no export, history, search or realtime frame has a way to it.
CREATE TABLE report_schedule (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    report_id uuid NOT NULL,
    owner_id uuid NOT NULL,
    -- Where its owner worked when they made it: whose access a copy is read with (R4). Not where the
    -- row sits, so not `org_node_id`.
    node_id uuid NOT NULL,
    assignment_id uuid,
    name text CHECK (char_length(name) BETWEEN 1 AND 200),
    -- What core-jobs' clock reads (R5).
    active boolean NOT NULL,
    cron text NOT NULL CHECK (char_length(cron) BETWEEN 1 AND 100),
    time_zone text NOT NULL CHECK (char_length(time_zone) BETWEEN 1 AND 64),
    calendar text CHECK (char_length(calendar) <= 63),
    on_non_working_day text NOT NULL DEFAULT 'run' CHECK (on_non_working_day IN ('run', 'skip', 'next', 'previous')),
    next_run_at timestamptz,
    parameters jsonb NOT NULL DEFAULT '{}',
    condition jsonb,
    channels text[] NOT NULL CHECK (cardinality(channels) BETWEEN 1 AND 3),
    attach jsonb NOT NULL DEFAULT '[]',
    summary boolean NOT NULL DEFAULT true,
    data text NOT NULL DEFAULT 'own' CHECK (data IN ('own', 'copy')),
    -- What the owner of a copy agreed to send (R23).
    confirmed bytea CHECK (octet_length(confirmed) = 32),
    paused_reason text CHECK (paused_reason IN ('byOwner', 'failing', 'ownerLeft', 'noAccess', 'noPermission',
        'copyChanged', 'stoppedByAdmin')),
    failures integer NOT NULL DEFAULT 0 CHECK (failures >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK (active = (paused_reason IS NULL)),
    CHECK (confirmed IS NULL OR data = 'copy'),
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, report_id) REFERENCES report (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, owner_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX report_schedule_due ON report_schedule (tenant_id, next_run_at) WHERE active;
CREATE INDEX report_schedule_owner ON report_schedule (tenant_id, owner_id, created_at);
CREATE INDEX report_schedule_report ON report_schedule (tenant_id, report_id);

-- R3: whom it goes to, as it was named.
CREATE TABLE report_schedule_recipient (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    schedule_id uuid NOT NULL,
    position integer NOT NULL,
    user_id uuid,
    profile_id uuid,
    node_id uuid,
    include_below boolean NOT NULL DEFAULT false,
    address text CHECK (char_length(address) <= 254 AND address !~ '[A-Z]'),
    chat text CHECK (char_length(chat) <= 100),
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (num_nonnulls(user_id, profile_id, node_id, address, chat) = 1),
    CHECK (node_id IS NOT NULL OR NOT include_below),
    UNIQUE (tenant_id, id),
    UNIQUE NULLS NOT DISTINCT (tenant_id, schedule_id, user_id, profile_id, node_id, address, chat),
    FOREIGN KEY (tenant_id, schedule_id) REFERENCES report_schedule (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, profile_id) REFERENCES profile (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, node_id) REFERENCES org_node (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX report_schedule_recipient_user ON report_schedule_recipient (tenant_id, user_id) WHERE user_id IS NOT NULL;

-- R12: a slot, a Send now or a test.
CREATE TABLE report_schedule_run (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    -- None for a test of what a form holds (R28).
    schedule_id uuid,
    report_id uuid NOT NULL,
    owner_id uuid NOT NULL,
    node_id uuid NOT NULL,
    assignment_id uuid,
    slot timestamptz,
    test boolean NOT NULL DEFAULT false,
    status text NOT NULL CHECK (status IN ('running', 'done', 'failed', 'skipped')),
    reason text CHECK (reason IN ('overlap', 'nonWorkingDay', 'calendarUndefined', 'reportChanged',
        'parametersInvalid', 'conditionInvalid', 'tooManyRecipients', 'limitReached', 'paused')),
    conditional boolean NOT NULL DEFAULT false,
    data text NOT NULL DEFAULT 'own' CHECK (data IN ('own', 'copy')),
    -- What the owner of a copy had agreed to when it began: it sends nothing else (R23).
    agreed bytea CHECK (octet_length(agreed) = 32),
    -- What the form of a test held: never served.
    request jsonb,
    -- Whether its recipients were looked up (and, for a copy, its one result kept), and how many.
    opened boolean NOT NULL DEFAULT false,
    recipients integer NOT NULL DEFAULT 0,
    -- Whether a message of it still has to be made. `status` says less: what its owner may know.
    going boolean NOT NULL DEFAULT true,
    -- Turns (R8): when it was last worked on, the job that opens it and its tries.
    worked_at timestamptz,
    job_id uuid,
    attempts integer NOT NULL DEFAULT 0,
    not_before timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (schedule_id IS NOT NULL OR test),
    CHECK (opened OR recipients = 0),
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, schedule_id) REFERENCES report_schedule (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, report_id) REFERENCES report (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, owner_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX report_schedule_run_of ON report_schedule_run (tenant_id, schedule_id, created_at DESC);
CREATE INDEX report_schedule_run_owner ON report_schedule_run (tenant_id, owner_id, created_at);
CREATE INDEX report_schedule_run_going ON report_schedule_run (tenant_id, worked_at NULLS FIRST) WHERE going;
CREATE INDEX report_schedule_run_old ON report_schedule_run (tenant_id, created_at);

-- R11: one run for one recipient. What is served of it is less than what is here (R13).
CREATE TABLE report_delivery (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    run_id uuid NOT NULL,
    position integer NOT NULL,
    user_id uuid,
    address text,
    chat text,
    -- Where the person works for this one (R4).
    node_id uuid,
    assignment_id uuid,
    status text NOT NULL DEFAULT 'waiting' CHECK (status IN ('waiting', 'sent', 'notSent', 'failed')),
    reason text CHECK (reason IN ('conditionNotMet', 'stopped', 'switchedOff', 'noAccess', 'nothingVisible', 'left',
        'paused', 'late', 'tooLarge', 'mailRefused', 'unreachable', 'broken')),
    -- What was known before anything was read, the one thing its owner is told of another's own figures.
    known text CHECK (known IN ('stopped', 'switchedOff', 'left', 'noAccess')),
    refused boolean NOT NULL DEFAULT false,
    -- The job that has it, and the tries so far.
    job_id uuid,
    attempts integer NOT NULL DEFAULT 0,
    not_before timestamptz,
    -- R10: it is decided that this one is sent, and its message is kept.
    prepared boolean NOT NULL DEFAULT false,
    -- What a file of it is checked against each time it is fetched.
    fingerprint bytea CHECK (octet_length(fingerprint) = 32),
    records boolean NOT NULL DEFAULT false,
    notification_id uuid,
    channels jsonb NOT NULL DEFAULT '[]',
    settled boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (num_nonnulls(user_id, address, chat) <= 1),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, run_id, position),
    FOREIGN KEY (tenant_id, run_id) REFERENCES report_schedule_run (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE SET NULL (user_id)
);
CREATE UNIQUE INDEX report_delivery_person ON report_delivery (tenant_id, run_id, user_id) WHERE user_id IS NOT NULL;
-- A settled one is masked, and two may look alike then.
CREATE UNIQUE INDEX report_delivery_address ON report_delivery (tenant_id, run_id, address)
    WHERE address IS NOT NULL AND NOT settled;
CREATE INDEX report_delivery_user ON report_delivery (tenant_id, user_id) WHERE user_id IS NOT NULL;
CREATE INDEX report_delivery_waiting ON report_delivery (tenant_id, run_id, position) WHERE status = 'waiting';

-- A delivery's message and files, sealed under the tenant's data key of purpose `documents`, for as long
-- as its mail is on the way. Without a delivery it is the run's copy, which all its recipients get.
CREATE TABLE report_delivery_part (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    run_id uuid NOT NULL,
    delivery_id uuid,
    part text NOT NULL CHECK (part IN ('message', 'chart', 'pdf', 'xlsx', 'csv')),
    name text NOT NULL,
    content bytea NOT NULL CHECK (octet_length(content) >= 47),
    size bigint NOT NULL CHECK (size >= 0),
    expires_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE NULLS NOT DISTINCT (tenant_id, run_id, delivery_id, part),
    FOREIGN KEY (tenant_id, run_id) REFERENCES report_schedule_run (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, delivery_id) REFERENCES report_delivery (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX report_delivery_part_old ON report_delivery_part (tenant_id, expires_at);

-- R7: whether the condition held the last time, for each person whose figures it was judged on.
CREATE TABLE report_condition_state (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    schedule_id uuid NOT NULL,
    user_id uuid NOT NULL,
    -- The condition, the values and the report it was judged for.
    basis bytea NOT NULL CHECK (octet_length(basis) = 32),
    held boolean NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, schedule_id, user_id),
    FOREIGN KEY (tenant_id, schedule_id) REFERENCES report_schedule (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);

-- A schedule that was deleted: a mail of it may still be stopped, and a stop of it holds for a later
-- one of the same owner for the same report (R19).
CREATE TABLE report_schedule_gone (
    -- The schedule's.
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    report_id uuid NOT NULL,
    owner_id uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, report_id) REFERENCES report (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, owner_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);

-- R19: who stopped what. It outlives the schedule, for a later one of the same owner for the same
-- report. An outside address is kept as its hash alone.
CREATE TABLE report_delivery_stop (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    schedule_id uuid NOT NULL,
    report_id uuid NOT NULL,
    owner_id uuid NOT NULL,
    user_id uuid,
    address_hash bytea CHECK (octet_length(address_hash) = 32),
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (num_nonnulls(user_id, address_hash) = 1),
    UNIQUE (tenant_id, id),
    UNIQUE NULLS NOT DISTINCT (tenant_id, schedule_id, user_id, address_hash),
    FOREIGN KEY (tenant_id, report_id) REFERENCES report (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, owner_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX report_delivery_stop_of ON report_delivery_stop (tenant_id, owner_id, report_id);

DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['report_schedule', 'report_schedule_recipient', 'report_schedule_run', 'report_delivery',
        'report_delivery_part', 'report_condition_state', 'report_schedule_gone', 'report_delivery_stop'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON %I FOR ALL
            USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
            WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))$p$, t);
    END LOOP;
END
$$;
