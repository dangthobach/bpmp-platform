package humangrpc

import (
	"context"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"math"
	"sort"
	"strings"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/adapter/enginegrpc"
	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/application"
	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/domain"
	authv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/authorization/v1"
	enginev1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/engine/v1"
	humanv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/human/v1"
	"github.com/dangthobach/bpmp-platform/go/platform/requestmeta"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/proto"
)

type Server struct {
	humanv1.UnimplementedHumanRuntimeServiceServer
	service  *application.Service
	query    application.QueryPort
	verifier application.ActorVerifier
	policy   application.RuntimePolicyProvider
	now      func() time.Time
	history  interface {
		ReadHistoryPage(context.Context, string, string, uint64, uint32) (*enginev1.ReadHistoryPageResponse, error)
	}
}

func (s *Server) SetHistoryReader(reader interface {
	ReadHistoryPage(context.Context, string, string, uint64, uint32) (*enginev1.ReadHistoryPageResponse, error)
}) {
	s.history = reader
}

func New(service *application.Service, query application.QueryPort, verifier application.ActorVerifier, policy application.RuntimePolicyProvider, now func() time.Time) (*Server, error) {
	if service == nil || query == nil || verifier == nil || policy == nil || now == nil {
		return nil, errors.New("service, query, verifier, policy, and clock are required")
	}
	return &Server{service: service, query: query, verifier: verifier, policy: policy, now: now}, nil
}

func (s *Server) GetWorkItem(ctx context.Context, r *humanv1.GetWorkItemRequest) (*humanv1.GetWorkItemResponse, error) {
	_, identity, err := s.verify(ctx, r.GetTenantId(), "", r.GetActorProof(), s.now())
	if err != nil {
		return nil, err
	}
	item, err := s.query.GetWorkItem(ctx, r.GetTenantId(), r.GetWorkItemId())
	if err != nil {
		return nil, status.Error(codes.NotFound, "work item not found")
	}
	if !item.CanAct(identity.ActorID, identity.Groups) {
		return nil, status.Error(codes.PermissionDenied, "actor is not assigned to work item")
	}
	return &humanv1.GetWorkItemResponse{WorkItem: toProtoWorkItem(item)}, nil
}
func (s *Server) ListWorkItems(ctx context.Context, r *humanv1.ListWorkItemsRequest) (*humanv1.ListWorkItemsResponse, error) {
	_, identity, err := s.verify(ctx, r.GetTenantId(), "", r.GetActorProof(), s.now())
	if err != nil {
		return nil, err
	}
	cursor, err := decodeCursor(r.GetPageToken())
	if err != nil {
		return nil, status.Error(codes.InvalidArgument, "invalid page token")
	}
	var listScope application.WorkItemListScope
	switch r.GetScope() {
	case humanv1.WorkItemListScope_WORK_ITEM_LIST_SCOPE_UNSPECIFIED, humanv1.WorkItemListScope_WORK_ITEM_LIST_SCOPE_ALL:
		listScope = application.WorkItemListScopeAll
	case humanv1.WorkItemListScope_WORK_ITEM_LIST_SCOPE_ASSIGNED_TO_ME:
		listScope = application.WorkItemListScopeAssignedToMe
	case humanv1.WorkItemListScope_WORK_ITEM_LIST_SCOPE_GROUP_QUEUE:
		listScope = application.WorkItemListScopeGroupQueue
	default:
		return nil, status.Error(codes.InvalidArgument, "invalid work-item list scope")
	}
	if cursor != nil && cursor.Scope != listScope {
		return nil, status.Error(codes.InvalidArgument, "page token does not match work-item list scope")
	}
	groups := make([]string, 0, len(identity.Groups))
	policy, err := s.policy.Policy(r.GetTenantId())
	if err != nil {
		return nil, status.Error(codes.Unavailable, "runtime policy unavailable")
	}
	if uint32(len(identity.Groups)) > policy.MaxAssignmentCandidates {
		return nil, status.Error(codes.ResourceExhausted, "assignment candidate limit exceeded")
	}
	pageSize, err := application.NormalizePageSize(int(r.GetPageSize()), policy)
	if err != nil {
		return nil, status.Error(codes.Unavailable, "runtime policy invalid")
	}
	for group := range identity.Groups {
		groups = append(groups, group)
	}
	attrFilters := make([]application.WorkItemAttributeFilter, 0, len(r.GetAttributeFilters()))
	for _, af := range r.GetAttributeFilters() {
		if af == nil {
			continue
		}
		attrFilters = append(attrFilters, application.WorkItemAttributeFilter{
			Key:      strings.TrimSpace(af.GetKey()),
			Operator: strings.TrimSpace(af.GetOperator()),
			Value:    af.GetValue(),
		})
	}
	filter := application.WorkItemFilter{
		ProjectID:        strings.TrimSpace(r.GetProjectId()),
		ProductCode:      strings.TrimSpace(r.GetProductCode()),
		ApplicationCode:  strings.TrimSpace(r.GetApplicationCode()),
		WorkflowType:     strings.TrimSpace(r.GetWorkflowType()),
		WorkflowVersion:  strings.TrimSpace(r.GetWorkflowVersion()),
		NodeID:           strings.TrimSpace(r.GetNodeId()),
		Status:           strings.TrimSpace(r.GetStatus()),
		AssigneeID:       strings.TrimSpace(r.GetAssigneeId()),
		CandidateGroup:   strings.TrimSpace(r.GetCandidateGroup()),
		TimeType:         strings.TrimSpace(r.GetTimeType()),
		Keyword:          strings.TrimSpace(r.GetKeyword()),
		KeywordFields:    r.GetKeywordFields(),
		AttributeFilters: attrFilters,
		IncludeCompleted: r.GetIncludeCompleted(),
		SortBy:           strings.TrimSpace(r.GetSortBy()),
		SortDir:          strings.TrimSpace(r.GetSortDir()),
	}
	if r.GetFromEpochMs() > 0 {
		t := time.UnixMilli(int64(r.GetFromEpochMs())).UTC()
		filter.FromTime = &t
	}
	if r.GetToEpochMs() > 0 {
		t := time.UnixMilli(int64(r.GetToEpochMs())).UTC()
		filter.ToTime = &t
	}

	var (
		items      []domain.WorkItem
		next       *application.PageCursor
		totalCount uint64
	)
	if filteredQuery, ok := s.query.(application.FilteredWorkItemQueryPort); ok {
		items, next, totalCount, err = filteredQuery.ListWorkItemsFiltered(
			ctx, r.GetTenantId(), identity.ActorID, groups, listScope, filter, pageSize, cursor,
		)
	} else {
		items, next, err = s.query.ListWorkItems(ctx, r.GetTenantId(), identity.ActorID, groups, listScope, pageSize, cursor)
		totalCount = uint64(len(items))
	}
	if err != nil {
		slog.Error("query work items failed", "tenant_id", r.GetTenantId(), "scope", listScope, "error", err)
		return nil, status.Error(codes.Internal, "query work items")
	}
	if next != nil {
		next.Scope = listScope
	}
	out := make([]*humanv1.WorkItem, 0, len(items))
	for _, item := range items {
		out = append(out, toProtoWorkItem(item))
	}
	return &humanv1.ListWorkItemsResponse{WorkItems: out, NextPageToken: encodeCursor(next), TotalCount: totalCount}, nil
}

func (s *Server) GetWorkItemFacets(ctx context.Context, r *humanv1.GetWorkItemFacetsRequest) (*humanv1.GetWorkItemFacetsResponse, error) {
	_, identity, err := s.verify(ctx, r.GetTenantId(), "", r.GetActorProof(), s.now())
	if err != nil {
		return nil, err
	}
	policy, err := s.policy.Policy(r.GetTenantId())
	if err != nil {
		return nil, status.Error(codes.Unavailable, "runtime policy unavailable")
	}
	if uint32(len(identity.Groups)) > policy.MaxAssignmentCandidates {
		return nil, status.Error(codes.ResourceExhausted, "assignment candidate limit exceeded")
	}
	groups := make([]string, 0, len(identity.Groups))
	for group := range identity.Groups {
		groups = append(groups, group)
	}
	if filteredQuery, ok := s.query.(application.FilteredWorkItemQueryPort); ok {
		facets, facetErr := filteredQuery.GetWorkItemFacets(ctx, r.GetTenantId(), identity.ActorID, groups, r.GetIncludeCompleted())
		if facetErr != nil {
			slog.Error("query work item facets failed", "tenant_id", r.GetTenantId(), "error", facetErr)
			return nil, status.Error(codes.Internal, "query work item facets")
		}
		byProduct := make([]*humanv1.ProductFacetCount, 0, len(facets.ByProduct))
		for _, p := range facets.ByProduct {
			byProduct = append(byProduct, &humanv1.ProductFacetCount{ProductCode: p.ProductCode, Count: p.Count})
		}
		byApp := make([]*humanv1.ApplicationFacetCount, 0, len(facets.ByApplication))
		for _, a := range facets.ByApplication {
			byApp = append(byApp, &humanv1.ApplicationFacetCount{ProductCode: a.ProductCode, ApplicationCode: a.ApplicationCode, Count: a.Count})
		}
		byWorkflow := make([]*humanv1.WorkflowTypeFacetCount, 0, len(facets.ByWorkflowType))
		for _, w := range facets.ByWorkflowType {
			byWorkflow = append(byWorkflow, &humanv1.WorkflowTypeFacetCount{WorkflowType: w.WorkflowType, Count: w.Count})
		}
		byNode := make([]*humanv1.NodeFacetCount, 0, len(facets.ByNodeID))
		for _, n := range facets.ByNodeID {
			byNode = append(byNode, &humanv1.NodeFacetCount{WorkflowType: n.WorkflowType, NodeId: n.NodeID, Count: n.Count})
		}
		byStatus := make([]*humanv1.StatusFacetCount, 0, len(facets.ByStatus))
		for _, st := range facets.ByStatus {
			byStatus = append(byStatus, &humanv1.StatusFacetCount{Status: st.Status, Count: st.Count})
		}
		byProject := make([]*humanv1.ProjectFacetCount, 0, len(facets.ByProject))
		for _, pr := range facets.ByProject {
			byProject = append(byProject, &humanv1.ProjectFacetCount{ProjectId: pr.ProjectID, Count: pr.Count})
		}
		return &humanv1.GetWorkItemFacetsResponse{
			MyCount:        facets.MyCount,
			TotalCount:     facets.TotalCount,
			ByProduct:      byProduct,
			ByApplication:  byApp,
			ByWorkflowType: byWorkflow,
			ByNodeId:       byNode,
			ByStatus:       byStatus,
			ByProject:      byProject,
		}, nil
	}
	// Fallback aggregation for lightweight in-memory query ports
	items, _, err := s.query.ListWorkItems(ctx, r.GetTenantId(), identity.ActorID, groups, application.WorkItemListScopeAll, 1000, nil)
	if err != nil {
		return nil, status.Error(codes.Internal, "query work item facets")
	}
	prodCounts := map[string]uint64{}
	appCounts := map[string]uint64{}
	appProduct := map[string]string{}
	var myCount uint64
	for _, it := range items {
		if it.Assignment.AssigneeID == identity.ActorID {
			myCount++
		}
		if it.ProductCode != "" {
			prodCounts[it.ProductCode]++
		}
		if it.ApplicationCode != "" {
			appCounts[it.ApplicationCode]++
			appProduct[it.ApplicationCode] = it.ProductCode
		}
	}
	byProduct := make([]*humanv1.ProductFacetCount, 0, len(prodCounts))
	for k, v := range prodCounts {
		byProduct = append(byProduct, &humanv1.ProductFacetCount{ProductCode: k, Count: v})
	}
	byApp := make([]*humanv1.ApplicationFacetCount, 0, len(appCounts))
	for k, v := range appCounts {
		byApp = append(byApp, &humanv1.ApplicationFacetCount{ProductCode: appProduct[k], ApplicationCode: k, Count: v})
	}
	return &humanv1.GetWorkItemFacetsResponse{
		MyCount:       myCount,
		TotalCount:    uint64(len(items)),
		ByProduct:     byProduct,
		ByApplication: byApp,
	}, nil
}
func (s *Server) CompleteWorkItem(ctx context.Context, r *humanv1.CompleteWorkItemRequest) (*humanv1.CompleteWorkItemResponse, error) {
	now := s.now()
	credential, identity, err := s.verify(ctx, r.GetTenantId(), r.GetCommandId(), r.GetActorProof(), now)
	if err != nil {
		return nil, err
	}
	idempotencyKey := r.GetIdempotencyKey()
	if idempotencyKey == "" {
		idempotencyKey = r.GetCommandId()
	}
	err = s.service.Complete(ctx, application.CompleteRequest{TenantID: r.GetTenantId(), WorkItemID: r.GetWorkItemId(), CommandID: r.GetCommandId(), IdempotencyKey: idempotencyKey, CorrelationID: r.GetCorrelationId(), Decision: r.GetDecision(), FormVersionID: r.GetFormVersionId(), Outputs: r.GetOutputs(), ExpectedVersion: r.GetExpectedVersion(), Actor: credential, ActorGroups: identity.Groups, OccurredAt: now})
	if err != nil {
		return nil, mapError(err)
	}
	return &humanv1.CompleteWorkItemResponse{CommandId: r.GetCommandId(), WorkItemVersion: r.GetExpectedVersion() + 1}, nil
}
func (s *Server) DelegateWorkItem(ctx context.Context, r *humanv1.DelegateWorkItemRequest) (*humanv1.DelegateWorkItemResponse, error) {
	now := s.now()
	credential, identity, err := s.verify(ctx, r.GetTenantId(), r.GetCommandId(), r.GetActorProof(), now)
	if err != nil {
		return nil, err
	}
	idempotencyKey := r.GetIdempotencyKey()
	if idempotencyKey == "" {
		idempotencyKey = r.GetCommandId()
	}
	err = s.service.Delegate(ctx, application.DelegateRequest{TenantID: r.GetTenantId(), WorkItemID: r.GetWorkItemId(), CommandID: r.GetCommandId(), IdempotencyKey: idempotencyKey, CorrelationID: r.GetCorrelationId(), ExpectedVersion: r.GetExpectedVersion(), Actor: credential, ActorGroups: identity.Groups, Assignment: domain.Assignment{AssigneeID: r.GetAssigneeId(), CandidateGroup: r.GetCandidateGroup()}, Reason: r.GetReason(), OccurredAt: now})
	if err != nil {
		return nil, mapError(err)
	}
	return &humanv1.DelegateWorkItemResponse{CommandId: r.GetCommandId(), WorkItemVersion: r.GetExpectedVersion() + 1}, nil
}
func (s *Server) GetCase(ctx context.Context, r *humanv1.GetCaseRequest) (*humanv1.GetCaseResponse, error) {
	_, identity, err := s.verify(ctx, r.GetTenantId(), "", r.GetActorProof(), s.now())
	if err != nil {
		return nil, err
	}
	_, canReadCase := identity.Capabilities["case.read"]
	_, canReadTask := identity.Capabilities["task.read"]
	if !canReadCase && !canReadTask {
		return nil, status.Error(codes.PermissionDenied, "actor lacks case.read or task.read capability")
	}
	view, err := s.query.GetCase(ctx, r.GetTenantId(), r.GetCaseId())
	if err != nil {
		return nil, status.Error(codes.NotFound, "case not found")
	}
	items := make([]*humanv1.CasePlanItem, 0, len(view.Case.Stages)+len(view.Case.Milestones))
	for id, state := range view.Case.Stages {
		items = append(items, &humanv1.CasePlanItem{PlanItemId: id, Kind: "STAGE", Status: string(state)})
	}
	for id, state := range view.Case.Milestones {
		items = append(items, &humanv1.CasePlanItem{PlanItemId: id, Kind: "MILESTONE", Status: string(state)})
	}
	return &humanv1.GetCaseResponse{Case: &humanv1.CaseView{TenantId: view.Case.TenantID, CaseId: view.Case.ID, CaseType: view.Case.CaseType, Status: string(view.Case.Status), PlanItems: items, Version: view.Case.Version}}, nil
}

func (s *Server) ListAuditRecords(ctx context.Context, r *humanv1.ListAuditRecordsRequest) (*humanv1.ListAuditRecordsResponse, error) {
	_, identity, err := s.verify(ctx, r.GetTenantId(), "", r.GetActorProof(), s.now())
	if err != nil {
		return nil, err
	}
	if _, allowed := identity.Capabilities["audit.read"]; !allowed {
		return nil, status.Error(codes.PermissionDenied, "actor lacks audit.read capability")
	}
	cursor, err := decodeAuditCursor(r.GetPageToken())
	if err != nil {
		return nil, status.Error(codes.InvalidArgument, "invalid audit page token")
	}
	policy, err := s.policy.Policy(r.GetTenantId())
	if err != nil {
		return nil, status.Error(codes.Unavailable, "runtime policy unavailable")
	}
	pageSize, err := application.NormalizePageSize(int(r.GetPageSize()), policy)
	if err != nil {
		return nil, status.Error(codes.Unavailable, "runtime policy invalid")
	}
	records, next, err := s.query.ListAuditRecords(ctx, r.GetTenantId(), r.GetWorkItemId(), r.GetCaseId(), pageSize, cursor)
	if err != nil {
		return nil, status.Error(codes.Internal, "query audit records")
	}
	out := make([]*humanv1.AuditRecord, 0, len(records))
	for _, record := range records {
		out = append(out, &humanv1.AuditRecord{
			AuditId: record.AuditID, WorkItemId: record.WorkItemID, CaseId: record.CaseID,
			ActorId: record.ActorID, Action: record.Action, OccurredAtEpochMs: uint64(record.OccurredAt.UnixMilli()),
			CommandId: record.CommandID, CorrelationId: record.CorrelationID, FromVersion: record.FromVersion,
			ToVersion: record.ToVersion, DetailsJson: append([]byte(nil), record.DetailsJSON...),
		})
	}
	return &humanv1.ListAuditRecordsResponse{Records: out, NextPageToken: encodeAuditCursor(next)}, nil
}

type workItemHistoryCursor struct {
	TenantID    string `json:"tenant_id"`
	WorkItemID  string `json:"work_item_id"`
	EngineAfter uint64 `json:"engine_after"`
	AuditToken  string `json:"audit_token"`
}

func (s *Server) GetWorkItemHistory(ctx context.Context, r *humanv1.GetWorkItemHistoryRequest) (*humanv1.GetWorkItemHistoryResponse, error) {
	_, identity, err := s.verify(ctx, r.GetTenantId(), "", r.GetActorProof(), s.now())
	if err != nil {
		return nil, err
	}
	if _, allowed := identity.Capabilities["audit.read"]; !allowed {
		slog.Warn("work-item history access denied", "reason", "audit_read_capability_missing")
		return nil, status.Error(codes.PermissionDenied, "actor lacks audit.read capability")
	}
	if s.history == nil {
		return nil, status.Error(codes.Unavailable, "Engine history reader is unavailable")
	}
	cursor := workItemHistoryCursor{TenantID: r.GetTenantId(), WorkItemID: r.GetWorkItemId()}
	if r.GetPageToken() != "" {
		if len(r.GetPageToken()) > 8192 {
			return nil, status.Error(codes.InvalidArgument, "task history page token is too large")
		}
		raw, decodeErr := base64.RawURLEncoding.DecodeString(r.GetPageToken())
		if decodeErr != nil || json.Unmarshal(raw, &cursor) != nil || cursor.TenantID != r.GetTenantId() || cursor.WorkItemID != r.GetWorkItemId() {
			return nil, status.Error(codes.InvalidArgument, "invalid task history page token")
		}
	}
	item, err := s.query.GetWorkItem(ctx, r.GetTenantId(), r.GetWorkItemId())
	if err != nil {
		return nil, status.Error(codes.NotFound, "work item not found")
	}
	if item.TenantID != r.GetTenantId() || item.ID != r.GetWorkItemId() || item.InstanceID == "" || item.NodeID == "" {
		return nil, status.Error(codes.DataLoss, "work item history scope is invalid")
	}
	if !item.CanAct(identity.ActorID, identity.Groups) {
		slog.Warn("work-item history access denied", "reason", "actor_not_assigned")
		return nil, status.Error(codes.PermissionDenied, "actor cannot read this work item history")
	}
	policy, err := s.policy.Policy(r.GetTenantId())
	if err != nil {
		return nil, status.Error(codes.Unavailable, "runtime policy unavailable")
	}
	pageSize, err := application.NormalizePageSize(int(r.GetPageSize()), policy)
	if err != nil {
		return nil, status.Error(codes.Unavailable, "runtime policy invalid")
	}
	if pageSize > 100 {
		pageSize = 100
	}
	engineCtx := enginegrpc.WithRuntimePolicy(ctx, policy)
	enginePage, err := s.history.ReadHistoryPage(engineCtx, r.GetTenantId(), item.InstanceID, cursor.EngineAfter, uint32(pageSize))
	if err != nil || enginePage == nil {
		slog.Error("Engine history query failed", "error", err)
		return nil, status.Error(codes.Unavailable, "Engine history query failed")
	}
	if cursor.EngineAfter > enginePage.GetWatermark() {
		return nil, status.Error(codes.InvalidArgument, "task history cursor exceeds Engine watermark")
	}
	auditCursor, err := decodeAuditCursor(cursor.AuditToken)
	if err != nil {
		return nil, status.Error(codes.InvalidArgument, "invalid task history audit cursor")
	}
	audits, nextAudit, err := s.query.ListAuditRecords(ctx, r.GetTenantId(), item.ID, "", pageSize, auditCursor)
	if err != nil {
		return nil, status.Error(codes.Internal, "query task audit history")
	}
	entries := make([]*humanv1.WorkItemHistoryEntry, 0, len(enginePage.GetEvents())+len(audits))
	for _, stored := range enginePage.GetEvents() {
		var event enginev1.EventEnvelope
		if err := proto.Unmarshal(stored.GetEventEnvelope(), &event); err != nil || event.GetMetadata() == nil || event.GetEvent() == nil || event.GetMetadata().GetTenantId() != r.GetTenantId() || event.GetMetadata().GetInstanceId() != item.InstanceID || event.GetMetadata().GetSequence() != stored.GetSequence() {
			return nil, status.Error(codes.DataLoss, "Engine returned an invalid event envelope")
		}
		nodeID := ""
		switch payload := event.GetEvent().(type) {
		case *enginev1.EventEnvelope_UserTaskActivated:
			nodeID = payload.UserTaskActivated.GetNodeId()
		case *enginev1.EventEnvelope_UserTaskCompleted:
			nodeID = payload.UserTaskCompleted.GetNodeId()
		case *enginev1.EventEnvelope_UserTaskCancelled:
			nodeID = payload.UserTaskCancelled.GetNodeId()
		}
		if nodeID != item.NodeID {
			continue
		}
		kind := strings.TrimPrefix(strings.TrimPrefix(fmt.Sprintf("%T", event.GetEvent()), "*enginev1.EventEnvelope_"), "*")
		entries = append(entries, &humanv1.WorkItemHistoryEntry{
			Source: "ENGINE", OccurredAtEpochMs: event.GetMetadata().GetOccurredAtEpochMs(),
			EngineSequence: stored.GetSequence(), ActorId: event.GetMetadata().GetActorId(), Action: kind,
			CommandId: event.GetMetadata().GetCausationCommandId(), CorrelationId: event.GetMetadata().GetCorrelationId(),
		})
	}
	for _, record := range audits {
		entries = append(entries, &humanv1.WorkItemHistoryEntry{
			Source: "HUMAN_RUNTIME", OccurredAtEpochMs: uint64(record.OccurredAt.UnixMilli()), AuditId: record.AuditID,
			ActorId: record.ActorID, Action: record.Action, CommandId: record.CommandID, CorrelationId: record.CorrelationID,
		})
	}
	sort.SliceStable(entries, func(i, j int) bool {
		if entries[i].GetOccurredAtEpochMs() != entries[j].GetOccurredAtEpochMs() {
			return entries[i].GetOccurredAtEpochMs() < entries[j].GetOccurredAtEpochMs()
		}
		if entries[i].GetSource() != entries[j].GetSource() {
			return entries[i].GetSource() < entries[j].GetSource()
		}
		if entries[i].GetEngineSequence() != entries[j].GetEngineSequence() {
			return entries[i].GetEngineSequence() < entries[j].GetEngineSequence()
		}
		return entries[i].GetAuditId() < entries[j].GetAuditId()
	})
	engineAfter := cursor.EngineAfter
	if enginePage.GetHasMore() {
		engineAfter = enginePage.GetNextAfterSequence()
	} else if engineEvents := enginePage.GetEvents(); len(engineEvents) != 0 {
		engineAfter = engineEvents[len(engineEvents)-1].GetSequence()
	}
	nextAuditToken := encodeAuditCursor(nextAudit)
	response := &humanv1.GetWorkItemHistoryResponse{Entries: entries, EngineWatermark: enginePage.GetWatermark()}
	if enginePage.GetHasMore() || nextAudit != nil {
		cursor.EngineAfter, cursor.AuditToken = engineAfter, nextAuditToken
		raw, _ := json.Marshal(cursor)
		response.NextPageToken = base64.RawURLEncoding.EncodeToString(raw)
	}
	return response, nil
}

func (s *Server) BulkMutateWorkItems(ctx context.Context, r *humanv1.BulkMutateWorkItemsRequest) (*humanv1.BulkMutateWorkItemsResponse, error) {
	now := s.now()
	credential, identity, err := s.verify(ctx, r.GetTenantId(), r.GetOperationId(), r.GetActorProof(), now)
	if err != nil {
		return nil, err
	}
	if r.GetMode() != humanv1.WorkItemBulkMode_WORK_ITEM_BULK_MODE_PARTIAL && r.GetMode() != humanv1.WorkItemBulkMode_WORK_ITEM_BULK_MODE_ATOMIC || r.GetOperationId() == "" || r.GetIdempotencyKey() == "" || len(r.GetItems()) == 0 || len(r.GetItems()) > application.MaxInlineBulkItems {
		return nil, status.Error(codes.InvalidArgument, "bulk mutation requires an explicit mode, operation/idempotency IDs, and 1-20 items")
	}
	var action application.BulkAction
	switch r.GetAction() {
	case humanv1.WorkItemBulkAction_WORK_ITEM_BULK_ACTION_CLAIM:
		action = application.BulkClaim
	case humanv1.WorkItemBulkAction_WORK_ITEM_BULK_ACTION_UNCLAIM:
		action = application.BulkUnclaim
	case humanv1.WorkItemBulkAction_WORK_ITEM_BULK_ACTION_COMPLETE:
		action = application.BulkComplete
	case humanv1.WorkItemBulkAction_WORK_ITEM_BULK_ACTION_DELEGATE:
		action = application.BulkDelegate
	default:
		return nil, status.Error(codes.InvalidArgument, "bulk action is required")
	}
	_, allowedBulkManifest := identity.Capabilities["task.bulk"]
	_, allowedBulkAction := identity.Capabilities["human.task.bulk."+strings.ToLower(string(action))]
	if !allowedBulkManifest && !allowedBulkAction {
		return nil, status.Error(codes.PermissionDenied, "actor lacks permission for this bulk action")
	}
	if r.GetMode() == humanv1.WorkItemBulkMode_WORK_ITEM_BULK_MODE_ATOMIC {
		return nil, status.Error(codes.FailedPrecondition, "ATOMIC_SCOPE_UNSUPPORTED: no atomic Human Runtime batch boundary is enabled")
	}
	items := make([]application.BulkItem, 0, len(r.GetItems()))
	seen := make(map[string]struct{}, len(r.GetItems()))
	for _, item := range r.GetItems() {
		if item == nil || item.GetWorkItemId() == "" || item.GetExpectedVersion() < 1 {
			return nil, status.Error(codes.InvalidArgument, "each bulk item requires a work item ID and positive expected version")
		}
		if _, duplicate := seen[item.GetWorkItemId()]; duplicate {
			return nil, status.Error(codes.InvalidArgument, "duplicate work item IDs are not allowed in a batch")
		}
		seen[item.GetWorkItemId()] = struct{}{}
		bulkItem := application.BulkItem{WorkItemID: item.GetWorkItemId(), ExpectedVersion: item.GetExpectedVersion(), Decision: item.GetDecision(), FormVersionID: item.GetFormVersionId(), Outputs: item.GetOutputs(), Reason: item.GetReason(), Assignment: domain.Assignment{AssigneeID: item.GetAssigneeId(), CandidateGroup: item.GetCandidateGroup()}}
		switch action {
		case application.BulkClaim:
			if item.GetAssigneeId() != "" || item.GetCandidateGroup() != "" || item.GetDecision() != "" || item.GetFormVersionId() != "" || len(item.GetOutputs()) != 0 || item.GetReason() != "" {
				return nil, status.Error(codes.InvalidArgument, "CLAIM accepts only work item ID and expected version")
			}
		case application.BulkUnclaim:
			if item.GetCandidateGroup() == "" || item.GetAssigneeId() != "" || item.GetDecision() != "" || item.GetFormVersionId() != "" || len(item.GetOutputs()) != 0 || item.GetReason() != "" {
				return nil, status.Error(codes.InvalidArgument, "UNCLAIM requires candidate_group and no other action values")
			}
		case application.BulkComplete:
			if item.GetDecision() == "" || item.GetAssigneeId() != "" || item.GetCandidateGroup() != "" || item.GetReason() != "" {
				return nil, status.Error(codes.InvalidArgument, "COMPLETE requires decision and accepts no assignment values")
			}
		case application.BulkDelegate:
			if (item.GetAssigneeId() == "") == (item.GetCandidateGroup() == "") || item.GetReason() == "" || item.GetDecision() != "" || item.GetFormVersionId() != "" || len(item.GetOutputs()) != 0 {
				return nil, status.Error(codes.InvalidArgument, "DELEGATE requires one target and a reason")
			}
		}
		items = append(items, bulkItem)
	}
	digestRequest := proto.Clone(r).(*humanv1.BulkMutateWorkItemsRequest)
	digestRequest.OperationId, digestRequest.IdempotencyKey, digestRequest.CorrelationId, digestRequest.ActorProof = "", "", "", nil
	digestBytes, err := (proto.MarshalOptions{Deterministic: true}).Marshal(digestRequest)
	if err != nil {
		return nil, status.Error(codes.InvalidArgument, "bulk request cannot be canonicalized")
	}
	digest := sha256.Sum256(digestBytes)
	operation := application.BulkOperation{
		TenantID: r.GetTenantId(), ActorID: identity.ActorID, OperationID: r.GetOperationId(),
		IdempotencyKey: r.GetIdempotencyKey(), Action: string(action), Mode: "PARTIAL", CorrelationID: r.GetCorrelationId(),
		RequestDigest: digest[:], OccurredAt: now,
	}
	operationID, receipts, duplicate, err := s.service.BulkMutate(ctx, operation, items, r.GetCorrelationId(), credential, identity.Groups)
	if err != nil {
		return nil, mapError(err)
	}
	response := &humanv1.BulkMutateWorkItemsResponse{OperationId: operationID, Duplicate: duplicate}
	succeeded, failed, retryable := 0, 0, false
	for _, receipt := range receipts {
		response.Receipts = append(response.Receipts, &humanv1.BulkWorkItemReceipt{
			WorkItemId: receipt.WorkItemID, CommandId: receipt.CommandID, Status: receipt.Status,
			ErrorCode: receipt.ErrorCode, Retryable: receipt.Retryable, ResultingVersion: receipt.ResultingVersion,
		})
		if receipt.Status == "SUCCEEDED" {
			succeeded++
		} else if receipt.Status == "FAILED" {
			failed++
			retryable = retryable || receipt.Retryable
		}
	}
	switch {
	case failed == 0:
		response.Status = "SUCCEEDED"
	case succeeded > 0:
		response.Status = "PARTIALLY_SUCCEEDED"
	case retryable:
		response.Status = "RETRYABLE"
	default:
		response.Status = "FAILED"
	}
	return response, nil
}

func (s *Server) ListAssignmentGroups(ctx context.Context, r *humanv1.ListAssignmentGroupsRequest) (*humanv1.ListAssignmentGroupsResponse, error) {
	_, identity, err := s.verify(ctx, r.GetTenantId(), "", r.GetActorProof(), s.now())
	if err != nil {
		return nil, err
	}
	if _, allowed := identity.Capabilities["authz.catalog.read"]; !allowed {
		return nil, status.Error(codes.PermissionDenied, "actor lacks authz.catalog.read capability")
	}
	groups, err := s.query.ListAssignmentGroups(ctx, r.GetTenantId())
	if err != nil {
		return nil, status.Error(codes.Internal, "query assignment groups")
	}
	out := make([]*humanv1.AssignmentGroup, 0, len(groups))
	for _, group := range groups {
		out = append(out, &humanv1.AssignmentGroup{GroupId: group.GroupID, PolicyCount: group.PolicyCount})
	}
	return &humanv1.ListAssignmentGroupsResponse{Groups: out}, nil
}

func (s *Server) ListAssignmentPolicies(ctx context.Context, r *humanv1.ListAssignmentPoliciesRequest) (*humanv1.ListAssignmentPoliciesResponse, error) {
	_, identity, err := s.verify(ctx, r.GetTenantId(), "", r.GetActorProof(), s.now())
	if err != nil {
		return nil, err
	}
	if _, allowed := identity.Capabilities["human.assignment-policy.read"]; !allowed {
		return nil, status.Error(codes.PermissionDenied, "actor lacks human.assignment-policy.read capability")
	}
	query, ok := s.query.(application.AssignmentPolicyQueryPort)
	if !ok {
		return nil, status.Error(codes.Unavailable, "assignment policy query is unavailable")
	}
	cursor, err := decodeAssignmentPolicyCursor(r.GetPageToken())
	if err != nil {
		return nil, status.Error(codes.InvalidArgument, "invalid assignment policy page token")
	}
	policy, err := s.policy.Policy(r.GetTenantId())
	if err != nil {
		return nil, status.Error(codes.Unavailable, "runtime policy unavailable")
	}
	pageSize, err := application.NormalizePageSize(int(r.GetPageSize()), policy)
	if err != nil {
		return nil, status.Error(codes.Unavailable, "runtime policy invalid")
	}
	items, next, err := query.ListAssignmentPolicies(ctx, r.GetTenantId(), r.GetWorkflowType(), r.GetWorkflowVersion(), strings.TrimSpace(r.GetProjectId()), pageSize, cursor)
	if err != nil {
		return nil, status.Error(codes.Internal, "query assignment policies")
	}
	response := &humanv1.ListAssignmentPoliciesResponse{Policies: make([]*humanv1.AssignmentPolicy, 0, len(items)), NextPageToken: encodeAssignmentPolicyCursor(next)}
	for _, item := range items {
		response.Policies = append(response.Policies, toProtoAssignmentPolicy(item))
	}
	return response, nil
}

func (s *Server) UpsertAssignmentPolicy(ctx context.Context, r *humanv1.UpsertAssignmentPolicyRequest) (*humanv1.UpsertAssignmentPolicyResponse, error) {
	now := s.now()
	_, identity, err := s.verify(ctx, r.GetTenantId(), r.GetCommandId(), r.GetActorProof(), now)
	if err != nil {
		return nil, err
	}
	if _, allowed := identity.Capabilities["human.assignment-policy.manage"]; !allowed {
		return nil, status.Error(codes.PermissionDenied, "actor lacks human.assignment-policy.manage capability")
	}
	if r.GetSlaDurationMs() > uint64(math.MaxInt64/int64(time.Millisecond)) {
		return nil, status.Error(codes.InvalidArgument, "assignment policy SLA duration is invalid")
	}
	policy, duplicate, err := s.service.UpsertAssignmentPolicy(ctx, application.UpsertAssignmentPolicyRequest{
		TenantID: r.GetTenantId(), CommandID: r.GetCommandId(), IdempotencyKey: r.GetIdempotencyKey(), CorrelationID: r.GetCorrelationId(), ActorID: identity.ActorID,
		ExpectedVersion: r.GetExpectedVersion(), OccurredAt: now,
		Policy: domain.AssignmentPolicy{TenantID: r.GetTenantId(), Reference: r.GetPolicyRef(), WorkflowType: r.GetWorkflowType(), WorkflowVersion: r.GetWorkflowVersion(), NodeID: r.GetNodeId(),
			Assignment: domain.Assignment{AssigneeID: r.GetAssigneeId(), CandidateGroup: r.GetCandidateGroup()}, SLADuration: time.Duration(r.GetSlaDurationMs()) * time.Millisecond,
			EscalationPolicyRef: r.GetEscalationPolicyRef(), ConfigVersion: r.GetConfigVersion(), ProjectID: strings.TrimSpace(r.GetProjectId())},
	})
	if err != nil {
		return nil, mapError(err)
	}
	return &humanv1.UpsertAssignmentPolicyResponse{Policy: toProtoAssignmentPolicy(policy), Duplicate: duplicate}, nil
}

func toProtoAssignmentPolicy(policy domain.AssignmentPolicy) *humanv1.AssignmentPolicy {
	return &humanv1.AssignmentPolicy{PolicyRef: policy.Reference, WorkflowType: policy.WorkflowType, WorkflowVersion: policy.WorkflowVersion, NodeId: policy.NodeID,
		AssigneeId: policy.Assignment.AssigneeID, CandidateGroup: policy.Assignment.CandidateGroup, SlaDurationMs: uint64(policy.SLADuration / time.Millisecond),
		EscalationPolicyRef: policy.EscalationPolicyRef, ConfigVersion: policy.ConfigVersion, ProjectId: policy.ProjectID, Version: policy.Version}
}

func encodeAssignmentPolicyCursor(cursor *application.AssignmentPolicyCursor) string {
	if cursor == nil {
		return ""
	}
	raw, _ := json.Marshal(cursor)
	return base64.RawURLEncoding.EncodeToString(raw)
}

func decodeAssignmentPolicyCursor(value string) (*application.AssignmentPolicyCursor, error) {
	if value == "" {
		return nil, nil
	}
	raw, err := base64.RawURLEncoding.DecodeString(value)
	if err != nil {
		return nil, err
	}
	var cursor application.AssignmentPolicyCursor
	if err := json.Unmarshal(raw, &cursor); err != nil {
		return nil, err
	}
	if cursor.PolicyRef == "" || cursor.WorkflowType == "" || cursor.WorkflowVersion == "" || cursor.NodeID == "" {
		return nil, errors.New("empty assignment policy cursor")
	}
	return &cursor, nil
}

func (s *Server) verify(ctx context.Context, tenantID, commandID string, proof *authv1.ActorProof, evaluatedAt time.Time) (application.ActorCredential, application.ActorIdentity, error) {
	credential, err := credentialFromProof(proof)
	if err != nil {
		return application.ActorCredential{}, application.ActorIdentity{}, status.Error(codes.Unauthenticated, err.Error())
	}
	identity, err := s.verifier.VerifyActor(ctx, application.ActorVerificationRequest{TenantID: tenantID, CommandID: commandID, EvaluatedAt: evaluatedAt, Credential: credential})
	if err != nil {
		return application.ActorCredential{}, application.ActorIdentity{}, status.Error(codes.Unauthenticated, "actor proof verification failed")
	}
	credential.ActorID = identity.ActorID
	requestmeta.Enrich(ctx, requestmeta.Values{
		TenantID: tenantID, CommandID: commandID, ActorID: identity.ActorID,
	})
	return credential, identity, nil
}

func credentialFromProof(proof *authv1.ActorProof) (application.ActorCredential, error) {
	if proof == nil || len(proof.GetSignedProof()) == 0 {
		return application.ActorCredential{}, application.ErrActorProof
	}
	switch proof.GetType() {
	case authv1.ActorProofType_ACTOR_PROOF_TYPE_ORIGINAL_JWT:
		return application.ActorCredential{OriginalSignedToken: append([]byte(nil), proof.GetSignedProof()...)}, nil
	case authv1.ActorProofType_ACTOR_PROOF_TYPE_SIGNED_INTERNAL_CONTEXT:
		return application.ActorCredential{SignedActorContext: append([]byte(nil), proof.GetSignedProof()...)}, nil
	default:
		return application.ActorCredential{}, application.ErrActorProof
	}
}
func toProtoWorkItem(w domain.WorkItem) *humanv1.WorkItem {
	deadline := uint64(0)
	if w.SLADeadline != nil {
		deadline = uint64(w.SLADeadline.UnixMilli())
	}
	createdAt := uint64(0)
	if !w.CreatedAt.IsZero() {
		createdAt = uint64(w.CreatedAt.UnixMilli())
	}
	updatedAt := uint64(0)
	if !w.UpdatedAt.IsZero() {
		updatedAt = uint64(w.UpdatedAt.UnixMilli())
	}
	return &humanv1.WorkItem{
		TenantId: w.TenantID, WorkItemId: w.ID, InstanceId: w.InstanceID,
		WorkflowType: w.WorkflowType, WorkflowVersion: w.WorkflowVersion, NodeId: w.NodeID,
		TaskType: w.TaskType, AssigneeId: w.Assignment.AssigneeID, CandidateGroup: w.Assignment.CandidateGroup,
		FormKey: w.FormKey, Status: string(w.Status), Decision: w.Decision,
		SlaDeadlineEpochMs: deadline, Version: w.Version, DelegationDepth: w.DelegationDepth,
		RecordCode: w.RecordCode, ProductCode: w.ProductCode, ApplicationCode: w.ApplicationCode,
		CustomerCode: w.CustomerCode, CustomerName: w.CustomerName,
		BranchCode: w.BranchCode, BranchName: w.BranchName, CreatedBy: w.CreatedBy,
		CreatedAtEpochMs: createdAt, UpdatedAtEpochMs: updatedAt,
		CustomAttributesJson: w.CustomAttributesJSON,
		ProjectId: w.ProjectID,
	}
}
func mapError(err error) error {
	switch {
	case errors.Is(err, application.ErrBulkRequest):
		return status.Error(codes.InvalidArgument, err.Error())
	case errors.Is(err, application.ErrBulkUnavailable):
		return status.Error(codes.Unavailable, err.Error())
	case errors.Is(err, application.ErrActorProof):
		return status.Error(codes.Unauthenticated, err.Error())
	case errors.Is(err, application.ErrForbidden):
		return status.Error(codes.PermissionDenied, err.Error())
	case errors.Is(err, application.ErrVersionConflict):
		return status.Error(codes.Aborted, err.Error())
	case errors.Is(err, application.ErrIdempotencyConflict):
		return status.Error(codes.AlreadyExists, err.Error())
	case errors.Is(err, application.ErrPolicyLimit):
		return status.Error(codes.ResourceExhausted, err.Error())
	case errors.Is(err, application.ErrAssignmentPolicy):
		return status.Error(codes.InvalidArgument, err.Error())
	default:
		return status.Error(codes.FailedPrecondition, err.Error())
	}
}
func encodeCursor(c *application.PageCursor) string {
	if c == nil {
		return ""
	}
	raw, _ := json.Marshal(c)
	return base64.RawURLEncoding.EncodeToString(raw)
}
func decodeCursor(value string) (*application.PageCursor, error) {
	if value == "" {
		return nil, nil
	}
	raw, err := base64.RawURLEncoding.DecodeString(value)
	if err != nil {
		return nil, err
	}
	var c application.PageCursor
	if err = json.Unmarshal(raw, &c); err != nil {
		return nil, err
	}
	if c.WorkItemID == "" || c.UpdatedAt.IsZero() {
		return nil, errors.New("empty cursor")
	}
	return &c, nil
}

func encodeAuditCursor(cursor *application.AuditCursor) string {
	if cursor == nil {
		return ""
	}
	raw, _ := json.Marshal(cursor)
	return base64.RawURLEncoding.EncodeToString(raw)
}

func decodeAuditCursor(value string) (*application.AuditCursor, error) {
	if value == "" {
		return nil, nil
	}
	raw, err := base64.RawURLEncoding.DecodeString(value)
	if err != nil {
		return nil, err
	}
	var cursor application.AuditCursor
	if err = json.Unmarshal(raw, &cursor); err != nil {
		return nil, err
	}
	if cursor.AuditID == "" || cursor.OccurredAt.IsZero() {
		return nil, errors.New("empty audit cursor")
	}
	return &cursor, nil
}

var _ humanv1.HumanRuntimeServiceServer = (*Server)(nil)
