-- Phase 3 (WP3.2 / Authorization.md §5.3): Static Separation of Duties (SSoD) constraints.
-- Prevents any single principal in a tenant from holding two mutually exclusive roles simultaneously.

CREATE TABLE IF NOT EXISTS role_sod_conflicts (
    tenant_id   UUID NOT NULL,
    conflict_id UUID NOT NULL,
    role_a_id   UUID NOT NULL,
    role_b_id   UUID NOT NULL,
    reason      TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, conflict_id),
    CONSTRAINT chk_sod_distinct_roles CHECK (role_a_id <> role_b_id),
    CONSTRAINT uq_sod_role_pair UNIQUE (tenant_id, role_a_id, role_b_id),
    CONSTRAINT fk_sod_role_a FOREIGN KEY (tenant_id, role_a_id)
        REFERENCES role (tenant_id, id) ON DELETE CASCADE,
    CONSTRAINT fk_sod_role_b FOREIGN KEY (tenant_id, role_b_id)
        REFERENCES role (tenant_id, id) ON DELETE CASCADE
);

ALTER TABLE role_sod_conflicts ENABLE ROW LEVEL SECURITY;
ALTER TABLE role_sod_conflicts FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS p_tenant_isolation_role_sod_conflicts ON role_sod_conflicts;
CREATE POLICY p_tenant_isolation_role_sod_conflicts ON role_sod_conflicts
    AS PERMISSIVE FOR ALL
    USING (tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid);

CREATE OR REPLACE FUNCTION enforce_static_sod_on_role_assignment()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
DECLARE
    v_conflict_reason TEXT;
BEGIN
    SELECT c.reason INTO v_conflict_reason
    FROM role_sod_conflicts c
    JOIN role_assignments existing
      ON existing.tenant_id = NEW.tenant_id
     AND existing.principal_type = NEW.principal_type
     AND existing.principal_id = NEW.principal_id
     AND (existing.expires_at IS NULL OR existing.expires_at > now())
    WHERE c.tenant_id = NEW.tenant_id
      AND (
          (c.role_a_id = NEW.role_id AND c.role_b_id = existing.role_id)
          OR (c.role_b_id = NEW.role_id AND c.role_a_id = existing.role_id)
      )
    LIMIT 1;

    IF v_conflict_reason IS NOT NULL THEN
        RAISE EXCEPTION 'SSOD_VIOLATION: conflicting role assignment (%)' , v_conflict_reason
            USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS trg_enforce_ssod_role_assignments ON role_assignments;
CREATE TRIGGER trg_enforce_ssod_role_assignments
    BEFORE INSERT OR UPDATE ON role_assignments
    FOR EACH ROW EXECUTE FUNCTION enforce_static_sod_on_role_assignment();
