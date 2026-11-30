package application

import (
	"context"
	"crypto/rand"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/domain"
)

var (
	ErrAllocationNotFound = errors.New("allocation resource not found")
	ErrAllocationInvalid  = errors.New("allocation request is invalid")
	ErrAllocationConflict = errors.New("allocation optimistic lock or unique conflict")
)

type AllocationStore interface {
	CreateAllocationGroup(ctx context.Context, group domain.AllocationGroup) (domain.AllocationGroup, error)
	GetAllocationGroup(ctx context.Context, tenantID, groupID string) (domain.AllocationGroup, error)
	GetAllocationGroupByCode(ctx context.Context, tenantID, groupCode string) (domain.AllocationGroup, error)
	ListAllocationGroups(ctx context.Context, tenantID string, limit int) ([]domain.AllocationGroup, error)
	UpdateAllocationGroup(ctx context.Context, group domain.AllocationGroup, expectedVersion int64) (domain.AllocationGroup, error)
	SoftDeleteAllocationGroup(ctx context.Context, tenantID, groupID string, expectedVersion int64, deletedBy, reason string, at time.Time) error

	ReplaceAllocationScopes(ctx context.Context, tenantID, groupID string, scopes []domain.AllocationScope, actorID string, at time.Time) error
	UpsertAllocationUsers(ctx context.Context, tenantID, groupID string, users []domain.AllocationUser, actorID string, at time.Time) error
	ListAllocationUsers(ctx context.Context, tenantID, groupID string) ([]domain.AllocationUser, error)
	UpsertCutOffRule(ctx context.Context, rule domain.CutOffRule, actorID string, at time.Time) (domain.CutOffRule, error)
	DeleteCutOffRule(ctx context.Context, tenantID, groupID, ruleID string) error
	ListCutOffRules(ctx context.Context, tenantID, groupID string) ([]domain.CutOffRule, error)
	ReplaceAllocationRoles(ctx context.Context, tenantID, groupID string, roles []domain.AllocationGroupRole, actorID string, at time.Time) error

	// AtomicAssignWorkItem updates work_items.assignee_id, increments allocation_users.total_count,
	// sets last_assigned_at, and appends case_allocation_history in a single local transaction.
	AtomicAssignWorkItem(ctx context.Context, params AtomicAssignParams) (domain.AllocationHistoryEntry, error)
	RecordAllocationOutcome(ctx context.Context, entry domain.AllocationHistoryEntry, lateItem *domain.AllocationLateItem) error
	ListAllocationHistory(ctx context.Context, tenantID, groupID, applicationID string, limit int) ([]domain.AllocationHistoryEntry, error)

	// Background job primitives
	ResetDueGroupCounters(ctx context.Context, now time.Time) (int, error)
	ApplyScheduledUserStatuses(ctx context.Context, now time.Time) (int, error)
	ClaimDueAllocationLateItems(ctx context.Context, workerID string, batchSize int, leaseDuration time.Duration, now time.Time) ([]domain.AllocationLateItem, error)
	CompleteAllocationLateItem(ctx context.Context, tenantID, itemID, status, lastError string, nextAttemptAt *time.Time, now time.Time) error
}

type AtomicAssignParams struct {
	TenantID          string
	AllocationGroupID string
	ApplicationID     string
	WorkItemID        string
	TargetActorID     string
	Action            domain.AllocationAction
	Reason            string
	ProcessedBy       string
	CorrelationID     string
	OccurredAt        time.Time
	HistoryID         string
}

type AutoAllocateRequest struct {
	TenantID          string
	AllocationGroupID string
	GroupCode         string
	ApplicationID     string
	WorkItemID        string
	PreAssignee       string
	ProcessedBy       string
	CorrelationID     string
	Action            domain.AllocationAction
	OccurredAt        time.Time
}

type AutoAllocateResult struct {
	Status          domain.AllocationOutcome `json:"status"`
	AssignedActorID string                   `json:"assignedActorId,omitempty"`
	Reason          string                   `json:"reason"`
	HistoryID       string                   `json:"historyId"`
}

type ManualAssignRequest struct {
	TenantID          string
	AllocationGroupID string
	ApplicationID     string
	WorkItemID        string
	TargetActorID     string
	ProcessedBy       string
	CorrelationID     string
	OccurredAt        time.Time
}

type AllocationService struct {
	store AllocationStore
	now   func() time.Time
}

func NewAllocationService(store AllocationStore) (*AllocationService, error) {
	if store == nil {
		return nil, errors.New("allocation store is required")
	}
	return &AllocationService{store: store, now: func() time.Time { return time.Now().UTC() }}, nil
}

func (s *AllocationService) CreateGroup(ctx context.Context, group domain.AllocationGroup) (domain.AllocationGroup, error) {
	if group.ID == "" {
		group.ID = newUUIDv4()
	}
	if group.ActiveStatus == "" {
		group.ActiveStatus = domain.AllocationActive
	}
	if group.Timezone == "" {
		group.Timezone = "Asia/Ho_Chi_Minh"
	}
	if err := group.Validate(); err != nil {
		return domain.AllocationGroup{}, fmt.Errorf("%w: %v", ErrAllocationInvalid, err)
	}
	at := s.now()
	group.CreatedAt = at
	group.UpdatedAt = at
	group.RowVersion = 1
	return s.store.CreateAllocationGroup(ctx, group)
}

func (s *AllocationService) GetGroup(ctx context.Context, tenantID, groupID string) (domain.AllocationGroup, error) {
	return s.store.GetAllocationGroup(ctx, tenantID, groupID)
}

func (s *AllocationService) ListGroups(ctx context.Context, tenantID string, limit int) ([]domain.AllocationGroup, error) {
	if limit <= 0 || limit > 200 {
		limit = 50
	}
	return s.store.ListAllocationGroups(ctx, tenantID, limit)
}

func (s *AllocationService) UpdateGroup(ctx context.Context, group domain.AllocationGroup, expectedVersion int64) (domain.AllocationGroup, error) {
	if expectedVersion <= 0 {
		return domain.AllocationGroup{}, fmt.Errorf("%w: expected_version must be positive", ErrAllocationInvalid)
	}
	if err := group.Validate(); err != nil {
		return domain.AllocationGroup{}, fmt.Errorf("%w: %v", ErrAllocationInvalid, err)
	}
	group.UpdatedAt = s.now()
	return s.store.UpdateAllocationGroup(ctx, group, expectedVersion)
}

func (s *AllocationService) DeleteGroup(ctx context.Context, tenantID, groupID string, expectedVersion int64, actorID, reason string) error {
	if expectedVersion <= 0 || strings.TrimSpace(reason) == "" {
		return fmt.Errorf("%w: expected_version and delete_reason are required", ErrAllocationInvalid)
	}
	return s.store.SoftDeleteAllocationGroup(ctx, tenantID, groupID, expectedVersion, actorID, reason, s.now())
}

func (s *AllocationService) UpsertScopes(ctx context.Context, tenantID, groupID string, scopes []domain.AllocationScope, actorID string) error {
	for i := range scopes {
		if scopes[i].ID == "" {
			scopes[i].ID = newUUIDv4()
		}
		scopes[i].TenantID = tenantID
		scopes[i].AllocationGroupID = groupID
		if scopes[i].ActiveStatus == "" {
			scopes[i].ActiveStatus = domain.AllocationActive
		}
	}
	return s.store.ReplaceAllocationScopes(ctx, tenantID, groupID, scopes, actorID, s.now())
}

func (s *AllocationService) UpsertUsers(ctx context.Context, tenantID, groupID string, users []domain.AllocationUser, actorID string) error {
	for i := range users {
		if users[i].ID == "" {
			users[i].ID = newUUIDv4()
		}
		users[i].TenantID = tenantID
		users[i].AllocationGroupID = groupID
		if users[i].ActiveStatus == "" {
			users[i].ActiveStatus = domain.AllocationActive
		}
	}
	return s.store.UpsertAllocationUsers(ctx, tenantID, groupID, users, actorID, s.now())
}

func (s *AllocationService) ListUsers(ctx context.Context, tenantID, groupID string) ([]domain.AllocationUser, error) {
	return s.store.ListAllocationUsers(ctx, tenantID, groupID)
}

func (s *AllocationService) UpsertCutOffRule(ctx context.Context, rule domain.CutOffRule, actorID string) (domain.CutOffRule, error) {
	if rule.ID == "" {
		rule.ID = newUUIDv4()
	}
	if rule.ActiveStatus == "" {
		rule.ActiveStatus = domain.AllocationActive
	}
	if err := rule.Validate(); err != nil {
		return domain.CutOffRule{}, fmt.Errorf("%w: %v", ErrAllocationInvalid, err)
	}
	return s.store.UpsertCutOffRule(ctx, rule, actorID, s.now())
}

func (s *AllocationService) DeleteCutOffRule(ctx context.Context, tenantID, groupID, ruleID string) error {
	return s.store.DeleteCutOffRule(ctx, tenantID, groupID, ruleID)
}

func (s *AllocationService) SetGroupRoles(ctx context.Context, tenantID, groupID string, roles []domain.AllocationGroupRole, actorID string) error {
	for i := range roles {
		roles[i].TenantID = tenantID
		roles[i].AllocationGroupID = groupID
		if roles[i].SubjectType != "USER" && roles[i].SubjectType != "GROUP" {
			return fmt.Errorf("%w: invalid subject_type %q", ErrAllocationInvalid, roles[i].SubjectType)
		}
		if roles[i].Role != "LEADER" && roles[i].Role != "VIEWER" {
			return fmt.Errorf("%w: invalid role %q", ErrAllocationInvalid, roles[i].Role)
		}
	}
	return s.store.ReplaceAllocationRoles(ctx, tenantID, groupID, roles, actorID, s.now())
}

func (s *AllocationService) AutoAllocate(ctx context.Context, req AutoAllocateRequest) (AutoAllocateResult, error) {
	if strings.TrimSpace(req.TenantID) == "" || strings.TrimSpace(req.WorkItemID) == "" || strings.TrimSpace(req.ApplicationID) == "" {
		return AutoAllocateResult{}, fmt.Errorf("%w: tenant_id, application_id, and work_item_id are required", ErrAllocationInvalid)
	}
	at := req.OccurredAt
	if at.IsZero() {
		at = s.now()
	}
	action := req.Action
	if action == "" {
		action = domain.AllocationActionAutoAssign
	}
	processedBy := req.ProcessedBy
	if processedBy == "" {
		processedBy = "system"
	}

	var (
		group domain.AllocationGroup
		err   error
	)
	if req.AllocationGroupID != "" {
		group, err = s.store.GetAllocationGroup(ctx, req.TenantID, req.AllocationGroupID)
	} else if req.GroupCode != "" {
		group, err = s.store.GetAllocationGroupByCode(ctx, req.TenantID, req.GroupCode)
	} else {
		return AutoAllocateResult{}, fmt.Errorf("%w: allocation_group_id or group_code is required", ErrAllocationInvalid)
	}
	if err != nil {
		return AutoAllocateResult{}, err
	}

	historyID := newUUIDv4()
	if group.ActiveStatus != domain.AllocationActive || group.IsDeleted {
		entry := domain.AllocationHistoryEntry{
			TenantID: req.TenantID, ID: historyID, AllocationGroupID: group.ID,
			ApplicationID: req.ApplicationID, WorkItemID: req.WorkItemID,
			Action: action, Status: domain.AllocationOutcomeFailed,
			Reason: "allocation group is inactive", ProcessedBy: processedBy,
			CorrelationID: req.CorrelationID, CreatedAt: at,
		}
		if recErr := s.store.RecordAllocationOutcome(ctx, entry, nil); recErr != nil {
			return AutoAllocateResult{}, recErr
		}
		return AutoAllocateResult{Status: domain.AllocationOutcomeFailed, Reason: entry.Reason, HistoryID: historyID}, nil
	}

	rules, err := s.store.ListCutOffRules(ctx, req.TenantID, group.ID)
	if err != nil {
		return AutoAllocateResult{}, err
	}
	if !domain.EvaluateCutoff(rules, at, group.Location()) {
		entry := domain.AllocationHistoryEntry{
			TenantID: req.TenantID, ID: historyID, AllocationGroupID: group.ID,
			ApplicationID: req.ApplicationID, WorkItemID: req.WorkItemID,
			Action: action, Status: domain.AllocationOutcomeLate,
			Reason: "outside cutoff window", ProcessedBy: processedBy,
			CorrelationID: req.CorrelationID, CreatedAt: at,
		}
		lateItem := &domain.AllocationLateItem{
			TenantID: req.TenantID, ID: newUUIDv4(), AllocationGroupID: group.ID,
			ApplicationID: req.ApplicationID, WorkItemID: req.WorkItemID,
			PreAssignee: req.PreAssignee, Status: "PENDING",
			NextAttemptAt: at.Add(5 * time.Minute), CreatedAt: at, UpdatedAt: at,
		}
		if recErr := s.store.RecordAllocationOutcome(ctx, entry, lateItem); recErr != nil {
			return AutoAllocateResult{}, recErr
		}
		return AutoAllocateResult{Status: domain.AllocationOutcomeLate, Reason: entry.Reason, HistoryID: historyID}, nil
	}

	users, err := s.store.ListAllocationUsers(ctx, req.TenantID, group.ID)
	if err != nil {
		return AutoAllocateResult{}, err
	}
	chosen, _, reason := domain.SelectAssignee(group, users, req.PreAssignee)
	if chosen == nil {
		entry := domain.AllocationHistoryEntry{
			TenantID: req.TenantID, ID: historyID, AllocationGroupID: group.ID,
			ApplicationID: req.ApplicationID, WorkItemID: req.WorkItemID,
			Action: action, Status: domain.AllocationOutcomeFailed,
			Reason: reason, ProcessedBy: processedBy,
			CorrelationID: req.CorrelationID, CreatedAt: at,
		}
		if recErr := s.store.RecordAllocationOutcome(ctx, entry, nil); recErr != nil {
			return AutoAllocateResult{}, recErr
		}
		return AutoAllocateResult{Status: domain.AllocationOutcomeFailed, Reason: reason, HistoryID: historyID}, nil
	}

	entry, err := s.store.AtomicAssignWorkItem(ctx, AtomicAssignParams{
		TenantID:          req.TenantID,
		AllocationGroupID: group.ID,
		ApplicationID:     req.ApplicationID,
		WorkItemID:        req.WorkItemID,
		TargetActorID:     chosen.ActorID,
		Action:            action,
		Reason:            reason,
		ProcessedBy:       processedBy,
		CorrelationID:     req.CorrelationID,
		OccurredAt:        at,
		HistoryID:         historyID,
	})
	if err != nil {
		return AutoAllocateResult{}, err
	}
	return AutoAllocateResult{
		Status:          entry.Status,
		AssignedActorID: entry.AssignedActorID,
		Reason:          entry.Reason,
		HistoryID:       entry.ID,
	}, nil
}

func (s *AllocationService) ManualAssign(ctx context.Context, req ManualAssignRequest) (AutoAllocateResult, error) {
	if strings.TrimSpace(req.TenantID) == "" || strings.TrimSpace(req.AllocationGroupID) == "" ||
		strings.TrimSpace(req.WorkItemID) == "" || strings.TrimSpace(req.TargetActorID) == "" {
		return AutoAllocateResult{}, fmt.Errorf("%w: tenant_id, allocation_group_id, work_item_id, and target_actor_id are required", ErrAllocationInvalid)
	}
	at := req.OccurredAt
	if at.IsZero() {
		at = s.now()
	}
	entry, err := s.store.AtomicAssignWorkItem(ctx, AtomicAssignParams{
		TenantID:          req.TenantID,
		AllocationGroupID: req.AllocationGroupID,
		ApplicationID:     req.ApplicationID,
		WorkItemID:        req.WorkItemID,
		TargetActorID:     req.TargetActorID,
		Action:            domain.AllocationActionManualAssign,
		Reason:            "manual assignment",
		ProcessedBy:       req.ProcessedBy,
		CorrelationID:     req.CorrelationID,
		OccurredAt:        at,
		HistoryID:         newUUIDv4(),
	})
	if err != nil {
		return AutoAllocateResult{}, err
	}
	return AutoAllocateResult{
		Status:          entry.Status,
		AssignedActorID: entry.AssignedActorID,
		Reason:          entry.Reason,
		HistoryID:       entry.ID,
	}, nil
}

func (s *AllocationService) ListHistory(ctx context.Context, tenantID, groupID, applicationID string, limit int) ([]domain.AllocationHistoryEntry, error) {
	if limit <= 0 || limit > 200 {
		limit = 50
	}
	return s.store.ListAllocationHistory(ctx, tenantID, groupID, applicationID, limit)
}

// Background Job 1: Reset daily counters for groups configured with reset_counter_by_day.
func (s *AllocationService) RunResetCounters(ctx context.Context) (int, error) {
	return s.store.ResetDueGroupCounters(ctx, s.now())
}

// Background Job 2: Scan auto_active_at / auto_deactive_at every 30 minutes.
func (s *AllocationService) RunAutoActiveScan(ctx context.Context) (int, error) {
	return s.store.ApplyScheduledUserStatuses(ctx, s.now())
}

// Background Job 3: Retry queued AllocationLate items when cutoff re-opens.
func (s *AllocationService) RunAllocationLateRetry(ctx context.Context, workerID string, batchSize int, leaseDuration time.Duration) (int, error) {
	now := s.now()
	items, err := s.store.ClaimDueAllocationLateItems(ctx, workerID, batchSize, leaseDuration, now)
	if err != nil {
		return 0, err
	}
	processed := 0
	for _, item := range items {
		res, allocErr := s.AutoAllocate(ctx, AutoAllocateRequest{
			TenantID:          item.TenantID,
			AllocationGroupID: item.AllocationGroupID,
			ApplicationID:     item.ApplicationID,
			WorkItemID:        item.WorkItemID,
			PreAssignee:       item.PreAssignee,
			ProcessedBy:       "worker:" + workerID,
			Action:            domain.AllocationActionLateRetry,
			OccurredAt:        now,
		})
		if allocErr != nil {
			next := now.Add(5 * time.Minute)
			_ = s.store.CompleteAllocationLateItem(ctx, item.TenantID, item.ID, "PENDING", allocErr.Error(), &next, now)
			continue
		}
		switch res.Status {
		case domain.AllocationOutcomeSuccess:
			_ = s.store.CompleteAllocationLateItem(ctx, item.TenantID, item.ID, "ASSIGNED", "", nil, now)
			processed++
		case domain.AllocationOutcomeLate:
			next := now.Add(5 * time.Minute)
			_ = s.store.CompleteAllocationLateItem(ctx, item.TenantID, item.ID, "PENDING", res.Reason, &next, now)
		default:
			_ = s.store.CompleteAllocationLateItem(ctx, item.TenantID, item.ID, "FAILED_TERMINAL", res.Reason, nil, now)
		}
	}
	return processed, nil
}

func newUUIDv4() string {
	var b [16]byte
	_, _ = rand.Read(b[:])
	b[6] = (b[6] & 0x0f) | 0x40
	b[8] = (b[8] & 0x3f) | 0x80
	return fmt.Sprintf("%08x-%04x-%04x-%04x-%012x", b[0:4], b[4:6], b[6:8], b[8:10], b[10:16])
}
