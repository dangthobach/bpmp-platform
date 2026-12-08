package gateway

import (
	"context"
	"encoding/json"
	"net/http"
	"strings"

	authv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/authorization/v1"
	enginev1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/engine/v1"
)

func WithEngineManagement(client enginev1.EngineManagementServiceClient) HandlerOption {
	return func(h *Handler) error {
		h.engineManagement = client
		return nil
	}
}

func (h *Handler) createBatchOperation(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasAnyCapability(scope.capabilities, []string{"workflow.batch.create", "workflow.manage"}) {
		writeError(w, errForbidden)
		return
	}
	if h.engineManagement == nil {
		writeError(w, errUpstream)
		return
	}
	var req enginev1.CreateBatchOperationRequest
	if err = decodeProtoBody(w, r, &req, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	req.TenantId = scope.tenantID
	req.ProjectId = strings.TrimSpace(req.GetProjectId())
	if req.ProjectId == "" {
		writeError(w, errInvalid)
		return
	}
	if req.BatchId == "" {
		req.BatchId = scope.commandID
	}
	if req.OccurredAtEpochMs == 0 {
		req.OccurredAtEpochMs = uint64(scope.occurredAt.UnixMilli())
	}
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, engineDependency,
		func(ctx context.Context) (*enginev1.CreateBatchOperationResponse, error) {
			return h.engineManagement.CreateBatchOperation(ctx, &req)
		})
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	writeJSON(w, http.StatusAccepted, resp)
}

func (h *Handler) listBatchOperations(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasAnyCapability(scope.capabilities, []string{"workflow.batch.read", "workflow.manage", "workflow.query.all"}) {
		writeError(w, errForbidden)
		return
	}
	if h.engineManagement == nil {
		writeError(w, errUpstream)
		return
	}
	projectID := strings.TrimSpace(r.URL.Query().Get("project_id"))
	if projectID == "" {
		writeError(w, errInvalid)
		return
	}
	limit, err := positiveUint32Query(r, "limit")
	if err != nil {
		writeError(w, errInvalid)
		return
	}
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, engineDependency,
		func(ctx context.Context) (*enginev1.ListBatchOperationsResponse, error) {
			return h.engineManagement.ListBatchOperations(ctx, &enginev1.ListBatchOperationsRequest{
				TenantId:  scope.tenantID,
				ProjectId: projectID,
				Limit:     limit,
			})
		})
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (h *Handler) getBatchOperation(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasAnyCapability(scope.capabilities, []string{"workflow.batch.read", "workflow.manage", "workflow.query.all"}) {
		writeError(w, errForbidden)
		return
	}
	if h.engineManagement == nil {
		writeError(w, errUpstream)
		return
	}
	batchID := strings.TrimSpace(r.PathValue("batchID"))
	projectID := strings.TrimSpace(r.URL.Query().Get("project_id"))
	if batchID == "" || projectID == "" {
		writeError(w, errInvalid)
		return
	}
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, engineDependency,
		func(ctx context.Context) (*enginev1.GetBatchOperationResponse, error) {
			return h.engineManagement.GetBatchOperation(ctx, &enginev1.GetBatchOperationRequest{
				TenantId:  scope.tenantID,
				ProjectId: projectID,
				BatchId:   batchID,
			})
		})
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (h *Handler) cancelBatchOperation(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasAnyCapability(scope.capabilities, []string{"workflow.batch.cancel", "workflow.manage"}) {
		writeError(w, errForbidden)
		return
	}
	if h.engineManagement == nil {
		writeError(w, errUpstream)
		return
	}
	var req enginev1.CancelBatchOperationRequest
	if err = decodeProtoBody(w, r, &req, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	req.TenantId = scope.tenantID
	req.BatchId = strings.TrimSpace(r.PathValue("batchID"))
	req.ProjectId = strings.TrimSpace(req.GetProjectId())
	if req.BatchId == "" || req.ProjectId == "" {
		writeError(w, errInvalid)
		return
	}
	if req.OccurredAtEpochMs == 0 {
		req.OccurredAtEpochMs = uint64(scope.occurredAt.UnixMilli())
	}
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, engineDependency,
		func(ctx context.Context) (*enginev1.CancelBatchOperationResponse, error) {
			return h.engineManagement.CancelBatchOperation(ctx, &req)
		})
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

type modifyInstanceRequest struct {
	ProjectID       string                     `json:"project_id"`
	WorkflowType    string                     `json:"workflow_type"`
	WorkflowVersion string                     `json:"workflow_version"`
	CancelNodeIDs   []string                   `json:"cancel_node_ids"`
	ActivateNodeIDs []string                   `json:"activate_node_ids"`
	Variables       map[string]json.RawMessage `json:"variables"`
	Reason          string                     `json:"reason"`
}

func (h *Handler) modifyWorkflowInstance(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasAnyCapability(scope.capabilities, []string{"workflow.instance.modify", "workflow.manage"}) {
		writeError(w, errForbidden)
		return
	}
	var body modifyInstanceRequest
	if err = decodeBody(w, r, &body, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, err)
		return
	}
	instanceID := strings.TrimSpace(r.PathValue("instanceID"))
	if !validID(instanceID) || !validID(body.WorkflowType) || !validID(body.WorkflowVersion) {
		writeError(w, errInvalid)
		return
	}
	variables, err := mapInitialWorkflowVariables(body.Variables)
	if err != nil {
		writeError(w, errInvalid)
		return
	}
	workload, err := h.workload.sign(scope.tenantID, scope.commandID, scope.occurredAt)
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	activeNode := ""
	if len(body.CancelNodeIDs) > 0 {
		activeNode = body.CancelNodeIDs[0]
	} else if len(body.ActivateNodeIDs) > 0 {
		activeNode = body.ActivateNodeIDs[0]
	}
	envelope := &enginev1.CommandEnvelope{
		TenantId:           scope.tenantID,
		ProjectId:          strings.TrimSpace(body.ProjectID),
		InstanceId:         instanceID,
		CommandId:          scope.commandID,
		IdempotencyKey:     scope.idempotencyKey,
		CorrelationId:      scope.correlationID,
		ActorId:            scope.actorID,
		WorkflowType:       body.WorkflowType,
		WorkflowVersion:    body.WorkflowVersion,
		OccurredAtEpochMs:  uint64(scope.occurredAt.UnixMilli()),
		EncryptionKeyScope: scope.runtimePolicy.EncryptionKeyScope,
		Command: &enginev1.CommandEnvelope_ModifyWorkflowInstance{
			ModifyWorkflowInstance: &enginev1.ModifyWorkflowInstance{
				CancelNodeIds:   body.CancelNodeIDs,
				ActivateNodeIds: body.ActivateNodeIDs,
				Variables:       variables,
				Reason:          strings.TrimSpace(body.Reason),
			},
		},
		AuthorizationContext: &authv1.AuthorizationContext{
			TenantId:           scope.tenantID,
			CommandId:          scope.commandID,
			CorrelationId:      scope.correlationID,
			EvaluatedAtEpochMs: uint64(scope.occurredAt.UnixMilli()),
			ActorProof:         actorProof(scope),
			WorkloadProof:      &authv1.WorkloadProof{SignedProof: workload},
			Resource: &authv1.TransitionResource{
				WorkflowType:    body.WorkflowType,
				WorkflowVersion: body.WorkflowVersion,
				InstanceId:      instanceID,
				ActiveNodeId:    activeNode,
				Action:          "MODIFY_WORKFLOW_INSTANCE",
				ProjectId:       strings.TrimSpace(body.ProjectID),
			},
		},
	}
	receipt, err := invokeUpstream(h, upstreamContext(r, scope), scope, engineDependency,
		func(ctx context.Context) (*enginev1.CommandReceipt, error) {
			return h.engine.HandleCommand(ctx, envelope)
		})
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	writeJSON(w, http.StatusAccepted, receipt)
}

func (h *Handler) migrateProcessInstance(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasAnyCapability(scope.capabilities, []string{"workflow.instance.migrate", "workflow.manage"}) {
		writeError(w, errForbidden)
		return
	}
	if h.engineManagement == nil {
		writeError(w, errUpstream)
		return
	}
	var req enginev1.MigrateProcessInstanceRequest
	if err = decodeProtoBody(w, r, &req, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	req.TenantId = scope.tenantID
	req.InstanceId = strings.TrimSpace(r.PathValue("instanceID"))
	req.CommandId = scope.commandID
	req.IdempotencyKey = scope.idempotencyKey
	req.ProjectId = strings.TrimSpace(req.GetProjectId())
	if req.InstanceId == "" {
		writeError(w, errInvalid)
		return
	}
	if req.OccurredAtEpochMs == 0 {
		req.OccurredAtEpochMs = uint64(scope.occurredAt.UnixMilli())
	}
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, engineDependency,
		func(ctx context.Context) (*enginev1.MigrateProcessInstanceResponse, error) {
			return h.engineManagement.MigrateProcessInstance(ctx, &req)
		})
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (h *Handler) broadcastSignal(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasAnyCapability(scope.capabilities, []string{"workflow.signal.broadcast", "workflow.boundary.trigger", "workflow.manage"}) {
		writeError(w, errForbidden)
		return
	}
	if h.engineManagement == nil {
		writeError(w, errUpstream)
		return
	}
	var req enginev1.BroadcastSignalRequest
	if err = decodeProtoBody(w, r, &req, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	req.TenantId = scope.tenantID
	req.ProjectId = strings.TrimSpace(req.GetProjectId())
	if strings.TrimSpace(req.GetSignalRef()) == "" {
		writeError(w, errInvalid)
		return
	}
	if req.SignalId == "" {
		req.SignalId = scope.commandID
	}
	if req.OccurredAtEpochMs == 0 {
		req.OccurredAtEpochMs = uint64(scope.occurredAt.UnixMilli())
	}
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, engineDependency,
		func(ctx context.Context) (*enginev1.BroadcastSignalResponse, error) {
			return h.engineManagement.BroadcastSignal(ctx, &req)
		})
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	writeJSON(w, http.StatusAccepted, resp)
}

func (h *Handler) listActiveTimers(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasAnyCapability(scope.capabilities, []string{"workflow.timer.read", "workflow.manage", "workflow.query.all"}) {
		writeError(w, errForbidden)
		return
	}
	if h.engineManagement == nil {
		writeError(w, errUpstream)
		return
	}
	limit, err := positiveUint32Query(r, "limit")
	if err != nil {
		writeError(w, errInvalid)
		return
	}
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, engineDependency,
		func(ctx context.Context) (*enginev1.ListActiveTimersResponse, error) {
			return h.engineManagement.ListActiveTimers(ctx, &enginev1.ListActiveTimersRequest{
				TenantId:   scope.tenantID,
				InstanceId: strings.TrimSpace(r.URL.Query().Get("instance_id")),
				Limit:      limit,
			})
		})
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (h *Handler) rescheduleTimer(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasAnyCapability(scope.capabilities, []string{"workflow.timer.reschedule", "workflow.manage"}) {
		writeError(w, errForbidden)
		return
	}
	if h.engineManagement == nil {
		writeError(w, errUpstream)
		return
	}
	var req enginev1.RescheduleTimerRequest
	if err = decodeProtoBody(w, r, &req, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	req.TenantId = scope.tenantID
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, engineDependency,
		func(ctx context.Context) (*enginev1.RescheduleTimerResponse, error) {
			return h.engineManagement.RescheduleTimer(ctx, &req)
		})
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}
