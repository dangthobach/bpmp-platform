-- Phase 0 (WP0.4): Enforce BEFORE TRUNCATE statement trigger on notification audit_evidence.

CREATE OR REPLACE FUNCTION notification_reject_audit_truncate()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION '% is strictly append-only (operation: %)', TG_TABLE_NAME, TG_OP;
END;
$$;

DROP TRIGGER IF EXISTS trg_audit_evidence_no_truncate ON audit_evidence;
CREATE TRIGGER trg_audit_evidence_no_truncate
    BEFORE TRUNCATE ON audit_evidence
    FOR EACH STATEMENT EXECUTE FUNCTION notification_reject_audit_truncate();
ALTER TABLE audit_evidence ENABLE ALWAYS TRIGGER trg_audit_evidence_no_truncate;
