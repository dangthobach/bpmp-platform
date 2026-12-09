-- Phase 4 (WP4.2 / Authorization.md §4):
-- Compliance-grade Tamper-Evident Append-Only Audit Log with per-tenant SHA-256 hash chaining,
-- monthly RANGE partitioning, advisory-lock fork prevention, impersonator_id tracking,
-- FORCE RLS on every child partition, and BEFORE UPDATE/DELETE + BEFORE TRUNCATE (ENABLE ALWAYS) triggers.

CREATE EXTENSION IF NOT EXISTS pgcrypto;

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'audit_owner') THEN
        CREATE ROLE audit_owner NOLOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'app_runtime') THEN
        CREATE ROLE app_runtime NOLOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE;
    END IF;
END $$;

CREATE SCHEMA IF NOT EXISTS audit AUTHORIZATION audit_owner;
REVOKE ALL ON SCHEMA audit FROM PUBLIC;
GRANT USAGE ON SCHEMA audit TO app_runtime;

CREATE TABLE IF NOT EXISTS audit.audit_events (
    tenant_id       UUID NOT NULL,
    seq_no          BIGINT NOT NULL,
    event_id        UUID NOT NULL,
    occurred_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    txn_id          TEXT NOT NULL,
    actor_id        TEXT NOT NULL,
    impersonator_id TEXT NULL,
    action          TEXT NOT NULL,
    resource_urn    TEXT NOT NULL,
    decision        VARCHAR(16) NOT NULL CHECK (decision IN ('ALLOW', 'DENY', 'MUTATED')),
    payload_diff    JSONB NOT NULL,
    prev_hash       CHAR(64) NOT NULL,
    row_hash        CHAR(64) NOT NULL,
    PRIMARY KEY (tenant_id, occurred_at, seq_no)
) PARTITION BY RANGE (occurred_at);

ALTER TABLE audit.audit_events OWNER TO audit_owner;
REVOKE ALL ON TABLE audit.audit_events FROM PUBLIC;
GRANT SELECT ON TABLE audit.audit_events TO app_runtime;

-- CRITICAL: PostgreSQL evaluates RLS policies on the parent partitioned table when
-- queries target audit.audit_events. Enable & FORCE RLS on the parent AND grant
-- audit_owner explicit access so SECURITY DEFINER functions operate under FORCE RLS.
ALTER TABLE audit.audit_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE audit.audit_events FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS p_audit_read_parent ON audit.audit_events;
CREATE POLICY p_audit_read_parent ON audit.audit_events
    FOR SELECT TO app_runtime
    USING (tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid);
DROP POLICY IF EXISTS p_audit_owner_all_parent ON audit.audit_events;
CREATE POLICY p_audit_owner_all_parent ON audit.audit_events
    FOR ALL TO audit_owner
    USING (true)
    WITH CHECK (true);

CREATE OR REPLACE FUNCTION audit.reject_mutation()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION 'audit.audit_events is strictly append-only (table: %, operation: %)', TG_TABLE_NAME, TG_OP;
END;
$$;

-- Automated partition builder: guarantees EVERY monthly child partition has FORCE RLS + Row & Statement TRUNCATE triggers.
CREATE OR REPLACE FUNCTION audit.ensure_month_partition(p_month_start DATE)
RETURNS TEXT
LANGUAGE plpgsql
AS $$
DECLARE
    v_start   TIMESTAMPTZ := date_trunc('month', p_month_start)::timestamptz;
    v_end     TIMESTAMPTZ := (date_trunc('month', p_month_start) + INTERVAL '1 month')::timestamptz;
    v_suffix  TEXT := to_char(v_start AT TIME ZONE 'UTC', '"y"YYYY"m"MM');
    v_part    TEXT := 'audit_events_' || v_suffix;
    v_fq      TEXT := format('audit.%I', v_part);
BEGIN
    IF to_regclass(v_fq) IS NULL THEN
        EXECUTE format(
            'CREATE TABLE audit.%I PARTITION OF audit.audit_events FOR VALUES FROM (%L) TO (%L)',
            v_part, v_start, v_end
        );
        EXECUTE format('ALTER TABLE audit.%I OWNER TO audit_owner', v_part);
    END IF;

    EXECUTE format('REVOKE ALL ON TABLE audit.%I FROM PUBLIC', v_part);
    EXECUTE format('GRANT SELECT ON TABLE audit.%I TO app_runtime', v_part);
    EXECUTE format('ALTER TABLE audit.%I ENABLE ROW LEVEL SECURITY', v_part);
    EXECUTE format('ALTER TABLE audit.%I FORCE ROW LEVEL SECURITY', v_part);

    EXECUTE format('DROP POLICY IF EXISTS p_audit_read_%s ON audit.%I', v_suffix, v_part);
    EXECUTE format(
        'CREATE POLICY p_audit_read_%s ON audit.%I FOR SELECT TO app_runtime USING (tenant_id = NULLIF(current_setting(''app.current_tenant'', true), '''')::uuid)',
        v_suffix, v_part
    );
    EXECUTE format('DROP POLICY IF EXISTS p_audit_owner_all_%s ON audit.%I', v_suffix, v_part);
    EXECUTE format(
        'CREATE POLICY p_audit_owner_all_%s ON audit.%I FOR ALL TO audit_owner USING (true) WITH CHECK (true)',
        v_suffix, v_part
    );

    EXECUTE format('DROP TRIGGER IF EXISTS trg_no_update_delete_%s ON audit.%I', v_suffix, v_part);
    EXECUTE format(
        'CREATE TRIGGER trg_no_update_delete_%s BEFORE UPDATE OR DELETE ON audit.%I FOR EACH ROW EXECUTE FUNCTION audit.reject_mutation()',
        v_suffix, v_part
    );

    EXECUTE format('DROP TRIGGER IF EXISTS trg_no_truncate_%s ON audit.%I', v_suffix, v_part);
    EXECUTE format(
        'CREATE TRIGGER trg_no_truncate_%s BEFORE TRUNCATE ON audit.%I FOR EACH STATEMENT EXECUTE FUNCTION audit.reject_mutation()',
        v_suffix, v_part
    );
    EXECUTE format('ALTER TABLE audit.%I ENABLE ALWAYS TRIGGER trg_no_truncate_%s', v_part, v_suffix);

    RETURN v_fq;
END;
$$;

-- Append-only writer with per-tenant transaction advisory lock preventing concurrent hash chain forks.
CREATE OR REPLACE FUNCTION audit.append_event(
    p_tenant_id       UUID,
    p_txn_id          TEXT,
    p_actor_id        TEXT,
    p_impersonator_id TEXT,
    p_action          TEXT,
    p_resource_urn    TEXT,
    p_decision        TEXT,
    p_payload         JSONB
) RETURNS CHAR(64)
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, audit, public
AS $$
DECLARE
    v_session_tenant UUID;
    v_last_seq  BIGINT := 0;
    v_prev_hash CHAR(64) := repeat('0', 64);
    v_new_seq   BIGINT;
    v_now       TIMESTAMPTZ := now();
    v_event_id  UUID := gen_random_uuid();
    v_row_hash  CHAR(64);
    v_canonical TEXT;
BEGIN
    -- Fail-closed tenant binding: caller cannot spoof audit rows for another tenant.
    v_session_tenant := NULLIF(current_setting('app.current_tenant', true), '')::uuid;
    IF v_session_tenant IS NULL OR v_session_tenant <> p_tenant_id THEN
        RAISE EXCEPTION 'audit.append_event tenant mismatch or missing app.current_tenant';
    END IF;

    PERFORM pg_advisory_xact_lock(hashtext('audit_chain:' || p_tenant_id::text));
    PERFORM audit.ensure_month_partition(v_now::date);

    SELECT seq_no, row_hash INTO v_last_seq, v_prev_hash
    FROM audit.audit_events
    WHERE tenant_id = p_tenant_id
    ORDER BY occurred_at DESC, seq_no DESC
    LIMIT 1;

    IF NOT FOUND THEN
        v_last_seq  := 0;
        v_prev_hash := repeat('0', 64);
    END IF;

    v_new_seq := v_last_seq + 1;
    v_canonical := concat_ws('|',
        'bpmp.audit.v1',
        p_tenant_id::text,
        v_new_seq::text,
        to_char(v_now AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
        p_txn_id,
        p_actor_id,
        COALESCE(p_impersonator_id, ''),
        p_action,
        p_resource_urn,
        p_decision,
        p_payload::text
    );
    v_row_hash := encode(digest(v_prev_hash || v_canonical, 'sha256'), 'hex');

    INSERT INTO audit.audit_events (
        tenant_id, seq_no, event_id, occurred_at, txn_id, actor_id,
        impersonator_id, action, resource_urn, decision, payload_diff, prev_hash, row_hash
    ) VALUES (
        p_tenant_id, v_new_seq, v_event_id, v_now, p_txn_id, p_actor_id,
        p_impersonator_id, p_action, p_resource_urn, p_decision, p_payload, v_prev_hash, v_row_hash
    );

    RETURN v_row_hash;
END;
$$;

ALTER FUNCTION audit.append_event(UUID, TEXT, TEXT, TEXT, TEXT, TEXT, TEXT, JSONB) OWNER TO audit_owner;
REVOKE ALL ON FUNCTION audit.append_event(UUID, TEXT, TEXT, TEXT, TEXT, TEXT, TEXT, JSONB) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION audit.append_event(UUID, TEXT, TEXT, TEXT, TEXT, TEXT, TEXT, JSONB) TO app_runtime;

-- Lock-free Transactional Outbox for high-throughput tenants (e.g. single-bank PDMS)
-- so business transactions never contend on per-tenant advisory locks; an async single-writer
-- drains audit_outbox in batches into audit.audit_events.
CREATE TABLE IF NOT EXISTS audit.audit_outbox (
    outbox_id       BIGSERIAL PRIMARY KEY,
    tenant_id       UUID NOT NULL,
    occurred_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    txn_id          TEXT NOT NULL,
    actor_id        TEXT NOT NULL,
    impersonator_id TEXT NULL,
    action          TEXT NOT NULL,
    resource_urn    TEXT NOT NULL,
    decision        VARCHAR(16) NOT NULL CHECK (decision IN ('ALLOW', 'DENY', 'MUTATED')),
    payload_diff    JSONB NOT NULL,
    flushed_at      TIMESTAMPTZ NULL
);
ALTER TABLE audit.audit_outbox OWNER TO audit_owner;
REVOKE ALL ON TABLE audit.audit_outbox FROM PUBLIC;
GRANT INSERT, SELECT ON TABLE audit.audit_outbox TO app_runtime;
GRANT USAGE, SELECT ON SEQUENCE audit.audit_outbox_outbox_id_seq TO app_runtime;
ALTER TABLE audit.audit_outbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE audit.audit_outbox FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS p_audit_outbox_runtime ON audit.audit_outbox;
CREATE POLICY p_audit_outbox_runtime ON audit.audit_outbox
    FOR ALL TO app_runtime
    USING (tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid);
DROP POLICY IF EXISTS p_audit_outbox_owner ON audit.audit_outbox;
CREATE POLICY p_audit_outbox_owner ON audit.audit_outbox
    FOR ALL TO audit_owner
    USING (true)
    WITH CHECK (true);
CREATE INDEX IF NOT EXISTS idx_audit_outbox_unflushed
    ON audit.audit_outbox (tenant_id, outbox_id)
    WHERE flushed_at IS NULL;

-- Continuous SHA-256 hash chain verifier for compliance & CI tamper detection.
CREATE OR REPLACE FUNCTION audit.verify_chain(p_tenant_id UUID)
RETURNS TABLE (valid BOOLEAN, checked_rows BIGINT, broken_at_seq BIGINT, head_hash CHAR(64))
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, audit, public
AS $$
DECLARE
    v_session_tenant UUID;
    rec         RECORD;
    v_expected  CHAR(64) := repeat('0', 64);
    v_calc      CHAR(64);
    v_canonical TEXT;
    v_count     BIGINT := 0;
BEGIN
    v_session_tenant := NULLIF(current_setting('app.current_tenant', true), '')::uuid;
    IF v_session_tenant IS NOT NULL AND v_session_tenant <> p_tenant_id THEN
        RAISE EXCEPTION 'audit.verify_chain tenant mismatch';
    END IF;
    FOR rec IN
        SELECT seq_no, occurred_at, txn_id, actor_id, impersonator_id,
               action, resource_urn, decision, payload_diff, prev_hash, row_hash
        FROM audit.audit_events
        WHERE tenant_id = p_tenant_id
        ORDER BY seq_no ASC
    LOOP
        v_count := v_count + 1;
        IF rec.seq_no <> v_count OR rec.prev_hash <> v_expected THEN
            RETURN QUERY SELECT FALSE, v_count, rec.seq_no, v_expected;
            RETURN;
        END IF;
        v_canonical := concat_ws('|',
            'bpmp.audit.v1',
            p_tenant_id::text,
            rec.seq_no::text,
            to_char(rec.occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
            rec.txn_id,
            rec.actor_id,
            COALESCE(rec.impersonator_id, ''),
            rec.action,
            rec.resource_urn,
            rec.decision,
            rec.payload_diff::text
        );
        v_calc := encode(digest(rec.prev_hash || v_canonical, 'sha256'), 'hex');
        IF v_calc <> rec.row_hash THEN
            RETURN QUERY SELECT FALSE, v_count, rec.seq_no, v_expected;
            RETURN;
        END IF;
        v_expected := rec.row_hash;
    END LOOP;

    RETURN QUERY SELECT TRUE, v_count, NULL::BIGINT, v_expected;
END;
$$;

ALTER FUNCTION audit.verify_chain(UUID) OWNER TO audit_owner;
REVOKE ALL ON FUNCTION audit.verify_chain(UUID) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION audit.verify_chain(UUID) TO app_runtime;

-- Pre-provision current and next 2 monthly partitions with FORCE RLS + triggers
SELECT audit.ensure_month_partition(date_trunc('month', now())::date);
SELECT audit.ensure_month_partition((date_trunc('month', now()) + INTERVAL '1 month')::date);
SELECT audit.ensure_month_partition((date_trunc('month', now()) + INTERVAL '2 months')::date);
