package gateway

import (
	"context"
	"errors"
	"io"
	"net/http"
	"strings"

	governancev1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/governance/v1"
	"google.golang.org/protobuf/encoding/protojson"
)

func WithGovernanceApproval(client governancev1.GovernanceApprovalServiceClient) HandlerOption {
	return func(h *Handler) error {
		if client == nil {
			return errors.New("governance approval client is nil")
		}
		h.governance = client
		return nil
	}
}

func (h *Handler) createGovernanceApproval(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "governance.approval.create") {
		writeError(w, errForbidden)
		return
	}
	if !validID(scope.commandID) || !validID(scope.idempotencyKey) {
		writeError(w, errInvalid)
		return
	}
	body, err := io.ReadAll(http.MaxBytesReader(w, r.Body, scope.runtimePolicy.MaxRequestBodyBytes))
	if err != nil {
		writeError(w, errInvalid)
		return
	}
	var req governancev1.CreateApprovalRequest
	if err := (protojson.UnmarshalOptions{DiscardUnknown: false}).Unmarshal(body, &req); err != nil {
		writeError(w, errInvalid)
		return
	}
	if req.Spec == nil || strings.TrimSpace(req.RequestId) == "" || strings.TrimSpace(req.Spec.InstanceId) == "" {
		writeError(w, errInvalid)
		return
	}
	req.IdempotencyKey = scope.idempotencyKey
	req.Spec.TenantId = scope.tenantID
	if req.CreatedAtEpochMs == 0 {
		req.CreatedAtEpochMs = uint64(h.now().UTC().UnixMilli())
	}
	ctx, cancel := context.WithTimeout(upstreamContext(r, scope), scope.runtimePolicy.UpstreamTimeout)
	defer cancel()
	resp, err := h.governance.CreateApproval(ctx, &req)
	if err != nil {
		writeError(w, err)
		return
	}
	writeJSON(w, http.StatusCreated, resp)
}

func (h *Handler) recordGovernanceApproval(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "governance.approval.decide") {
		writeError(w, errForbidden)
		return
	}
	requestID := strings.TrimSpace(r.PathValue("requestID"))
	if !validID(requestID) {
		writeError(w, errInvalid)
		return
	}
	body, err := io.ReadAll(http.MaxBytesReader(w, r.Body, scope.runtimePolicy.MaxRequestBodyBytes))
	if err != nil {
		writeError(w, errInvalid)
		return
	}
	var req governancev1.RecordApprovalRequest
	if err := (protojson.UnmarshalOptions{DiscardUnknown: false}).Unmarshal(body, &req); err != nil {
		writeError(w, errInvalid)
		return
	}
	req.TenantId = scope.tenantID
	req.RequestId = requestID
	if req.Approval != nil {
		req.Approval.TenantId = scope.tenantID
		req.Approval.ActorId = scope.actorID
	}
	ctx, cancel := context.WithTimeout(upstreamContext(r, scope), scope.runtimePolicy.UpstreamTimeout)
	defer cancel()
	resp, err := h.governance.RecordApproval(ctx, &req)
	if err != nil {
		writeError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}

func (h *Handler) submitGovernanceApproval(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "governance.approval.submit") {
		writeError(w, errForbidden)
		return
	}
	requestID := strings.TrimSpace(r.PathValue("requestID"))
	if !validID(requestID) || !validID(scope.commandID) || !validID(scope.idempotencyKey) {
		writeError(w, errInvalid)
		return
	}
	req := &governancev1.SubmitApprovalRequest{
		TenantId:           scope.tenantID,
		RequestId:          requestID,
		CommandId:          scope.commandID,
		IdempotencyKey:     scope.idempotencyKey,
		CorrelationId:      scope.correlationID,
		SubmittedAtEpochMs: uint64(h.now().UTC().UnixMilli()),
	}
	ctx, cancel := context.WithTimeout(upstreamContext(r, scope), scope.runtimePolicy.UpstreamTimeout)
	defer cancel()
	resp, err := h.governance.SubmitApproval(ctx, req)
	if err != nil {
		writeError(w, err)
		return
	}
	writeJSON(w, http.StatusAccepted, resp)
}

func (h *Handler) getGovernanceApproval(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if !hasCapability(scope.capabilities, "governance.approval.read") {
		writeError(w, errForbidden)
		return
	}
	requestID := strings.TrimSpace(r.PathValue("requestID"))
	if !validID(requestID) {
		writeError(w, errInvalid)
		return
	}
	ctx, cancel := context.WithTimeout(upstreamContext(r, scope), scope.runtimePolicy.UpstreamTimeout)
	defer cancel()
	resp, err := h.governance.GetApproval(ctx, &governancev1.GetApprovalRequest{
		TenantId:  scope.tenantID,
		RequestId: requestID,
	})
	if err != nil {
		writeError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, resp)
}
