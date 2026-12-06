package gateway

import (
	"context"
	"net/http"
	"strconv"
	"strings"

	authoringv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/authoring/v1"
	humanv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/human/v1"
	projectionv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/projection/v1"
)

func (h *Handler) authoringExtendedClient() (authoringv1.AuthoringServiceClient, bool) {
	client, ok := h.authoring.(authoringv1.AuthoringServiceClient)
	return client, ok
}

func (h *Handler) listProjects(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "authoring.listProcessModel") {
		writeError(w, errForbidden)
		return
	}
	client, ok := h.authoringExtendedClient()
	if !ok {
		writeError(w, errUpstream)
		return
	}
	pageSize, err := positiveUint32Query(r, "page_size")
	if err != nil || pageSize > 100 {
		writeError(w, errInvalid)
		return
	}
	includeArchived := strings.EqualFold(strings.TrimSpace(r.URL.Query().Get("include_archived")), "true")
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.ListProjectsResponse, error) {
		return client.ListProjects(ctx, &authoringv1.ListProjectsRequest{
			TenantId:        scope.tenantID,
			ActorProof:      actorProof(scope),
			PageToken:       r.URL.Query().Get("page_token"),
			PageSize:        pageSize,
			Search:          r.URL.Query().Get("search"),
			IncludeArchived: includeArchived,
		})
	})
	if err != nil {
		writeAuthoringError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (h *Handler) getProject(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "authoring.listProcessModel") {
		writeError(w, errForbidden)
		return
	}
	client, ok := h.authoringExtendedClient()
	if !ok {
		writeError(w, errUpstream)
		return
	}
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.GetProjectResponse, error) {
		return client.GetProject(ctx, &authoringv1.GetProjectRequest{
			TenantId:   scope.tenantID,
			ProjectId:  r.PathValue("projectID"),
			ActorProof: actorProof(scope),
		})
	})
	if err != nil {
		writeAuthoringError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (h *Handler) createProject(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "authoring.createProcessModel") {
		writeError(w, errForbidden)
		return
	}
	client, ok := h.authoringExtendedClient()
	if !ok {
		writeError(w, errUpstream)
		return
	}
	var req authoringv1.CreateProjectRequest
	if err = decodeProtoBody(w, r, &req, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	req.TenantId, req.CommandId, req.IdempotencyKey, req.CorrelationId, req.ActorProof = scope.tenantID, scope.commandID, scope.idempotencyKey, scope.correlationID, actorProof(scope)
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.CreateProjectResponse, error) {
		return client.CreateProject(ctx, &req)
	})
	if err != nil {
		writeAuthoringError(w, err)
		return
	}
	writeJSON(w, http.StatusCreated, resp)
}

func (h *Handler) updateProject(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "authoring.saveProcessModelDraft") {
		writeError(w, errForbidden)
		return
	}
	client, ok := h.authoringExtendedClient()
	if !ok {
		writeError(w, errUpstream)
		return
	}
	var req authoringv1.UpdateProjectRequest
	if err = decodeProtoBody(w, r, &req, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	req.TenantId, req.ProjectId = scope.tenantID, r.PathValue("projectID")
	req.CommandId, req.IdempotencyKey, req.CorrelationId, req.ActorProof = scope.commandID, scope.idempotencyKey, scope.correlationID, actorProof(scope)
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.UpdateProjectResponse, error) {
		return client.UpdateProject(ctx, &req)
	})
	if err != nil {
		writeAuthoringError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (h *Handler) archiveProject(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "authoring.saveProcessModelDraft") {
		writeError(w, errForbidden)
		return
	}
	client, ok := h.authoringExtendedClient()
	if !ok {
		writeError(w, errUpstream)
		return
	}
	expectedRev := int64(1)
	if raw := strings.TrimSpace(r.URL.Query().Get("expected_revision")); raw != "" {
		parsed, parseErr := strconv.ParseInt(raw, 10, 64)
		if parseErr != nil || parsed < 1 {
			writeError(w, errInvalid)
			return
		}
		expectedRev = parsed
	}
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.ArchiveProjectResponse, error) {
		return client.ArchiveProject(ctx, &authoringv1.ArchiveProjectRequest{
			TenantId:         scope.tenantID,
			ProjectId:        r.PathValue("projectID"),
			CommandId:        scope.commandID,
			IdempotencyKey:   scope.idempotencyKey,
			CorrelationId:    scope.correlationID,
			ActorProof:       actorProof(scope),
			ExpectedRevision: expectedRev,
		})
	})
	if err != nil {
		writeAuthoringError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (h *Handler) listKeywordProfiles(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "authoring.listProcessModel") {
		writeError(w, errForbidden)
		return
	}
	client, ok := h.authoringExtendedClient()
	if !ok {
		writeError(w, errUpstream)
		return
	}
	pageSize, err := positiveUint32Query(r, "page_size")
	if err != nil || pageSize > 100 {
		writeError(w, errInvalid)
		return
	}
	q := r.URL.Query()
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.ListKeywordProfilesResponse, error) {
		return client.ListKeywordProfiles(ctx, &authoringv1.ListKeywordProfilesRequest{
			TenantId:       scope.tenantID,
			ActorProof:     actorProof(scope),
			ProjectId:      q.Get("project_id"),
			ProcessModelId: q.Get("process_model_id"),
			Search:         q.Get("search"),
			PageToken:      q.Get("page_token"),
			PageSize:       pageSize,
		})
	})
	if err != nil {
		writeAuthoringError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (h *Handler) getKeywordProfile(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "authoring.listProcessModel") {
		writeError(w, errForbidden)
		return
	}
	client, ok := h.authoringExtendedClient()
	if !ok {
		writeError(w, errUpstream)
		return
	}
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.GetKeywordProfileResponse, error) {
		return client.GetKeywordProfile(ctx, &authoringv1.GetKeywordProfileRequest{
			TenantId:   scope.tenantID,
			ProfileId:  r.PathValue("profileID"),
			ActorProof: actorProof(scope),
		})
	})
	if err != nil {
		writeAuthoringError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (h *Handler) createKeywordProfile(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "authoring.createProcessModel") {
		writeError(w, errForbidden)
		return
	}
	client, ok := h.authoringExtendedClient()
	if !ok {
		writeError(w, errUpstream)
		return
	}
	var req authoringv1.CreateKeywordProfileRequest
	if err = decodeProtoBody(w, r, &req, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	req.TenantId, req.CommandId, req.IdempotencyKey, req.CorrelationId, req.ActorProof = scope.tenantID, scope.commandID, scope.idempotencyKey, scope.correlationID, actorProof(scope)
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.CreateKeywordProfileResponse, error) {
		return client.CreateKeywordProfile(ctx, &req)
	})
	if err != nil {
		writeAuthoringError(w, err)
		return
	}
	writeJSON(w, http.StatusCreated, resp)
}

func (h *Handler) updateKeywordProfile(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "authoring.saveProcessModelDraft") {
		writeError(w, errForbidden)
		return
	}
	client, ok := h.authoringExtendedClient()
	if !ok {
		writeError(w, errUpstream)
		return
	}
	var req authoringv1.UpdateKeywordProfileRequest
	if err = decodeProtoBody(w, r, &req, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	req.TenantId, req.ProfileId = scope.tenantID, r.PathValue("profileID")
	req.CommandId, req.IdempotencyKey, req.CorrelationId, req.ActorProof = scope.commandID, scope.idempotencyKey, scope.correlationID, actorProof(scope)
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.UpdateKeywordProfileResponse, error) {
		return client.UpdateKeywordProfile(ctx, &req)
	})
	if err != nil {
		writeAuthoringError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (h *Handler) deleteKeywordProfile(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "authoring.saveProcessModelDraft") {
		writeError(w, errForbidden)
		return
	}
	client, ok := h.authoringExtendedClient()
	if !ok {
		writeError(w, errUpstream)
		return
	}
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.DeleteKeywordProfileResponse, error) {
		return client.DeleteKeywordProfile(ctx, &authoringv1.DeleteKeywordProfileRequest{
			TenantId:       scope.tenantID,
			ProfileId:      r.PathValue("profileID"),
			CommandId:      scope.commandID,
			IdempotencyKey: scope.idempotencyKey,
			CorrelationId:  scope.correlationID,
			ActorProof:     actorProof(scope),
		})
	})
	if err != nil {
		writeAuthoringError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (h *Handler) listKeywordProfileAssignments(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "authoring.listProcessModel") {
		writeError(w, errForbidden)
		return
	}
	client, ok := h.authoringExtendedClient()
	if !ok {
		writeError(w, errUpstream)
		return
	}
	pageSize, err := positiveUint32Query(r, "page_size")
	if err != nil || pageSize > 100 {
		writeError(w, errInvalid)
		return
	}
	q := r.URL.Query()
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.ListKeywordProfileAssignmentsResponse, error) {
		return client.ListKeywordProfileAssignments(ctx, &authoringv1.ListKeywordProfileAssignmentsRequest{
			TenantId:      scope.tenantID,
			ActorProof:    actorProof(scope),
			ProfileId:     q.Get("profile_id"),
			ScopeType:     q.Get("scope_type"),
			SearchScopeId: q.Get("search_scope_id"),
			PageToken:     q.Get("page_token"),
			PageSize:      pageSize,
		})
	})
	if err != nil {
		writeAuthoringError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (h *Handler) createKeywordProfileAssignment(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "authoring.createProcessModel") {
		writeError(w, errForbidden)
		return
	}
	client, ok := h.authoringExtendedClient()
	if !ok {
		writeError(w, errUpstream)
		return
	}
	var req authoringv1.CreateKeywordProfileAssignmentRequest
	if err = decodeProtoBody(w, r, &req, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	req.TenantId, req.CommandId, req.IdempotencyKey, req.CorrelationId, req.ActorProof = scope.tenantID, scope.commandID, scope.idempotencyKey, scope.correlationID, actorProof(scope)
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.CreateKeywordProfileAssignmentResponse, error) {
		return client.CreateKeywordProfileAssignment(ctx, &req)
	})
	if err != nil {
		writeAuthoringError(w, err)
		return
	}
	writeJSON(w, http.StatusCreated, resp)
}

func (h *Handler) updateKeywordProfileAssignment(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "authoring.saveProcessModelDraft") {
		writeError(w, errForbidden)
		return
	}
	client, ok := h.authoringExtendedClient()
	if !ok {
		writeError(w, errUpstream)
		return
	}
	var req authoringv1.UpdateKeywordProfileAssignmentRequest
	if err = decodeProtoBody(w, r, &req, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	req.TenantId, req.AssignmentId = scope.tenantID, r.PathValue("assignmentID")
	req.CommandId, req.IdempotencyKey, req.CorrelationId, req.ActorProof = scope.commandID, scope.idempotencyKey, scope.correlationID, actorProof(scope)
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.UpdateKeywordProfileAssignmentResponse, error) {
		return client.UpdateKeywordProfileAssignment(ctx, &req)
	})
	if err != nil {
		writeAuthoringError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (h *Handler) deleteKeywordProfileAssignment(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "authoring.saveProcessModelDraft") {
		writeError(w, errForbidden)
		return
	}
	client, ok := h.authoringExtendedClient()
	if !ok {
		writeError(w, errUpstream)
		return
	}
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.DeleteKeywordProfileAssignmentResponse, error) {
		return client.DeleteKeywordProfileAssignment(ctx, &authoringv1.DeleteKeywordProfileAssignmentRequest{
			TenantId:       scope.tenantID,
			AssignmentId:   r.PathValue("assignmentID"),
			CommandId:      scope.commandID,
			IdempotencyKey: scope.idempotencyKey,
			CorrelationId:  scope.correlationID,
			ActorProof:     actorProof(scope),
		})
	})
	if err != nil {
		writeAuthoringError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (h *Handler) resolveKeywordProfile(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	client, ok := h.authoringExtendedClient()
	if !ok {
		writeError(w, errUpstream)
		return
	}
	q := r.URL.Query()
	var groups []string
	for _, raw := range q["group_id"] {
		for _, part := range strings.Split(raw, ",") {
			if trimmed := strings.TrimSpace(part); trimmed != "" {
				groups = append(groups, trimmed)
			}
		}
	}
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.ResolveKeywordProfileResponse, error) {
		return client.ResolveKeywordProfile(ctx, &authoringv1.ResolveKeywordProfileRequest{
			TenantId:       scope.tenantID,
			ActorProof:     actorProof(scope),
			ProjectId:      q.Get("project_id"),
			ProcessModelId: q.Get("process_model_id"),
			WorkflowType:   q.Get("workflow_type"),
			UserId:         q.Get("user_id"),
			GroupIds:       groups,
		})
	})
	if err != nil {
		writeAuthoringError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (h *Handler) getProcessInstance(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	client, ok := h.projection.(projectionv1.ProjectionQueryServiceClient)
	if !ok {
		writeError(w, errUpstream)
		return
	}
	resp, err := invokeUpstream(h, upstreamContext(r, scope), scope, projectionDependency, func(ctx context.Context) (*projectionv1.GetWorkflowInstanceResponse, error) {
		return client.GetWorkflowInstance(ctx, &projectionv1.GetWorkflowInstanceRequest{
			TenantId:   scope.tenantID,
			InstanceId: r.PathValue("instanceID"),
			ActorProof: actorProof(scope),
		})
	})
	if err != nil {
		writeProjectionError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

type readinessCheckItem struct {
	Key     string `json:"key"`
	Label   string `json:"label"`
	Status  string `json:"status"`
	Details string `json:"details"`
}

func (h *Handler) getProcessModelReadiness(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "authoring.getProcessModel") {
		writeError(w, errForbidden)
		return
	}
	if h.authoring == nil {
		writeError(w, errUpstream)
		return
	}
	modelID := strings.TrimSpace(r.PathValue("processModelID"))
	if modelID == "" {
		writeError(w, errInvalid)
		return
	}
	modelResp, err := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.GetProcessModelResponse, error) {
		return h.authoring.GetProcessModel(ctx, &authoringv1.GetProcessModelRequest{
			TenantId: scope.tenantID, ProcessModelId: modelID, ActorProof: actorProof(scope),
		})
	})
	if err != nil {
		writeAuthoringError(w, err)
		return
	}
	model := modelResp.GetModel()
	projectID := strings.TrimSpace(model.GetProjectId())
	checks := make([]readinessCheckItem, 0, 4)

	if projectID != "" {
		checks = append(checks, readinessCheckItem{Key: "project_scope", Label: "Project Scope", Status: "PASS", Details: "Bound to project " + projectID})
	} else {
		checks = append(checks, readinessCheckItem{Key: "project_scope", Label: "Project Scope", Status: "WARN", Details: "Model is not bound to a Project (Service) yet"})
	}

	validation := strings.ToUpper(strings.TrimSpace(modelResp.GetDraft().GetValidationStatus()))
	if validation == "VALID" || validation == "PASSED" {
		checks = append(checks, readinessCheckItem{Key: "bpmn_validation", Label: "BPMN Validation", Status: "PASS", Details: "Latest draft passed validation"})
	} else {
		checks = append(checks, readinessCheckItem{Key: "bpmn_validation", Label: "BPMN Validation", Status: "WARN", Details: "Draft validation status: " + validation})
	}

	if ext, ok := h.authoringExtendedClient(); ok {
		kpResp, kpErr := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.ResolveKeywordProfileResponse, error) {
			return ext.ResolveKeywordProfile(ctx, &authoringv1.ResolveKeywordProfileRequest{
				TenantId: scope.tenantID, ProjectId: projectID, ProcessModelId: modelID, WorkflowType: model.GetModelKey(), ActorProof: actorProof(scope),
			})
		})
		if kpErr == nil && kpResp != nil && kpResp.GetProfile() != nil {
			checks = append(checks, readinessCheckItem{Key: "keyword_profile", Label: "Keyword Profile", Status: "PASS", Details: "Resolved profile: " + kpResp.GetProfile().GetName()})
		} else {
			checks = append(checks, readinessCheckItem{Key: "keyword_profile", Label: "Keyword Profile", Status: "WARN", Details: "No keyword profile assigned for this project/model"})
		}
	}

	if polClient, ok := h.human.(assignmentPolicyHumanRuntime); ok {
		polResp, polErr := invokeUpstream(h, upstreamContext(r, scope), scope, humanDependency, func(ctx context.Context) (*humanv1.ListAssignmentPoliciesResponse, error) {
			return polClient.ListAssignmentPolicies(ctx, &humanv1.ListAssignmentPoliciesRequest{
				TenantId: scope.tenantID, WorkflowType: model.GetModelKey(), ProjectId: projectID, PageSize: 20, ActorProof: actorProof(scope),
			})
		})
		if polErr == nil && polResp != nil && len(polResp.GetPolicies()) > 0 {
			checks = append(checks, readinessCheckItem{Key: "assignment_policies", Label: "Assignment Policies", Status: "PASS", Details: "Found configured human task routing policies"})
		} else {
			checks = append(checks, readinessCheckItem{Key: "assignment_policies", Label: "Assignment Policies", Status: "WARN", Details: "No assignment policy found for workflow " + model.GetModelKey()})
		}
	}

	ready := true
	for _, c := range checks {
		if c.Status == "FAIL" {
			ready = false
		}
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"process_model_id": modelID,
		"model_key":        model.GetModelKey(),
		"project_id":       projectID,
		"ready":            ready,
		"checks":           checks,
	})
}
