-- Migration 021: User UI Preferences, Active Session Registry, Password Reset Audit & RBAC Hot-Path Indexes

-- ─── User UI Preferences (Sidebar pinned nav, recents, workspace UI state) ───

CREATE TABLE IF NOT EXISTS user_ui_preference (
    tenant_id         UUID        NOT NULL REFERENCES tenant(id) ON DELETE RESTRICT,
    user_id           UUID        NOT NULL REFERENCES user_account(id) ON DELETE CASCADE,
    pinned_nav_ids    JSONB       NOT NULL DEFAULT '["nav-create-case","nav-tasklist"]'::jsonb,
    recent_nav_visits JSONB       NOT NULL DEFAULT '[]'::jsonb,
    sidebar_collapsed BOOLEAN     NOT NULL DEFAULT false,
    theme             VARCHAR(16) NOT NULL DEFAULT 'light' CHECK (theme IN ('light', 'dark', 'system')),
    locale            VARCHAR(16) NOT NULL DEFAULT 'vi',
    extra             JSONB       NOT NULL DEFAULT '{}'::jsonb,
    version           BIGINT      NOT NULL DEFAULT 1 CHECK (version >= 1),
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, user_id)
);

CREATE TRIGGER trg_user_ui_preference_updated_at
    BEFORE UPDATE ON user_ui_preference
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- ─── Active User Session Registry (Security & Sessions tab + instant revoke) ─

CREATE TABLE IF NOT EXISTS user_session_registry (
    id                 UUID         PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id          UUID         NOT NULL REFERENCES tenant(id) ON DELETE RESTRICT,
    user_id            UUID         NOT NULL REFERENCES user_account(id) ON DELETE CASCADE,
    session_token_hash VARCHAR(128) NOT NULL UNIQUE,
    device_label       VARCHAR(256) NOT NULL DEFAULT 'Unknown Browser',
    ip_address         VARCHAR(64)  NOT NULL DEFAULT '',
    location_label     VARCHAR(200) NOT NULL DEFAULT '',
    mfa_verified       BOOLEAN      NOT NULL DEFAULT false,
    created_at         TIMESTAMPTZ  NOT NULL DEFAULT now(),
    last_active_at     TIMESTAMPTZ  NOT NULL DEFAULT now(),
    expires_at         TIMESTAMPTZ  NOT NULL,
    revoked_at         TIMESTAMPTZ,
    revoked_by         UUID
);

CREATE INDEX IF NOT EXISTS idx_user_session_registry_active
    ON user_session_registry (tenant_id, user_id, last_active_at DESC)
    WHERE revoked_at IS NULL;

-- ─── Password Reset Audit Ledger (IdP delegation & compliance trail) ─────────

CREATE TABLE IF NOT EXISTS user_password_reset_audit (
    id           UUID         PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id    UUID         NOT NULL REFERENCES tenant(id) ON DELETE RESTRICT,
    user_id      UUID         NOT NULL REFERENCES user_account(id) ON DELETE CASCADE,
    requested_by VARCHAR(200) NOT NULL,
    mode         VARCHAR(32)  NOT NULL DEFAULT 'EMAIL_LINK'
                 CHECK (mode IN ('EMAIL_LINK', 'TEMPORARY_PASSWORD', 'FORCE_UPDATE_ON_LOGIN')),
    reason       TEXT         NOT NULL DEFAULT '',
    status       VARCHAR(32)  NOT NULL DEFAULT 'DISPATCHED'
                 CHECK (status IN ('DISPATCHED', 'COMPLETED', 'FAILED')),
    created_at   TIMESTAMPTZ  NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_user_password_reset_audit_user
    ON user_password_reset_audit (tenant_id, user_id, created_at DESC);

-- ─── High-performance Covering Indexes for Hot-Path ActorContext & RBAC ──────

CREATE INDEX IF NOT EXISTS idx_role_permission_active_covering
    ON role_permission (role_id, permission_id)
    WHERE NOT is_deleted;

CREATE INDEX IF NOT EXISTS idx_user_role_tenant_user_active
    ON user_role (tenant_id, user_id, role_id)
    WHERE NOT is_deleted AND resource_scope_id IS NULL;

CREATE INDEX IF NOT EXISTS idx_permission_tenant_active_code
    ON permission (tenant_id, code)
    WHERE NOT is_deleted;
