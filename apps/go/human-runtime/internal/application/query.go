package application

import (
	"context"
	"errors"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/domain"
)

type PageCursor struct {
	UpdatedAt  time.Time
	WorkItemID string
	Scope      WorkItemListScope
}

type WorkItemListScope int32

const (
	WorkItemListScopeAll WorkItemListScope = iota
	WorkItemListScopeAssignedToMe
	WorkItemListScopeGroupQueue
)

type CaseView struct{ Case domain.Case }
type AuditCursor struct {
	OccurredAt time.Time
	AuditID    string
}
type AssignmentPolicyCursor struct {
	PolicyRef, WorkflowType, WorkflowVersion, NodeID string
}
type AuditRecord struct {
	AuditID       string
	WorkItemID    string
	CaseID        string
	ActorID       string
	Action        string
	OccurredAt    time.Time
	CommandID     string
	CorrelationID string
	FromVersion   int64
	ToVersion     int64
	DetailsJSON   []byte
}
type AssignmentGroup struct {
	GroupID     string
	PolicyCount uint64
}
type AssignmentPolicyPage struct {
	Policies []domain.AssignmentPolicy
	Next     *AssignmentPolicyCursor
}

type WorkItemFilter struct {
	ProductCode      string
	ApplicationCode  string
	WorkflowType     string
	NodeID           string
	TimeType         string // created | updated | sla_deadline
	FromTime         *time.Time
	ToTime           *time.Time
	Keyword          string
	IncludeCompleted bool
	SortBy           string // updated_at | created_at | record_code | customer_code | customer_name | branch_code | branch_name | node_id | created_by
	SortDir          string // asc | desc
}

func (f WorkItemFilter) HasFilterOrCustomSort() bool {
	return f.ProductCode != "" || f.ApplicationCode != "" || f.WorkflowType != "" ||
		f.NodeID != "" || f.FromTime != nil || f.ToTime != nil || f.Keyword != "" ||
		f.IncludeCompleted || (f.SortBy != "" && f.SortBy != "updated_at") || f.SortDir == "asc"
}

type ProductFacetCount struct {
	ProductCode string
	Count       uint64
}

type ApplicationFacetCount struct {
	ProductCode     string
	ApplicationCode string
	Count           uint64
}

type WorkItemFacets struct {
	MyCount       uint64
	TotalCount    uint64
	ByProduct     []ProductFacetCount
	ByApplication []ApplicationFacetCount
}

type FilteredWorkItemQueryPort interface {
	ListWorkItemsFiltered(context.Context, string, string, []string, WorkItemListScope, WorkItemFilter, int, *PageCursor) ([]domain.WorkItem, *PageCursor, uint64, error)
	GetWorkItemFacets(context.Context, string, string, []string, bool) (WorkItemFacets, error)
}

type QueryPort interface {
	GetWorkItem(context.Context, string, string) (domain.WorkItem, error)
	ListWorkItems(context.Context, string, string, []string, WorkItemListScope, int, *PageCursor) ([]domain.WorkItem, *PageCursor, error)
	GetCase(context.Context, string, string) (CaseView, error)
	ListAuditRecords(context.Context, string, string, string, int, *AuditCursor) ([]AuditRecord, *AuditCursor, error)
	ListAssignmentGroups(context.Context, string) ([]AssignmentGroup, error)
}

type AssignmentPolicyQueryPort interface {
	ListAssignmentPolicies(context.Context, string, string, string, int, *AssignmentPolicyCursor) ([]domain.AssignmentPolicy, *AssignmentPolicyCursor, error)
}

type ActorIdentity struct {
	ActorID      string
	Groups       map[string]struct{}
	Capabilities map[string]struct{}
}
type ActorVerificationRequest struct {
	TenantID    string
	CommandID   string
	EvaluatedAt time.Time
	Credential  ActorCredential
}

func NormalizePageSize(limit int, policy RuntimePolicy) (int, error) {
	if policy.QueryDefaultPageSize == 0 ||
		policy.QueryMaxPageSize < policy.QueryDefaultPageSize {
		return 0, errors.New("query page policy is invalid")
	}
	if limit <= 0 || uint64(limit) > uint64(policy.QueryMaxPageSize) {
		return int(policy.QueryDefaultPageSize), nil
	}
	return limit, nil
}

// BuildWorkItemPage converts a limit+1 keyset query result into a bounded page.
func BuildWorkItemPage(items []domain.WorkItem, limit int) ([]domain.WorkItem, *PageCursor) {
	if len(items) <= limit {
		return items, nil
	}
	items = items[:limit]
	last := items[len(items)-1]
	return items, &PageCursor{UpdatedAt: last.UpdatedAt, WorkItemID: last.ID}
}

type ActorVerifier interface {
	VerifyActor(context.Context, ActorVerificationRequest) (ActorIdentity, error)
}
