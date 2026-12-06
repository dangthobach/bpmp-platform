ALTER TABLE integration_endpoints
    ADD COLUMN IF NOT EXISTS project_id TEXT NOT NULL DEFAULT '';

ALTER TABLE dt_datasources
    ADD COLUMN IF NOT EXISTS project_id TEXT NOT NULL DEFAULT '';

CREATE INDEX IF NOT EXISTS idx_integration_endpoints_tenant_project
    ON integration_endpoints (tenant_id, project_id);

CREATE INDEX IF NOT EXISTS idx_dt_datasources_tenant_project
    ON dt_datasources (tenant_id, project_id);
