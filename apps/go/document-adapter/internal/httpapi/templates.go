package httpapi

import (
	"encoding/base64"
	"errors"
	"net/http"
	"strconv"
	"strings"

	"github.com/dangthobach/bpmp-platform/apps/go/document-adapter/internal/template"
)

func (h *Handler) handleTemplates(w http.ResponseWriter, r *http.Request) {
	if h.templates == nil {
		writeProblem(w, http.StatusNotImplemented, "not_enabled", "document template module is not configured")
		return
	}
	actor := actorFromRequest(r)
	if actor.TenantID == "" || actor.ActorID == "" {
		writeProblem(w, http.StatusUnauthorized, "unauthorized", "missing trusted tenant or actor context")
		return
	}
	requiredCap := "document.write"
	if r.Method == http.MethodGet {
		requiredCap = "document.read"
	}
	if !hasTemplateCapability(actor.Capabilities, requiredCap, "document.write") && !(r.Method != http.MethodGet && hasTemplateCapability(actor.Capabilities, "document.write")) {
		writeProblem(w, http.StatusForbidden, "forbidden", "missing required capability: "+requiredCap)
		return
	}
	if r.Method != http.MethodGet && !hasTemplateCapability(actor.Capabilities, "document.write") {
		writeProblem(w, http.StatusForbidden, "forbidden", "missing required capability: document.write")
		return
	}
	path := r.URL.Path

	switch {
	case r.Method == http.MethodGet && path == "/v1/documents/analytics":
		writeJSON(w, http.StatusOK, map[string]any{"items": h.templates.GetUsageAnalytics(r.Context(), actor.TenantID)})
		return

	case r.Method == http.MethodPost && path == "/v1/document-templates/validate":
		var body struct {
			TemplateType  template.TemplateType `json:"templateType"`
			ContentBase64 string                `json:"contentBase64"`
		}
		if err := decodeJSON(w, r, &body); err != nil {
			writeProblem(w, http.StatusBadRequest, "invalid_request", err.Error())
			return
		}
		raw, err := base64.StdEncoding.DecodeString(body.ContentBase64)
		if err != nil {
			writeProblem(w, http.StatusBadRequest, "invalid_request", "invalid base64 content")
			return
		}
		writeJSON(w, http.StatusOK, template.ValidateAndExtract(body.TemplateType, raw))
		return

	case r.Method == http.MethodGet && path == "/v1/document-templates":
		writeJSON(w, http.StatusOK, map[string]any{"items": h.templates.ListTemplates(r.Context(), actor.TenantID)})
		return

	case r.Method == http.MethodPost && path == "/v1/document-templates":
		var body struct {
			Code          string                `json:"code"`
			Name          string                `json:"name"`
			TemplateType  template.TemplateType `json:"templateType"`
			Category      string                `json:"category"`
			Description   string                `json:"description"`
			FileName      string                `json:"fileName"`
			ChangeNote    string                `json:"changeNote"`
			ContentBase64 string                `json:"contentBase64"`
		}
		if err := decodeJSON(w, r, &body); err != nil {
			writeProblem(w, http.StatusBadRequest, "invalid_request", err.Error())
			return
		}
		raw, err := base64.StdEncoding.DecodeString(body.ContentBase64)
		if err != nil {
			writeProblem(w, http.StatusBadRequest, "invalid_request", "invalid base64 content")
			return
		}
		tpl, ver, err := h.templates.UploadTemplate(r.Context(), template.UploadTemplateRequest{
			TenantID: actor.TenantID, ActorID: actor.ActorID,
			Code: body.Code, Name: body.Name, TemplateType: body.TemplateType,
			Category: body.Category, Description: body.Description,
			FileName: body.FileName, ChangeNote: body.ChangeNote, Content: raw,
		})
		if err != nil {
			writeTemplateError(w, err)
			return
		}
		writeJSON(w, http.StatusCreated, map[string]any{"template": tpl, "version": ver})
		return

	case r.Method == http.MethodPost && strings.HasPrefix(path, "/v1/document-templates/versions/") &&
		(strings.HasSuffix(path, "/publish") || strings.HasSuffix(path, "/rollback")):
		action := "PUBLISH"
		verID := strings.TrimPrefix(path, "/v1/document-templates/versions/")
		if strings.HasSuffix(verID, "/rollback") {
			action = "ROLLBACK"
			verID = strings.TrimSuffix(verID, "/rollback")
		} else {
			verID = strings.TrimSuffix(verID, "/publish")
		}
		var body struct {
			Reason string `json:"reason"`
		}
		_ = decodeJSON(w, r, &body)
		rel, err := h.templates.PublishOrRollback(r.Context(), actor.TenantID, verID, action, actor.ActorID, body.Reason)
		if err != nil {
			writeTemplateError(w, err)
			return
		}
		writeJSON(w, http.StatusOK, rel)
		return

	case strings.HasPrefix(path, "/v1/document-templates/"):
		rest := strings.TrimPrefix(path, "/v1/document-templates/")
		parts := strings.Split(rest, "/")
		code := parts[0]
		switch {
		case len(parts) == 1 && r.Method == http.MethodGet:
			tpl, vers, err := h.templates.GetTemplate(r.Context(), actor.TenantID, code)
			if err != nil {
				writeTemplateError(w, err)
				return
			}
			writeJSON(w, http.StatusOK, map[string]any{"template": tpl, "versions": vers})
			return
		case len(parts) == 2 && parts[1] == "generate" && r.Method == http.MethodPost:
			var body struct {
				Data map[string]any `json:"data"`
			}
			if err := decodeJSON(w, r, &body); err != nil {
				writeProblem(w, http.StatusBadRequest, "invalid_request", err.Error())
				return
			}
			res, err := h.templates.Generate(r.Context(), actor.TenantID, code, r.Header.Get("X-Application"), body.Data)
			if err != nil {
				writeTemplateError(w, err)
				return
			}
			w.Header().Set("Content-Type", res.ContentType)
			w.Header().Set("Content-Disposition", `attachment; filename="`+res.FileName+`"`)
			w.Header().Set("X-Template-Version", strconv.Itoa(res.TemplateVersion))
			w.Header().Set("X-Engine-Version", res.EngineVersion)
			w.Header().Set("X-Generation-Time-Ms", strconv.FormatInt(res.GenerationTimeMs, 10))
			w.WriteHeader(http.StatusOK)
			_, _ = w.Write(res.Content)
			return
		case len(parts) == 3 && parts[1] == "versions" && parts[2] == "compare" && r.Method == http.MethodPost:
			var body struct {
				FromVersion int `json:"fromVersion"`
				ToVersion   int `json:"toVersion"`
			}
			if err := decodeJSON(w, r, &body); err != nil {
				writeProblem(w, http.StatusBadRequest, "invalid_request", err.Error())
				return
			}
			diff, err := h.templates.CompareVersions(r.Context(), actor.TenantID, code, body.FromVersion, body.ToVersion)
			if err != nil {
				writeTemplateError(w, err)
				return
			}
			writeJSON(w, http.StatusOK, diff)
			return
		}
	}
	writeProblem(w, http.StatusNotFound, "not_found", "template route not found")
}

func hasTemplateCapability(caps []string, allowed ...string) bool {
	for _, want := range allowed {
		for _, got := range caps {
			if got == want {
				return true
			}
		}
	}
	return false
}

func writeTemplateError(w http.ResponseWriter, err error) {
	switch {
	case errors.Is(err, template.ErrInvalidTemplate):
		writeProblem(w, http.StatusBadRequest, "invalid_template", err.Error())
	case errors.Is(err, template.ErrNotFound):
		writeProblem(w, http.StatusNotFound, "not_found", err.Error())
	case errors.Is(err, template.ErrConflict):
		writeProblem(w, http.StatusConflict, "conflict", err.Error())
	default:
		writeProblem(w, http.StatusInternalServerError, "internal_error", "template operation failed")
	}
}
