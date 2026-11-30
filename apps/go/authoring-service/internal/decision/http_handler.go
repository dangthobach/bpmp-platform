package decision

import (
	"encoding/json"
	"errors"
	"net/http"
	"strings"
)

type HTTPHandler struct {
	rt *RuntimeService
}

func NewHTTPHandler(rt *RuntimeService) *HTTPHandler {
	return &HTTPHandler{rt: rt}
}

func (h *HTTPHandler) Routes() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("POST /v1/decisions/{key}/publish", h.handlePublish)
	mux.HandleFunc("POST /v1/decisions/{key}/rollback", h.handleRollback)
	mux.HandleFunc("POST /v1/decisions/{key}/evaluate", h.handleEvaluate)
	mux.HandleFunc("GET /v1/decisions/{key}/audit", h.handleAudit)
	mux.HandleFunc("PUT /v1/decisions/chains/{chainKey}", h.handleRegisterChain)
	mux.HandleFunc("POST /v1/decisions/chains/{chainKey}/evaluate", h.handleEvaluateChain)
	return mux
}

func (h *HTTPHandler) handlePublish(w http.ResponseWriter, r *http.Request) {
	tenantID, actorID, ok := extractActor(w, r)
	if !ok {
		return
	}
	var body struct {
		VersionNum int64  `json:"versionNum"`
		DmnXML     string `json:"dmnXml"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeErr(w, http.StatusBadRequest, "INVALID_JSON", "invalid request body")
		return
	}
	if body.VersionNum <= 0 {
		body.VersionNum = 1
	}
	pub, err := h.rt.Publish(r.Context(), tenantID, r.PathValue("key"), body.VersionNum, body.DmnXML, actorID)
	if err != nil {
		writeDecisionErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"modelKey":    pub.ModelKey,
		"versionNum":  pub.VersionNum,
		"contentHash": pub.ContentHash,
		"releaseSeq":  pub.ReleaseSeq,
		"publishedAt": pub.PublishedAt,
	})
}

func (h *HTTPHandler) handleRollback(w http.ResponseWriter, r *http.Request) {
	tenantID, actorID, ok := extractActor(w, r)
	if !ok {
		return
	}
	var body struct {
		TargetVersion int64 `json:"targetVersion"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeErr(w, http.StatusBadRequest, "INVALID_JSON", "invalid request body")
		return
	}
	pub, err := h.rt.Rollback(r.Context(), tenantID, r.PathValue("key"), body.TargetVersion, actorID)
	if err != nil {
		writeDecisionErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"modelKey":    pub.ModelKey,
		"versionNum":  pub.VersionNum,
		"contentHash": pub.ContentHash,
		"releaseSeq":  pub.ReleaseSeq,
	})
}

func (h *HTTPHandler) handleEvaluate(w http.ResponseWriter, r *http.Request) {
	tenantID, actorID, ok := extractActor(w, r)
	if !ok {
		return
	}
	var body struct {
		Input map[string]any `json:"input"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeErr(w, http.StatusBadRequest, "INVALID_JSON", "invalid request body")
		return
	}
	ev, err := h.rt.Evaluate(r.Context(), tenantID, r.PathValue("key"), actorID, r.Header.Get("X-Correlation-ID"), body.Input)
	if err != nil {
		writeDecisionErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, ev)
}

func (h *HTTPHandler) handleAudit(w http.ResponseWriter, r *http.Request) {
	tenantID, _, ok := extractActor(w, r)
	if !ok {
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"items": h.rt.ListAudit(tenantID, r.PathValue("key"))})
}

func (h *HTTPHandler) handleRegisterChain(w http.ResponseWriter, r *http.Request) {
	tenantID, _, ok := extractActor(w, r)
	if !ok {
		return
	}
	var body struct {
		Steps []string `json:"steps"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil || len(body.Steps) == 0 {
		writeErr(w, http.StatusBadRequest, "INVALID_REQUEST", "steps array is required")
		return
	}
	h.rt.RegisterChain(tenantID, r.PathValue("chainKey"), body.Steps)
	w.WriteHeader(http.StatusNoContent)
}

func (h *HTTPHandler) handleEvaluateChain(w http.ResponseWriter, r *http.Request) {
	tenantID, actorID, ok := extractActor(w, r)
	if !ok {
		return
	}
	var body struct {
		Input map[string]any `json:"input"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeErr(w, http.StatusBadRequest, "INVALID_JSON", "invalid request body")
		return
	}
	evs, merged, err := h.rt.EvaluateChain(r.Context(), tenantID, r.PathValue("chainKey"), actorID, r.Header.Get("X-Correlation-ID"), body.Input)
	if err != nil {
		writeDecisionErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"evidences": evs, "output": merged})
}

func extractActor(w http.ResponseWriter, r *http.Request) (string, string, bool) {
	tenantID := strings.TrimSpace(r.Header.Get("X-BPMP-Tenant-ID"))
	actorID := strings.TrimSpace(r.Header.Get("X-BPMP-Actor-ID"))
	if tenantID == "" || actorID == "" {
		writeErr(w, http.StatusUnauthorized, "UNAUTHORIZED", "missing trusted tenant or actor context")
		return "", "", false
	}
	return tenantID, actorID, true
}

func writeDecisionErr(w http.ResponseWriter, err error) {
	switch {
	case errors.Is(err, ErrInvalidDMN):
		writeErr(w, http.StatusBadRequest, "INVALID_DMN", err.Error())
	case errors.Is(err, ErrNotFound):
		writeErr(w, http.StatusNotFound, "NOT_FOUND", err.Error())
	case errors.Is(err, ErrUniqueConflict):
		writeErr(w, http.StatusConflict, "UNIQUE_CONFLICT", err.Error())
	default:
		writeErr(w, http.StatusInternalServerError, "INTERNAL_ERROR", "decision evaluation failed")
	}
}

func writeErr(w http.ResponseWriter, status int, code, detail string) {
	w.Header().Set("Content-Type", "application/problem+json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(map[string]any{"status": status, "code": code, "detail": detail})
}

func writeJSON(w http.ResponseWriter, status int, payload any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(payload)
}
