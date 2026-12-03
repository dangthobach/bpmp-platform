package postgres

import (
	"context"
	"errors"
	"fmt"
	"math"
	"strings"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/application"
	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/domain"
)

func (s *Store) ListAssignmentGroups(ctx context.Context, tenantID string) ([]application.AssignmentGroup, error) {
	rows, err := s.pool.Query(ctx, `SELECT candidate_group, count(*) FROM assignment_policies
		WHERE tenant_id=$1 AND candidate_group IS NOT NULL AND NOT is_deleted
		GROUP BY candidate_group ORDER BY candidate_group`, tenantID)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	groups := make([]application.AssignmentGroup, 0)
	for rows.Next() {
		var group application.AssignmentGroup
		var policyCount int64
		if err = rows.Scan(&group.GroupID, &policyCount); err != nil {
			return nil, err
		}
		if policyCount < 0 {
			return nil, errors.New("assignment policy count is invalid")
		}
		group.PolicyCount = uint64(policyCount)
		groups = append(groups, group)
	}
	if err = rows.Err(); err != nil {
		return nil, err
	}
	return groups, nil
}

func (s *Store) ListAssignmentPolicies(ctx context.Context, tenantID, workflowType, workflowVersion string, limit int, cursor *application.AssignmentPolicyCursor) ([]domain.AssignmentPolicy, *application.AssignmentPolicyCursor, error) {
	if limit <= 0 {
		return nil, nil, errors.New("assignment policy query limit must be normalized")
	}
	var policyRef, cursorWorkflowType, cursorWorkflowVersion, cursorNodeID string
	if cursor != nil {
		policyRef, cursorWorkflowType, cursorWorkflowVersion, cursorNodeID = cursor.PolicyRef, cursor.WorkflowType, cursor.WorkflowVersion, cursor.NodeID
	}
	rows, err := s.pool.Query(ctx, `SELECT policy_ref,workflow_type,workflow_version,node_id,COALESCE(assignee_id,''),
		COALESCE(candidate_group,''),sla_duration_ms,COALESCE(escalation_policy_ref,''),config_version,version
		FROM assignment_policies WHERE tenant_id=$1 AND NOT is_deleted AND ($2='' OR workflow_type=$2)
		AND ($3='' OR workflow_version=$3) AND ($4='' OR (policy_ref,workflow_type,workflow_version,node_id)>($4,$5,$6,$7))
		ORDER BY policy_ref,workflow_type,workflow_version,node_id LIMIT $8`, tenantID, workflowType, workflowVersion,
		policyRef, cursorWorkflowType, cursorWorkflowVersion, cursorNodeID, limit+1)
	if err != nil {
		return nil, nil, err
	}
	defer rows.Close()
	policies := make([]domain.AssignmentPolicy, 0, limit+1)
	for rows.Next() {
		var policy domain.AssignmentPolicy
		var slaMilliseconds int64
		policy.TenantID = tenantID
		if err = rows.Scan(&policy.Reference, &policy.WorkflowType, &policy.WorkflowVersion, &policy.NodeID,
			&policy.Assignment.AssigneeID, &policy.Assignment.CandidateGroup, &slaMilliseconds,
			&policy.EscalationPolicyRef, &policy.ConfigVersion, &policy.Version); err != nil {
			return nil, nil, err
		}
		if slaMilliseconds < 0 || slaMilliseconds > math.MaxInt64/int64(time.Millisecond) {
			return nil, nil, errors.New("assignment policy SLA duration is invalid")
		}
		policy.SLADuration = time.Duration(slaMilliseconds) * time.Millisecond
		policies = append(policies, policy)
	}
	if err = rows.Err(); err != nil {
		return nil, nil, err
	}
	var next *application.AssignmentPolicyCursor
	if len(policies) > limit {
		policies = policies[:limit]
		last := policies[len(policies)-1]
		next = &application.AssignmentPolicyCursor{PolicyRef: last.Reference, WorkflowType: last.WorkflowType, WorkflowVersion: last.WorkflowVersion, NodeID: last.NodeID}
	}
	return policies, next, nil
}

func (s *Store) ListWorkItems(ctx context.Context, tenantID, actorID string, groups []string, scope application.WorkItemListScope, limit int, cursor *application.PageCursor) ([]domain.WorkItem, *application.PageCursor, error) {
	if limit <= 0 {
		return nil, nil, errors.New("work-item query limit must be normalized")
	}
	arguments := []any{tenantID}
	assignmentFilter := ""
	cursorParameter := 2
	switch scope {
	case application.WorkItemListScopeAll:
		arguments = append(arguments, actorID, groups)
		assignmentFilter = "(assignee_id=$2 OR candidate_group=ANY($3::text[]))"
		cursorParameter = 4
	case application.WorkItemListScopeAssignedToMe:
		arguments = append(arguments, actorID)
		assignmentFilter = "assignee_id=$2"
		cursorParameter = 3
	case application.WorkItemListScopeGroupQueue:
		arguments = append(arguments, groups)
		assignmentFilter = "candidate_group=ANY($2::text[])"
		cursorParameter = 3
	default:
		return nil, nil, errors.New("work-item list scope is invalid")
	}
	cursorTime := time.Date(9999, 12, 31, 23, 59, 59, 0, time.UTC)
	cursorID := "~"
	if cursor != nil {
		cursorTime = cursor.UpdatedAt
		cursorID = cursor.WorkItemID
	}
	updatedAtParameter := cursorParameter
	workItemIDParameter := cursorParameter + 1
	limitParameter := cursorParameter + 2
	query := fmt.Sprintf(`%s WHERE tenant_id=$1 AND NOT is_deleted AND status IN ('ACTIVE','COMPLETION_REQUESTED')
	        AND %s AND (updated_at,work_item_id)<($%d::timestamptz,$%d::text)
        ORDER BY updated_at DESC,work_item_id DESC LIMIT $%d`, workItemSelect, assignmentFilter,
		updatedAtParameter, workItemIDParameter, limitParameter)
	arguments = append(arguments, cursorTime, cursorID, limit+1)
	rows, err := s.pool.Query(ctx, query, arguments...)
	if err != nil {
		return nil, nil, err
	}
	defer rows.Close()
	items := make([]domain.WorkItem, 0, limit+1)
	for rows.Next() {
		item, scanErr := scanWorkItem(rows)
		if scanErr != nil {
			return nil, nil, scanErr
		}
		items = append(items, item)
	}
	if err = rows.Err(); err != nil {
		return nil, nil, err
	}
	items, next := application.BuildWorkItemPage(items, limit)
	return items, next, nil
}

func (s *Store) ListWorkItemsFiltered(
	ctx context.Context,
	tenantID, actorID string,
	groups []string,
	scope application.WorkItemListScope,
	filter application.WorkItemFilter,
	limit int,
	cursor *application.PageCursor,
) ([]domain.WorkItem, *application.PageCursor, uint64, error) {
	if limit <= 0 {
		return nil, nil, 0, errors.New("work-item query limit must be normalized")
	}
	args := []any{tenantID}
	nextArg := func(v any) string {
		args = append(args, v)
		return fmt.Sprintf("$%d", len(args))
	}

	clauses := []string{"tenant_id = $1", "NOT is_deleted"}
	if filter.IncludeCompleted {
		clauses = append(clauses, "status IN ('ACTIVE','COMPLETION_REQUESTED','COMPLETED')")
	} else {
		clauses = append(clauses, "status IN ('ACTIVE','COMPLETION_REQUESTED')")
	}
	switch scope {
	case application.WorkItemListScopeAll:
		a := nextArg(actorID)
		g := nextArg(groups)
		clauses = append(clauses, fmt.Sprintf("(assignee_id = %s OR candidate_group = ANY(%s::text[]))", a, g))
	case application.WorkItemListScopeAssignedToMe:
		a := nextArg(actorID)
		clauses = append(clauses, fmt.Sprintf("assignee_id = %s", a))
	case application.WorkItemListScopeGroupQueue:
		g := nextArg(groups)
		clauses = append(clauses, fmt.Sprintf("candidate_group = ANY(%s::text[])", g))
	default:
		return nil, nil, 0, errors.New("work-item list scope is invalid")
	}

	if v := strings.TrimSpace(filter.ProductCode); v != "" {
		clauses = append(clauses, fmt.Sprintf("product_code = %s", nextArg(v)))
	}
	if v := strings.TrimSpace(filter.ApplicationCode); v != "" {
		clauses = append(clauses, fmt.Sprintf("application_code = %s", nextArg(v)))
	}
	if v := strings.TrimSpace(filter.WorkflowType); v != "" {
		clauses = append(clauses, fmt.Sprintf("workflow_type = %s", nextArg(v)))
	}
	if v := strings.TrimSpace(filter.NodeID); v != "" {
		clauses = append(clauses, fmt.Sprintf("node_id = %s", nextArg(v)))
	}

	timeCol := "created_at"
	switch strings.ToLower(strings.TrimSpace(filter.TimeType)) {
	case "updated", "updated_at":
		timeCol = "updated_at"
	case "sla", "sla_deadline":
		timeCol = "sla_deadline"
	}
	if filter.FromTime != nil {
		clauses = append(clauses, fmt.Sprintf("%s >= %s::timestamptz", timeCol, nextArg(*filter.FromTime)))
	}
	if filter.ToTime != nil {
		clauses = append(clauses, fmt.Sprintf("%s <= %s::timestamptz", timeCol, nextArg(*filter.ToTime)))
	}
	if kw := strings.TrimSpace(filter.Keyword); kw != "" {
		pattern := "%" + kw + "%"
		p := nextArg(pattern)
		clauses = append(clauses, fmt.Sprintf(
			"(record_code ILIKE %s OR work_item_id ILIKE %s OR instance_id ILIKE %s OR customer_code ILIKE %s OR customer_name ILIKE %s OR branch_code ILIKE %s OR branch_name ILIKE %s OR node_id ILIKE %s)",
			p, p, p, p, p, p, p, p,
		))
	}

	baseWhere := strings.Join(clauses, " AND ")
	var totalCount int64
	if err := s.pool.QueryRow(ctx, "SELECT count(*) FROM work_items WHERE "+baseWhere, args...).Scan(&totalCount); err != nil {
		return nil, nil, 0, err
	}

	sortCol := "updated_at"
	switch strings.ToLower(strings.TrimSpace(filter.SortBy)) {
	case "created_at", "started_at", "startedat":
		sortCol = "created_at"
	case "record_code", "recordcode":
		sortCol = "record_code"
	case "customer_code", "customercode":
		sortCol = "customer_code"
	case "customer_name", "customername":
		sortCol = "customer_name"
	case "branch_code", "branchcode":
		sortCol = "branch_code"
	case "branch_name", "branchname":
		sortCol = "branch_name"
	case "node_id", "taskname", "task_name":
		sortCol = "node_id"
	case "created_by", "createdby":
		sortCol = "created_by"
	}
	sortDir := "DESC"
	if strings.EqualFold(strings.TrimSpace(filter.SortDir), "asc") {
		sortDir = "ASC"
	}

	pageClauses := append([]string(nil), clauses...)
	if cursor != nil && sortCol == "updated_at" {
		ct := nextArg(cursor.UpdatedAt)
		cid := nextArg(cursor.WorkItemID)
		op := "<"
		if sortDir == "ASC" {
			op = ">"
		}
		pageClauses = append(pageClauses, fmt.Sprintf("(updated_at, work_item_id) %s (%s::timestamptz, %s::text)", op, ct, cid))
	}
	limitParam := nextArg(limit + 1)
	query := fmt.Sprintf("%s WHERE %s ORDER BY %s %s, work_item_id %s LIMIT %s",
		workItemSelect, strings.Join(pageClauses, " AND "), sortCol, sortDir, sortDir, limitParam)

	rows, err := s.pool.Query(ctx, query, args...)
	if err != nil {
		return nil, nil, 0, err
	}
	defer rows.Close()
	items := make([]domain.WorkItem, 0, limit+1)
	for rows.Next() {
		item, scanErr := scanWorkItem(rows)
		if scanErr != nil {
			return nil, nil, 0, scanErr
		}
		items = append(items, item)
	}
	if err = rows.Err(); err != nil {
		return nil, nil, 0, err
	}
	items, next := application.BuildWorkItemPage(items, limit)
	if totalCount < 0 {
		totalCount = 0
	}
	return items, next, uint64(totalCount), nil
}

func (s *Store) GetWorkItemFacets(
	ctx context.Context,
	tenantID, actorID string,
	groups []string,
	includeCompleted bool,
) (application.WorkItemFacets, error) {
	statusClause := "status IN ('ACTIVE','COMPLETION_REQUESTED')"
	if includeCompleted {
		statusClause = "status IN ('ACTIVE','COMPLETION_REQUESTED','COMPLETED')"
	}
	var facets application.WorkItemFacets
	var myCount, totalCount int64
	err := s.pool.QueryRow(ctx, fmt.Sprintf(`
		SELECT
			COALESCE(SUM(CASE WHEN assignee_id = $2 THEN 1 ELSE 0 END), 0),
			COUNT(*)
		FROM work_items
		WHERE tenant_id = $1 AND NOT is_deleted AND %s
		  AND (assignee_id = $2 OR candidate_group = ANY($3::text[]))`, statusClause),
		tenantID, actorID, groups,
	).Scan(&myCount, &totalCount)
	if err != nil {
		return facets, err
	}
	if myCount > 0 {
		facets.MyCount = uint64(myCount)
	}
	if totalCount > 0 {
		facets.TotalCount = uint64(totalCount)
	}

	prodRows, err := s.pool.Query(ctx, fmt.Sprintf(`
		SELECT product_code, COUNT(*)
		FROM work_items
		WHERE tenant_id = $1 AND NOT is_deleted AND %s
		  AND (assignee_id = $2 OR candidate_group = ANY($3::text[]))
		  AND product_code <> ''
		GROUP BY product_code
		ORDER BY product_code`, statusClause),
		tenantID, actorID, groups,
	)
	if err != nil {
		return facets, err
	}
	defer prodRows.Close()
	for prodRows.Next() {
		var pc string
		var cnt int64
		if scanErr := prodRows.Scan(&pc, &cnt); scanErr != nil {
			return facets, scanErr
		}
		if cnt > 0 {
			facets.ByProduct = append(facets.ByProduct, application.ProductFacetCount{
				ProductCode: pc, Count: uint64(cnt),
			})
		}
	}
	if err = prodRows.Err(); err != nil {
		return facets, err
	}

	appRows, err := s.pool.Query(ctx, fmt.Sprintf(`
		SELECT product_code, application_code, COUNT(*)
		FROM work_items
		WHERE tenant_id = $1 AND NOT is_deleted AND %s
		  AND (assignee_id = $2 OR candidate_group = ANY($3::text[]))
		  AND application_code <> ''
		GROUP BY product_code, application_code
		ORDER BY product_code, application_code`, statusClause),
		tenantID, actorID, groups,
	)
	if err != nil {
		return facets, err
	}
	defer appRows.Close()
	for appRows.Next() {
		var pc, ac string
		var cnt int64
		if scanErr := appRows.Scan(&pc, &ac, &cnt); scanErr != nil {
			return facets, scanErr
		}
		if cnt > 0 {
			facets.ByApplication = append(facets.ByApplication, application.ApplicationFacetCount{
				ProductCode: pc, ApplicationCode: ac, Count: uint64(cnt),
			})
		}
	}
	if err = appRows.Err(); err != nil {
		return facets, err
	}
	return facets, nil
}

func (s *Store) GetCase(ctx context.Context, tenantID, caseID string) (application.CaseView, error) {
	var c domain.Case
	err := s.pool.QueryRow(ctx, `SELECT tenant_id,case_id,case_type,status,version,updated_at FROM human_cases WHERE tenant_id=$1 AND case_id=$2 AND NOT is_deleted`, tenantID, caseID).Scan(&c.TenantID, &c.ID, &c.CaseType, &c.Status, &c.Version, &c.UpdatedAt)
	if err != nil {
		return application.CaseView{}, err
	}
	c.Stages = map[string]domain.PlanItemStatus{}
	c.Milestones = map[string]domain.PlanItemStatus{}
	rows, err := s.pool.Query(ctx, `SELECT plan_item_id,plan_item_kind,status FROM human_case_plan_items WHERE tenant_id=$1 AND case_id=$2 AND NOT is_deleted ORDER BY plan_item_id`, tenantID, caseID)
	if err != nil {
		return application.CaseView{}, err
	}
	defer rows.Close()
	for rows.Next() {
		var id, kind string
		var status domain.PlanItemStatus
		if err = rows.Scan(&id, &kind, &status); err != nil {
			return application.CaseView{}, err
		}
		if kind == "STAGE" {
			c.Stages[id] = status
		} else {
			c.Milestones[id] = status
		}
	}
	if err = rows.Err(); err != nil {
		return application.CaseView{}, err
	}
	return application.CaseView{Case: c}, nil
}

func (s *Store) ListAuditRecords(ctx context.Context, tenantID, workItemID, caseID string, limit int, cursor *application.AuditCursor) ([]application.AuditRecord, *application.AuditCursor, error) {
	if limit <= 0 {
		return nil, nil, errors.New("audit query limit must be normalized")
	}
	cursorTime := time.Date(9999, 12, 31, 23, 59, 59, 0, time.UTC)
	cursorID := "~"
	if cursor != nil {
		cursorTime = cursor.OccurredAt
		cursorID = cursor.AuditID
	}
	rows, err := s.pool.Query(ctx, `SELECT audit_id,COALESCE(work_item_id,''),COALESCE(case_id,''),actor_id,action,occurred_at,
		COALESCE(command_id,''),COALESCE(correlation_id,''),COALESCE(from_version,0),COALESCE(to_version,0),details
		FROM human_audit_log WHERE tenant_id=$1 AND NOT is_deleted AND ($2='' OR work_item_id=$2) AND ($3='' OR case_id=$3)
		AND (occurred_at,audit_id)<($4,$5) ORDER BY occurred_at DESC,audit_id DESC LIMIT $6`, tenantID, workItemID, caseID, cursorTime, cursorID, limit+1)
	if err != nil {
		return nil, nil, err
	}
	defer rows.Close()
	records := make([]application.AuditRecord, 0, limit+1)
	for rows.Next() {
		var record application.AuditRecord
		if err = rows.Scan(&record.AuditID, &record.WorkItemID, &record.CaseID, &record.ActorID, &record.Action, &record.OccurredAt, &record.CommandID, &record.CorrelationID, &record.FromVersion, &record.ToVersion, &record.DetailsJSON); err != nil {
			return nil, nil, err
		}
		records = append(records, record)
	}
	if err = rows.Err(); err != nil {
		return nil, nil, err
	}
	var next *application.AuditCursor
	if len(records) > limit {
		records = records[:limit]
		last := records[len(records)-1]
		next = &application.AuditCursor{OccurredAt: last.OccurredAt, AuditID: last.AuditID}
	}
	return records, next, nil
}

var _ application.QueryPort = (*Store)(nil)
