ALTER TABLE applications
    ADD COLUMN IF NOT EXISTS project_id TEXT NOT NULL DEFAULT '';

ALTER TABLE templates
    ADD COLUMN IF NOT EXISTS project_id TEXT NOT NULL DEFAULT '';

ALTER TABLE trigger_rules
    ADD COLUMN IF NOT EXISTS project_id TEXT NOT NULL DEFAULT '';

CREATE INDEX IF NOT EXISTS idx_notification_templates_tenant_project
    ON templates (tenant_id, project_id);

CREATE INDEX IF NOT EXISTS idx_notification_trigger_rules_tenant_project
    ON trigger_rules (tenant_id, project_id);
