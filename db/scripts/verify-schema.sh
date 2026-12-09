#!/usr/bin/env bash
set -Eeuo pipefail

if [[ $# -ne 1 ]]; then
  echo "usage: verify-schema.sh <namespace>" >&2
  exit 2
fi

namespace=$1
psql_args=(-X --no-psqlrc --set=ON_ERROR_STOP=1 --quiet --tuples-only --no-align)

for variable in PGHOST PGPORT PGDATABASE PGUSER; do
  if [[ -z "${!variable:-}" ]]; then
    echo "$variable is required" >&2
    exit 2
  fi
done

schema=${PGSCHEMA:-public}
if [[ ! "$schema" =~ ^[a-z_][a-z0-9_]{0,62}$ ]]; then
  echo "PGSCHEMA must be a valid PostgreSQL schema name" >&2
  exit 2
fi

psql_args+=(--set=schema="$schema")
export PGOPTIONS="-c search_path=\"$schema\",public"

assert_zero() {
  local description=$1
  local query=$2
  local actual
  actual=$(psql "${psql_args[@]}" --command="$query")
  if [[ "$actual" != "0" ]]; then
    echo "schema contract failed: $description (violations=$actual)" >&2
    exit 1
  fi
}

assert_one() {
  local description=$1
  local query=$2
  local actual
  actual=$(psql "${psql_args[@]}" --command="$query")
  if [[ "$actual" != "1" ]]; then
    echo "schema contract failed: $description (actual=$actual)" >&2
    exit 1
  fi
}

assert_one "migration ledger exists" \
    "SELECT count(*) FROM pg_class WHERE oid = to_regclass(format('%I.bpmp_schema_migrations', '$schema'));"
assert_one "migration ledger is append-only" \
    "SELECT count(*) FROM pg_trigger WHERE tgrelid = format('%I.bpmp_schema_migrations', '$schema')::regclass AND tgname = 'bpmp_schema_migrations_no_mutation' AND tgenabled <> 'D';"

case "$namespace" in
  human-runtime)
    assert_zero "Human Runtime required tables" "
      SELECT count(*) FROM unnest(ARRAY[
        'assignment_policies','work_items','human_audit_log','human_event_inbox',
        'human_cases','human_case_plan_items','escalation_outbox',
        'human_tenant_security_profiles','human_actor_revoke_epochs'
      ]) AS required(name)
      WHERE to_regclass('$schema' || '.' || required.name) IS NULL;"
    assert_zero "Human Runtime mutable entities expose version and is_deleted" "
      SELECT count(*) FROM (VALUES
        ('assignment_policies'),('work_items'),('human_cases'),
        ('human_case_plan_items'),('escalation_outbox'),
        ('human_tenant_security_profiles'),('human_actor_revoke_epochs')
      ) AS entity(table_name)
      CROSS JOIN (VALUES ('version'),('is_deleted')) AS required(column_name)
      WHERE NOT EXISTS (
        SELECT 1 FROM information_schema.columns c
        WHERE c.table_schema = '$schema'
          AND c.table_name = entity.table_name
          AND c.column_name = required.column_name
      );"
    assert_one "Human Runtime audit trigger" \
      "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'human_audit_log'::regclass AND tgname = 'human_audit_immutable' AND tgenabled <> 'D';"
    assert_one "Human Runtime audit TRUNCATE trigger" \
      "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'human_audit_log'::regclass AND tgname = 'trg_human_audit_log_no_truncate' AND tgenabled <> 'D';"
    assert_one "Human Runtime delegation depth column" \
      "SELECT count(*) FROM information_schema.columns WHERE table_schema = '$schema' AND table_name = 'work_items' AND column_name = 'delegation_depth';"
    ;;
  configuration-service)
    assert_zero "Configuration Service required tables" "
      SELECT count(*) FROM unnest(ARRAY[
        'configuration_profiles','configuration_versions','configuration_active_scopes',
        'configuration_audit','configuration_outbox',
        'configuration_outbox_publish_state','configuration_idempotency'
      ]) AS required(name)
      WHERE to_regclass('$schema' || '.' || required.name) IS NULL;"
    assert_one "Configuration profile optimistic version" \
    "SELECT count(*) FROM information_schema.columns WHERE table_schema = '$schema' AND table_name = 'configuration_profiles' AND column_name = 'aggregate_version';"
    assert_one "Configuration profile soft delete" \
    "SELECT count(*) FROM information_schema.columns WHERE table_schema = '$schema' AND table_name = 'configuration_profiles' AND column_name = 'is_deleted';"
    assert_one "Configuration audit trigger" \
      "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'configuration_audit'::regclass AND tgname = 'configuration_audit_no_update' AND tgenabled <> 'D';"
    assert_one "Configuration audit TRUNCATE trigger" \
      "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'configuration_audit'::regclass AND tgname = 'trg_configuration_audit_no_truncate' AND tgenabled <> 'D';"
    assert_one "Configuration outbox sequence uniqueness" \
      "SELECT count(*) FROM pg_constraint WHERE conrelid = 'configuration_outbox'::regclass AND conname = 'configuration_outbox_event_sequence_key' AND contype = 'u';"
    ;;
  projection-service)
    assert_zero "Projection Service required tables" "
      SELECT count(*) FROM unnest(ARRAY[
        'projection_event_inbox','projection_checkpoints','workflow_instance_read_models'
      ]) AS required(name)
      WHERE to_regclass('$schema' || '.' || required.name) IS NULL;"
    assert_zero "Projection read model exposes version and is_deleted" "
      SELECT count(*) FROM (VALUES ('version'),('is_deleted')) AS required(column_name)
      WHERE NOT EXISTS (
        SELECT 1 FROM information_schema.columns c
        WHERE c.table_schema = '$schema'
          AND c.table_name = 'workflow_instance_read_models'
          AND c.column_name = required.column_name
      );"
    assert_one "Projection immutable identity trigger" \
      "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'workflow_instance_read_models'::regclass AND tgname = 'projection_read_model_identity_guard' AND tgenabled <> 'D';"
    assert_one "Projection revoke incidents TRUNCATE trigger" \
      "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'query_revoke_incidents'::regclass AND tgname = 'trg_query_revoke_incidents_no_truncate' AND tgenabled <> 'D';"
    ;;
  governance-service)
    assert_zero "Governance Service required tables" "
      SELECT count(*) FROM unnest(ARRAY[
        'governance_approval_requests','governance_signed_approvals',
        'governance_service_audit'
      ]) AS required(name)
      WHERE to_regclass('$schema' || '.' || required.name) IS NULL;"
    assert_one "Governance aggregate optimistic version" \
    "SELECT count(*) FROM information_schema.columns WHERE table_schema = '$schema' AND table_name = 'governance_approval_requests' AND column_name = 'aggregate_version';"
    assert_one "Governance audit trigger" \
      "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'governance_service_audit'::regclass AND tgname = 'governance_audit_no_update' AND tgenabled <> 'D';"
    assert_one "Governance audit TRUNCATE trigger" \
      "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'governance_service_audit'::regclass AND tgname = 'trg_governance_service_audit_no_truncate' AND tgenabled <> 'D';"
    assert_one "Governance approval ownership foreign key" \
      "SELECT count(*) FROM pg_constraint WHERE conrelid = 'governance_signed_approvals'::regclass AND contype = 'f';"
    ;;
  notification-service)
    assert_zero "Notification Service required tables" "
      SELECT count(*) FROM unnest(ARRAY[
        'categories','applications','application_api_keys',
        'layouts','layout_versions','templates','template_versions',
        'template_variants','template_releases','publication_releases',
        'provider_profiles','provider_revisions','provider_health',
        'breaker_overrides','breaker_transitions','routing_policies','routing_policy_versions',
        'trigger_rules','trigger_rule_revisions','workflow_instance_contexts',
        'subject_contacts','recipient_preferences','suppressions',
        'notification_requests','deliveries','delivery_payloads',
        'delivery_attempts','delivery_events','provider_callbacks',
        'inapp_messages','delivery_metrics_hourly',
        'outbox','inbox','command_receipts','audit_evidence',
        'notification_dispatch_jobs'
      ]) AS required(name)
      WHERE to_regclass('$schema' || '.' || required.name) IS NULL;"
    assert_zero "Notification Service owner entities expose row_version and is_deleted" "
      SELECT count(*) FROM (VALUES
        ('categories'),('applications'),('application_api_keys'),
        ('layouts'),('layout_versions'),('templates'),('template_versions'),
        ('template_variants'),('template_releases'),('publication_releases'),
        ('provider_profiles'),('provider_revisions'),('provider_health'),
        ('breaker_overrides'),('breaker_transitions'),('routing_policies'),('routing_policy_versions'),
        ('trigger_rules'),('trigger_rule_revisions'),('workflow_instance_contexts'),
        ('subject_contacts'),('recipient_preferences'),('suppressions'),
        ('notification_requests'),('deliveries'),('delivery_payloads'),
        ('delivery_attempts'),('delivery_events'),('provider_callbacks'),
        ('inapp_messages'),('delivery_metrics_hourly'),
        ('outbox'),('inbox'),('command_receipts'),('audit_evidence')
      ) AS entity(table_name)
      CROSS JOIN (VALUES ('row_version'),('is_deleted')) AS required(column_name)
      WHERE NOT EXISTS (
        SELECT 1 FROM information_schema.columns c
        WHERE c.table_schema = '$schema'
          AND c.table_name = entity.table_name
          AND c.column_name = required.column_name
      );"
    assert_one "Notification audit append-only trigger" \
      "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'audit_evidence'::regclass AND tgname = 'notification_audit_no_mutation' AND tgenabled <> 'D';"
    assert_one "Notification audit TRUNCATE trigger" \
      "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'audit_evidence'::regclass AND tgname = 'trg_audit_evidence_no_truncate' AND tgenabled <> 'D';"
    assert_one "Notification breaker transitions append-only trigger" \
      "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'breaker_transitions'::regclass AND tgname = 'notification_breaker_transitions_no_mutation' AND tgenabled <> 'D';"
    assert_zero "Notification immutable published artifact triggers" "
      SELECT count(*) FROM unnest(ARRAY[
        'template_versions','template_variants','layout_versions',
        'provider_revisions','routing_policy_versions','trigger_rule_revisions'
      ]) AS guarded(table_name)
      WHERE NOT EXISTS (
        SELECT 1 FROM pg_trigger
        WHERE tgrelid = (format('%I.%I', '$schema', guarded.table_name))::regclass
          AND tgname = 'notification_immutable_published_guard'
          AND tgenabled <> 'D'
      );"
    ;;
  authoring-service)
    assert_zero "Authoring Service required tables" "
      SELECT count(*) FROM unnest(ARRAY[
        'process_model_drafts','authoring_audit_evidence','authoring_decision_audit_evidence',
        'authoring_form_audit_evidence','decision_eval_audit'
      ]) AS required(name)
      WHERE to_regclass('$schema' || '.' || required.name) IS NULL;"
    assert_zero "Authoring audit TRUNCATE triggers" "
      SELECT count(*) FROM unnest(ARRAY[
        'authoring_audit_evidence','authoring_decision_audit_evidence',
        'authoring_form_audit_evidence','decision_eval_audit'
      ]) AS guarded(table_name)
      WHERE NOT EXISTS (
        SELECT 1 FROM pg_trigger
        WHERE tgrelid = (format('%I.%I', '$schema', guarded.table_name))::regclass
          AND tgname = 'trg_' || guarded.table_name || '_no_truncate'
          AND tgenabled <> 'D'
      );"
    ;;
  case-service)
    assert_zero "Case Service required tables" "
      SELECT count(*) FROM unnest(ARRAY[
        'customer_cases','case_outbox','case_inbox','service_offerings'
      ]) AS required(name)
      WHERE to_regclass('$schema' || '.' || required.name) IS NULL;"
    ;;
  document-adapter)
    assert_zero "Document Adapter required tables" "
      SELECT count(*) FROM unnest(ARRAY[
        'document_upload_sessions','documents','document_audit_log','document_outbox'
      ]) AS required(name)
      WHERE to_regclass('$schema' || '.' || required.name) IS NULL;"
    assert_one "Document audit UPDATE/DELETE trigger" \
      "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'document_audit_log'::regclass AND tgname = 'trg_document_audit_log_no_mutation' AND tgenabled <> 'D';"
    assert_one "Document audit TRUNCATE trigger" \
      "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'document_audit_log'::regclass AND tgname = 'trg_document_audit_log_no_truncate' AND tgenabled <> 'D';"
    ;;
  integration-hub)
    assert_zero "Integration Hub required tables" "
      SELECT count(*) FROM unnest(ARRAY[
        'integration_endpoints','integration_deliveries','integration_audit_log','dt_query_audit_log'
      ]) AS required(name)
      WHERE to_regclass('$schema' || '.' || required.name) IS NULL;"
    assert_one "Integration audit UPDATE/DELETE trigger" \
      "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'integration_audit_log'::regclass AND tgname = 'trg_integration_audit_log_no_mutation' AND tgenabled <> 'D';"
    assert_one "Integration audit TRUNCATE trigger" \
      "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'integration_audit_log'::regclass AND tgname = 'trg_integration_audit_log_no_truncate' AND tgenabled <> 'D';"
    assert_one "Data transform audit TRUNCATE trigger" \
      "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'dt_query_audit_log'::regclass AND tgname = 'trg_dt_query_audit_log_no_truncate' AND tgenabled <> 'D';"
    ;;
  master-data-service)
    assert_zero "Master Data Service required tables" "
      SELECT count(*) FROM unnest(ARRAY[
        'mdm_datasets','mdm_publications','mdm_audit_log','mdm_outbox'
      ]) AS required(name)
      WHERE to_regclass('$schema' || '.' || required.name) IS NULL;"
    assert_one "MDM audit TRUNCATE trigger" \
      "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'mdm_audit_log'::regclass AND tgname = 'trg_mdm_audit_log_no_truncate' AND tgenabled <> 'D';"
    ;;
  audit-projection)
    assert_zero "Audit Projection required tables" "
      SELECT count(*) FROM unnest(ARRAY[
        'audit_projection_entries','audit_projection_checkpoints','audit_retention_policies'
      ]) AS required(name)
      WHERE to_regclass('$schema' || '.' || required.name) IS NULL;"
    ;;
  *)
    echo "unsupported schema namespace: $namespace" >&2
    exit 2
    ;;
esac

# Phase 1 (WP1.3 / Authorization.md §6.1 #3): Zero tenant tables or child partitions may lack FORCE RLS or an active policy.
assert_zero "All tenant_id tables enforce ENABLE + FORCE ROW LEVEL SECURITY with at least one policy" "
  SELECT count(*)
  FROM information_schema.columns col
  JOIN pg_namespace ns ON ns.nspname = col.table_schema
  JOIN pg_class cls ON cls.relnamespace = ns.oid AND cls.relname = col.table_name
  WHERE col.table_schema = '$schema'
    AND col.column_name = 'tenant_id'
    AND cls.relkind IN ('r', 'p')
    AND (
      NOT cls.relrowsecurity
      OR NOT cls.relforcerowsecurity
      OR NOT EXISTS (
        SELECT 1 FROM pg_policies pol
        WHERE pol.schemaname = col.table_schema
          AND pol.tablename = col.table_name
      )
    );"

# Phase 0 (P0.1.4): Every regular VIEW in the schema must declare security_invoker = true so RLS executes as the caller.
assert_zero "All views declare security_invoker = true" "
  SELECT count(*)
  FROM pg_class cls
  JOIN pg_namespace ns ON ns.oid = cls.relnamespace
  WHERE ns.nspname = '$schema'
    AND cls.relkind = 'v'
    AND NOT EXISTS (
      SELECT 1
      FROM unnest(COALESCE(cls.reloptions, ARRAY[]::text[])) AS opt
      WHERE lower(opt) = 'security_invoker=true'
    );"

echo "schema contract passed: namespace=$namespace database=$PGDATABASE"
