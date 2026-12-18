ALTER TABLE defined_value_revalidation_job
    ADD COLUMN created_at timestamptz NOT NULL DEFAULT now(),
    ADD UNIQUE (tenant_id, id);

DROP INDEX defined_value_revalidation_job_node;
CREATE INDEX no_defined_value_revalidation_job
    ON defined_value_revalidation_job (tenant_id, org_node_id, created_at, id);

ALTER TABLE defined_value_revalidation_page_record
    ADD COLUMN created_at timestamptz NOT NULL DEFAULT now();

-- A page's receipts end with its queue entry, including when offboarding removes the entry.
DELETE FROM defined_value_revalidation_page_record AS receipt
    WHERE NOT EXISTS (
        SELECT 1 FROM job_queue AS job
        WHERE job.tenant_id = receipt.tenant_id AND job.id = receipt.job_id
    );

ALTER TABLE defined_value_revalidation_page_record
    ADD FOREIGN KEY (tenant_id, job_id) REFERENCES job_queue (tenant_id, id) ON DELETE CASCADE;
