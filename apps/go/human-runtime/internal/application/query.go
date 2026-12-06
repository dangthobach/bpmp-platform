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
	SortBy     string
	SortValue  string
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

type WorkItemAttributeFilter struct {
	Key      string
	Operator string
	Value    string
}

type WorkItemFilter struct {
	ProjectID        string
	ProductCode      string
	ApplicationCode  string
	WorkflowType     string
	WorkflowVersion  string
	NodeID           string
	Status           string
	AssigneeID       string
	CandidateGroup   string
	TimeType         string // created | updated | sla_deadline
	FromTime         *time.Time
	ToTime           *time.Time
	Keyword          string
	KeywordFields    []string
	AttributeFilters []WorkItemAttributeFilter
	IncludeCompleted bool
	SortBy           string // updated_at | created_at | sla_deadline | status | workflow_type | record_code | customer_code | customer_name | branch_code | branch_name | node_id | created_by | attr:<key>
	SortDir          string // asc | desc
}

func (f WorkItemFilter) HasFilterOrCustomSort() bool {
	return f.ProjectID != "" || f.ProductCode != "" || f.ApplicationCode != "" || f.WorkflowType != "" ||
		f.WorkflowVersion != "" || f.NodeID != "" || f.Status != "" || f.AssigneeID != "" || f.CandidateGroup != "" ||
		f.FromTime != nil || f.ToTime != nil || f.Keyword != "" || len(f.AttributeFilters) > 0 ||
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

type WorkflowTypeFacetCount struct {
	WorkflowType string
	Count        uint64
}

type NodeFacetCount struct {
	WorkflowType string
	NodeID       string
	Count        uint64
}

type StatusFacetCount struct {
	Status string
	Count  uint64
}

type ProjectFacetCount struct {
	ProjectID string
	Count     uint64
}

type WorkItemFacets struct {
	MyCount        uint64
	TotalCount     uint64
	ByProduct      []ProductFacetCount
	ByApplication  []ApplicationFacetCount
	ByWorkflowType []WorkflowTypeFacetCount
	ByNodeID       []NodeFacetCount
	ByStatus       []StatusFacetCount
	ByProject      []ProjectFacetCount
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
	ListAssignmentPolicies(context.Context, string, string, string, string, int, *AssignmentPolicyCursor) ([]domain.AssignmentPolicy, *AssignmentPolicyCursor, error)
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
