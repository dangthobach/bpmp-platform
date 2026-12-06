package main

import (
	"encoding/json"
	"net/http"
	"strconv"

	"github.com/dangthobach/bpmp-platform/apps/go/case-service/internal/application"
	"github.com/google/uuid"
)

func (h *handler) listOfferings(w http.ResponseWriter, r *http.Request) {
	tenant, _, ok := h.authenticateProof(w, r, "", "case.read")
	if !ok {
		return
	}
	if h.offerings == nil {
		writeProblem(w, http.StatusServiceUnavailable, "offerings_unavailable")
		return
	}
	limit, err := strconv.Atoi(defaultValue(r.URL.Query().Get("limit"), "50"))
	if err != nil {
		writeProblem(w, http.StatusBadRequest, "invalid_limit")
		return
	}
	items, err := h.offerings.List(r.Context(), tenant, r.URL.Query().Get("status"), r.URL.Query().Get("project_id"), limit)
	if err != nil {
		writeServiceError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"offerings": items})
}

func (h *handler) createOffering(w http.ResponseWriter, r *http.Request) {
	tenant, actor, ok := h.authenticateProof(w, r, r.Header.Get("X-Command-ID"), "case.create")
	if !ok {
		return
	}
	if h.offerings == nil {
		writeProblem(w, http.StatusServiceUnavailable, "offerings_unavailable")
		return
	}
	r.Body = http.MaxBytesReader(w, r.Body, 64<<10)
	var body struct {
		ProjectID            string          `json:"project_id"`
		Code                 string          `json:"code"`
		Name                 string          `json:"name"`
		Description          string          `json:"description"`
		CategoryCode         string          `json:"category_code"`
		WorkflowType         string          `json:"workflow_type"`
		WorkflowVersion      string          `json:"workflow_version"`
		IntakeFormKey        string          `json:"intake_form_key"`
		SLAPolicyRef         string          `json:"sla_policy_ref"`
		IntakeMode           string          `json:"intake_mode"`
		MFERemoteName        string          `json:"mfe_remote_name"`
		MFERoutePath         string          `json:"mfe_route_path"`
		ExternalURL          string          `json:"external_url"`
		RequiredCapabilities []string        `json:"required_capabilities"`
		IconKey              string          `json:"icon_key"`
		DisplayOrder         int             `json:"display_order"`
		IntakeConfig         json.RawMessage `json:"intake_config"`
		DocumentRequirements json.RawMessage `json:"document_requirements"`
		NotificationConfig   json.RawMessage `json:"notification_config"`
		MDMMetadata          json.RawMessage `json:"mdm_metadata"`
	}
	decoder := json.NewDecoder(r.Body)
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(&body); err != nil {
		writeProblem(w, http.StatusBadRequest, "invalid_body")
		return
	}
	req := application.CreateOfferingRequest{
		TenantID:     tenant,
		ProjectID:    body.ProjectID,
		ActorID:      actor,
		Code:         body.Code,
		Name:         body.Name,
		Description:  body.Description,
		CategoryCode: body.CategoryCode,
	}
	if body.WorkflowType != "" || body.WorkflowVersion != "" {
		req.InitialDraft = &application.CreateOfferingVersionRequest{
			WorkflowType:         body.WorkflowType,
			WorkflowVersion:      body.WorkflowVersion,
			IntakeFormKey:        body.IntakeFormKey,
			SLAPolicyRef:         body.SLAPolicyRef,
			IntakeMode:           body.IntakeMode,
			MFERemoteName:        body.MFERemoteName,
			MFERoutePath:         body.MFERoutePath,
			ExternalURL:          body.ExternalURL,
			RequiredCapabilities: body.RequiredCapabilities,
			IconKey:              body.IconKey,
			DisplayOrder:         body.DisplayOrder,
			IntakeConfig:         body.IntakeConfig,
			DocumentRequirements: body.DocumentRequirements,
			NotificationConfig:   body.NotificationConfig,
			MDMMetadata:          body.MDMMetadata,
		}
	}
	detail, err := h.offerings.Create(r.Context(), req)
	if err != nil {
		writeServiceError(w, err)
		return
	}
	writeJSON(w, http.StatusCreated, detail)
}

func (h *handler) getOffering(w http.ResponseWriter, r *http.Request) {
	tenant, _, ok := h.authenticateProof(w, r, "", "case.read")
	if !ok {
		return
	}
	if h.offerings == nil {
		writeProblem(w, http.StatusServiceUnavailable, "offerings_unavailable")
		return
	}
	id, err := uuid.Parse(r.PathValue("offeringID"))
	if err != nil {
		writeProblem(w, http.StatusBadRequest, "invalid_offering_id")
		return
	}
	detail, err := h.offerings.GetDetail(r.Context(), tenant, id)
	if err != nil {
		writeServiceError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, detail)
}

func (h *handler) createOfferingVersion(w http.ResponseWriter, r *http.Request) {
	tenant, actor, ok := h.authenticateProof(w, r, r.Header.Get("X-Command-ID"), "case.create")
	if !ok {
		return
	}
	if h.offerings == nil {
		writeProblem(w, http.StatusServiceUnavailable, "offerings_unavailable")
		return
	}
	offeringID, err := uuid.Parse(r.PathValue("offeringID"))
	if err != nil {
		writeProblem(w, http.StatusBadRequest, "invalid_offering_id")
		return
	}
	r.Body = http.MaxBytesReader(w, r.Body, 64<<10)
	var body struct {
		WorkflowType         string          `json:"workflow_type"`
		WorkflowVersion      string          `json:"workflow_version"`
		IntakeFormKey        string          `json:"intake_form_key"`
		SLAPolicyRef         string          `json:"sla_policy_ref"`
		IntakeMode           string          `json:"intake_mode"`
		MFERemoteName        string          `json:"mfe_remote_name"`
		MFERoutePath         string          `json:"mfe_route_path"`
		ExternalURL          string          `json:"external_url"`
		RequiredCapabilities []string        `json:"required_capabilities"`
		IconKey              string          `json:"icon_key"`
		DisplayOrder         int             `json:"display_order"`
		IntakeConfig         json.RawMessage `json:"intake_config"`
		DocumentRequirements json.RawMessage `json:"document_requirements"`
		NotificationConfig   json.RawMessage `json:"notification_config"`
		MDMMetadata          json.RawMessage `json:"mdm_metadata"`
	}
	decoder := json.NewDecoder(r.Body)
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(&body); err != nil {
		writeProblem(w, http.StatusBadRequest, "invalid_body")
		return
	}
	version, err := h.offerings.CreateVersion(r.Context(), application.CreateOfferingVersionRequest{
		TenantID:             tenant,
		OfferingID:           offeringID,
		ActorID:              actor,
		WorkflowType:         body.WorkflowType,
		WorkflowVersion:      body.WorkflowVersion,
		IntakeFormKey:        body.IntakeFormKey,
		SLAPolicyRef:         body.SLAPolicyRef,
		IntakeMode:           body.IntakeMode,
		MFERemoteName:        body.MFERemoteName,
		MFERoutePath:         body.MFERoutePath,
		ExternalURL:          body.ExternalURL,
		RequiredCapabilities: body.RequiredCapabilities,
		IconKey:              body.IconKey,
		DisplayOrder:         body.DisplayOrder,
		IntakeConfig:         body.IntakeConfig,
		DocumentRequirements: body.DocumentRequirements,
		NotificationConfig:   body.NotificationConfig,
		MDMMetadata:          body.MDMMetadata,
	})
	if err != nil {
		writeServiceError(w, err)
		return
	}
	writeJSON(w, http.StatusCreated, version)
}

func (h *handler) publishOfferingVersion(w http.ResponseWriter, r *http.Request) {
	tenant, actor, ok := h.authenticateProof(w, r, r.Header.Get("X-Command-ID"), "case.create")
	if !ok {
		return
	}
	if h.offerings == nil {
		writeProblem(w, http.StatusServiceUnavailable, "offerings_unavailable")
		return
	}
	offeringID, err := uuid.Parse(r.PathValue("offeringID"))
	if err != nil {
		writeProblem(w, http.StatusBadRequest, "invalid_offering_id")
		return
	}
	versionID, err := uuid.Parse(r.PathValue("versionID"))
	if err != nil {
		writeProblem(w, http.StatusBadRequest, "invalid_version_id")
		return
	}
	version, err := h.offerings.PublishVersion(r.Context(), tenant, offeringID, versionID, actor)
	if err != nil {
		writeServiceError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, version)
}

func (h *handler) retireOfferingVersion(w http.ResponseWriter, r *http.Request) {
	tenant, actor, ok := h.authenticateProof(w, r, r.Header.Get("X-Command-ID"), "case.create")
	if !ok {
		return
	}
	if h.offerings == nil {
		writeProblem(w, http.StatusServiceUnavailable, "offerings_unavailable")
		return
	}
	offeringID, err := uuid.Parse(r.PathValue("offeringID"))
	if err != nil {
		writeProblem(w, http.StatusBadRequest, "invalid_offering_id")
		return
	}
	versionID, err := uuid.Parse(r.PathValue("versionID"))
	if err != nil {
		writeProblem(w, http.StatusBadRequest, "invalid_version_id")
		return
	}
	version, err := h.offerings.RetireVersion(r.Context(), tenant, offeringID, versionID, actor)
	if err != nil {
		writeServiceError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, version)
}
