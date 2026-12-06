BEGIN;

ALTER TABLE work_items
    ADD COLUMN IF NOT EXISTS custom_attributes JSONB NOT NULL DEFAULT '{}'::jsonb
    CHECK (jsonb_typeof(custom_attributes) = 'object');

CREATE INDEX IF NOT EXISTS work_items_custom_attributes_gin_idx
    ON work_items USING GIN (custom_attributes);

CREATE INDEX IF NOT EXISTS work_items_workflow_node_status_idx
    ON work_items (tenant_id, workflow_type, node_id, status, updated_at DESC, work_item_id DESC);

COMMIT;
