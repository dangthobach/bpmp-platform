ALTER TABLE service_offerings
    ADD COLUMN IF NOT EXISTS project_id TEXT NOT NULL DEFAULT '';

CREATE INDEX IF NOT EXISTS idx_service_offerings_tenant_project
    ON service_offerings (tenant_id, project_id)
    WHERE NOT is_deleted;
