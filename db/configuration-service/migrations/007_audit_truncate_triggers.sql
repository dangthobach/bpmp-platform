-- Phase 0 (WP0.4): Enforce BEFORE TRUNCATE statement trigger on configuration_audit.

CREATE OR REPLACE FUNCTION configuration_reject_audit_truncate()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION '% is strictly append-only (operation: %)', TG_TABLE_NAME, TG_OP;
END;
$$;

DROP TRIGGER IF EXISTS trg_configuration_audit_no_truncate ON configuration_audit;
CREATE TRIGGER trg_configuration_audit_no_truncate
    BEFORE TRUNCATE ON configuration_audit
    FOR EACH STATEMENT EXECUTE FUNCTION configuration_reject_audit_truncate();
ALTER TABLE configuration_audit ENABLE ALWAYS TRIGGER trg_configuration_audit_no_truncate;
