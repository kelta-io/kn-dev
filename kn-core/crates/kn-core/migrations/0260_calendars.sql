-- Kelta Next core schema 0260 (kn-dev spec p10/20 R1, R5, R6, R8, R9): the five tables of the
-- calendar collections. Calendars are shared reference data of the tenant: `treeScope: root-write`
-- (every binding reads, only a root binding writes, spec p9/05 R26), so each table carries the
-- three restrictive write policies of a `root-write` table with no personal column (the rule is
-- `false`: a binding below the root writes no row, the root's `kn_org_root` role passes). Reads
-- are not restricted beyond the tenant.
--
-- A calendar's rules, schedules and cutoff rules are effective-dated: an exclusion constraint per
-- table, named as `kn_db::ddl::names::range_key` computes (a test checks the names), refuses two
-- rows of one key that cover overlapping dates (`409 RANGE_OVERLAP`). `daterange(from, to, '[]')`
-- is closed at both ends; a NULL end is open. Needs btree_gist (migration 0240).

CREATE TABLE calendar (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL CHECK (key ~ '^[a-z][a-z0-9-]{0,62}$'),
    display_name text NOT NULL CHECK (char_length(display_name) BETWEEN 1 AND 100),
    description text,
    time_zone text NOT NULL CHECK (char_length(time_zone) BETWEEN 1 AND 64),
    country_code text CHECK (country_code ~ '^[A-Z]{2}$'),
    subdivision text CHECK (subdivision ~ '^[A-Z]{2}-[A-Z0-9]{1,3}$'),
    active boolean NOT NULL DEFAULT true,
    parent_id uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, key),
    FOREIGN KEY (tenant_id, parent_id) REFERENCES calendar (tenant_id, id) ON DELETE RESTRICT,
    CHECK (parent_id IS DISTINCT FROM id)
);
CREATE INDEX calendar_parent ON calendar (tenant_id, parent_id) WHERE parent_id IS NOT NULL;

CREATE TABLE calendar_rule (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    calendar_id uuid NOT NULL,
    effective_from date NOT NULL,
    effective_to date,
    work_days jsonb NOT NULL,
    note text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, calendar_id, effective_from),
    FOREIGN KEY (tenant_id, calendar_id) REFERENCES calendar (tenant_id, id) ON DELETE RESTRICT,
    CHECK (effective_to IS NULL OR effective_to >= effective_from),
    CONSTRAINT rk_calendar_rule_679a320f53c8 EXCLUDE USING gist
        (tenant_id WITH =, calendar_id WITH =, daterange(effective_from, effective_to, '[]') WITH &&)
);

CREATE TABLE calendar_day (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    calendar_id uuid NOT NULL,
    calendar_date date NOT NULL,
    kind text NOT NULL CHECK (kind IN ('HOLIDAY', 'WORKING')),
    name text,
    note text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, calendar_id, calendar_date),
    FOREIGN KEY (tenant_id, calendar_id) REFERENCES calendar (tenant_id, id) ON DELETE RESTRICT
);

CREATE TABLE period_schedule (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    calendar_id uuid NOT NULL,
    key text NOT NULL CHECK (key ~ '^[a-z][a-z0-9-]{0,62}$'),
    effective_from date NOT NULL,
    effective_to date,
    unit text NOT NULL CHECK (unit IN ('day', 'week', 'month', 'year')),
    every integer NOT NULL DEFAULT 1 CHECK (every BETWEEN 1 AND 3660),
    anchor_date date NOT NULL,
    days_of_month jsonb NOT NULL DEFAULT '[]'::jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, calendar_id, key, effective_from),
    FOREIGN KEY (tenant_id, calendar_id) REFERENCES calendar (tenant_id, id) ON DELETE RESTRICT,
    CHECK (effective_to IS NULL OR effective_to >= effective_from),
    CONSTRAINT rk_period_schedule_740360d631e8 EXCLUDE USING gist
        (tenant_id WITH =, calendar_id WITH =, key WITH =, daterange(effective_from, effective_to, '[]') WITH &&)
);

CREATE TABLE cutoff_rule (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    calendar_id uuid NOT NULL,
    key text NOT NULL CHECK (key ~ '^[a-z][a-z0-9-]{0,62}$'),
    effective_from date NOT NULL,
    effective_to date,
    schedule text CHECK (schedule ~ '^[a-z][a-z0-9-]{0,62}$'),
    anchor text NOT NULL CHECK (anchor IN ('period-start', 'period-end', 'reference-date')),
    offset_working_days integer NOT NULL DEFAULT 0 CHECK (offset_working_days BETWEEN -370 AND 370),
    roll text NOT NULL DEFAULT 'following' CHECK (roll IN ('following', 'preceding', 'modified-following')),
    local_time text NOT NULL DEFAULT '23:59:59',
    description text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, calendar_id, key, effective_from),
    FOREIGN KEY (tenant_id, calendar_id) REFERENCES calendar (tenant_id, id) ON DELETE RESTRICT,
    CHECK (effective_to IS NULL OR effective_to >= effective_from),
    CONSTRAINT rk_cutoff_rule_740360d631e8 EXCLUDE USING gist
        (tenant_id WITH =, calendar_id WITH =, key WITH =, daterange(effective_from, effective_to, '[]') WITH &&)
);

-- Row security, the tenant policy of every tenant table, and the root-write set (spec p9/05 R26).
DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['calendar', 'calendar_rule', 'calendar_day', 'period_schedule', 'cutoff_rule'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON %I FOR ALL
            USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
            WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))$p$, t);
        EXECUTE format('CREATE POLICY org_root_write_insert ON %I AS RESTRICTIVE FOR INSERT TO SESSION_USER WITH CHECK (false)', t);
        EXECUTE format('CREATE POLICY org_root_write_update ON %I AS RESTRICTIVE FOR UPDATE TO SESSION_USER USING (false) WITH CHECK (false)', t);
        EXECUTE format('CREATE POLICY org_root_write_delete ON %I AS RESTRICTIVE FOR DELETE TO SESSION_USER USING (false)', t);
    END LOOP;
END
$$;

-- R21: a scheduled job's calendar (a key, like `fan_out`'s node type: the `calendars` delete guard
-- refuses a delete while a job names it, `409 IN_USE`) and what a slot on a non-working day does.
ALTER TABLE scheduled_job ADD COLUMN calendar text CHECK (calendar ~ '^[a-z][a-z0-9-]{0,62}$');
ALTER TABLE scheduled_job ADD COLUMN on_non_working_day text NOT NULL DEFAULT 'run'
    CHECK (on_non_working_day IN ('run', 'skip', 'next', 'previous'));
ALTER TABLE scheduled_job ADD CONSTRAINT scheduled_job_calendar_required
    CHECK (on_non_working_day = 'run' OR calendar IS NOT NULL);
CREATE INDEX ix_scheduled_job_calendar ON scheduled_job (tenant_id, calendar) WHERE calendar IS NOT NULL;
