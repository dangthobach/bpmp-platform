BEGIN;

ALTER TABLE workflow_instance_read_models
    ADD COLUMN IF NOT EXISTS record_code TEXT NOT NULL DEFAULT '';

ALTER TABLE workflow_instance_read_models
    ADD COLUMN IF NOT EXISTS custom_attributes JSONB NOT NULL DEFAULT '{}'::jsonb
    CHECK (jsonb_typeof(custom_attributes) = 'object');

CREATE INDEX IF NOT EXISTS workflow_instance_read_models_record_code_idx
    ON workflow_instance_read_models (tenant_id, workflow_type, record_code);

CREATE INDEX IF NOT EXISTS workflow_instance_read_models_custom_attrs_gin_idx
    ON workflow_instance_read_models USING GIN (custom_attributes);

COMMIT;
