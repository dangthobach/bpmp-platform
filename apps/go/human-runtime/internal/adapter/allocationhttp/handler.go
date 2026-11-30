package allocationhttp

import (
	"encoding/json"
	"errors"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/application"
	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/domain"
)

type Handler struct {
	svc *application.AllocationService
}

func NewHandler(svc *application.AllocationService) (*Handler, error) {
	if svc == nil {
		return nil, errors.New("allocation service is required")
	}
	return &Handler{svc: svc}, nil
}

func (h *Handler) Routes() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("GET /v1/allocations/groups", h.listGroups)
	mux.HandleFunc("POST /v1/allocations/groups", h.createGroup)
	mux.HandleFunc("GET /v1/allocations/groups/{id}", h.getGroup)
	mux.HandleFunc("PATCH /v1/allocations/groups/{id}", h.updateGroup)
	mux.HandleFunc("DELETE /v1/allocations/groups/{id}", h.deleteGroup)
	mux.HandleFunc("PUT /v1/allocations/groups/{id}/scopes", h.replaceScopes)
	mux.HandleFunc("GET /v1/allocations/groups/{id}/users", h.listUsers)
	mux.HandleFunc("PUT /v1/allocations/groups/{id}/users", h.upsertUsers)
	mux.HandleFunc("POST /v1/allocations/groups/{id}/cutoff-rules", h.upsertCutOffRule)
	mux.HandleFunc("DELETE /v1/allocations/groups/{id}/cutoff-rules/{ruleID}", h.deleteCutOffRule)
	mux.HandleFunc("PUT /v1/allocations/groups/{id}/roles", h.replaceRoles)
	mux.HandleFunc("POST /v1/allocations/auto-assign", h.autoAssign)
	mux.HandleFunc("POST /v1/allocations/manual-assign", h.manualAssign)
	mux.HandleFunc("GET /v1/allocations/history", h.listHistory)
	return mux
}

func (h *Handler) listGroups(w http.ResponseWriter, r *http.Request) {
	tenantID, _, ok := extractContext(w, r)
	if !ok {
		return
	}
	limit, _ := strconv.Atoi(r.URL.Query().Get("limit"))
	groups, err := h.svc.ListGroups(r.Context(), tenantID, limit)
	if err != nil {
		writeErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"items": groups})
}

func (h *Handler) createGroup(w http.ResponseWriter, r *http.Request) {
	tenantID, actorID, ok := extractContext(w, r)
	if !ok {
		return
	}
	var body struct {
		GroupCode         string `json:"groupCode"`
		Name              string `json:"name"`
		ActiveStatus      string `json:"activeStatus"`
		LimitCheck        bool   `json:"limitCheck"`
		ResetCounterByDay bool   `json:"resetCounterByDay"`
		TimeResetCounter  string `json:"timeResetCounter"`
		Timezone          string `json:"timezone"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeProblem(w, http.StatusBadRequest, "INVALID_JSON", "invalid request body")
		return
	}
	created, err := h.svc.CreateGroup(r.Context(), domain.AllocationGroup{
		TenantID:          tenantID,
		GroupCode:         body.GroupCode,
		Name:              body.Name,
		ActiveStatus:      domain.AllocationStatus(body.ActiveStatus),
		LimitCheck:        body.LimitCheck,
		ResetCounterByDay: body.ResetCounterByDay,
		TimeResetCounter:  body.TimeResetCounter,
		Timezone:          body.Timezone,
		CreatedBy:         actorID,
		UpdatedBy:         actorID,
	})
	if err != nil {
		writeErr(w, err)
		return
	}
	w.Header().Set("ETag", `"`+strconv.FormatInt(created.RowVersion, 10)+`"`)
	writeJSON(w, http.StatusCreated, created)
}

func (h *Handler) getGroup(w http.ResponseWriter, r *http.Request) {
	tenantID, _, ok := extractContext(w, r)
	if !ok {
		return
	}
	g, err := h.svc.GetGroup(r.Context(), tenantID, r.PathValue("id"))
	if err != nil {
		writeErr(w, err)
		return
	}
	w.Header().Set("ETag", `"`+strconv.FormatInt(g.RowVersion, 10)+`"`)
	writeJSON(w, http.StatusOK, g)
}

func (h *Handler) updateGroup(w http.ResponseWriter, r *http.Request) {
	tenantID, actorID, ok := extractContext(w, r)
	if !ok {
		return
	}
	var body struct {
		GroupCode         string `json:"groupCode"`
		Name              string `json:"name"`
		ActiveStatus      string `json:"activeStatus"`
		LimitCheck        bool   `json:"limitCheck"`
		ResetCounterByDay bool   `json:"resetCounterByDay"`
		TimeResetCounter  string `json:"timeResetCounter"`
		Timezone          string `json:"timezone"`
		ExpectedVersion   int64  `json:"expectedVersion"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeProblem(w, http.StatusBadRequest, "INVALID_JSON", "invalid request body")
		return
	}
	expected := resolveExpectedVersion(r, body.ExpectedVersion)
	if expected <= 0 {
		writeProblem(w, http.StatusPreconditionRequired, "PRECONDITION_REQUIRED", "If-Match or expectedVersion is required")
		return
	}
	updated, err := h.svc.UpdateGroup(r.Context(), domain.AllocationGroup{
		TenantID:          tenantID,
		ID:                r.PathValue("id"),
		GroupCode:         body.GroupCode,
		Name:              body.Name,
		ActiveStatus:      domain.AllocationStatus(body.ActiveStatus),
		LimitCheck:        body.LimitCheck,
		ResetCounterByDay: body.ResetCounterByDay,
		TimeResetCounter:  body.TimeResetCounter,
		Timezone:          body.Timezone,
		UpdatedBy:         actorID,
	}, expected)
	if err != nil {
		writeErr(w, err)
		return
	}
	w.Header().Set("ETag", `"`+strconv.FormatInt(updated.RowVersion, 10)+`"`)
	writeJSON(w, http.StatusOK, updated)
}

func (h *Handler) deleteGroup(w http.ResponseWriter, r *http.Request) {
	tenantID, actorID, ok := extractContext(w, r)
	if !ok {
		return
	}
	var body struct {
		Reason          string `json:"reason"`
		ExpectedVersion int64  `json:"expectedVersion"`
	}
	_ = json.NewDecoder(r.Body).Decode(&body)
	expected := resolveExpectedVersion(r, body.ExpectedVersion)
	if expected <= 0 {
		writeProblem(w, http.StatusPreconditionRequired, "PRECONDITION_REQUIRED", "If-Match or expectedVersion is required")
		return
	}
	if err := h.svc.DeleteGroup(r.Context(), tenantID, r.PathValue("id"), expected, actorID, body.Reason); err != nil {
		writeErr(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (h *Handler) replaceScopes(w http.ResponseWriter, r *http.Request) {
	tenantID, actorID, ok := extractContext(w, r)
	if !ok {
		return
	}
	var body struct {
		Scopes []domain.AllocationScope `json:"scopes"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeProblem(w, http.StatusBadRequest, "INVALID_JSON", "invalid request body")
		return
	}
	if err := h.svc.UpsertScopes(r.Context(), tenantID, r.PathValue("id"), body.Scopes, actorID); err != nil {
		writeErr(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (h *Handler) listUsers(w http.ResponseWriter, r *http.Request) {
	tenantID, _, ok := extractContext(w, r)
	if !ok {
		return
	}
	users, err := h.svc.ListUsers(r.Context(), tenantID, r.PathValue("id"))
	if err != nil {
		writeErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"items": users})
}

func (h *Handler) upsertUsers(w http.ResponseWriter, r *http.Request) {
	tenantID, actorID, ok := extractContext(w, r)
	if !ok {
		return
	}
	var body struct {
		Users []domain.AllocationUser `json:"users"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeProblem(w, http.StatusBadRequest, "INVALID_JSON", "invalid request body")
		return
	}
	if err := h.svc.UpsertUsers(r.Context(), tenantID, r.PathValue("id"), body.Users, actorID); err != nil {
		writeErr(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (h *Handler) upsertCutOffRule(w http.ResponseWriter, r *http.Request) {
	tenantID, actorID, ok := extractContext(w, r)
	if !ok {
		return
	}
	var body struct {
		ID           string `json:"id"`
		ActiveStatus string `json:"activeStatus"`
		DayType      string `json:"dayType"`
		SpecificDate string `json:"specificDate"`
		ActiveTime   string `json:"activeTime"`
		DeactiveTime string `json:"deactiveTime"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeProblem(w, http.StatusBadRequest, "INVALID_JSON", "invalid request body")
		return
	}
	rule, err := h.svc.UpsertCutOffRule(r.Context(), domain.CutOffRule{
		TenantID:          tenantID,
		ID:                body.ID,
		AllocationGroupID: r.PathValue("id"),
		ActiveStatus:      domain.AllocationStatus(body.ActiveStatus),
		DayType:           domain.CutOffDayType(body.DayType),
		SpecificDate:      body.SpecificDate,
		ActiveTime:        body.ActiveTime,
		DeactiveTime:      body.DeactiveTime,
	}, actorID)
	if err != nil {
		writeErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, rule)
}

func (h *Handler) deleteCutOffRule(w http.ResponseWriter, r *http.Request) {
	tenantID, _, ok := extractContext(w, r)
	if !ok {
		return
	}
	if err := h.svc.DeleteCutOffRule(r.Context(), tenantID, r.PathValue("id"), r.PathValue("ruleID")); err != nil {
		writeErr(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (h *Handler) replaceRoles(w http.ResponseWriter, r *http.Request) {
	tenantID, actorID, ok := extractContext(w, r)
	if !ok {
		return
	}
	var body struct {
		Roles []domain.AllocationGroupRole `json:"roles"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeProblem(w, http.StatusBadRequest, "INVALID_JSON", "invalid request body")
		return
	}
	if err := h.svc.SetGroupRoles(r.Context(), tenantID, r.PathValue("id"), body.Roles, actorID); err != nil {
		writeErr(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (h *Handler) autoAssign(w http.ResponseWriter, r *http.Request) {
	tenantID, actorID, ok := extractContext(w, r)
	if !ok {
		return
	}
	var body struct {
		AllocationGroupID string `json:"allocationGroupId"`
		GroupCode         string `json:"groupCode"`
		ApplicationID     string `json:"applicationId"`
		WorkItemID        string `json:"workItemId"`
		PreAssignee       string `json:"preAssignee"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeProblem(w, http.StatusBadRequest, "INVALID_JSON", "invalid request body")
		return
	}
	res, err := h.svc.AutoAllocate(r.Context(), application.AutoAllocateRequest{
		TenantID:          tenantID,
		AllocationGroupID: body.AllocationGroupID,
		GroupCode:         body.GroupCode,
		ApplicationID:     body.ApplicationID,
		WorkItemID:        body.WorkItemID,
		PreAssignee:       body.PreAssignee,
		ProcessedBy:       actorID,
		CorrelationID:     r.Header.Get("X-Correlation-ID"),
		OccurredAt:        time.Now().UTC(),
	})
	if err != nil {
		writeErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, res)
}

func (h *Handler) manualAssign(w http.ResponseWriter, r *http.Request) {
	tenantID, actorID, ok := extractContext(w, r)
	if !ok {
		return
	}
	var body struct {
		AllocationGroupID string `json:"allocationGroupId"`
		ApplicationID     string `json:"applicationId"`
		WorkItemID        string `json:"workItemId"`
		TargetActorID     string `json:"targetActorId"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeProblem(w, http.StatusBadRequest, "INVALID_JSON", "invalid request body")
		return
	}
	res, err := h.svc.ManualAssign(r.Context(), application.ManualAssignRequest{
		TenantID:          tenantID,
		AllocationGroupID: body.AllocationGroupID,
		ApplicationID:     body.ApplicationID,
		WorkItemID:        body.WorkItemID,
		TargetActorID:     body.TargetActorID,
		ProcessedBy:       actorID,
		CorrelationID:     r.Header.Get("X-Correlation-ID"),
		OccurredAt:        time.Now().UTC(),
	})
	if err != nil {
		writeErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, res)
}

func (h *Handler) listHistory(w http.ResponseWriter, r *http.Request) {
	tenantID, _, ok := extractContext(w, r)
	if !ok {
		return
	}
	limit, _ := strconv.Atoi(r.URL.Query().Get("limit"))
	entries, err := h.svc.ListHistory(r.Context(), tenantID, r.URL.Query().Get("allocationGroupId"), r.URL.Query().Get("applicationId"), limit)
	if err != nil {
		writeErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"items": entries})
}

func extractContext(w http.ResponseWriter, r *http.Request) (tenantID, actorID string, ok bool) {
	tenantID = strings.TrimSpace(r.Header.Get("X-BPMP-Tenant-ID"))
	actorID = strings.TrimSpace(r.Header.Get("X-BPMP-Actor-ID"))
	if tenantID == "" || actorID == "" {
		writeProblem(w, http.StatusUnauthorized, "UNAUTHORIZED", "missing trusted tenant or actor context")
		return "", "", false
	}
	return tenantID, actorID, true
}

func resolveExpectedVersion(r *http.Request, bodyVersion int64) int64 {
	if ifMatch := strings.Trim(strings.TrimSpace(r.Header.Get("If-Match")), `"`); ifMatch != "" {
		if parsed, err := strconv.ParseInt(ifMatch, 10, 64); err == nil && parsed > 0 {
			return parsed
		}
	}
	return bodyVersion
}

func writeErr(w http.ResponseWriter, err error) {
	switch {
	case errors.Is(err, application.ErrAllocationInvalid):
		writeProblem(w, http.StatusBadRequest, "INVALID_REQUEST", err.Error())
	case errors.Is(err, application.ErrAllocationNotFound):
		writeProblem(w, http.StatusNotFound, "NOT_FOUND", err.Error())
	case errors.Is(err, application.ErrAllocationConflict):
		writeProblem(w, http.StatusConflict, "CONFLICT", err.Error())
	default:
		writeProblem(w, http.StatusInternalServerError, "INTERNAL_ERROR", "allocation operation failed")
	}
}

func writeProblem(w http.ResponseWriter, status int, code, detail string) {
	w.Header().Set("Content-Type", "application/problem+json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(map[string]any{
		"status": status,
		"code":   code,
		"detail": detail,
	})
}

func writeJSON(w http.ResponseWriter, status int, payload any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(payload)
}
