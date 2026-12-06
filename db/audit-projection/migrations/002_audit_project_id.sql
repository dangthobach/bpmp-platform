ALTER TABLE audit_projection_entries
    ADD COLUMN IF NOT EXISTS project_id TEXT NOT NULL DEFAULT '';

CREATE INDEX IF NOT EXISTS idx_audit_projection_entries_tenant_project
    ON audit_projection_entries (tenant_id, project_id);
