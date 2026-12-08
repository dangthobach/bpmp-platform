package httpapi

import (
	"encoding/json"
	"errors"
	"net/http"
	"strings"

	"github.com/dangthobach/bpmp-platform/apps/go/master-data-service/internal/governance"
)

func (h *Handler) handleGovernance(w http.ResponseWriter, r *http.Request) {
	actor := actorFromRequest(r)
	if actor.TenantID == "" || actor.ActorID == "" {
		writeProblem(w, http.StatusUnauthorized, "unauthorized", "missing trusted tenant or actor context")
		return
	}
	path := r.URL.Path
	if !hasMDMGovernanceCapability(r.Method, path, actor.Capabilities) {
		writeProblem(w, http.StatusForbidden, "forbidden", "missing required mdm governance capability")
		return
	}
	switch {
	case r.Method == http.MethodPost && strings.HasPrefix(path, "/v1/mdm/datasets/") && strings.HasSuffix(path, "/change-requests"):
		code := strings.TrimSuffix(strings.TrimPrefix(path, "/v1/mdm/datasets/"), "/change-requests")
		var body struct {
			Action  string           `json:"action"`
			Note    string           `json:"note"`
			Records []map[string]any `json:"records"`
		}
		if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 1<<20)).Decode(&body); err != nil {
			writeProblem(w, http.StatusBadRequest, "invalid_request", err.Error())
			return
		}
		cr, err := h.gov.CreateChangeRequest(actor.TenantID, code, body.Action, actor.ActorID, body.Note, body.Records)
		if err != nil {
			writeGovError(w, err)
			return
		}
		writeJSON(w, http.StatusCreated, cr)
		return

	case r.Method == http.MethodPost && strings.HasPrefix(path, "/v1/mdm/change-requests/") && strings.HasSuffix(path, "/submit"):
		crID := strings.TrimSuffix(strings.TrimPrefix(path, "/v1/mdm/change-requests/"), "/submit")
		cr, err := h.gov.SubmitChangeRequest(actor.TenantID, crID, actor.ActorID)
		if err != nil {
			writeGovError(w, err)
			return
		}
		writeJSON(w, http.StatusOK, cr)
		return

	case r.Method == http.MethodPost && strings.HasPrefix(path, "/v1/mdm/change-requests/") &&
		(strings.HasSuffix(path, "/approve") || strings.HasSuffix(path, "/reject")):
		decision := "APPROVE"
		crID := strings.TrimPrefix(path, "/v1/mdm/change-requests/")
		if strings.HasSuffix(crID, "/reject") {
			decision = "REJECT"
			crID = strings.TrimSuffix(crID, "/reject")
		} else {
			crID = strings.TrimSuffix(crID, "/approve")
		}
		var body struct {
			Note string `json:"note"`
		}
		_ = json.NewDecoder(http.MaxBytesReader(w, r.Body, 1<<20)).Decode(&body)
		cr, err := h.gov.DecideChangeRequest(actor.TenantID, crID, actor.ActorID, decision, body.Note)
		if err != nil {
			writeGovError(w, err)
			return
		}
		writeJSON(w, http.StatusOK, cr)
		return

	case r.Method == http.MethodPost && strings.HasPrefix(path, "/v1/mdm/datasets/") && strings.HasSuffix(path, "/search"):
		code := strings.TrimSuffix(strings.TrimPrefix(path, "/v1/mdm/datasets/"), "/search")
		var body struct {
			Conditions []governance.SearchCondition `json:"conditions"`
		}
		if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 1<<20)).Decode(&body); err != nil {
			writeProblem(w, http.StatusBadRequest, "invalid_request", err.Error())
			return
		}
		writeJSON(w, http.StatusOK, map[string]any{"items": h.gov.AdvancedSearch(actor.TenantID, code, body.Conditions)})
		return

	case r.Method == http.MethodGet && strings.HasPrefix(path, "/v1/mdm/datasets/") && strings.HasSuffix(path, "/export"):
		code := strings.TrimSuffix(strings.TrimPrefix(path, "/v1/mdm/datasets/"), "/export")
		csvBytes, err := h.gov.ExportCSV(actor.TenantID, code, nil)
		if err != nil {
			writeGovError(w, err)
			return
		}
		w.Header().Set("Content-Type", "text/csv; charset=utf-8")
		w.Header().Set("Content-Disposition", `attachment; filename="`+code+`.csv"`)
		w.WriteHeader(http.StatusOK)
		_, _ = w.Write(csvBytes)
		return

	case r.Method == http.MethodGet && path == "/v1/mdm/audit":
		writeJSON(w, http.StatusOK, map[string]any{"items": h.gov.ListAudit(actor.TenantID, r.URL.Query().Get("datasetCode"))})
		return
	}
	writeProblem(w, http.StatusNotFound, "not_found", "mdm route not found")
}

func hasMDMGovernanceCapability(method, path string, caps []string) bool {
	has := func(allowed ...string) bool {
		for _, want := range allowed {
			for _, got := range caps {
				if got == want {
					return true
				}
			}
		}
		return false
	}
	switch {
	case method == http.MethodPost && strings.HasPrefix(path, "/v1/mdm/change-requests/") &&
		(strings.HasSuffix(path, "/approve") || strings.HasSuffix(path, "/reject")):
		return has("mdm.approve", "mdm.publish")
	case method == http.MethodPost && strings.HasPrefix(path, "/v1/mdm/datasets/") && strings.HasSuffix(path, "/search"):
		return has("mdm.read", "mdm.write", "mdm.publish")
	case method == http.MethodGet:
		return has("mdm.read", "mdm.write", "mdm.publish")
	default:
		return has("mdm.write", "mdm.publish")
	}
}

func writeGovError(w http.ResponseWriter, err error) {
	switch {
	case errors.Is(err, governance.ErrInvalidRequest):
		writeProblem(w, http.StatusBadRequest, "invalid_request", err.Error())
	case errors.Is(err, governance.ErrSelfApproval):
		writeProblem(w, http.StatusForbidden, "self_approval_forbidden", err.Error())
	case errors.Is(err, governance.ErrNotFound):
		writeProblem(w, http.StatusNotFound, "not_found", err.Error())
	case errors.Is(err, governance.ErrInvalidTransition):
		writeProblem(w, http.StatusConflict, "invalid_transition", err.Error())
	default:
		writeProblem(w, http.StatusInternalServerError, "internal_error", "mdm governance error")
	}
}
