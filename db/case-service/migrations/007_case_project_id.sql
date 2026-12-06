ALTER TABLE customer_cases
    ADD COLUMN IF NOT EXISTS project_id TEXT NOT NULL DEFAULT '';

CREATE INDEX IF NOT EXISTS idx_customer_cases_tenant_project
    ON customer_cases (tenant_id, project_id)
    WHERE NOT is_deleted;
