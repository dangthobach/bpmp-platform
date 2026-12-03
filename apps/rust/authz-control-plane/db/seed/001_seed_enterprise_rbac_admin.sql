-- =============================================================================
-- Enterprise RBAC, Resource Registry, Attribute Schema & Full-Access ADMIN Seed
-- =============================================================================
-- Idempotent seed script for `authz-control-plane` PostgreSQL database.
-- Ensures:
--   1. Default enterprise tenant (`ecmbpm`) exists and is active.
--   2. Complete `resource_type` catalog (24 domain resources) with schema_def &
--      `schema_field_registry` mappings so policy/filter evaluation never fails
--      with NOT_FOUND.
--   3. Complete `permission` catalog (every capability enforced across
--      api-gateway, authz-control-plane, authoring-service, human-runtime,
--      projection-service, bpmp-engine, case-service, notification-service,
--      document-adapter, integration-hub, master-data-service, audit-projection,
--      configuration-service, governance-service, cockpit-gateway, organization).
--   4. Enterprise role hierarchy (`SUPER_ADMIN` -> `ADMIN` -> domain roles)
--      with full FK linkage (`role` -> `role_permission` -> `permission`).
--   5. Reusable `fn_sync_admin_role_full_permissions(tenant_id)` function that
--      binds 100% of active tenant permissions to `ADMIN` & `SUPER_ADMIN` and
--      is invoked for every active tenant in the database.
--   6. Standard `tenant_attribute_definition` schema (lowercase keys matching
--      migration 020 regex `^[a-z][a-z0-9._-]{0,63}$`).
--   7. Bootstrap `admin` account assigned `ADMIN` & `SUPER_ADMIN` roles +
--      baseline attributes and UI preferences.
-- =============================================================================

BEGIN;

-- ─── 1. Default Enterprise Tenant ────────────────────────────────────────────

INSERT INTO tenant (id, code, name, is_active, config)
VALUES (
    '00000000-0000-4000-8000-000000000001'::uuid,
    'ecmbpm',
    'ECMBPM Enterprise Platform',
    true,
    '{
        "fail_mode": "DENY",
        "rebac_max_depth": 10,
        "shadow_mode_enabled": false
    }'::jsonb
)
ON CONFLICT (code) DO UPDATE
SET is_active = true,
    is_deleted = false,
    deleted_at = NULL,
    deleted_by = NULL;

-- ─── 2. Helper Function: Synchronize All Enterprise Resources, Permissions,
--        Roles, Role-Permissions, and Attribute Definitions for a Tenant ────

CREATE OR REPLACE FUNCTION fn_bootstrap_tenant_enterprise_rbac(p_tenant_id UUID)
RETURNS TABLE(
    seeded_resources INT,
    seeded_permissions INT,
    seeded_roles INT,
    admin_bindings INT
)
LANGUAGE plpgsql
AS $$
DECLARE
    v_resources    INT := 0;
    v_permissions  INT := 0;
    v_roles        INT := 0;
    v_admin_binds  INT := 0;
    v_role_super   UUID;
    v_role_admin   UUID;
    v_role_org     UUID;
    v_role_arch    UUID;
    v_role_ops     UUID;
    v_role_sup     UUID;
    v_role_user    UUID;
    v_role_auditor UUID;
BEGIN
    -- ── 2A. Resource Types (Layer C) ─────────────────────────────────────────
    WITH resource_catalog(code, name, schema_def) AS (
        VALUES
        ('tenant', 'Tenant Registry', '{"attributes":["code","is_active"],"actions":["read","manage"],"field_mappings":{"code":{"sql":"code"}}}'::jsonb),
        ('organization', 'Organization & Branch Tree', '{"attributes":["branch_id","code","kind","path"],"actions":["read","manage"],"field_mappings":{"branchId":{"sql":"branch_id"}}}'::jsonb),
        ('identity_user', 'Identity User Account', '{"attributes":["username","is_active","branch","region","team"],"actions":["read","manage","assign","revoke"],"field_mappings":{"username":{"sql":"username"}}}'::jsonb),
        ('identity_attribute', 'Dynamic User Attributes', '{"attributes":["attribute_key","value_text","value_int"],"actions":["read","manage","schema_read","schema_manage"],"field_mappings":{"attributeKey":{"sql":"attribute_key"}}}'::jsonb),
        ('identity_session', 'User Active Sessions & Security', '{"attributes":["user_id","mfa_verified","expires_at"],"actions":["read","revoke","reset_password"],"field_mappings":{"userId":{"sql":"user_id"}}}'::jsonb),
        ('authorization_catalog', 'Authorization Catalog & Policy Bundles', '{"attributes":["version_num","state","owner_id"],"actions":["read","write","publish","revoke","owner_register"],"field_mappings":{"state":{"sql":"state"}}}'::jsonb),
        ('user_preference', 'User UI Preferences', '{"attributes":["user_id","theme","locale"],"actions":["read","write"],"field_mappings":{"userId":{"sql":"user_id"}}}'::jsonb),
        ('process_model', 'BPMN Process Model', '{"attributes":["model_key","category","status"],"actions":["query","create","read","update","validate","checkin","deploy","rollback"],"field_mappings":{"modelKey":{"sql":"model_key"}}}'::jsonb),
        ('process_model_draft', 'BPMN Process Draft', '{"attributes":["revision","validation_status"],"actions":["read","update","validate"],"field_mappings":{"revision":{"sql":"revision"}}}'::jsonb),
        ('process_model_version', 'BPMN Process Version', '{"attributes":["version_num","version_tag"],"actions":["query","create","read"],"field_mappings":{"versionNum":{"sql":"version_num"}}}'::jsonb),
        ('decision_model', 'DMN Decision Model', '{"attributes":["model_key","status"],"actions":["query","create","read","update","validate","checkin","evaluate","publish"],"field_mappings":{"modelKey":{"sql":"model_key"}}}'::jsonb),
        ('form_definition', 'Task & Start Form Definition', '{"attributes":["form_key","status"],"actions":["query","create","read","update","validate","publish"],"field_mappings":{"formKey":{"sql":"form_key"}}}'::jsonb),
        ('runtime_deployment', 'Engine Runtime Deployment', '{"attributes":["deployment_id","status"],"actions":["query","create","read","rollback"],"field_mappings":{"status":{"sql":"status"}}}'::jsonb),
        ('workflow_instance', 'Workflow Execution Instance', '{"attributes":["workflow_type","status","branch_id","initiator_actor_id"],"actions":["start","query","complete","trigger"],"field_mappings":{"workflowType":{"sql":"workflow_type"},"branchId":{"sql":"resource_branch_id"}}}'::jsonb),
        ('work_item', 'Human Work Item / Task', '{"attributes":["product_code","application_code","workflow_type","node_id","assignee_id","candidate_group","branch_code","status"],"actions":["read","claim","unclaim","complete","delegate","bulk","assign","admin"],"field_mappings":{"productCode":{"sql":"product_code"},"applicationCode":{"sql":"application_code"},"branchCode":{"sql":"branch_code"}}}'::jsonb),
        ('assignment_policy', 'Work Queue & Assignment Policy', '{"attributes":["workflow_type","node_id","candidate_group"],"actions":["query","manage"],"field_mappings":{"workflowType":{"sql":"workflow_type"}}}'::jsonb),
        ('customer_case', 'Customer Case & Service Offering', '{"attributes":["case_code","product_code","application_code","branch_code","status"],"actions":["read","create","update"],"field_mappings":{"caseCode":{"sql":"case_code"},"branchCode":{"sql":"branch_code"}}}'::jsonb),
        ('notification', 'Notification Inbox, Templates & Providers', '{"attributes":["channel","status","application_id"],"actions":["read","write","send","publish","activate","rollback","override","probe","audit"],"field_mappings":{"channel":{"sql":"channel"}}}'::jsonb),
        ('document', 'Document & Template Storage', '{"attributes":["document_id","case_id","legal_hold"],"actions":["read","write","download","hold"],"field_mappings":{"caseId":{"sql":"case_id"}}}'::jsonb),
        ('integration_endpoint', 'Integration Endpoints & Data Transform', '{"attributes":["endpoint_key","status"],"actions":["read","write","retry","query","admin"],"field_mappings":{"endpointKey":{"sql":"endpoint_key"}}}'::jsonb),
        ('master_data', 'Master Data Management (MDM)', '{"attributes":["dataset_code","version","status"],"actions":["read","write","approve","publish","ack"],"field_mappings":{"datasetCode":{"sql":"dataset_code"}}}'::jsonb),
        ('audit_record', 'Platform & Compliance Audit Log', '{"attributes":["actor_id","action","occurred_at"],"actions":["read","rebuild"],"field_mappings":{"actorId":{"sql":"actor_id"}}}'::jsonb),
        ('configuration_profile', 'Dynamic Runtime Configuration', '{"attributes":["profile_key","state"],"actions":["read","manage"],"field_mappings":{"profileKey":{"sql":"profile_key"}}}'::jsonb),
        ('governance_approval', 'Maker-Checker Governance Approval', '{"attributes":["request_id","status"],"actions":["read","create","decide","submit"],"field_mappings":{"status":{"sql":"status"}}}'::jsonb)
    )
    INSERT INTO resource_type (tenant_id, code, name, schema_def)
    SELECT p_tenant_id, rc.code, rc.name, rc.schema_def
    FROM resource_catalog rc
    ON CONFLICT (tenant_id, code) DO UPDATE
    SET name = EXCLUDED.name,
        schema_def = EXCLUDED.schema_def;

    GET DIAGNOSTICS v_resources = ROW_COUNT;

    -- ── 2B. Schema Field Registry (EC-5) ─────────────────────────────────────
    INSERT INTO schema_field_registry (tenant_id, resource_type, canonical_name, sql_name, data_type, description)
    VALUES
        (p_tenant_id, 'work_item', 'productCode', 'product_code', 'string', 'Business product line code (e.g. NCLOS_GROUP, BGTEE)'),
        (p_tenant_id, 'work_item', 'applicationCode', 'application_code', 'string', 'Business application/sub-process code (e.g. SDD, PSCF)'),
        (p_tenant_id, 'work_item', 'branchCode', 'branch_code', 'string', 'Originating branch code'),
        (p_tenant_id, 'work_item', 'workflowType', 'workflow_type', 'string', 'BPMN process definition key'),
        (p_tenant_id, 'work_item', 'status', 'status', 'enum', 'Work item lifecycle state'),
        (p_tenant_id, 'workflow_instance', 'workflowType', 'workflow_type', 'string', 'BPMN process definition key'),
        (p_tenant_id, 'workflow_instance', 'branchId', 'resource_branch_id', 'string', 'Owning branch identifier'),
        (p_tenant_id, 'customer_case', 'branchCode', 'branch_code', 'string', 'Case owning branch code')
    ON CONFLICT (tenant_id, resource_type, canonical_name) DO NOTHING;

    -- ── 2C. Complete Platform Permission / Capability Catalog ────────────────
    WITH perm_catalog(code, resource_type, action, scope) AS (
        VALUES
        -- Tenant & Organization
        ('tenant.read', 'tenant', 'read', 'all'),
        ('tenant.manage', 'tenant', 'manage', 'all'),
        ('platform.tenant.manage', 'tenant', 'manage', 'all'),
        ('organization.read', 'organization', 'read', 'all'),
        ('organization.manage', 'organization', 'manage', 'all'),

        -- Identity, Roles, Attributes, Sessions & Preferences
        ('identity.user.read', 'identity_user', 'read', 'all'),
        ('identity.profile.manage', 'identity_user', 'manage', 'all'),
        ('identity.role.assign', 'identity_user', 'assign', 'all'),
        ('identity.role.revoke', 'identity_user', 'revoke', 'all'),
        ('identity.attributes.read', 'identity_attribute', 'read', 'all'),
        ('identity.attributes.manage', 'identity_attribute', 'manage', 'all'),
        ('identity.attributes.schema.read', 'identity_attribute', 'schema_read', 'all'),
        ('identity.attributes.schema.manage', 'identity_attribute', 'schema_manage', 'all'),
        ('identity.permissions.read', 'identity_user', 'read', 'all'),
        ('identity.session.read', 'identity_session', 'read', 'all'),
        ('identity.session.revoke', 'identity_session', 'revoke', 'all'),
        ('identity.password.reset', 'identity_session', 'reset_password', 'all'),
        ('identity.actor-context.issue', 'identity_user', 'read', 'all'),
        ('identity.subject.resolve', 'identity_user', 'read', 'all'),
        ('user.preferences.read', 'user_preference', 'read', 'own'),
        ('user.preferences.write', 'user_preference', 'write', 'own'),

        -- Authorization Catalog & Control Plane
        ('authz.catalog.read', 'authorization_catalog', 'read', 'all'),
        ('authz.catalog.write', 'authorization_catalog', 'write', 'all'),
        ('authz.catalog.publish', 'authorization_catalog', 'publish', 'all'),
        ('authz.catalog.owner-register', 'authorization_catalog', 'owner_register', 'all'),
        ('authz.revoke', 'authorization_catalog', 'revoke', 'all'),
        ('authz.filter', 'authorization_catalog', 'read', 'all'),

        -- Authoring: Process Models, Decision Models, Forms, Runtime Deployments
        ('authoring.read', 'process_model', 'read', 'all'),
        ('authoring.write', 'process_model', 'update', 'all'),
        ('authoring.listProcessModel', 'process_model', 'query', 'all'),
        ('authoring.createProcessModel', 'process_model', 'create', 'all'),
        ('authoring.getProcessModel', 'process_model', 'read', 'all'),
        ('authoring.getProcessModelDraft', 'process_model_draft', 'read', 'all'),
        ('authoring.saveProcessModelDraft', 'process_model_draft', 'update', 'all'),
        ('authoring.validateProcessModel', 'process_model_draft', 'validate', 'all'),
        ('authoring.checkinProcessModel', 'process_model_version', 'create', 'all'),
        ('authoring.listProcessModelVersions', 'process_model_version', 'query', 'all'),
        ('authoring.getProcessModelVersion', 'process_model_version', 'read', 'all'),
        ('authoring.deployProcessModel', 'runtime_deployment', 'create', 'all'),
        ('authoring.listRuntimeDeployments', 'runtime_deployment', 'query', 'all'),
        ('authoring.getRuntimeDeployment', 'runtime_deployment', 'read', 'all'),
        ('authoring.rollbackRuntimeDeployment', 'runtime_deployment', 'rollback', 'all'),
        ('authoring.listDecisionModel', 'decision_model', 'query', 'all'),
        ('authoring.createDecisionModel', 'decision_model', 'create', 'all'),
        ('authoring.getDecisionModel', 'decision_model', 'read', 'all'),
        ('authoring.getDecisionModelDraft', 'decision_model', 'read', 'all'),
        ('authoring.saveDecisionModelDraft', 'decision_model', 'update', 'all'),
        ('authoring.validateDecisionModel', 'decision_model', 'validate', 'all'),
        ('authoring.checkinDecisionModel', 'decision_model', 'checkin', 'all'),
        ('authoring.listDecisionModelVersions', 'decision_model', 'query', 'all'),
        ('authoring.getDecisionModelVersion', 'decision_model', 'read', 'all'),
        ('authoring.decision.evaluate', 'decision_model', 'evaluate', 'all'),
        ('authoring.decision.publish', 'decision_model', 'publish', 'all'),
        ('authoring.listForm', 'form_definition', 'query', 'all'),
        ('authoring.createForm', 'form_definition', 'create', 'all'),
        ('authoring.getForm', 'form_definition', 'read', 'all'),
        ('authoring.getPublishedForm', 'form_definition', 'read', 'all'),
        ('authoring.saveFormDraft', 'form_definition', 'update', 'all'),
        ('authoring.validateFormDraft', 'form_definition', 'validate', 'all'),
        ('authoring.publishForm', 'form_definition', 'publish', 'all'),
        ('authoring.listFormVersions', 'form_definition', 'query', 'all'),
        ('authoring.getFormVersion', 'form_definition', 'read', 'all'),

        -- Engine & Projection (Workflows, Operation, Optimize, Monitoring MFE)
        ('process.read', 'workflow_instance', 'query', 'all'),
        ('process.manage', 'workflow_instance', 'trigger', 'all'),
        ('workflow.start', 'workflow_instance', 'start', 'all'),
        ('workflow.query.all', 'workflow_instance', 'query', 'all'),
        ('workflow.query.own', 'workflow_instance', 'query', 'own'),
        ('workflow.boundary.trigger', 'workflow_instance', 'trigger', 'all'),
        ('task.service.complete', 'workflow_instance', 'complete', 'all'),
        ('task.user.complete', 'workflow_instance', 'complete', 'all'),
        ('task.script.complete', 'workflow_instance', 'complete', 'all'),
        ('task.multi_instance.complete', 'workflow_instance', 'complete', 'all'),

        -- Human Runtime, Tasklist, Assignment Policies & Allocation
        ('task.read', 'work_item', 'read', 'all'),
        ('task.claim', 'work_item', 'claim', 'all'),
        ('task.unclaim', 'work_item', 'unclaim', 'all'),
        ('task.complete', 'work_item', 'complete', 'all'),
        ('task.delegate', 'work_item', 'delegate', 'all'),
        ('task.bulk', 'work_item', 'bulk', 'all'),
        ('human.task.read', 'work_item', 'read', 'all'),
        ('human.task.assign', 'work_item', 'assign', 'all'),
        ('human.allocation.read', 'work_item', 'read', 'all'),
        ('human.allocation.assign', 'work_item', 'assign', 'all'),
        ('human.allocation.admin', 'work_item', 'admin', 'all'),
        ('human.assignment-policy.read', 'assignment_policy', 'query', 'all'),
        ('human.assignment-policy.manage', 'assignment_policy', 'manage', 'all'),

        -- Customer Case & Service Offerings
        ('case.read', 'customer_case', 'read', 'all'),
        ('case.create', 'customer_case', 'create', 'all'),

        -- Notification Service (Inbox, Templates, Providers, Rules, Routing, Metrics)
        ('notification.read', 'notification', 'read', 'all'),
        ('notification.manage', 'notification', 'write', 'all'),
        ('notification.inbox', 'notification', 'read', 'own'),
        ('notification.inbox.read', 'notification', 'read', 'own'),
        ('notification.inbox.write', 'notification', 'write', 'own'),
        ('notification.preference.read', 'notification', 'read', 'own'),
        ('notification.preference.write', 'notification', 'write', 'own'),
        ('notification.updateNotificationPreferences', 'notification', 'write', 'own'),
        ('notification.operations.plan', 'notification', 'send', 'all'),
        ('notification.operations.send', 'notification', 'send', 'all'),
        ('notification.operations.test_send', 'notification', 'send', 'all'),
        ('notification.preview.render', 'notification', 'read', 'all'),
        ('notification.template.read', 'notification', 'read', 'all'),
        ('notification.template.write', 'notification', 'write', 'all'),
        ('notification.template.validate', 'notification', 'read', 'all'),
        ('notification.template.batch', 'notification', 'write', 'all'),
        ('notification.template.publish', 'notification', 'publish', 'all'),
        ('notification.release.activate', 'notification', 'activate', 'all'),
        ('notification.release.rollback', 'notification', 'rollback', 'all'),
        ('notification.variable_mapping.read', 'notification', 'read', 'all'),
        ('notification.rule.read', 'notification', 'read', 'all'),
        ('notification.rule.write', 'notification', 'write', 'all'),
        ('notification.rule.activate', 'notification', 'activate', 'all'),
        ('notification.application.read', 'notification', 'read', 'all'),
        ('notification.application.write', 'notification', 'write', 'all'),
        ('notification.application.rotate_key', 'notification', 'write', 'all'),
        ('notification.provider.read', 'notification', 'read', 'all'),
        ('notification.provider.write', 'notification', 'write', 'all'),
        ('notification.provider.activate', 'notification', 'activate', 'all'),
        ('notification.provider.probe', 'notification', 'probe', 'all'),
        ('notification.breaker.override', 'notification', 'override', 'all'),
        ('notification.breaker.probe', 'notification', 'probe', 'all'),
        ('notification.routing.read', 'notification', 'read', 'all'),
        ('notification.routing.write', 'notification', 'write', 'all'),
        ('notification.delivery.read', 'notification', 'read', 'all'),
        ('notification.delivery.resend', 'notification', 'send', 'all'),
        ('notification.metrics.read', 'notification', 'read', 'all'),
        ('notification.audit.read', 'notification', 'audit', 'all'),

        -- Document Adapter
        ('document.read', 'document', 'read', 'all'),
        ('document.write', 'document', 'write', 'all'),
        ('document.download', 'document', 'download', 'all'),
        ('document.hold', 'document', 'hold', 'all'),

        -- Integration Hub & Data Transform
        ('integration.endpoint.read', 'integration_endpoint', 'read', 'all'),
        ('integration.endpoint.write', 'integration_endpoint', 'write', 'all'),
        ('integration.delivery.read', 'integration_endpoint', 'read', 'all'),
        ('integration.delivery.write', 'integration_endpoint', 'write', 'all'),
        ('integration.delivery.retry', 'integration_endpoint', 'retry', 'all'),
        ('integration.datatransform.query', 'integration_endpoint', 'query', 'all'),
        ('integration.datatransform.admin', 'integration_endpoint', 'admin', 'all'),

        -- Master Data Management (MDM)
        ('mdm.read', 'master_data', 'read', 'all'),
        ('mdm.write', 'master_data', 'write', 'all'),
        ('mdm.approve', 'master_data', 'approve', 'all'),
        ('mdm.publish', 'master_data', 'publish', 'all'),
        ('mdm.ack', 'master_data', 'ack', 'all'),

        -- Audit Projection
        ('audit.read', 'audit_record', 'read', 'all'),
        ('audit.projection.read', 'audit_record', 'read', 'all'),
        ('audit.projection.rebuild', 'audit_record', 'rebuild', 'all'),

        -- Configuration Service (API + Studio MFE)
        ('configuration.read', 'configuration_profile', 'read', 'all'),
        ('configuration.manage', 'configuration_profile', 'manage', 'all'),
        ('configuration.profile.read', 'configuration_profile', 'read', 'all'),
        ('configuration.profile.manage', 'configuration_profile', 'manage', 'all'),

        -- Governance (Maker-Checker)
        ('governance.approval.read', 'governance_approval', 'read', 'all'),
        ('governance.approval.create', 'governance_approval', 'create', 'all'),
        ('governance.approval.decide', 'governance_approval', 'decide', 'all'),
        ('governance.approval.submit', 'governance_approval', 'submit', 'all')
    )
    INSERT INTO permission (tenant_id, code, resource_type, action, scope)
    SELECT p_tenant_id, pc.code, pc.resource_type, pc.action, pc.scope
    FROM perm_catalog pc
    ON CONFLICT (tenant_id, code) DO UPDATE
    SET resource_type = EXCLUDED.resource_type,
        action        = EXCLUDED.action,
        scope         = EXCLUDED.scope;

    GET DIAGNOSTICS v_permissions = ROW_COUNT;

    -- ── 2D. Enterprise Role Hierarchy ────────────────────────────────────────
    INSERT INTO role (tenant_id, code, name, priority)
    VALUES
        (p_tenant_id, 'ADMIN',              'Platform Administrator (Full Access)', 1000),
        (p_tenant_id, 'SUPER_ADMIN',        'Super Administrator (Full Access)',    1100),
        (p_tenant_id, 'organization-admin', 'Organization & IAM Administrator',      900),
        (p_tenant_id, 'PROCESS_ARCHITECT',  'BPMN Process & Decision Architect',     700),
        (p_tenant_id, 'OPS_MANAGER',        'Operations & Task Queue Manager',       650),
        (p_tenant_id, 'CASE_SUPERVISOR',    'Branch Case & Task Supervisor',         500),
        (p_tenant_id, 'AUDITOR',            'Compliance & Security Auditor',         300),
        (p_tenant_id, 'BUSINESS_USER',      'End User / Case Officer',               200)
    ON CONFLICT (tenant_id, code) DO UPDATE
    SET name     = EXCLUDED.name,
        priority = EXCLUDED.priority;

    GET DIAGNOSTICS v_roles = ROW_COUNT;

    SELECT id INTO v_role_admin   FROM role WHERE tenant_id = p_tenant_id AND code = 'ADMIN';
    SELECT id INTO v_role_super   FROM role WHERE tenant_id = p_tenant_id AND code = 'SUPER_ADMIN';
    SELECT id INTO v_role_org     FROM role WHERE tenant_id = p_tenant_id AND code = 'organization-admin';
    SELECT id INTO v_role_arch    FROM role WHERE tenant_id = p_tenant_id AND code = 'PROCESS_ARCHITECT';
    SELECT id INTO v_role_ops     FROM role WHERE tenant_id = p_tenant_id AND code = 'OPS_MANAGER';
    SELECT id INTO v_role_sup     FROM role WHERE tenant_id = p_tenant_id AND code = 'CASE_SUPERVISOR';
    SELECT id INTO v_role_auditor FROM role WHERE tenant_id = p_tenant_id AND code = 'AUDITOR';
    SELECT id INTO v_role_user    FROM role WHERE tenant_id = p_tenant_id AND code = 'BUSINESS_USER';

    -- Establish clean acyclic inheritance links
    UPDATE role SET parent_role_id = v_role_admin WHERE id = v_role_super AND parent_role_id IS DISTINCT FROM v_role_admin;
    UPDATE role SET parent_role_id = v_role_user  WHERE id = v_role_sup   AND parent_role_id IS DISTINCT FROM v_role_user;

    -- ── 2E. Bind 100% of Active Permissions to ADMIN & SUPER_ADMIN ───────────
    INSERT INTO role_permission (role_id, permission_id)
    SELECT r.id, p.id
    FROM role r
    JOIN permission p ON p.tenant_id = r.tenant_id AND NOT p.is_deleted
    WHERE r.tenant_id = p_tenant_id
      AND r.code IN ('ADMIN', 'SUPER_ADMIN')
      AND NOT r.is_deleted
    ON CONFLICT (role_id, permission_id) DO NOTHING;

    GET DIAGNOSTICS v_admin_binds = ROW_COUNT;

    -- ── 2F. Least-Privilege Bindings for Specialized Enterprise Roles ────────
    -- BUSINESS_USER: Self-service Client Portal + Tasklist Inbox + Personal Notifications
    INSERT INTO role_permission (role_id, permission_id)
    SELECT v_role_user, p.id
    FROM permission p
    WHERE p.tenant_id = p_tenant_id AND NOT p.is_deleted
      AND p.code IN (
          'user.preferences.read', 'user.preferences.write',
          'case.read', 'case.create',
          'workflow.start', 'workflow.query.own',
          'task.read', 'task.claim', 'task.unclaim', 'task.complete', 'task.user.complete',
          'human.task.read', 'authoring.getPublishedForm',
          'mdm.read', 'document.read', 'document.write', 'document.download',
          'notification.read', 'notification.inbox', 'notification.inbox.read', 'notification.inbox.write',
          'notification.preference.read', 'notification.preference.write', 'notification.updateNotificationPreferences'
      )
    ON CONFLICT (role_id, permission_id) DO NOTHING;

    -- CASE_SUPERVISOR (inherits BUSINESS_USER + delegation/bulk/branch allocation)
    INSERT INTO role_permission (role_id, permission_id)
    SELECT v_role_sup, p.id
    FROM permission p
    WHERE p.tenant_id = p_tenant_id AND NOT p.is_deleted
      AND p.code IN (
          'task.delegate', 'task.bulk', 'human.task.assign',
          'human.allocation.read', 'human.allocation.assign',
          'workflow.query.all', 'audit.read', 'organization.read'
      )
    ON CONFLICT (role_id, permission_id) DO NOTHING;

    -- PROCESS_ARCHITECT (Modeler, Decision, Forms, Deploy, Optimize)
    INSERT INTO role_permission (role_id, permission_id)
    SELECT v_role_arch, p.id
    FROM permission p
    WHERE p.tenant_id = p_tenant_id AND NOT p.is_deleted
      AND (
          p.code LIKE 'authoring.%'
          OR p.code IN (
              'user.preferences.read', 'user.preferences.write',
              'workflow.query.all', 'workflow.start',
              'mdm.read', 'organization.read', 'governance.approval.read', 'governance.approval.create',
              'notification.inbox.read', 'notification.read'
          )
      )
    ON CONFLICT (role_id, permission_id) DO NOTHING;

    -- OPS_MANAGER (Operation, Task Management, Allocation, Notification, Integration)
    INSERT INTO role_permission (role_id, permission_id)
    SELECT v_role_ops, p.id
    FROM permission p
    WHERE p.tenant_id = p_tenant_id AND NOT p.is_deleted
      AND (
          p.code LIKE 'human.%'
          OR p.code LIKE 'task.%'
          OR p.code LIKE 'notification.%'
          OR p.code LIKE 'integration.%'
          OR p.code IN (
              'user.preferences.read', 'user.preferences.write',
              'workflow.query.all', 'workflow.start', 'workflow.boundary.trigger',
              'case.read', 'case.create', 'mdm.read', 'audit.read', 'audit.projection.read',
              'organization.read', 'document.read', 'document.download', 'configuration.read'
          )
      )
    ON CONFLICT (role_id, permission_id) DO NOTHING;

    -- organization-admin (IAM, Roles, Attributes, Access Catalog, Tenant, Org, MDM, Config)
    INSERT INTO role_permission (role_id, permission_id)
    SELECT v_role_org, p.id
    FROM permission p
    WHERE p.tenant_id = p_tenant_id AND NOT p.is_deleted
      AND (
          p.code LIKE 'identity.%'
          OR p.code LIKE 'authz.%'
          OR p.code LIKE 'organization.%'
          OR p.code LIKE 'tenant.%'
          OR p.code LIKE 'mdm.%'
          OR p.code LIKE 'configuration.%'
          OR p.code LIKE 'governance.%'
          OR p.code LIKE 'audit.%'
          OR p.code IN ('user.preferences.read', 'user.preferences.write', 'notification.inbox.read', 'notification.read')
      )
    ON CONFLICT (role_id, permission_id) DO NOTHING;

    -- AUDITOR (Read-only across all domains)
    INSERT INTO role_permission (role_id, permission_id)
    SELECT v_role_auditor, p.id
    FROM permission p
    WHERE p.tenant_id = p_tenant_id AND NOT p.is_deleted
      AND (
          p.code LIKE '%.read'
          OR p.code IN (
              'workflow.query.all', 'user.preferences.read', 'user.preferences.write',
              'authoring.listProcessModel', 'authoring.getProcessModel',
              'authoring.listProcessModelVersions', 'authoring.getProcessModelVersion',
              'authoring.listDecisionModel', 'authoring.getDecisionModel',
              'authoring.listForm', 'authoring.getForm', 'authoring.listRuntimeDeployments',
              'notification.metrics.read'
          )
      )
    ON CONFLICT (role_id, permission_id) DO NOTHING;

    -- ── 2G. Standard Tenant Attribute Definitions (Migration 020 Schema) ─────
    INSERT INTO tenant_attribute_definition
        (tenant_id, attribute_key, value_type, max_values, workflow_namespaces, description, is_active)
    VALUES
        (p_tenant_id, 'dao_code',       'string',      1, ARRAY['credit','nclos','ods'], 'Mã cán bộ kinh doanh / quản lý quan hệ khách hàng (DAO)', true),
        (p_tenant_id, 'region',         'string',      1, ARRAY['credit','nclos','ods'], 'Vùng / Khu vực quản lý (Miền Bắc, Miền Trung, Miền Nam)', true),
        (p_tenant_id, 'branch',         'string',      1, ARRAY['credit','nclos','ods'], 'Đơn vị kinh doanh / Chi nhánh chính', true),
        (p_tenant_id, 'sub_branch',     'string',      1, ARRAY['credit','nclos','ods'], 'Phòng giao dịch / Chi nhánh cấp 2 trực thuộc', true),
        (p_tenant_id, 'team',           'string',      1, ARRAY['credit','nclos','ops'], 'Nhóm vận hành / Tổ chuyên môn xử lý hồ sơ', true),
        (p_tenant_id, 'segment',        'string',      1, ARRAY['credit','nclos'],       'Phân khúc khách hàng phụ trách (SME, CIB, Retail, Priority)', true),
        (p_tenant_id, 'product_lines',  'string_list', 16, ARRAY['credit','nclos'],      'Danh sách dòng sản phẩm được phép xử lý trong Tasklist', true),
        (p_tenant_id, 'approval_limit', 'int64',       1, ARRAY['credit','nclos'],       'Hạn mức phê duyệt tối đa (VND) dùng cho ABAC / DMN', true),
        (p_tenant_id, 'mfa_enforced',   'bool',        1, ARRAY['security'],             'Bắt buộc xác thực đa yếu tố (2FA/MFA) khi thao tác nhạy cảm', true)
    ON CONFLICT (tenant_id, attribute_key) DO UPDATE
    SET description         = EXCLUDED.description,
        workflow_namespaces = EXCLUDED.workflow_namespaces,
        is_active           = true;

    RETURN QUERY SELECT v_resources, v_permissions, v_roles, v_admin_binds;
END;
$$;

-- ─── 3. Run Bootstrap Across EVERY Active Tenant ─────────────────────────────

DO $$
DECLARE
    t RECORD;
BEGIN
    FOR t IN SELECT id FROM tenant WHERE is_active AND NOT is_deleted LOOP
        PERFORM * FROM fn_bootstrap_tenant_enterprise_rbac(t.id);
    END LOOP;
END $$;

-- ─── 4. Bootstrap Default Enterprise Admin User (`ecmbpm`) ───────────────────

INSERT INTO user_account (id, tenant_id, username, external_id, attributes, attributes_version, is_active)
VALUES (
    '00000000-0000-4000-8000-000000000010'::uuid,
    '00000000-0000-4000-8000-000000000001'::uuid,
    'admin',
    'keycloak-admin-0001',
    '{"dao_code":["DAO00001"],"region":["Miền Bắc"],"branch":["Hội Sở Chính"],"team":["BPM Platform Admin"],"segment":["ALL"]}'::jsonb,
    1,
    true
)
ON CONFLICT (tenant_id, username) DO UPDATE
SET is_active = true,
    is_deleted = false,
    deleted_at = NULL,
    deleted_by = NULL;

-- Assign ADMIN and SUPER_ADMIN roles to bootstrap admin account
INSERT INTO user_role (user_id, role_id, tenant_id)
SELECT u.id, r.id, u.tenant_id
FROM user_account u
JOIN role r ON r.tenant_id = u.tenant_id AND r.code IN ('ADMIN', 'SUPER_ADMIN') AND NOT r.is_deleted
WHERE u.tenant_id = '00000000-0000-4000-8000-000000000001'::uuid
  AND u.username = 'admin'
ON CONFLICT (user_id, role_id) DO NOTHING;

-- Seed normalized indexed user_attribute rows for bootstrap admin account
INSERT INTO user_attribute (tenant_id, user_id, attribute_key, value_text, value_int, value_bool)
SELECT u.tenant_id, u.id, v.k, v.val_text, v.val_int, v.val_bool
FROM user_account u
CROSS JOIN (
    VALUES
        ('dao_code',       'DAO00001',           NULL::bigint, NULL::boolean),
        ('region',         'Miền Bắc',           NULL::bigint, NULL::boolean),
        ('branch',         'Hội Sở Chính',       NULL::bigint, NULL::boolean),
        ('team',           'BPM Platform Admin', NULL::bigint, NULL::boolean),
        ('segment',        'ALL',                NULL::bigint, NULL::boolean),
        ('approval_limit', '100000000000',       100000000000::bigint, NULL::boolean),
        ('mfa_enforced',   'true',               NULL::bigint, true)
) AS v(k, val_text, val_int, val_bool)
WHERE u.tenant_id = '00000000-0000-4000-8000-000000000001'::uuid
  AND u.username = 'admin'
ON CONFLICT (tenant_id, user_id, attribute_key, value_text) DO NOTHING;

-- Seed default UI preferences for bootstrap admin account
INSERT INTO user_ui_preference (tenant_id, user_id, pinned_nav_ids, recent_nav_visits)
SELECT u.tenant_id, u.id,
       '["nav-create-case","nav-tasklist","nav-identity"]'::jsonb,
       '[{"navId":"nav-create-case","visitedAt":"Vừa xong"},{"navId":"nav-tasklist","visitedAt":"2 phút trước"},{"navId":"nav-identity","visitedAt":"5 phút trước"}]'::jsonb
FROM user_account u
WHERE u.tenant_id = '00000000-0000-4000-8000-000000000001'::uuid
  AND u.username = 'admin'
ON CONFLICT (tenant_id, user_id) DO NOTHING;

COMMIT;
