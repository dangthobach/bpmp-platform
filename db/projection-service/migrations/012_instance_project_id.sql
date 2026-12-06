BEGIN;

ALTER TABLE workflow_instance_read_models
    ADD COLUMN IF NOT EXISTS project_id TEXT NOT NULL DEFAULT '';

CREATE INDEX IF NOT EXISTS workflow_instance_read_models_project_idx
    ON workflow_instance_read_models (tenant_id, project_id, updated_at DESC, instance_id DESC)
    WHERE NOT is_deleted;

COMMIT;
