ALTER TABLE assignment_policies
    ADD COLUMN IF NOT EXISTS project_id TEXT NOT NULL DEFAULT '';

CREATE INDEX IF NOT EXISTS idx_assignment_policies_tenant_project
    ON assignment_policies (tenant_id, project_id)
    WHERE NOT is_deleted;
