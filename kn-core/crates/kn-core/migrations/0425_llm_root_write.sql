-- Kn-dev spec p10/12 R36: LLM configuration is shared by every node in the tenant.
-- Child assignments may read the model and prompt under their grants, but only the
-- root binding may write them. The catalog's root-write policy uses the same
-- restrictive application-role write checks as other shared configuration.
UPDATE collection SET tree_scope = 'root-write'
    WHERE system_collection IS TRUE AND name IN ('llm-models', 'llm-prompts');

DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['llm_model', 'llm_prompt'] LOOP
        EXECUTE format('CREATE POLICY org_root_write_insert ON %I AS RESTRICTIVE FOR INSERT TO SESSION_USER WITH CHECK (false)', t);
        EXECUTE format('CREATE POLICY org_root_write_update ON %I AS RESTRICTIVE FOR UPDATE TO SESSION_USER USING (false) WITH CHECK (false)', t);
        EXECUTE format('CREATE POLICY org_root_write_delete ON %I AS RESTRICTIVE FOR DELETE TO SESSION_USER USING (false)', t);
    END LOOP;
END $$;
