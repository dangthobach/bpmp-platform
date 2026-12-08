#!/usr/bin/env bash
# Periodic Head-Hash Anchoring to Amazon S3 Object Lock (COMPLIANCE mode WORM)
# Completes cryptographic tamper-evidence beyond local PostgreSQL superuser boundaries (Authorization.md §4).
set -Eeuo pipefail

: "${PGHOST:?PGHOST required}"
: "${PGPORT:=5432}"
: "${PGDATABASE:?PGDATABASE required}"
: "${PGUSER:?PGUSER required}"
: "${WORM_S3_BUCKET:?WORM_S3_BUCKET required}"
: "${WORM_RETENTION_DAYS:=2555}" # 7 years default compliance retention

ts_utc=$(date -u +"%Y-%m-%dT%H:%M:%SZ")
retain_until=$(date -u -d "+${WORM_RETENTION_DAYS} days" +"%Y-%m-%dT%H:%M:%SZ")
out_file=$(mktemp)
trap 'rm -f "$out_file"' EXIT

psql -X --no-psqlrc --set=ON_ERROR_STOP=1 --quiet --tuples-only --no-align <<'SQL' > "$out_file"
SELECT json_build_object(
  'anchored_at_utc', to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"'),
  'tenants', COALESCE(json_agg(row_to_json(heads)), '[]'::json)
)
FROM (
  SELECT DISTINCT ON (tenant_id)
    tenant_id,
    seq_no,
    occurred_at,
    row_hash
  FROM audit.audit_events
  ORDER BY tenant_id, occurred_at DESC, seq_no DESC
) heads;
SQL

sha256_b64=$(openssl dgst -sha256 -binary "$out_file" | openssl base64)
s3_key="audit-anchors/$(date -u +%Y/%m/%d)/head-hashes-${ts_utc}.json"

aws s3api put-object \
  --bucket "$WORM_S3_BUCKET" \
  --key "$s3_key" \
  --body "$out_file" \
  --content-type "application/json" \
  --checksum-sha256 "$sha256_b64" \
  --object-lock-mode COMPLIANCE \
  --object-lock-retain-until-date "$retain_until"

echo "Anchored audit head hashes to s3://${WORM_S3_BUCKET}/${s3_key} (COMPLIANCE until ${retain_until})"
