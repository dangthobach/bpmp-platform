BEGIN;

ALTER TABLE work_items
    ADD COLUMN IF NOT EXISTS project_id TEXT NOT NULL DEFAULT '';

CREATE INDEX IF NOT EXISTS work_items_tenant_project_idx
    ON work_items (tenant_id, project_id, updated_at DESC, work_item_id DESC)
    WHERE NOT is_deleted;

COMMIT;
