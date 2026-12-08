package httpapi

import (
	"errors"
	"net/http"
	"strconv"
	"strings"

	"github.com/dangthobach/bpmp-platform/apps/go/integration-hub/internal/datatransform"
)

func (h *Handler) handleDataTransform(w http.ResponseWriter, r *http.Request) {
	if h.dt == nil {
		writeProblem(w, http.StatusNotImplemented, "not_enabled", "data transform module is not configured")
		return
	}
	actor := actorFromRequest(r)
	if actor.TenantID == "" || actor.ActorID == "" {
		writeProblem(w, http.StatusUnauthorized, "unauthorized", "missing trusted tenant or actor context")
		return
	}
	if !hasDataTransformCapability(r.URL.Path, actor.Capabilities) {
		writeProblem(w, http.StatusForbidden, "forbidden", "missing required data-transform capability")
		return
	}
	clientID := strings.TrimSpace(r.Header.Get("Client-Id"))
	if clientID == "" {
		clientID = strings.TrimSpace(r.Header.Get("X-Request-Client-ID"))
	}
	if clientID == "" {
		clientID = actor.ActorID
	}

	path := r.URL.Path
	switch {
	case r.Method == http.MethodPost && path == "/v1/data-transform/query":
		var req datatransform.QueryRequest
		if err := decodeJSON(w, r, &req); err != nil {
			writeProblem(w, http.StatusBadRequest, "INVALID_REQUEST_STRUCTURE", err.Error())
			return
		}
		resp, err := h.dt.ExecuteQuery(r.Context(), actor.TenantID, clientID, actor.CorrelationID, req)
		if err != nil {
			writeDTError(w, err, actor.CorrelationID)
			return
		}
		writeJSON(w, http.StatusOK, resp)
		return

	case r.Method == http.MethodPost && strings.HasPrefix(path, "/v1/data-transform/procedures/"):
		alias := strings.TrimPrefix(path, "/v1/data-transform/procedures/")
		var body struct {
			Params map[string]any `json:"params"`
		}
		if r.Body != nil && r.ContentLength != 0 {
			if err := decodeJSON(w, r, &body); err != nil {
				writeProblem(w, http.StatusBadRequest, "INVALID_REQUEST_STRUCTURE", err.Error())
				return
			}
		}
		resp, err := h.dt.ExecuteProcedure(r.Context(), actor.TenantID, clientID, actor.CorrelationID, alias, body.Params)
		if err != nil {
			writeDTError(w, err, actor.CorrelationID)
			return
		}
		writeJSON(w, http.StatusOK, resp)
		return

	case r.Method == http.MethodPost && path == "/v1/admin/data-transform/datasources":
		var ds datatransform.DatasourceConfig
		if err := decodeJSON(w, r, &ds); err != nil {
			writeProblem(w, http.StatusBadRequest, "INVALID_REQUEST_STRUCTURE", err.Error())
			return
		}
		ds.TenantID = actor.TenantID
		if err := h.dt.RegisterDatasource(ds); err != nil {
			writeDTError(w, err, actor.CorrelationID)
			return
		}
		writeJSON(w, http.StatusCreated, ds)
		return

	case r.Method == http.MethodPost && path == "/v1/admin/data-transform/entities":
		var ent datatransform.EntityConfig
		if err := decodeJSON(w, r, &ent); err != nil {
			writeProblem(w, http.StatusBadRequest, "INVALID_REQUEST_STRUCTURE", err.Error())
			return
		}
		ent.TenantID = actor.TenantID
		if err := h.dt.RegisterEntity(ent); err != nil {
			writeDTError(w, err, actor.CorrelationID)
			return
		}
		writeJSON(w, http.StatusCreated, ent)
		return

	case r.Method == http.MethodPost && path == "/v1/admin/data-transform/permissions/entities":
		var p datatransform.EntityPermission
		if err := decodeJSON(w, r, &p); err != nil {
			writeProblem(w, http.StatusBadRequest, "INVALID_REQUEST_STRUCTURE", err.Error())
			return
		}
		p.TenantID = actor.TenantID
		h.dt.GrantEntityPermission(p)
		w.WriteHeader(http.StatusNoContent)
		return

	case r.Method == http.MethodPost && path == "/v1/admin/data-transform/join-rules":
		var jr datatransform.JoinRule
		if err := decodeJSON(w, r, &jr); err != nil {
			writeProblem(w, http.StatusBadRequest, "INVALID_REQUEST_STRUCTURE", err.Error())
			return
		}
		jr.TenantID = actor.TenantID
		h.dt.SetJoinRule(jr)
		w.WriteHeader(http.StatusNoContent)
		return

	case r.Method == http.MethodPost && path == "/v1/admin/data-transform/procedures":
		var sp datatransform.StoredProcedureConfig
		if err := decodeJSON(w, r, &sp); err != nil {
			writeProblem(w, http.StatusBadRequest, "INVALID_REQUEST_STRUCTURE", err.Error())
			return
		}
		sp.TenantID = actor.TenantID
		if err := h.dt.RegisterProcedure(sp); err != nil {
			writeDTError(w, err, actor.CorrelationID)
			return
		}
		writeJSON(w, http.StatusCreated, sp)
		return

	case r.Method == http.MethodPost && path == "/v1/admin/data-transform/permissions/procedures":
		var body struct {
			ClientID       string `json:"clientId"`
			ProcedureAlias string `json:"procedureAlias"`
		}
		if err := decodeJSON(w, r, &body); err != nil {
			writeProblem(w, http.StatusBadRequest, "INVALID_REQUEST_STRUCTURE", err.Error())
			return
		}
		h.dt.GrantProcedurePermission(actor.TenantID, body.ClientID, body.ProcedureAlias)
		w.WriteHeader(http.StatusNoContent)
		return

	case r.Method == http.MethodPost && strings.HasPrefix(path, "/v1/admin/data-transform/cache/invalidate/"):
		entity := strings.TrimPrefix(path, "/v1/admin/data-transform/cache/invalidate/")
		h.dt.InvalidateEntityCache(actor.TenantID, entity)
		w.WriteHeader(http.StatusNoContent)
		return

	case r.Method == http.MethodGet && path == "/v1/admin/data-transform/audit/logs":
		writeJSON(w, http.StatusOK, map[string]any{"items": h.dt.ListAudit(actor.TenantID)})
		return
	}

	writeProblem(w, http.StatusNotFound, "not_found", "data transform route not found")
}

func hasDataTransformCapability(path string, caps []string) bool {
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
	case strings.HasPrefix(path, "/v1/admin/data-transform/"):
		return has("integration.datatransform.admin", "integration.endpoint.write")
	case strings.HasPrefix(path, "/v1/data-transform/procedures/"):
		return has("integration.datatransform.procedure", "integration.datatransform.admin")
	default:
		return has("integration.datatransform.query", "integration.datatransform.admin", "integration.endpoint.read")
	}
}

func writeDTError(w http.ResponseWriter, err error, requestID string) {
	var apiErr *datatransform.APIError
	if errors.As(err, &apiErr) {
		if apiErr.RetryAfter > 0 {
			w.Header().Set("Retry-After", strconv.Itoa(apiErr.RetryAfter))
		}
		details := map[string]any{"retryable": apiErr.Retryable}
		if apiErr.Procedure != "" {
			details["procedure"] = apiErr.Procedure
		}
		if len(apiErr.Errors) > 0 {
			details["errors"] = apiErr.Errors
		}
		writeJSON(w, apiErr.HTTPStatus, map[string]any{
			"code":      apiErr.Code,
			"message":   apiErr.Message,
			"details":   details,
			"requestId": requestID,
		})
		return
	}
	writeProblem(w, http.StatusInternalServerError, "INTERNAL_ERROR", "data transform operation failed")
}
