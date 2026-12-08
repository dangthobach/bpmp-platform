-- Phase 4 (WP4.3 / Authorization.md §5.6):
-- Separate Platform Staff identities (is_platform_staff = true) from tenant_memberships,
-- and enforce Just-in-Time (JIT), ticket-bound, time-boxed (<= 60 min) Break-Glass sessions.

CREATE TABLE IF NOT EXISTS platform_staff_accounts (
    staff_id          UUID PRIMARY KEY,
    username          VARCHAR(128) NOT NULL UNIQUE,
    email             VARCHAR(255) NOT NULL UNIQUE,
    is_platform_staff BOOLEAN NOT NULL DEFAULT TRUE CHECK (is_platform_staff = TRUE),
    require_fido2_mfa BOOLEAN NOT NULL DEFAULT TRUE CHECK (require_fido2_mfa = TRUE),
    is_active         BOOLEAN NOT NULL DEFAULT TRUE,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS break_glass_sessions (
    tenant_id                UUID NOT NULL REFERENCES tenant(id) ON DELETE RESTRICT,
    session_id               UUID NOT NULL,
    staff_id                 UUID NOT NULL REFERENCES platform_staff_accounts(staff_id) ON DELETE RESTRICT,
    support_ticket_id        VARCHAR(128) NOT NULL CHECK (length(trim(support_ticket_id)) >= 3),
    business_reason          TEXT NOT NULL CHECK (length(trim(business_reason)) >= 10),
    access_mode              VARCHAR(24) NOT NULL DEFAULT 'READ_ONLY' CHECK (access_mode IN ('READ_ONLY', 'LIMITED_WRITE')),
    granted_scopes           TEXT[] NOT NULL DEFAULT '{}',
    target_subject_id        TEXT NOT NULL,
    tenant_admin_approved_by UUID NULL,
    status                   VARCHAR(24) NOT NULL DEFAULT 'PENDING_APPROVAL'
        CHECK (status IN ('PENDING_APPROVAL', 'ACTIVE', 'EXPIRED', 'REVOKED')),
    created_at               TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at               TIMESTAMPTZ NOT NULL,
    revoked_at               TIMESTAMPTZ NULL,
    PRIMARY KEY (tenant_id, session_id),
    CONSTRAINT chk_break_glass_ttl_max_60m CHECK (expires_at > created_at AND expires_at <= created_at + INTERVAL '60 minutes')
);

CREATE INDEX IF NOT EXISTS idx_break_glass_active
    ON break_glass_sessions (tenant_id, staff_id, expires_at)
    WHERE status = 'ACTIVE';

ALTER TABLE break_glass_sessions ENABLE ROW LEVEL SECURITY;
ALTER TABLE break_glass_sessions FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS p_tenant_isolation_break_glass ON break_glass_sessions;
CREATE POLICY p_tenant_isolation_break_glass ON break_glass_sessions
    AS PERMISSIVE FOR ALL
    USING (tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid);
