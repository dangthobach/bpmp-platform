package postgres

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"regexp"
	"strings"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/application"
	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/domain"
	"github.com/dangthobach/bpmp-platform/go/platform/pgtenant"
	"github.com/jackc/pgx/v5"
)

var validAttrKeyRegex = regexp.MustCompile(`^[a-zA-Z][a-zA-Z0-9_.-]{0,63}$`)

func (s *Store) ListAssignmentGroups(ctx context.Context, tenantID string) ([]application.AssignmentGroup, error) {
	groups := make([]application.AssignmentGroup, 0)
	err := pgtenant.WithPgxTenantIdentifierReadTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT candidate_group, count(*) FROM assignment_policies
			WHERE tenant_id=$1 AND candidate_group IS NOT NULL AND NOT is_deleted
			GROUP BY candidate_group ORDER BY candidate_group`, tenantID)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var group application.AssignmentGroup
			var policyCount int64
			if err = rows.Scan(&group.GroupID, &policyCount); err != nil {
				return err
			}
			if policyCount < 0 {
				return errors.New("assignment policy count is invalid")
			}
			group.PolicyCount = uint64(policyCount)
			groups = append(groups, group)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, err
	}
	return groups, nil
}

func (s *Store) ListAssignmentPolicies(ctx context.Context, tenantID, workflowType, workflowVersion, projectID string, limit int, cursor *application.AssignmentPolicyCursor) ([]domain.AssignmentPolicy, *application.AssignmentPolicyCursor, error) {
	if limit <= 0 {
		return nil, nil, errors.New("assignment policy query limit must be normalized")
	}
	var policyRef, cursorWorkflowType, cursorWorkflowVersion, cursorNodeID string
	if cursor != nil {
		policyRef, cursorWorkflowType, cursorWorkflowVersion, cursorNodeID = cursor.PolicyRef, cursor.WorkflowType, cursor.WorkflowVersion, cursor.NodeID
	}
	policies := make([]domain.AssignmentPolicy, 0, limit+1)
	err := pgtenant.WithPgxTenantIdentifierReadTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT policy_ref,workflow_type,workflow_version,node_id,COALESCE(assignee_id,''),
			COALESCE(candidate_group,''),sla_duration_ms,COALESCE(escalation_policy_ref,''),config_version,COALESCE(project_id,''),version
			FROM assignment_policies WHERE tenant_id=$1 AND NOT is_deleted AND ($2='' OR workflow_type=$2)
			AND ($3='' OR workflow_version=$3) AND ($4='' OR project_id=$4) AND ($5='' OR (policy_ref,workflow_type,workflow_version,node_id)>($5,$6,$7,$8))
			ORDER BY policy_ref,workflow_type,workflow_version,node_id LIMIT $9`, tenantID, workflowType, workflowVersion, projectID,
			policyRef, cursorWorkflowType, cursorWorkflowVersion, cursorNodeID, limit+1)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var policy domain.AssignmentPolicy
			var slaMilliseconds int64
			policy.TenantID = tenantID
			if err = rows.Scan(&policy.Reference, &policy.WorkflowType, &policy.WorkflowVersion, &policy.NodeID,
				&policy.Assignment.AssigneeID, &policy.Assignment.CandidateGroup, &slaMilliseconds,
				&policy.EscalationPolicyRef, &policy.ConfigVersion, &policy.ProjectID, &policy.Version); err != nil {
				return err
			}
			if slaMilliseconds < 0 || slaMilliseconds > math.MaxInt64/int64(time.Millisecond) {
				return errors.New("assignment policy SLA duration is invalid")
			}
			policy.SLADuration = time.Duration(slaMilliseconds) * time.Millisecond
			policies = append(policies, policy)
		}
		return rows.Err()
	})
	if err != nil {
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
	items := make([]domain.WorkItem, 0, limit+1)
	err := pgtenant.WithPgxTenantIdentifierReadTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		rows, err := tx.Query(ctx, query, arguments...)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			item, scanErr := scanWorkItem(rows)
			if scanErr != nil {
				return scanErr
			}
			items = append(items, item)
		}
		return rows.Err()
	})
	if err != nil {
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
	if st := strings.ToUpper(strings.TrimSpace(filter.Status)); st != "" && st != "ALL" {
		switch st {
		case "ACTIVE", "COMPLETION_REQUESTED", "COMPLETED", "CANCELLED":
			clauses = append(clauses, fmt.Sprintf("status = %s", nextArg(st)))
		default:
			return nil, nil, 0, errors.New("work-item status filter is invalid")
		}
	} else if filter.IncludeCompleted {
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

	if v := strings.TrimSpace(filter.ProjectID); v != "" {
		clauses = append(clauses, fmt.Sprintf("project_id = %s", nextArg(v)))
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
	if v := strings.TrimSpace(filter.WorkflowVersion); v != "" {
		clauses = append(clauses, fmt.Sprintf("workflow_version = %s", nextArg(v)))
	}
	if v := strings.TrimSpace(filter.NodeID); v != "" {
		clauses = append(clauses, fmt.Sprintf("node_id = %s", nextArg(v)))
	}
	if v := strings.TrimSpace(filter.AssigneeID); v != "" {
		clauses = append(clauses, fmt.Sprintf("assignee_id = %s", nextArg(v)))
	}
	if v := strings.TrimSpace(filter.CandidateGroup); v != "" {
		clauses = append(clauses, fmt.Sprintf("candidate_group = %s", nextArg(v)))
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
		if len(filter.KeywordFields) > 0 {
			orParts := make([]string, 0, len(filter.KeywordFields))
			for _, field := range filter.KeywordFields {
				if expr := workItemSearchExpr(field, nextArg); expr != "" {
					orParts = append(orParts, fmt.Sprintf("%s ILIKE %s", expr, p))
				}
			}
			if len(orParts) > 0 {
				clauses = append(clauses, "("+strings.Join(orParts, " OR ")+")")
			}
		} else {
			clauses = append(clauses, fmt.Sprintf(
				"(record_code ILIKE %s OR work_item_id ILIKE %s OR instance_id ILIKE %s OR customer_code ILIKE %s OR customer_name ILIKE %s OR branch_code ILIKE %s OR branch_name ILIKE %s OR node_id ILIKE %s OR custom_attributes::text ILIKE %s)",
				p, p, p, p, p, p, p, p, p,
			))
		}
	}
	for _, af := range filter.AttributeFilters {
		key := strings.TrimSpace(af.Key)
		if !validAttrKeyRegex.MatchString(key) {
			return nil, nil, 0, errors.New("work-item attribute filter key is invalid")
		}
		kParam := nextArg(key)
		switch strings.ToUpper(strings.TrimSpace(af.Operator)) {
		case "", "EQ":
			vParam := nextArg(af.Value)
			clauses = append(clauses, fmt.Sprintf("COALESCE(custom_attributes->>%s,'') = %s", kParam, vParam))
		case "NEQ":
			vParam := nextArg(af.Value)
			clauses = append(clauses, fmt.Sprintf("COALESCE(custom_attributes->>%s,'') <> %s", kParam, vParam))
		case "CONTAINS":
			vParam := nextArg("%" + af.Value + "%")
			clauses = append(clauses, fmt.Sprintf("COALESCE(custom_attributes->>%s,'') ILIKE %s", kParam, vParam))
		default:
			return nil, nil, 0, errors.New("work-item attribute filter operator is invalid")
		}
	}

	baseWhere := strings.Join(clauses, " AND ")
	countArgs := append([]any(nil), args...)

	sortExpr, sortCanonical, isTimestampSort := resolveWorkItemSort(filter.SortBy, nextArg)
	sortDir := "DESC"
	if strings.EqualFold(strings.TrimSpace(filter.SortDir), "asc") {
		sortDir = "ASC"
	}

	pageClauses := append([]string(nil), clauses...)
	if cursor != nil && cursor.WorkItemID != "" {
		op := "<"
		if sortDir == "ASC" {
			op = ">"
		}
		cid := nextArg(cursor.WorkItemID)
		if isTimestampSort {
			cursorTS := cursor.UpdatedAt
			if cursor.SortValue != "" {
				if parsed, parseErr := time.Parse(time.RFC3339Nano, cursor.SortValue); parseErr == nil {
					cursorTS = parsed
				}
			}
			ct := nextArg(cursorTS)
			pageClauses = append(pageClauses, fmt.Sprintf("(%s, work_item_id) %s (%s::timestamptz, %s::text)", sortExpr, op, ct, cid))
		} else {
			cv := nextArg(cursor.SortValue)
			pageClauses = append(pageClauses, fmt.Sprintf("(%s, work_item_id) %s (%s::text, %s::text)", sortExpr, op, cv, cid))
		}
	}
	limitParam := nextArg(limit + 1)
	query := fmt.Sprintf("%s WHERE %s ORDER BY %s %s, work_item_id %s LIMIT %s",
		workItemSelect, strings.Join(pageClauses, " AND "), sortExpr, sortDir, sortDir, limitParam)

	var totalCount int64
	items := make([]domain.WorkItem, 0, limit+1)
	err := pgtenant.WithPgxTenantIdentifierReadTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		if err := tx.QueryRow(ctx, "SELECT count(*) FROM work_items WHERE "+baseWhere, countArgs...).Scan(&totalCount); err != nil {
			return err
		}
		rows, err := tx.Query(ctx, query, args...)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			item, scanErr := scanWorkItem(rows)
			if scanErr != nil {
				return scanErr
			}
			items = append(items, item)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, nil, 0, err
	}
	var next *application.PageCursor
	if len(items) > limit {
		items = items[:limit]
		last := items[len(items)-1]
		next = &application.PageCursor{
			UpdatedAt:  last.UpdatedAt,
			WorkItemID: last.ID,
			SortBy:     sortCanonical,
			SortValue:  extractWorkItemSortValue(last, sortCanonical),
		}
	}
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
	err := pgtenant.WithPgxTenantIdentifierReadTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		var myCount, totalCount int64
		err := tx.QueryRow(ctx, fmt.Sprintf(`
			SELECT
				COALESCE(SUM(CASE WHEN assignee_id = $2 THEN 1 ELSE 0 END), 0),
				COUNT(*)
			FROM work_items
			WHERE tenant_id = $1 AND NOT is_deleted AND %s
			  AND (assignee_id = $2 OR candidate_group = ANY($3::text[]))`, statusClause),
			tenantID, actorID, groups,
		).Scan(&myCount, &totalCount)
		if err != nil {
			return err
		}
		if myCount > 0 {
			facets.MyCount = uint64(myCount)
		}
		if totalCount > 0 {
			facets.TotalCount = uint64(totalCount)
		}

		prodRows, err := tx.Query(ctx, fmt.Sprintf(`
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
			return err
		}
		for prodRows.Next() {
			var pc string
			var cnt int64
			if scanErr := prodRows.Scan(&pc, &cnt); scanErr != nil {
				prodRows.Close()
				return scanErr
			}
			if cnt > 0 {
				facets.ByProduct = append(facets.ByProduct, application.ProductFacetCount{
					ProductCode: pc, Count: uint64(cnt),
				})
			}
		}
		prodRows.Close()
		if err = prodRows.Err(); err != nil {
			return err
		}

		appRows, err := tx.Query(ctx, fmt.Sprintf(`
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
			return err
		}
		for appRows.Next() {
			var pc, ac string
			var cnt int64
			if scanErr := appRows.Scan(&pc, &ac, &cnt); scanErr != nil {
				appRows.Close()
				return scanErr
			}
			if cnt > 0 {
				facets.ByApplication = append(facets.ByApplication, application.ApplicationFacetCount{
					ProductCode: pc, ApplicationCode: ac, Count: uint64(cnt),
				})
			}
		}
		appRows.Close()
		if err = appRows.Err(); err != nil {
			return err
		}

		wfRows, err := tx.Query(ctx, fmt.Sprintf(`
			SELECT workflow_type, COUNT(*)
			FROM work_items
			WHERE tenant_id = $1 AND NOT is_deleted AND %s
			  AND (assignee_id = $2 OR candidate_group = ANY($3::text[]))
			  AND workflow_type <> ''
			GROUP BY workflow_type
			ORDER BY workflow_type`, statusClause),
			tenantID, actorID, groups,
		)
		if err != nil {
			return err
		}
		for wfRows.Next() {
			var wt string
			var cnt int64
			if scanErr := wfRows.Scan(&wt, &cnt); scanErr != nil {
				wfRows.Close()
				return scanErr
			}
			if cnt > 0 {
				facets.ByWorkflowType = append(facets.ByWorkflowType, application.WorkflowTypeFacetCount{WorkflowType: wt, Count: uint64(cnt)})
			}
		}
		wfRows.Close()
		if err = wfRows.Err(); err != nil {
			return err
		}

		nodeRows, err := tx.Query(ctx, fmt.Sprintf(`
			SELECT workflow_type, node_id, COUNT(*)
			FROM work_items
			WHERE tenant_id = $1 AND NOT is_deleted AND %s
			  AND (assignee_id = $2 OR candidate_group = ANY($3::text[]))
			  AND node_id <> ''
			GROUP BY workflow_type, node_id
			ORDER BY workflow_type, node_id`, statusClause),
			tenantID, actorID, groups,
		)
		if err != nil {
			return err
		}
		for nodeRows.Next() {
			var wt, nid string
			var cnt int64
			if scanErr := nodeRows.Scan(&wt, &nid, &cnt); scanErr != nil {
				nodeRows.Close()
				return scanErr
			}
			if cnt > 0 {
				facets.ByNodeID = append(facets.ByNodeID, application.NodeFacetCount{WorkflowType: wt, NodeID: nid, Count: uint64(cnt)})
			}
		}
		nodeRows.Close()
		if err = nodeRows.Err(); err != nil {
			return err
		}

		statusRows, err := tx.Query(ctx, fmt.Sprintf(`
			SELECT status, COUNT(*)
			FROM work_items
			WHERE tenant_id = $1 AND NOT is_deleted AND %s
			  AND (assignee_id = $2 OR candidate_group = ANY($3::text[]))
			GROUP BY status
			ORDER BY status`, statusClause),
			tenantID, actorID, groups,
		)
		if err != nil {
			return err
		}
		for statusRows.Next() {
			var st string
			var cnt int64
			if scanErr := statusRows.Scan(&st, &cnt); scanErr != nil {
				statusRows.Close()
				return scanErr
			}
			if cnt > 0 {
				facets.ByStatus = append(facets.ByStatus, application.StatusFacetCount{Status: st, Count: uint64(cnt)})
			}
		}
		statusRows.Close()
		if err = statusRows.Err(); err != nil {
			return err
		}

		projRows, err := tx.Query(ctx, fmt.Sprintf(`
			SELECT project_id, COUNT(*)
			FROM work_items
			WHERE tenant_id = $1 AND NOT is_deleted AND %s
			  AND (assignee_id = $2 OR candidate_group = ANY($3::text[]))
			  AND project_id <> ''
			GROUP BY project_id
			ORDER BY project_id`, statusClause),
			tenantID, actorID, groups,
		)
		if err != nil {
			return err
		}
		for projRows.Next() {
			var pid string
			var cnt int64
			if scanErr := projRows.Scan(&pid, &cnt); scanErr != nil {
				projRows.Close()
				return scanErr
			}
			if cnt > 0 {
				facets.ByProject = append(facets.ByProject, application.ProjectFacetCount{ProjectID: pid, Count: uint64(cnt)})
			}
		}
		projRows.Close()
		return projRows.Err()
	})
	return facets, err
}

func workItemSearchExpr(field string, nextArg func(any) string) string {
	trimmed := strings.TrimSpace(field)
	switch strings.ToLower(trimmed) {
	case "record_code", "recordcode":
		return "COALESCE(record_code,'')"
	case "work_item_id", "workitemid", "id":
		return "work_item_id"
	case "instance_id", "processinstancekey", "instanceid":
		return "instance_id"
	case "workflow_type", "workflowtype":
		return "workflow_type"
	case "node_id", "currentstep", "task_name", "taskname":
		return "node_id"
	case "assignee", "assignee_id", "assigneeid":
		return "COALESCE(assignee_id,'')"
	case "candidate_group", "candidategroup":
		return "COALESCE(candidate_group,'')"
	case "customer_code", "customercode":
		return "COALESCE(customer_code,'')"
	case "customer_name", "customername":
		return "COALESCE(customer_name,'')"
	case "branch_code", "branchcode":
		return "COALESCE(branch_code,'')"
	case "branch_name", "branchname":
		return "COALESCE(branch_name,'')"
	case "created_by", "startedby", "createdby":
		return "COALESCE(created_by,'')"
	default:
		key := strings.TrimPrefix(trimmed, "attr:")
		if validAttrKeyRegex.MatchString(key) {
			return fmt.Sprintf("COALESCE(custom_attributes->>%s,'')", nextArg(key))
		}
		return ""
	}
}

func resolveWorkItemSort(sortBy string, nextArg func(any) string) (expr string, canonical string, isTimestamp bool) {
	trimmed := strings.TrimSpace(sortBy)
	if strings.HasPrefix(trimmed, "attr:") {
		key := strings.TrimPrefix(trimmed, "attr:")
		if validAttrKeyRegex.MatchString(key) {
			return fmt.Sprintf("COALESCE(custom_attributes->>%s,'')", nextArg(key)), "attr:" + key, false
		}
	}
	switch strings.ToLower(trimmed) {
	case "", "updated_at", "updatedat":
		return "updated_at", "updated_at", true
	case "created_at", "createdat", "started_at", "startedat":
		return "created_at", "created_at", true
	case "sla_deadline", "sladeadline", "due_soon":
		return "COALESCE(sla_deadline, '9999-12-31T23:59:59Z'::timestamptz)", "sla_deadline", true
	case "record_code", "recordcode":
		return "COALESCE(record_code,'')", "record_code", false
	case "customer_code", "customercode":
		return "COALESCE(customer_code,'')", "customer_code", false
	case "customer_name", "customername":
		return "COALESCE(customer_name,'')", "customer_name", false
	case "branch_code", "branchcode":
		return "COALESCE(branch_code,'')", "branch_code", false
	case "branch_name", "branchname":
		return "COALESCE(branch_name,'')", "branch_name", false
	case "node_id", "taskname", "task_name", "currentstep":
		return "COALESCE(node_id,'')", "node_id", false
	case "created_by", "createdby", "startedby":
		return "COALESCE(created_by,'')", "created_by", false
	case "status":
		return "status", "status", false
	case "workflow_type", "workflowtype":
		return "workflow_type", "workflow_type", false
	case "assignee", "assignee_id", "assigneeid":
		return "COALESCE(assignee_id,'')", "assignee_id", false
	default:
		if validAttrKeyRegex.MatchString(trimmed) {
			return fmt.Sprintf("COALESCE(custom_attributes->>%s,'')", nextArg(trimmed)), "attr:" + trimmed, false
		}
		return "updated_at", "updated_at", true
	}
}

func extractWorkItemSortValue(w domain.WorkItem, canonical string) string {
	switch canonical {
	case "updated_at":
		return w.UpdatedAt.UTC().Format(time.RFC3339Nano)
	case "created_at":
		return w.CreatedAt.UTC().Format(time.RFC3339Nano)
	case "sla_deadline":
		if w.SLADeadline != nil {
			return w.SLADeadline.UTC().Format(time.RFC3339Nano)
		}
		return "9999-12-31T23:59:59Z"
	case "record_code":
		return w.RecordCode
	case "customer_code":
		return w.CustomerCode
	case "customer_name":
		return w.CustomerName
	case "branch_code":
		return w.BranchCode
	case "branch_name":
		return w.BranchName
	case "node_id":
		return w.NodeID
	case "created_by":
		return w.CreatedBy
	case "status":
		return string(w.Status)
	case "workflow_type":
		return w.WorkflowType
	case "assignee_id":
		return w.Assignment.AssigneeID
	default:
		if strings.HasPrefix(canonical, "attr:") && w.CustomAttributesJSON != "" {
			var attrs map[string]any
			if json.Unmarshal([]byte(w.CustomAttributesJSON), &attrs) == nil {
				if v, ok := attrs[strings.TrimPrefix(canonical, "attr:")]; ok && v != nil {
					return fmt.Sprint(v)
				}
			}
		}
		return ""
	}
}

func (s *Store) GetCase(ctx context.Context, tenantID, caseID string) (application.CaseView, error) {
	var c domain.Case
	c.Stages = map[string]domain.PlanItemStatus{}
	c.Milestones = map[string]domain.PlanItemStatus{}
	err := pgtenant.WithPgxTenantIdentifierReadTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		if err := tx.QueryRow(ctx, `SELECT tenant_id,case_id,case_type,status,version,updated_at FROM human_cases WHERE tenant_id=$1 AND case_id=$2 AND NOT is_deleted`, tenantID, caseID).Scan(&c.TenantID, &c.ID, &c.CaseType, &c.Status, &c.Version, &c.UpdatedAt); err != nil {
			return err
		}
		rows, err := tx.Query(ctx, `SELECT plan_item_id,plan_item_kind,status FROM human_case_plan_items WHERE tenant_id=$1 AND case_id=$2 AND NOT is_deleted ORDER BY plan_item_id`, tenantID, caseID)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var id, kind string
			var status domain.PlanItemStatus
			if err = rows.Scan(&id, &kind, &status); err != nil {
				return err
			}
			if kind == "STAGE" {
				c.Stages[id] = status
			} else {
				c.Milestones[id] = status
			}
		}
		return rows.Err()
	})
	if err != nil {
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
	records := make([]application.AuditRecord, 0, limit+1)
	err := pgtenant.WithPgxTenantIdentifierReadTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT audit_id,COALESCE(work_item_id,''),COALESCE(case_id,''),actor_id,action,occurred_at,
			COALESCE(command_id,''),COALESCE(correlation_id,''),COALESCE(from_version,0),COALESCE(to_version,0),details
			FROM human_audit_log WHERE tenant_id=$1 AND NOT is_deleted AND ($2='' OR work_item_id=$2) AND ($3='' OR case_id=$3)
			AND (occurred_at,audit_id)<($4,$5) ORDER BY occurred_at DESC,audit_id DESC LIMIT $6`, tenantID, workItemID, caseID, cursorTime, cursorID, limit+1)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var record application.AuditRecord
			if err = rows.Scan(&record.AuditID, &record.WorkItemID, &record.CaseID, &record.ActorID, &record.Action, &record.OccurredAt, &record.CommandID, &record.CorrelationID, &record.FromVersion, &record.ToVersion, &record.DetailsJSON); err != nil {
				return err
			}
			records = append(records, record)
		}
		return rows.Err()
	})
	if err != nil {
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
