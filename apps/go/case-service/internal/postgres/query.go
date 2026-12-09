package postgres

import (
	"context"
	"errors"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/case-service/internal/application"
	"github.com/dangthobach/bpmp-platform/go/platform/pgtenant"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

func (s *Store) GetView(ctx context.Context, tenantID, caseID uuid.UUID) (application.CaseView, error) {
	var view application.CaseView
	err := pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenantID.String(), func(ctx context.Context, tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT c.tenant_id,c.id,COALESCE(c.project_id,''),c.customer_ref,c.offering_id,c.offering_version_id,COALESCE(c.branch_ref,''),
			c.workflow_type,c.workflow_version,COALESCE(c.intake_payload,'{}'::jsonb),
			c.business_status,c.orchestration_status,COALESCE(c.workflow_instance_id,''),c.row_version,
			c.created_at,c.updated_at,j.status,j.attempts,c.engine_sequence,
			COALESCE((SELECT max(o.aggregate_version) FROM case_outbox o WHERE o.tenant_id=c.tenant_id
				AND o.aggregate_id=c.id AND o.published_at IS NOT NULL),0)
			FROM customer_cases c JOIN workflow_start_jobs j ON j.tenant_id=c.tenant_id AND j.case_id=c.id
			WHERE c.tenant_id=$1 AND c.id=$2 AND NOT c.is_deleted`, tenantID, caseID).Scan(
			&view.Case.TenantID, &view.Case.ID, &view.Case.ProjectID, &view.Case.CustomerRef, &view.Case.OfferingID, &view.Case.OfferingVersionID, &view.Case.BranchRef,
			&view.Case.WorkflowType, &view.Case.WorkflowVersion, &view.Case.IntakePayload, &view.Case.BusinessStatus, &view.Case.OrchestrationStatus,
			&view.Case.WorkflowInstanceID, &view.Case.Version, &view.Case.CreatedAt, &view.Case.UpdatedAt,
			&view.StartStatus, &view.StartAttempts, &view.EngineSequence, &view.PublishedVersion)
	})
	if errors.Is(err, pgx.ErrNoRows) {
		return view, application.ErrNotFound
	}
	view.AsOf = view.Case.UpdatedAt
	return view, err
}

func (s *Store) Timeline(ctx context.Context, tenantID, caseID uuid.UUID, afterVersion int64, limit int) ([]application.TimelineEntry, error) {
	var entries []application.TimelineEntry
	err := pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenantID.String(), func(ctx context.Context, tx pgx.Tx) error {
		if _, err := get(ctx, tx, tenantID, caseID); err != nil {
			return err
		}
		rows, err := tx.Query(ctx, `SELECT event_id,aggregate_version,event_type,occurred_at,published_at
			FROM case_outbox WHERE tenant_id=$1 AND aggregate_id=$2 AND aggregate_version>$3
			ORDER BY aggregate_version LIMIT $4`, tenantID, caseID, afterVersion, limit)
		if err != nil {
			return err
		}
		defer rows.Close()
		entries = make([]application.TimelineEntry, 0, limit)
		for rows.Next() {
			var entry application.TimelineEntry
			if err = rows.Scan(&entry.EventID, &entry.AggregateVersion, &entry.EventType, &entry.OccurredAt, &entry.PublishedAt); err != nil {
				return err
			}
			entries = append(entries, entry)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, err
	}
	return entries, nil
}

func (s *Store) ProcessEvents(ctx context.Context, tenantID, caseID uuid.UUID, afterSequence int64, limit int) (application.ProcessEventPage, error) {
	var page application.ProcessEventPage
	err := pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenantID.String(), func(ctx context.Context, tx pgx.Tx) error {
		if _, err := get(ctx, tx, tenantID, caseID); err != nil {
			return err
		}
		rows, err := tx.Query(ctx, `SELECT event_id,engine_sequence,event_type,occurred_at
			FROM case_engine_events WHERE tenant_id=$1 AND case_id=$2 AND engine_sequence>$3
			ORDER BY engine_sequence LIMIT $4`, tenantID, caseID, afterSequence, limit+1)
		if err != nil {
			return err
		}
		defer rows.Close()
		page = application.ProcessEventPage{Events: make([]application.ProcessEvent, 0, limit)}
		for rows.Next() {
			var event application.ProcessEvent
			if err = rows.Scan(&event.EventID, &event.Sequence, &event.EventType, &event.OccurredAt); err != nil {
				return err
			}
			page.Events = append(page.Events, event)
		}
		if err = rows.Err(); err != nil {
			return err
		}
		if len(page.Events) > limit {
			page.Events = page.Events[:limit]
			page.NextAfterSequence = page.Events[len(page.Events)-1].Sequence
		}
		return nil
	})
	if err != nil {
		return application.ProcessEventPage{}, err
	}
	return page, nil
}

func (s *Store) Search(ctx context.Context, tenantID uuid.UUID, customerRef, projectID string, beforeCreatedAt time.Time, beforeID uuid.UUID, limit int) (application.SearchPage, error) {
	var before any
	if !beforeCreatedAt.IsZero() {
		before = beforeCreatedAt
	}
	var page application.SearchPage
	err := pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenantID.String(), func(ctx context.Context, tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT tenant_id,id,COALESCE(project_id,''),customer_ref,offering_id,offering_version_id,COALESCE(branch_ref,''),
			workflow_type,workflow_version,COALESCE(intake_payload,'{}'::jsonb),
			business_status,orchestration_status,COALESCE(workflow_instance_id,''),row_version,created_at,updated_at
			FROM customer_cases WHERE tenant_id=$1 AND NOT is_deleted AND ($2='' OR customer_ref=$2)
			AND ($3='' OR project_id=$3)
			AND ($4::timestamptz IS NULL OR (created_at,id)<($4,$5))
			ORDER BY created_at DESC,id DESC LIMIT $6`, tenantID, customerRef, projectID, before, beforeID, limit+1)
		if err != nil {
			return err
		}
		defer rows.Close()
		page = application.SearchPage{Cases: make([]application.Case, 0, limit)}
		for rows.Next() {
			var item application.Case
			if err = rows.Scan(&item.TenantID, &item.ID, &item.ProjectID, &item.CustomerRef, &item.OfferingID, &item.OfferingVersionID, &item.BranchRef,
				&item.WorkflowType, &item.WorkflowVersion, &item.IntakePayload, &item.BusinessStatus, &item.OrchestrationStatus,
				&item.WorkflowInstanceID, &item.Version, &item.CreatedAt, &item.UpdatedAt); err != nil {
				return err
			}
			page.Cases = append(page.Cases, item)
		}
		if err = rows.Err(); err != nil {
			return err
		}
		if len(page.Cases) > limit {
			page.Cases = page.Cases[:limit]
			last := page.Cases[len(page.Cases)-1]
			page.NextCreatedAt, page.NextID = &last.CreatedAt, last.ID
		}
		return nil
	})
	if err != nil {
		return application.SearchPage{}, err
	}
	return page, nil
}
