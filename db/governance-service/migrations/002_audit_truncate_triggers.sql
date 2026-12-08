-- Phase 0 (WP0.4): Enforce BEFORE TRUNCATE statement trigger on governance_service_audit.

CREATE OR REPLACE FUNCTION governance_reject_audit_truncate()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION '% is strictly append-only (operation: %)', TG_TABLE_NAME, TG_OP;
END;
$$;

DROP TRIGGER IF EXISTS trg_governance_service_audit_no_truncate ON governance_service_audit;
CREATE TRIGGER trg_governance_service_audit_no_truncate
    BEFORE TRUNCATE ON governance_service_audit
    FOR EACH STATEMENT EXECUTE FUNCTION governance_reject_audit_truncate();
ALTER TABLE governance_service_audit ENABLE ALWAYS TRIGGER trg_governance_service_audit_no_truncate;
