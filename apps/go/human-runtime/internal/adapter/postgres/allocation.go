package postgres

import (
	"context"
	"errors"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"

	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/application"
	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/domain"
	"github.com/dangthobach/bpmp-platform/go/platform/pgtenant"
)

var _ application.AllocationStore = (*Store)(nil)

func (s *Store) CreateAllocationGroup(ctx context.Context, g domain.AllocationGroup) (domain.AllocationGroup, error) {
	err := pgtenant.WithPgxTenantTx(ctx, s.pool, g.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO allocation_groups (
				tenant_id, id, group_code, name, active_status, limit_check,
				reset_counter_by_day, time_reset_counter, timezone, row_version,
				created_at, created_by, updated_at, updated_by
			) VALUES ($1,$2::uuid,$3,$4,$5,$6,$7,NULLIF($8,'')::time,$9,$10,$11,$12,$13,$14)`,
			g.TenantID, g.ID, g.GroupCode, g.Name, string(g.ActiveStatus), g.LimitCheck,
			g.ResetCounterByDay, g.TimeResetCounter, g.Timezone, g.RowVersion,
			g.CreatedAt, g.CreatedBy, g.UpdatedAt, g.UpdatedBy,
		)
		return err
	})
	if err != nil {
		if isUniqueViolation(err) {
			return domain.AllocationGroup{}, application.ErrAllocationConflict
		}
		return domain.AllocationGroup{}, err
	}
	return g, nil
}

func (s *Store) GetAllocationGroup(ctx context.Context, tenantID, groupID string) (domain.AllocationGroup, error) {
	var g domain.AllocationGroup
	err := pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		var scanErr error
		row := tx.QueryRow(ctx, `
			SELECT tenant_id, id::text, group_code, name, active_status, limit_check,
			       reset_counter_by_day, COALESCE(to_char(time_reset_counter, 'HH24:MI:SS'), ''),
			       timezone, COALESCE(to_char(last_counter_reset_date, 'YYYY-MM-DD'), ''),
			       row_version, created_at, created_by, updated_at, updated_by, is_deleted
			FROM allocation_groups
			WHERE tenant_id=$1 AND id=$2::uuid AND NOT is_deleted`, tenantID, groupID)
		g, scanErr = scanAllocationGroup(row)
		return scanErr
	})
	return g, err
}

func (s *Store) GetAllocationGroupByCode(ctx context.Context, tenantID, groupCode string) (domain.AllocationGroup, error) {
	var g domain.AllocationGroup
	err := pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		var scanErr error
		row := tx.QueryRow(ctx, `
			SELECT tenant_id, id::text, group_code, name, active_status, limit_check,
			       reset_counter_by_day, COALESCE(to_char(time_reset_counter, 'HH24:MI:SS'), ''),
			       timezone, COALESCE(to_char(last_counter_reset_date, 'YYYY-MM-DD'), ''),
			       row_version, created_at, created_by, updated_at, updated_by, is_deleted
			FROM allocation_groups
			WHERE tenant_id=$1 AND group_code=$2 AND NOT is_deleted`, tenantID, groupCode)
		g, scanErr = scanAllocationGroup(row)
		return scanErr
	})
	return g, err
}

func (s *Store) ListAllocationGroups(ctx context.Context, tenantID string, limit int) ([]domain.AllocationGroup, error) {
	var groups []domain.AllocationGroup
	err := pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `
			SELECT tenant_id, id::text, group_code, name, active_status, limit_check,
			       reset_counter_by_day, COALESCE(to_char(time_reset_counter, 'HH24:MI:SS'), ''),
			       timezone, COALESCE(to_char(last_counter_reset_date, 'YYYY-MM-DD'), ''),
			       row_version, created_at, created_by, updated_at, updated_by, is_deleted
			FROM allocation_groups
			WHERE tenant_id=$1 AND NOT is_deleted
			ORDER BY created_at DESC, id DESC
			LIMIT $2`, tenantID, limit)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			g, scanErr := scanAllocationGroup(rows)
			if scanErr != nil {
				return scanErr
			}
			groups = append(groups, g)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, err
	}
	return groups, nil
}

func (s *Store) UpdateAllocationGroup(ctx context.Context, g domain.AllocationGroup, expectedVersion int64) (domain.AllocationGroup, error) {
	err := pgtenant.WithPgxTenantTx(ctx, s.pool, g.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `
			UPDATE allocation_groups
			SET name=$1, active_status=$2, limit_check=$3, reset_counter_by_day=$4,
			    time_reset_counter=NULLIF($5,'')::time, timezone=$6,
			    updated_at=$7, updated_by=$8, row_version=row_version+1
			WHERE tenant_id=$9 AND id=$10::uuid AND NOT is_deleted AND row_version=$11`,
			g.Name, string(g.ActiveStatus), g.LimitCheck, g.ResetCounterByDay,
			g.TimeResetCounter, g.Timezone, g.UpdatedAt, g.UpdatedBy,
			g.TenantID, g.ID, expectedVersion,
		)
		if err != nil {
			return err
		}
		if tag.RowsAffected() == 0 {
			return application.ErrAllocationConflict
		}
		return nil
	})
	if err != nil {
		return domain.AllocationGroup{}, err
	}
	g.RowVersion = expectedVersion + 1
	return g, nil
}

func (s *Store) SoftDeleteAllocationGroup(ctx context.Context, tenantID, groupID string, expectedVersion int64, deletedBy, reason string, at time.Time) error {
	return pgtenant.WithPgxTenantTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `
			UPDATE allocation_groups
			SET is_deleted=true, deleted_at=$1, deleted_by=$2, delete_reason=$3,
			    updated_at=$1, updated_by=$2, row_version=row_version+1
			WHERE tenant_id=$4 AND id=$5::uuid AND NOT is_deleted AND row_version=$6`,
			at, deletedBy, reason, tenantID, groupID, expectedVersion,
		)
		if err != nil {
			return err
		}
		if tag.RowsAffected() == 0 {
			return application.ErrAllocationConflict
		}
		return nil
	})
}

func (s *Store) ReplaceAllocationScopes(ctx context.Context, tenantID, groupID string, scopes []domain.AllocationScope, actorID string, at time.Time) error {
	return pgtenant.WithPgxTenantTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `DELETE FROM allocation_group_scopes WHERE tenant_id=$1 AND allocation_group_id=$2::uuid`, tenantID, groupID); err != nil {
			return err
		}
		for _, sc := range scopes {
			if _, err := tx.Exec(ctx, `
				INSERT INTO allocation_group_scopes
					(tenant_id, id, allocation_group_id, workflow_type, queue_code, active_status, created_at, created_by, updated_at, updated_by)
				VALUES ($1,$2::uuid,$3::uuid,$4,$5,$6,$7,$8,$7,$8)`,
				tenantID, sc.ID, groupID, sc.WorkflowType, sc.QueueCode, string(sc.ActiveStatus), at, actorID); err != nil {
				return err
			}
		}
		return nil
	})
}

func (s *Store) UpsertAllocationUsers(ctx context.Context, tenantID, groupID string, users []domain.AllocationUser, actorID string, at time.Time) error {
	return pgtenant.WithPgxTenantTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		for _, u := range users {
			if _, err := tx.Exec(ctx, `
				INSERT INTO allocation_users
					(tenant_id, id, allocation_group_id, actor_id, source_group_code, active_status,
					 auto_active_at, auto_deactive_at, limit_case, created_at, created_by, updated_at, updated_by)
				VALUES ($1,$2::uuid,$3::uuid,$4,NULLIF($5,''),$6,$7,$8,$9,$10,$11,$10,$11)
				ON CONFLICT (tenant_id, allocation_group_id, actor_id) DO UPDATE SET
					source_group_code = EXCLUDED.source_group_code,
					active_status     = EXCLUDED.active_status,
					auto_active_at    = EXCLUDED.auto_active_at,
					auto_deactive_at  = EXCLUDED.auto_deactive_at,
					limit_case        = EXCLUDED.limit_case,
					updated_at        = EXCLUDED.updated_at,
					updated_by        = EXCLUDED.updated_by,
					row_version       = allocation_users.row_version + 1`,
				tenantID, u.ID, groupID, u.ActorID, u.SourceGroupCode, string(u.ActiveStatus),
				u.AutoActiveAt, u.AutoDeactiveAt, u.LimitCase, at, actorID); err != nil {
				return err
			}
		}
		return nil
	})
}

func (s *Store) ListAllocationUsers(ctx context.Context, tenantID, groupID string) ([]domain.AllocationUser, error) {
	var out []domain.AllocationUser
	err := pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `
			SELECT tenant_id, id::text, allocation_group_id::text, actor_id, COALESCE(source_group_code, ''),
			       active_status, auto_active_at, auto_deactive_at, limit_case, total_count, last_assigned_at, row_version
			FROM allocation_users
			WHERE tenant_id=$1 AND allocation_group_id=$2::uuid
			ORDER BY total_count ASC, last_assigned_at ASC NULLS FIRST, actor_id ASC`, tenantID, groupID)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var u domain.AllocationUser
			var status string
			if err = rows.Scan(&u.TenantID, &u.ID, &u.AllocationGroupID, &u.ActorID, &u.SourceGroupCode,
				&status, &u.AutoActiveAt, &u.AutoDeactiveAt, &u.LimitCase, &u.TotalCount, &u.LastAssignedAt, &u.RowVersion); err != nil {
				return err
			}
			u.ActiveStatus = domain.AllocationStatus(status)
			out = append(out, u)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, err
	}
	return out, nil
}

func (s *Store) UpsertCutOffRule(ctx context.Context, r domain.CutOffRule, actorID string, at time.Time) (domain.CutOffRule, error) {
	err := pgtenant.WithPgxTenantTx(ctx, s.pool, r.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO allocation_cutoff_rules
				(tenant_id, id, allocation_group_id, active_status, day_type, specific_date, active_time, deactive_time, created_at, created_by, updated_at, updated_by)
			VALUES ($1,$2::uuid,$3::uuid,$4,NULLIF($5,''),NULLIF($6,'')::date,$7::time,$8::time,$9,$10,$9,$10)
			ON CONFLICT (tenant_id, id) DO UPDATE SET
				active_status = EXCLUDED.active_status,
				day_type      = EXCLUDED.day_type,
				specific_date = EXCLUDED.specific_date,
				active_time   = EXCLUDED.active_time,
				deactive_time = EXCLUDED.deactive_time,
				updated_at    = EXCLUDED.updated_at,
				updated_by    = EXCLUDED.updated_by,
				row_version   = allocation_cutoff_rules.row_version + 1`,
			r.TenantID, r.ID, r.AllocationGroupID, string(r.ActiveStatus), string(r.DayType),
			r.SpecificDate, r.ActiveTime, r.DeactiveTime, at, actorID)
		return err
	})
	if err != nil {
		return domain.CutOffRule{}, err
	}
	return r, nil
}

func (s *Store) DeleteCutOffRule(ctx context.Context, tenantID, groupID, ruleID string) error {
	return pgtenant.WithPgxTenantTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `DELETE FROM allocation_cutoff_rules WHERE tenant_id=$1 AND allocation_group_id=$2::uuid AND id=$3::uuid`, tenantID, groupID, ruleID)
		return err
	})
}

func (s *Store) ListCutOffRules(ctx context.Context, tenantID, groupID string) ([]domain.CutOffRule, error) {
	var out []domain.CutOffRule
	err := pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `
			SELECT tenant_id, id::text, allocation_group_id::text, active_status,
			       COALESCE(day_type, ''), COALESCE(to_char(specific_date, 'YYYY-MM-DD'), ''),
			       to_char(active_time, 'HH24:MI:SS'), to_char(deactive_time, 'HH24:MI:SS'), row_version
			FROM allocation_cutoff_rules
			WHERE tenant_id=$1 AND allocation_group_id=$2::uuid`, tenantID, groupID)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var r domain.CutOffRule
			var status, dayType string
			if err = rows.Scan(&r.TenantID, &r.ID, &r.AllocationGroupID, &status, &dayType, &r.SpecificDate, &r.ActiveTime, &r.DeactiveTime, &r.RowVersion); err != nil {
				return err
			}
			r.ActiveStatus = domain.AllocationStatus(status)
			r.DayType = domain.CutOffDayType(dayType)
			out = append(out, r)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, err
	}
	return out, nil
}

func (s *Store) ReplaceAllocationRoles(ctx context.Context, tenantID, groupID string, roles []domain.AllocationGroupRole, actorID string, at time.Time) error {
	return pgtenant.WithPgxTenantTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `DELETE FROM allocation_group_roles WHERE tenant_id=$1 AND allocation_group_id=$2::uuid`, tenantID, groupID); err != nil {
			return err
		}
		for _, role := range roles {
			if _, err := tx.Exec(ctx, `
				INSERT INTO allocation_group_roles (tenant_id, allocation_group_id, subject_type, subject_id, role, created_at, created_by)
				VALUES ($1,$2::uuid,$3,$4,$5,$6,$7)`,
				tenantID, groupID, role.SubjectType, role.SubjectID, role.Role, at, actorID); err != nil {
				return err
			}
		}
		return nil
	})
}

func (s *Store) AtomicAssignWorkItem(ctx context.Context, p application.AtomicAssignParams) (domain.AllocationHistoryEntry, error) {
	tx, err := pgtenant.BeginPgxTenantTx(ctx, s.pool, p.TenantID, pgx.TxOptions{IsoLevel: pgx.Serializable})
	if err != nil {
		return domain.AllocationHistoryEntry{}, err
	}
	defer func() { _ = tx.Rollback(ctx) }()

	// 1. Update work_items assignee atomically (clears candidate_group to preserve CHECK constraint)
	var currentVersion int64
	err = tx.QueryRow(ctx, `
		UPDATE work_items
		SET assignee_id=$1, candidate_group=NULL, version=version+1, updated_at=$2
		WHERE tenant_id=$3 AND work_item_id=$4 AND status='ACTIVE' AND NOT is_deleted
		RETURNING version`, p.TargetActorID, p.OccurredAt, p.TenantID, p.WorkItemID).Scan(&currentVersion)
	if errors.Is(err, pgx.ErrNoRows) {
		return domain.AllocationHistoryEntry{}, application.ErrAllocationNotFound
	}
	if err != nil {
		return domain.AllocationHistoryEntry{}, err
	}

	// 2. Increment allocation_users counter if user belongs to the group
	_, err = tx.Exec(ctx, `
		UPDATE allocation_users
		SET total_count = total_count + 1, last_assigned_at = $1, updated_at = $1, row_version = row_version + 1
		WHERE tenant_id=$2 AND allocation_group_id=$3::uuid AND actor_id=$4`,
		p.OccurredAt, p.TenantID, p.AllocationGroupID, p.TargetActorID)
	if err != nil {
		return domain.AllocationHistoryEntry{}, err
	}

	// 3. Append immutable case_allocation_history
	entry := domain.AllocationHistoryEntry{
		TenantID: p.TenantID, ID: p.HistoryID, AllocationGroupID: p.AllocationGroupID,
		ApplicationID: p.ApplicationID, WorkItemID: p.WorkItemID, AssignedActorID: p.TargetActorID,
		Action: p.Action, Status: domain.AllocationOutcomeSuccess, Reason: p.Reason,
		ProcessedBy: p.ProcessedBy, CorrelationID: p.CorrelationID, CreatedAt: p.OccurredAt,
	}
	_, err = tx.Exec(ctx, `
		INSERT INTO case_allocation_history
			(tenant_id, id, allocation_group_id, application_id, work_item_id, assigned_actor_id, action, status, reason, processed_by, correlation_id, created_at)
		VALUES ($1,$2::uuid,$3::uuid,$4,$5,$6,$7,$8,$9,$10,$11,$12)`,
		entry.TenantID, entry.ID, entry.AllocationGroupID, entry.ApplicationID, entry.WorkItemID,
		entry.AssignedActorID, string(entry.Action), string(entry.Status), entry.Reason,
		entry.ProcessedBy, entry.CorrelationID, entry.CreatedAt)
	if err != nil {
		return domain.AllocationHistoryEntry{}, err
	}

	// 4. Append human_audit_log entry for unified work-item traceability
	if err = appendAudit(ctx, tx, p.TenantID, "allocation:"+p.HistoryID, p.WorkItemID, "", p.ProcessedBy,
		string(p.Action), p.OccurredAt, "", p.CorrelationID, currentVersion-1, currentVersion,
		map[string]any{"allocation_group_id": p.AllocationGroupID, "assignee_id": p.TargetActorID, "reason": p.Reason}); err != nil {
		return domain.AllocationHistoryEntry{}, err
	}

	if err = tx.Commit(ctx); err != nil {
		return domain.AllocationHistoryEntry{}, err
	}
	return entry, nil
}

func (s *Store) RecordAllocationOutcome(ctx context.Context, entry domain.AllocationHistoryEntry, lateItem *domain.AllocationLateItem) error {
	return pgtenant.WithPgxTenantTx(ctx, s.pool, entry.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `
			INSERT INTO case_allocation_history
				(tenant_id, id, allocation_group_id, application_id, work_item_id, assigned_actor_id, action, status, reason, processed_by, correlation_id, created_at)
			VALUES ($1,$2::uuid,$3::uuid,$4,$5,NULLIF($6,''),$7,$8,$9,$10,$11,$12)`,
			entry.TenantID, entry.ID, entry.AllocationGroupID, entry.ApplicationID, entry.WorkItemID,
			entry.AssignedActorID, string(entry.Action), string(entry.Status), entry.Reason,
			entry.ProcessedBy, entry.CorrelationID, entry.CreatedAt); err != nil {
			return err
		}

		if lateItem != nil {
			if _, err := tx.Exec(ctx, `
				INSERT INTO allocation_late_queue
					(tenant_id, id, allocation_group_id, application_id, work_item_id, pre_assignee, status, next_attempt_at, created_at, updated_at)
				VALUES ($1,$2::uuid,$3::uuid,$4,$5,NULLIF($6,''),$7,$8,$9,$10)
				ON CONFLICT (tenant_id, work_item_id) DO UPDATE SET
					status = 'PENDING',
					next_attempt_at = EXCLUDED.next_attempt_at,
					updated_at = EXCLUDED.updated_at`,
				lateItem.TenantID, lateItem.ID, lateItem.AllocationGroupID, lateItem.ApplicationID,
				lateItem.WorkItemID, lateItem.PreAssignee, lateItem.Status, lateItem.NextAttemptAt,
				lateItem.CreatedAt, lateItem.UpdatedAt); err != nil {
				return err
			}
		}
		return nil
	})
}

func (s *Store) ListAllocationHistory(ctx context.Context, tenantID, groupID, applicationID string, limit int) ([]domain.AllocationHistoryEntry, error) {
	var out []domain.AllocationHistoryEntry
	err := pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `
			SELECT tenant_id, id::text, allocation_group_id::text, application_id, work_item_id,
			       COALESCE(assigned_actor_id, ''), action, status, COALESCE(reason, ''),
			       processed_by, correlation_id, created_at
			FROM case_allocation_history
			WHERE tenant_id=$1
			  AND ($2='' OR allocation_group_id=$2::uuid)
			  AND ($3='' OR application_id=$3)
			ORDER BY created_at DESC, id DESC
			LIMIT $4`, tenantID, groupID, applicationID, limit)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var e domain.AllocationHistoryEntry
			var action, status string
			if err = rows.Scan(&e.TenantID, &e.ID, &e.AllocationGroupID, &e.ApplicationID, &e.WorkItemID,
				&e.AssignedActorID, &action, &status, &e.Reason, &e.ProcessedBy, &e.CorrelationID, &e.CreatedAt); err != nil {
				return err
			}
			e.Action = domain.AllocationAction(action)
			e.Status = domain.AllocationOutcome(status)
			out = append(out, e)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, err
	}
	return out, nil
}

func (s *Store) ResetDueGroupCounters(ctx context.Context, now time.Time) (int, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return 0, err
	}
	defer func() { _ = tx.Rollback(ctx) }()

	rows, err := tx.Query(ctx, `
		SELECT tenant_id, id::text, timezone, COALESCE(to_char(time_reset_counter, 'HH24:MI:SS'), '00:00:00'),
		       COALESCE(to_char(last_counter_reset_date, 'YYYY-MM-DD'), '')
		FROM allocation_groups
		WHERE reset_counter_by_day = true AND active_status = 'ACTIVE' AND NOT is_deleted
		FOR UPDATE SKIP LOCKED`)
	if err != nil {
		return 0, err
	}
	type dueGroup struct {
		tenantID  string
		groupID   string
		localDate string
	}
	var due []dueGroup
	for rows.Next() {
		var tenantID, groupID, tz, resetClock, lastDate string
		if err = rows.Scan(&tenantID, &groupID, &tz, &resetClock, &lastDate); err != nil {
			rows.Close()
			return 0, err
		}
		loc, locErr := time.LoadLocation(tz)
		if locErr != nil {
			loc = time.UTC
		}
		localNow := now.In(loc)
		today := localNow.Format("2006-01-02")
		if lastDate == today {
			continue
		}
		if localNow.Format("15:04:05") >= resetClock {
			due = append(due, dueGroup{tenantID: tenantID, groupID: groupID, localDate: today})
		}
	}
	rows.Close()

	for _, g := range due {
		if err = pgtenant.BindPgxTenant(ctx, tx, g.tenantID); err != nil {
			return 0, err
		}
		if _, err = tx.Exec(ctx, `UPDATE allocation_users SET total_count=0, updated_at=$1 WHERE tenant_id=$2 AND allocation_group_id=$3::uuid`, now, g.tenantID, g.groupID); err != nil {
			return 0, err
		}
		if _, err = tx.Exec(ctx, `UPDATE allocation_groups SET last_counter_reset_date=$1::date, updated_at=$2 WHERE tenant_id=$3 AND id=$4::uuid`, g.localDate, now, g.tenantID, g.groupID); err != nil {
			return 0, err
		}
	}
	if err = tx.Commit(ctx); err != nil {
		return 0, err
	}
	return len(due), nil
}

func (s *Store) ApplyScheduledUserStatuses(ctx context.Context, now time.Time) (int, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return 0, err
	}
	defer func() { _ = tx.Rollback(ctx) }()

	rows, err := tx.Query(ctx, `
		SELECT tenant_id, id::text, active_status, auto_active_at, auto_deactive_at
		FROM allocation_users
		WHERE (auto_active_at IS NOT NULL AND auto_active_at <= $1)
		   OR (auto_deactive_at IS NOT NULL AND auto_deactive_at <= $1)
		FOR UPDATE SKIP LOCKED`, now)
	if err != nil {
		return 0, err
	}
	type flip struct {
		tenantID string
		id       string
		status   domain.AllocationStatus
	}
	var flips []flip
	for rows.Next() {
		var u domain.AllocationUser
		var status string
		if err = rows.Scan(&u.TenantID, &u.ID, &status, &u.AutoActiveAt, &u.AutoDeactiveAt); err != nil {
			rows.Close()
			return 0, err
		}
		u.ActiveStatus = domain.AllocationStatus(status)
		if nextStatus, changed := domain.ComputeScheduledStatus(u, now); changed {
			flips = append(flips, flip{tenantID: u.TenantID, id: u.ID, status: nextStatus})
		}
	}
	rows.Close()

	for _, f := range flips {
		if err = pgtenant.BindPgxTenant(ctx, tx, f.tenantID); err != nil {
			return 0, err
		}
		if _, err = tx.Exec(ctx, `
			UPDATE allocation_users
			SET active_status=$1, updated_at=$2, updated_by='system:scheduler', row_version=row_version+1
			WHERE tenant_id=$3 AND id=$4::uuid`, string(f.status), now, f.tenantID, f.id); err != nil {
			return 0, err
		}
	}
	if err = tx.Commit(ctx); err != nil {
		return 0, err
	}
	return len(flips), nil
}

func (s *Store) ClaimDueAllocationLateItems(ctx context.Context, workerID string, batchSize int, leaseDuration time.Duration, now time.Time) ([]domain.AllocationLateItem, error) {
	if batchSize <= 0 {
		batchSize = 50
	}
	leaseUntil := now.Add(leaseDuration)
	rows, err := s.pool.Query(ctx, `
		WITH due AS (
			SELECT tenant_id, id
			FROM allocation_late_queue
			WHERE status = 'PENDING'
			  AND next_attempt_at <= $1
			  AND (lease_until IS NULL OR lease_until <= $1)
			ORDER BY next_attempt_at ASC, id ASC
			LIMIT $2
			FOR UPDATE SKIP LOCKED
		)
		UPDATE allocation_late_queue q
		SET lease_owner = $3, lease_until = $4, attempts = q.attempts + 1, updated_at = $1
		FROM due
		WHERE q.tenant_id = due.tenant_id AND q.id = due.id
		RETURNING q.tenant_id, q.id::text, q.allocation_group_id::text, q.application_id, q.work_item_id,
		          COALESCE(q.pre_assignee, ''), q.status, q.attempts, q.next_attempt_at, q.created_at, q.updated_at`,
		now, batchSize, workerID, leaseUntil)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var items []domain.AllocationLateItem
	for rows.Next() {
		var it domain.AllocationLateItem
		if err = rows.Scan(&it.TenantID, &it.ID, &it.AllocationGroupID, &it.ApplicationID, &it.WorkItemID,
			&it.PreAssignee, &it.Status, &it.Attempts, &it.NextAttemptAt, &it.CreatedAt, &it.UpdatedAt); err != nil {
			return nil, err
		}
		items = append(items, it)
	}
	return items, rows.Err()
}

func (s *Store) CompleteAllocationLateItem(ctx context.Context, tenantID, itemID, status, lastError string, nextAttemptAt *time.Time, now time.Time) error {
	return pgtenant.WithPgxTenantTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			UPDATE allocation_late_queue
			SET status=$1, last_error=NULLIF($2,''), next_attempt_at=COALESCE($3, next_attempt_at),
			    lease_owner=NULL, lease_until=NULL, updated_at=$4
			WHERE tenant_id=$5 AND id=$6::uuid`,
			status, lastError, nextAttemptAt, now, tenantID, itemID)
		return err
	})
}

func scanAllocationGroup(row pgx.Row) (domain.AllocationGroup, error) {
	var g domain.AllocationGroup
	var status string
	err := row.Scan(
		&g.TenantID, &g.ID, &g.GroupCode, &g.Name, &status, &g.LimitCheck,
		&g.ResetCounterByDay, &g.TimeResetCounter, &g.Timezone, &g.LastCounterResetDate,
		&g.RowVersion, &g.CreatedAt, &g.CreatedBy, &g.UpdatedAt, &g.UpdatedBy, &g.IsDeleted,
	)
	if errors.Is(err, pgx.ErrNoRows) {
		return domain.AllocationGroup{}, application.ErrAllocationNotFound
	}
	if err != nil {
		return domain.AllocationGroup{}, fmt.Errorf("scan allocation group: %w", err)
	}
	g.ActiveStatus = domain.AllocationStatus(status)
	return g, nil
}

func isUniqueViolation(err error) bool {
	var pgErr *pgconn.PgError
	return errors.As(err, &pgErr) && pgErr.Code == "23505"
}
