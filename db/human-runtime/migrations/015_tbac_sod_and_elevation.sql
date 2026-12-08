-- Phase 3 (WP3.1–WP3.3 / Authorization.md §5.3):
--  1. Add TBAC, DSoD, DBoD, claimed_at SLA timer, and Just-in-Time Task Elevation columns to work_items.
--  2. Add process_instance_task_completions ledger (with FORCE RLS) to feed disallowed_task_completers automatically.

ALTER TABLE work_items
    ADD COLUMN IF NOT EXISTS claimed_at                 TIMESTAMPTZ NULL,
    ADD COLUMN IF NOT EXISTS claim_sla_seconds          INT NULL CHECK (claim_sla_seconds IS NULL OR claim_sla_seconds > 0),
    ADD COLUMN IF NOT EXISTS delegated_by               TEXT NULL,
    ADD COLUMN IF NOT EXISTS bound_resource_urn         TEXT NULL,
    ADD COLUMN IF NOT EXISTS elevated_permissions       TEXT[] NOT NULL DEFAULT '{}',
    ADD COLUMN IF NOT EXISTS disallowed_task_completers TEXT[] NOT NULL DEFAULT '{}',
    ADD COLUMN IF NOT EXISTS disallowed_users           TEXT[] NOT NULL DEFAULT '{}',
    ADD COLUMN IF NOT EXISTS disallowed_groups          TEXT[] NOT NULL DEFAULT '{}',
    ADD COLUMN IF NOT EXISTS required_same_actor_id     TEXT NULL;

CREATE INDEX IF NOT EXISTS idx_work_items_claimed_sla
    ON work_items (tenant_id, claimed_at)
    WHERE status = 'ACTIVE' AND claimed_at IS NOT NULL AND claim_sla_seconds IS NOT NULL;

CREATE TABLE IF NOT EXISTS process_instance_task_completions (
    tenant_id    TEXT NOT NULL,
    instance_id  TEXT NOT NULL,
    node_id      TEXT NOT NULL,
    work_item_id TEXT NOT NULL,
    completed_by TEXT NOT NULL,
    completed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, instance_id, node_id, work_item_id)
);

CREATE INDEX IF NOT EXISTS idx_pitc_tenant_instance
    ON process_instance_task_completions (tenant_id, instance_id, node_id);

ALTER TABLE process_instance_task_completions ENABLE ROW LEVEL SECURITY;
ALTER TABLE process_instance_task_completions FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS p_tenant_isolation_pitc ON process_instance_task_completions;
CREATE POLICY p_tenant_isolation_pitc ON process_instance_task_completions
    AS PERMISSIVE FOR ALL
    USING (tenant_id = NULLIF(current_setting('app.current_tenant', true), ''))
    WITH CHECK (tenant_id = NULLIF(current_setting('app.current_tenant', true), ''));
