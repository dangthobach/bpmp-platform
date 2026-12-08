-- Phase 2 (WP2.2 / Authorization.md §3.3): Adjacency List + Closure Table (org_unit_closure)
-- Eliminates per-request WITH RECURSIVE CTEs while maintaining SQL foreign-key referential integrity.

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'uq_org_node_tenant_id') THEN
        ALTER TABLE org_node ADD CONSTRAINT uq_org_node_tenant_id UNIQUE (tenant_id, id);
    END IF;
END $$;

CREATE TABLE IF NOT EXISTS org_unit_closure (
    tenant_id     UUID NOT NULL,
    org_id        UUID NOT NULL,
    ancestor_id   UUID NOT NULL,
    descendant_id UUID NOT NULL,
    depth         INT NOT NULL CHECK (depth >= 0),
    PRIMARY KEY (tenant_id, ancestor_id, descendant_id),
    CONSTRAINT fk_ouc_ancestor FOREIGN KEY (tenant_id, ancestor_id)
        REFERENCES org_node (tenant_id, id) ON DELETE CASCADE,
    CONSTRAINT fk_ouc_descendant FOREIGN KEY (tenant_id, descendant_id)
        REFERENCES org_node (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_ouc_tenant_ancestor
    ON org_unit_closure (tenant_id, ancestor_id, descendant_id);
CREATE INDEX IF NOT EXISTS idx_ouc_tenant_descendant
    ON org_unit_closure (tenant_id, descendant_id, ancestor_id);
CREATE INDEX IF NOT EXISTS idx_ouc_tenant_org
    ON org_unit_closure (tenant_id, org_id);

ALTER TABLE org_unit_closure ENABLE ROW LEVEL SECURITY;
ALTER TABLE org_unit_closure FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS p_tenant_isolation_org_unit_closure ON org_unit_closure;
CREATE POLICY p_tenant_isolation_org_unit_closure ON org_unit_closure
    AS PERMISSIVE FOR ALL
    USING (
        tenant_id = NULLIF(
            COALESCE(
                NULLIF(current_setting('app.current_tenant', true), ''),
                NULLIF(current_setting('app.tenant_id', true), '')
            ),
            ''
        )::uuid
    )
    WITH CHECK (
        tenant_id = NULLIF(
            COALESCE(
                NULLIF(current_setting('app.current_tenant', true), ''),
                NULLIF(current_setting('app.tenant_id', true), '')
            ),
            ''
        )::uuid
    );

-- Backfill closure entries from existing org_node adjacency list
WITH RECURSIVE closure_seed AS (
    SELECT tenant_id, org_id, id AS ancestor_id, id AS descendant_id, 0 AS depth
    FROM org_node
    UNION ALL
    SELECT c.tenant_id, c.org_id, cs.ancestor_id, c.id AS descendant_id, cs.depth + 1
    FROM closure_seed cs
    JOIN org_node c
      ON c.tenant_id = cs.tenant_id
     AND c.org_id = cs.org_id
     AND c.parent_id = cs.descendant_id
    WHERE cs.depth < 128
)
INSERT INTO org_unit_closure (tenant_id, org_id, ancestor_id, descendant_id, depth)
SELECT tenant_id, org_id, ancestor_id, descendant_id, depth
FROM closure_seed
ON CONFLICT (tenant_id, ancestor_id, descendant_id) DO NOTHING;
