-- Phase 1 (P1.6 / AD-2): Local read-only replica of org_unit_closure synchronized via Kafka
-- (bpmp.org.events.v1) from authz-app so Dynamic Tasklist tree queries execute EXISTS(...)
-- inside human_db with O(1) B-tree lookup without violating ADR-004 (DB-per-bounded-context).

CREATE TABLE IF NOT EXISTS org_unit_closure (
    tenant_id      TEXT        NOT NULL,
    org_id         TEXT        NOT NULL,
    ancestor_id    TEXT        NOT NULL,
    descendant_id  TEXT        NOT NULL,
    depth          INT         NOT NULL CHECK (depth >= 0),
    org_version    BIGINT      NOT NULL DEFAULT 1,
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, ancestor_id, descendant_id)
);

CREATE INDEX IF NOT EXISTS idx_human_org_closure_ancestor
    ON org_unit_closure (tenant_id, ancestor_id, descendant_id);

CREATE INDEX IF NOT EXISTS idx_human_org_closure_descendant
    ON org_unit_closure (tenant_id, descendant_id, ancestor_id);

CREATE INDEX IF NOT EXISTS idx_human_org_closure_org
    ON org_unit_closure (tenant_id, org_id);

ALTER TABLE org_unit_closure ENABLE ROW LEVEL SECURITY;
ALTER TABLE org_unit_closure FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS p_tenant_isolation_org_unit_closure ON org_unit_closure;
CREATE POLICY p_tenant_isolation_org_unit_closure ON org_unit_closure
    AS PERMISSIVE FOR ALL
    USING (tenant_id = NULLIF(current_setting('app.current_tenant', true), ''))
    WITH CHECK (tenant_id = NULLIF(current_setting('app.current_tenant', true), ''));
