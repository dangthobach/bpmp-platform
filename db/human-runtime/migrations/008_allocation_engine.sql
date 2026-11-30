BEGIN;

-- Slice 1 (Hardened): Allocation Engine consolidated into human-runtime (human_db).
-- Strict UUID identity (tenant_id UUID, id UUID), optimal bounded column types,
-- tenant-scoped composite foreign keys, and domain-logic CHECK constraints.

CREATE TABLE IF NOT EXISTS allocation_groups (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    group_code VARCHAR(64) NOT NULL,
    name VARCHAR(200) NOT NULL,
    active_status VARCHAR(16) NOT NULL DEFAULT 'ACTIVE' CHECK (active_status IN ('ACTIVE', 'DEACTIVE')),
    limit_check BOOLEAN NOT NULL DEFAULT FALSE,
    reset_counter_by_day BOOLEAN NOT NULL DEFAULT TRUE,
    time_reset_counter TIME,
    timezone VARCHAR(64) NOT NULL DEFAULT 'Asia/Ho_Chi_Minh',
    last_counter_reset_date DATE,
    row_version BIGINT NOT NULL DEFAULT 1 CHECK (row_version > 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    created_by VARCHAR(128) NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_by VARCHAR(128) NOT NULL,
    is_deleted BOOLEAN NOT NULL DEFAULT FALSE,
    deleted_at TIMESTAMPTZ,
    deleted_by VARCHAR(128),
    delete_reason VARCHAR(500),
    PRIMARY KEY (tenant_id, id),
    CHECK (length(trim(group_code)) > 0 AND length(trim(name)) > 0),
    CHECK (NOT reset_counter_by_day OR time_reset_counter IS NOT NULL),
    CHECK ((is_deleted AND deleted_at IS NOT NULL AND deleted_by IS NOT NULL AND delete_reason IS NOT NULL)
        OR (NOT is_deleted AND deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL))
);

CREATE UNIQUE INDEX IF NOT EXISTS uidx_allocation_groups_tenant_code
    ON allocation_groups (tenant_id, group_code)
    WHERE NOT is_deleted;

CREATE TABLE IF NOT EXISTS allocation_group_scopes (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    allocation_group_id UUID NOT NULL,
    workflow_type VARCHAR(128) NOT NULL,
    queue_code VARCHAR(128) NOT NULL,
    active_status VARCHAR(16) NOT NULL DEFAULT 'ACTIVE' CHECK (active_status IN ('ACTIVE', 'DEACTIVE')),
    row_version BIGINT NOT NULL DEFAULT 1 CHECK (row_version > 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    created_by VARCHAR(128) NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_by VARCHAR(128) NOT NULL,
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, allocation_group_id, workflow_type, queue_code),
    CHECK (length(trim(workflow_type)) > 0 AND length(trim(queue_code)) > 0),
    FOREIGN KEY (tenant_id, allocation_group_id)
        REFERENCES allocation_groups (tenant_id, id) ON DELETE RESTRICT
);

CREATE TABLE IF NOT EXISTS allocation_users (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    allocation_group_id UUID NOT NULL,
    actor_id VARCHAR(128) NOT NULL,
    source_group_code VARCHAR(128),
    active_status VARCHAR(16) NOT NULL DEFAULT 'ACTIVE' CHECK (active_status IN ('ACTIVE', 'DEACTIVE')),
    auto_active_at TIMESTAMPTZ,
    auto_deactive_at TIMESTAMPTZ,
    limit_case INTEGER CHECK (limit_case IS NULL OR limit_case >= 0),
    total_count INTEGER NOT NULL DEFAULT 0 CHECK (total_count >= 0),
    last_assigned_at TIMESTAMPTZ,
    row_version BIGINT NOT NULL DEFAULT 1 CHECK (row_version > 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    created_by VARCHAR(128) NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_by VARCHAR(128) NOT NULL,
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, allocation_group_id, actor_id),
    CHECK (length(trim(actor_id)) > 0),
    CHECK (auto_active_at IS NULL OR auto_deactive_at IS NULL OR auto_active_at <> auto_deactive_at),
    FOREIGN KEY (tenant_id, allocation_group_id)
        REFERENCES allocation_groups (tenant_id, id) ON DELETE RESTRICT
);

CREATE INDEX IF NOT EXISTS idx_allocation_users_round_robin
    ON allocation_users (tenant_id, allocation_group_id, active_status, total_count ASC, last_assigned_at ASC NULLS FIRST, actor_id ASC);

CREATE INDEX IF NOT EXISTS idx_allocation_users_schedule
    ON allocation_users (auto_active_at, auto_deactive_at)
    WHERE auto_active_at IS NOT NULL OR auto_deactive_at IS NOT NULL;

CREATE TABLE IF NOT EXISTS allocation_cutoff_rules (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    allocation_group_id UUID NOT NULL,
    active_status VARCHAR(16) NOT NULL DEFAULT 'ACTIVE' CHECK (active_status IN ('ACTIVE', 'DEACTIVE')),
    day_type VARCHAR(16) CHECK (day_type IN ('EVERYDAY', 'WORKING_DAY', 'WEEKEND')),
    specific_date DATE,
    active_time TIME NOT NULL,
    deactive_time TIME NOT NULL,
    row_version BIGINT NOT NULL DEFAULT 1 CHECK (row_version > 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    created_by VARCHAR(128) NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_by VARCHAR(128) NOT NULL,
    PRIMARY KEY (tenant_id, id),
    CHECK ((specific_date IS NOT NULL) <> (day_type IS NOT NULL)),
    CHECK (active_time < deactive_time),
    FOREIGN KEY (tenant_id, allocation_group_id)
        REFERENCES allocation_groups (tenant_id, id) ON DELETE RESTRICT
);

CREATE TABLE IF NOT EXISTS allocation_group_roles (
    tenant_id UUID NOT NULL,
    allocation_group_id UUID NOT NULL,
    subject_type VARCHAR(16) NOT NULL CHECK (subject_type IN ('USER', 'GROUP')),
    subject_id VARCHAR(128) NOT NULL,
    role VARCHAR(16) NOT NULL CHECK (role IN ('LEADER', 'VIEWER')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    created_by VARCHAR(128) NOT NULL,
    PRIMARY KEY (tenant_id, allocation_group_id, subject_type, subject_id),
    CHECK (length(trim(subject_id)) > 0),
    FOREIGN KEY (tenant_id, allocation_group_id)
        REFERENCES allocation_groups (tenant_id, id) ON DELETE RESTRICT
);

CREATE TABLE IF NOT EXISTS allocation_late_queue (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    allocation_group_id UUID NOT NULL,
    application_id VARCHAR(128) NOT NULL,
    work_item_id VARCHAR(128) NOT NULL,
    pre_assignee VARCHAR(128),
    status VARCHAR(24) NOT NULL DEFAULT 'PENDING' CHECK (status IN ('PENDING', 'ASSIGNED', 'FAILED_TERMINAL', 'CANCELLED')),
    attempts SMALLINT NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    next_attempt_at TIMESTAMPTZ NOT NULL,
    lease_owner VARCHAR(128),
    lease_until TIMESTAMPTZ,
    last_error VARCHAR(500),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, work_item_id),
    CHECK ((lease_owner IS NULL) = (lease_until IS NULL)),
    CHECK (status = 'PENDING' OR (lease_owner IS NULL AND lease_until IS NULL)),
    FOREIGN KEY (tenant_id, allocation_group_id)
        REFERENCES allocation_groups (tenant_id, id) ON DELETE RESTRICT
);

CREATE INDEX IF NOT EXISTS idx_allocation_late_queue_ready
    ON allocation_late_queue (next_attempt_at, id)
    WHERE status = 'PENDING';

CREATE TABLE IF NOT EXISTS case_allocation_history (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    allocation_group_id UUID NOT NULL,
    application_id VARCHAR(128) NOT NULL,
    work_item_id VARCHAR(128) NOT NULL,
    assigned_actor_id VARCHAR(128),
    action VARCHAR(24) NOT NULL CHECK (action IN ('AUTO_ASSIGN', 'MANUAL_ASSIGN', 'UNASSIGN', 'LATE_RETRY')),
    status VARCHAR(24) NOT NULL CHECK (status IN ('SUCCESS', 'FAILED', 'ALLOCATION_LATE')),
    reason VARCHAR(500),
    processed_by VARCHAR(128) NOT NULL,
    correlation_id VARCHAR(128) NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, id),
    CHECK (status <> 'SUCCESS' OR assigned_actor_id IS NOT NULL),
    FOREIGN KEY (tenant_id, allocation_group_id)
        REFERENCES allocation_groups (tenant_id, id) ON DELETE RESTRICT
);

CREATE INDEX IF NOT EXISTS idx_case_allocation_history_group_time
    ON case_allocation_history (tenant_id, allocation_group_id, created_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_case_allocation_history_app
    ON case_allocation_history (tenant_id, application_id, created_at DESC);

CREATE OR REPLACE FUNCTION reject_allocation_history_mutation() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'case_allocation_history is append-only';
END;
$$;

DROP TRIGGER IF EXISTS case_allocation_history_immutable ON case_allocation_history;
CREATE TRIGGER case_allocation_history_immutable
BEFORE UPDATE OR DELETE ON case_allocation_history
FOR EACH ROW EXECUTE FUNCTION reject_allocation_history_mutation();

COMMIT;
