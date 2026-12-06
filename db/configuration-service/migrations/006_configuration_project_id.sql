ALTER TABLE configuration_profiles
    ADD COLUMN IF NOT EXISTS project_id TEXT NOT NULL DEFAULT '';

ALTER TABLE configuration_profiles
    DROP CONSTRAINT IF EXISTS configuration_profiles_scope_type_check;

ALTER TABLE configuration_profiles
    ADD CONSTRAINT configuration_profiles_scope_type_check
    CHECK (scope_type IN ('PLATFORM','ENVIRONMENT','TENANT','PROJECT','WORKFLOW_TYPE','WORKFLOW_VERSION','APPROVED_INSTANCE_OVERRIDE'));

CREATE INDEX IF NOT EXISTS idx_configuration_profiles_tenant_project
    ON configuration_profiles (tenant_id, project_id)
    WHERE NOT is_deleted;
