package postgres

import (
	"context"
	"errors"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/application"
	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/domain"
	"github.com/dangthobach/bpmp-platform/go/platform/pgtenant"
)

func (s *Store) ListExpiredClaimedItems(ctx context.Context, now time.Time, limit int) ([]application.ExpiredClaimedItem, error) {
	if limit <= 0 {
		return nil, errors.New("claim SLA query limit must be positive")
	}
	rows, err := s.pool.Query(ctx, `
		SELECT w.tenant_id, w.work_item_id, w.activation_event_id, w.instance_id, w.workflow_type, w.workflow_version,
		       w.node_id, w.task_type, w.assignment_policy_ref, COALESCE(w.assignee_id,''), COALESCE(w.candidate_group,''),
		       COALESCE(w.form_key,''), w.status, COALESCE(w.decision,''), COALESCE(w.completion_command_id,''),
		       COALESCE(w.completion_payload_digest,''), w.delegation_depth, w.sla_deadline, COALESCE(w.escalation_policy_ref,''),
		       w.version, w.created_at, w.updated_at, COALESCE(w.record_code,''), COALESCE(w.product_code,''),
		       COALESCE(w.application_code,''), COALESCE(w.customer_code,''), COALESCE(w.customer_name,''),
		       COALESCE(w.branch_code,''), COALESCE(w.branch_name,''), COALESCE(w.created_by,''),
		       COALESCE(w.custom_attributes::text,'{}'), COALESCE(w.project_id,''),
		       w.claimed_at, w.claim_sla_seconds, COALESCE(w.delegated_by,''), COALESCE(w.bound_resource_urn,''),
		       COALESCE(w.elevated_permissions,'{}'), COALESCE(w.disallowed_task_completers,'{}'),
		       COALESCE(w.disallowed_users,'{}'), COALESCE(w.disallowed_groups,'{}'),
		       COALESCE(w.required_same_actor_id,''),
		       COALESCE(NULLIF(ap.candidate_group,''), NULLIF(w.candidate_group,''), w.assignment_policy_ref)
		FROM work_items w
		LEFT JOIN assignment_policies ap
		       ON ap.tenant_id = w.tenant_id
		      AND ap.policy_ref = w.assignment_policy_ref
		      AND ap.workflow_type = w.workflow_type
		      AND ap.workflow_version = w.workflow_version
		      AND ap.node_id = w.node_id
		      AND NOT ap.is_deleted
		WHERE w.status = 'ACTIVE'
		  AND NOT w.is_deleted
		  AND w.claimed_at IS NOT NULL
		  AND w.claim_sla_seconds IS NOT NULL
		  AND w.claimed_at + make_interval(secs => w.claim_sla_seconds) <= $1
		ORDER BY w.claimed_at ASC, w.tenant_id ASC, w.work_item_id ASC
		LIMIT $2`, now.UTC(), limit)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	items := make([]application.ExpiredClaimedItem, 0, limit)
	for rows.Next() {
		var entry application.ExpiredClaimedItem
		var w domain.WorkItem
		var claimSLASeconds int32
		if err = rows.Scan(
			&w.TenantID, &w.ID, &w.ActivationEventID, &w.InstanceID, &w.WorkflowType, &w.WorkflowVersion,
			&w.NodeID, &w.TaskType, &w.AssignmentPolicyRef, &w.Assignment.AssigneeID, &w.Assignment.CandidateGroup,
			&w.FormKey, &w.Status, &w.Decision, &w.CompletionCommandID, &w.CompletionPayloadDigest,
			&w.DelegationDepth, &w.SLADeadline, &w.EscalationPolicyRef, &w.Version, &w.CreatedAt, &w.UpdatedAt,
			&w.RecordCode, &w.ProductCode, &w.ApplicationCode, &w.CustomerCode, &w.CustomerName,
			&w.BranchCode, &w.BranchName, &w.CreatedBy, &w.CustomAttributesJSON, &w.ProjectID,
			&w.ClaimedAt, &claimSLASeconds, &w.DelegatedBy, &w.BoundResourceURN,
			&w.ElevatedPermissions, &w.DisallowedTaskCompleters, &w.DisallowedUsers, &w.DisallowedGroups,
			&w.RequiredSameActorID, &entry.FallbackQueue,
		); err != nil {
			return nil, err
		}
		if claimSLASeconds > 0 {
			w.ClaimSLADuration = time.Duration(claimSLASeconds) * time.Second
		}
		entry.Item = w
		items = append(items, entry)
	}
	if err = rows.Err(); err != nil {
		return nil, err
	}
	return items, nil
}

func (s *Store) SaveAutoUnclaimed(ctx context.Context, updated domain.WorkItem, reason string) error {
	tx, err := pgtenant.BeginPgxTenantIdentifierTx(ctx, s.pool, updated.TenantID, pgx.TxOptions{IsoLevel: pgx.Serializable})
	if err != nil {
		return err
	}
	defer func() { _ = tx.Rollback(ctx) }()

	result, err := tx.Exec(ctx, `
		UPDATE work_items
		SET assignee_id = NULLIF($1, ''),
		    candidate_group = NULLIF($2, ''),
		    claimed_at = $3,
		    delegated_by = NULLIF($4, ''),
		    updated_at = $5,
		    version = $6
		WHERE tenant_id = $7
		  AND work_item_id = $8
		  AND version = $9
		  AND status = 'ACTIVE'
		  AND NOT is_deleted`,
		updated.Assignment.AssigneeID, updated.Assignment.CandidateGroup,
		updated.ClaimedAt, updated.DelegatedBy, updated.UpdatedAt, updated.Version,
		updated.TenantID, updated.ID, updated.Version-1,
	)
	if err != nil {
		return err
	}
	if result.RowsAffected() != 1 {
		return application.ErrVersionConflict
	}
	auditID := fmt.Sprintf("claim-sla-unclaim:%s:%d", updated.ID, updated.Version)
	details := map[string]any{
		"reason":             reason,
		"candidate_group":    updated.Assignment.CandidateGroup,
		"bound_resource_urn": updated.BoundResourceURN,
	}
	if err = appendAudit(ctx, tx, updated.TenantID, auditID, updated.ID, "", "system", "CLAIM_SLA_AUTO_UNCLAIMED", updated.UpdatedAt, "", "", updated.Version-1, updated.Version, details); err != nil {
		return err
	}
	return tx.Commit(ctx)
}

var _ application.ClaimSLAStore = (*Store)(nil)
