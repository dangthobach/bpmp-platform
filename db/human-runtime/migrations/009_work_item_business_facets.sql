BEGIN;

-- Denormalized business summary columns on work_items for high-throughput
-- Product / Application Tasklist filtering, sorting, and live directory facet counts.
ALTER TABLE work_items
    ADD COLUMN IF NOT EXISTS record_code      text NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS product_code     text NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS application_code text NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS customer_code    text NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS customer_name    text NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS branch_code      text NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS branch_name      text NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS created_by       text NOT NULL DEFAULT '';

-- Composite partial indexes for Product / Application tree & inbox filtering
CREATE INDEX IF NOT EXISTS work_items_product_app_active_idx
    ON work_items (tenant_id, product_code, application_code, status, updated_at DESC)
    WHERE NOT is_deleted;

CREATE INDEX IF NOT EXISTS work_items_workflow_node_active_idx
    ON work_items (tenant_id, workflow_type, node_id, status, updated_at DESC)
    WHERE NOT is_deleted;

CREATE INDEX IF NOT EXISTS work_items_record_customer_idx
    ON work_items (tenant_id, record_code, customer_code)
    WHERE NOT is_deleted;

CREATE INDEX IF NOT EXISTS work_items_created_at_idx
    ON work_items (tenant_id, created_at DESC, work_item_id DESC)
    WHERE NOT is_deleted;

COMMIT;
