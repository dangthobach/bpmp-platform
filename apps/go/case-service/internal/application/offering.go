package application

import (
	"context"
	"encoding/json"
	"net/url"
	"regexp"
	"strings"
	"time"

	"github.com/google/uuid"
)

var validRemoteNamePattern = regexp.MustCompile(`^[a-z0-9][a-z0-9-]{0,63}$`)

const (
	IntakeModeBuiltinForm  = "BUILTIN_FORM"
	IntakeModeFederatedMFE = "FEDERATED_MFE"
	IntakeModeExternalURL  = "EXTERNAL_URL"
)

type ServiceOffering struct {
	TenantID        uuid.UUID               `json:"tenant_id"`
	ProjectID       string                  `json:"project_id,omitempty"`
	ID              uuid.UUID               `json:"id"`
	Code            string                  `json:"code"`
	Name            string                  `json:"name"`
	Description     string                  `json:"description,omitempty"`
	CategoryCode    string                  `json:"category_code,omitempty"`
	Status          string                  `json:"status"`
	ActiveVersionID *uuid.UUID              `json:"active_version_id,omitempty"`
	ActiveVersion   *ServiceOfferingVersion `json:"active_version,omitempty"`
	Version         int64                   `json:"version"`
	CreatedAt       time.Time               `json:"created_at"`
	UpdatedAt       time.Time               `json:"updated_at"`
}

type ServiceOfferingVersion struct {
	TenantID             uuid.UUID       `json:"tenant_id"`
	ID                   uuid.UUID       `json:"id"`
	OfferingID           uuid.UUID       `json:"offering_id"`
	VersionNumber        int             `json:"version_number"`
	Status               string          `json:"status"`
	WorkflowType         string          `json:"workflow_type"`
	WorkflowVersion      string          `json:"workflow_version"`
	IntakeFormKey        string          `json:"intake_form_key,omitempty"`
	SLAPolicyRef         string          `json:"sla_policy_ref,omitempty"`
	IntakeMode           string          `json:"intake_mode"`
	MFERemoteName        string          `json:"mfe_remote_name,omitempty"`
	MFERoutePath         string          `json:"mfe_route_path,omitempty"`
	ExternalURL          string          `json:"external_url,omitempty"`
	RequiredCapabilities []string        `json:"required_capabilities,omitempty"`
	IconKey              string          `json:"icon_key,omitempty"`
	DisplayOrder         int             `json:"display_order"`
	IntakeConfig         json.RawMessage `json:"intake_config,omitempty"`
	DocumentRequirements json.RawMessage `json:"document_requirements,omitempty"`
	NotificationConfig   json.RawMessage `json:"notification_config,omitempty"`
	MDMMetadata          json.RawMessage `json:"mdm_metadata,omitempty"`
	CreatedAt            time.Time       `json:"created_at"`
	CreatedBy            string          `json:"created_by"`
	PublishedAt          *time.Time      `json:"published_at,omitempty"`
	PublishedBy          string          `json:"published_by,omitempty"`
}

type OfferingDetail struct {
	Offering ServiceOffering          `json:"offering"`
	Versions []ServiceOfferingVersion `json:"versions"`
}

type CreateOfferingRequest struct {
	TenantID     uuid.UUID
	ProjectID    string
	ActorID      string
	Code         string
	Name         string
	Description  string
	CategoryCode string
	InitialDraft *CreateOfferingVersionRequest
}

type CreateOfferingVersionRequest struct {
	TenantID             uuid.UUID
	OfferingID           uuid.UUID
	ActorID              string
	WorkflowType         string
	WorkflowVersion      string
	IntakeFormKey        string
	SLAPolicyRef         string
	IntakeMode           string
	MFERemoteName        string
	MFERoutePath         string
	ExternalURL          string
	RequiredCapabilities []string
	IconKey              string
	DisplayOrder         int
	IntakeConfig         json.RawMessage
	DocumentRequirements json.RawMessage
	NotificationConfig   json.RawMessage
	MDMMetadata          json.RawMessage
}

type OfferingRepository interface {
	CreateOffering(ctx context.Context, offering ServiceOffering, initial *ServiceOfferingVersion, actorID string) (OfferingDetail, error)
	ListOfferings(ctx context.Context, tenantID uuid.UUID, statusFilter, projectID string, limit int) ([]ServiceOffering, error)
	GetOfferingDetail(ctx context.Context, tenantID, offeringID uuid.UUID) (OfferingDetail, error)
	CreateOfferingVersion(ctx context.Context, version ServiceOfferingVersion) (ServiceOfferingVersion, error)
	PublishOfferingVersion(ctx context.Context, tenantID, offeringID, versionID uuid.UUID, actorID string, now time.Time) (ServiceOfferingVersion, error)
	RetireOfferingVersion(ctx context.Context, tenantID, offeringID, versionID uuid.UUID, actorID string, now time.Time) (ServiceOfferingVersion, error)
	GetOfferingVersion(ctx context.Context, tenantID, versionID uuid.UUID) (ServiceOfferingVersion, error)
}

type OfferingService struct {
	repo  OfferingRepository
	now   func() time.Time
	newID func() uuid.UUID
}

func NewOfferingService(repo OfferingRepository, now func() time.Time, newID func() uuid.UUID) (*OfferingService, error) {
	if repo == nil || now == nil || newID == nil {
		return nil, ErrInvalid
	}
	return &OfferingService{repo: repo, now: now, newID: newID}, nil
}

func normalizeJSON(raw json.RawMessage, fallback string) (json.RawMessage, error) {
	trimmed := strings.TrimSpace(string(raw))
	if trimmed == "" {
		return json.RawMessage(fallback), nil
	}
	if !json.Valid([]byte(trimmed)) {
		return nil, ErrInvalid
	}
	return json.RawMessage(trimmed), nil
}

func (s *OfferingService) Create(ctx context.Context, req CreateOfferingRequest) (OfferingDetail, error) {
	req.ActorID = strings.TrimSpace(req.ActorID)
	req.ProjectID = strings.TrimSpace(req.ProjectID)
	req.Code = strings.TrimSpace(req.Code)
	req.Name = strings.TrimSpace(req.Name)
	req.Description = strings.TrimSpace(req.Description)
	req.CategoryCode = strings.TrimSpace(req.CategoryCode)
	if req.TenantID == uuid.Nil || req.ActorID == "" || req.Code == "" || req.Name == "" ||
		len(req.Code) > 128 || len(req.Name) > 256 || len(req.CategoryCode) > 128 {
		return OfferingDetail{}, ErrInvalid
	}
	now := s.now().UTC()
	offeringID := s.newID()
	offering := ServiceOffering{
		TenantID:     req.TenantID,
		ProjectID:    req.ProjectID,
		ID:           offeringID,
		Code:         req.Code,
		Name:         req.Name,
		Description:  req.Description,
		CategoryCode: req.CategoryCode,
		Status:       "DRAFT",
		Version:      1,
		CreatedAt:    now,
		UpdatedAt:    now,
	}
	var initial *ServiceOfferingVersion
	if req.InitialDraft != nil {
		ver, err := s.buildVersion(CreateOfferingVersionRequest{
			TenantID:             req.TenantID,
			OfferingID:           offeringID,
			ActorID:              req.ActorID,
			WorkflowType:         req.InitialDraft.WorkflowType,
			WorkflowVersion:      req.InitialDraft.WorkflowVersion,
			IntakeFormKey:        req.InitialDraft.IntakeFormKey,
			SLAPolicyRef:         req.InitialDraft.SLAPolicyRef,
			IntakeMode:           req.InitialDraft.IntakeMode,
			MFERemoteName:        req.InitialDraft.MFERemoteName,
			MFERoutePath:         req.InitialDraft.MFERoutePath,
			ExternalURL:          req.InitialDraft.ExternalURL,
			RequiredCapabilities: req.InitialDraft.RequiredCapabilities,
			IconKey:              req.InitialDraft.IconKey,
			DisplayOrder:         req.InitialDraft.DisplayOrder,
			IntakeConfig:         req.InitialDraft.IntakeConfig,
			DocumentRequirements: req.InitialDraft.DocumentRequirements,
			NotificationConfig:   req.InitialDraft.NotificationConfig,
			MDMMetadata:          req.InitialDraft.MDMMetadata,
		}, now)
		if err != nil {
			return OfferingDetail{}, err
		}
		initial = &ver
	}
	return s.repo.CreateOffering(ctx, offering, initial, req.ActorID)
}

func (s *OfferingService) List(ctx context.Context, tenantID uuid.UUID, statusFilter, projectID string, limit int) ([]ServiceOffering, error) {
	if tenantID == uuid.Nil {
		return nil, ErrInvalid
	}
	if limit <= 0 || limit > 100 {
		limit = 50
	}
	statusFilter = strings.ToUpper(strings.TrimSpace(statusFilter))
	if statusFilter != "" && statusFilter != "DRAFT" && statusFilter != "ACTIVE" && statusFilter != "ARCHIVED" {
		return nil, ErrInvalid
	}
	return s.repo.ListOfferings(ctx, tenantID, statusFilter, strings.TrimSpace(projectID), limit)
}

func (s *OfferingService) GetDetail(ctx context.Context, tenantID, offeringID uuid.UUID) (OfferingDetail, error) {
	if tenantID == uuid.Nil || offeringID == uuid.Nil {
		return OfferingDetail{}, ErrInvalid
	}
	return s.repo.GetOfferingDetail(ctx, tenantID, offeringID)
}

func (s *OfferingService) CreateVersion(ctx context.Context, req CreateOfferingVersionRequest) (ServiceOfferingVersion, error) {
	ver, err := s.buildVersion(req, s.now().UTC())
	if err != nil {
		return ServiceOfferingVersion{}, err
	}
	return s.repo.CreateOfferingVersion(ctx, ver)
}

func (s *OfferingService) PublishVersion(ctx context.Context, tenantID, offeringID, versionID uuid.UUID, actorID string) (ServiceOfferingVersion, error) {
	actorID = strings.TrimSpace(actorID)
	if tenantID == uuid.Nil || offeringID == uuid.Nil || versionID == uuid.Nil || actorID == "" {
		return ServiceOfferingVersion{}, ErrInvalid
	}
	return s.repo.PublishOfferingVersion(ctx, tenantID, offeringID, versionID, actorID, s.now().UTC())
}

func (s *OfferingService) RetireVersion(ctx context.Context, tenantID, offeringID, versionID uuid.UUID, actorID string) (ServiceOfferingVersion, error) {
	actorID = strings.TrimSpace(actorID)
	if tenantID == uuid.Nil || offeringID == uuid.Nil || versionID == uuid.Nil || actorID == "" {
		return ServiceOfferingVersion{}, ErrInvalid
	}
	return s.repo.RetireOfferingVersion(ctx, tenantID, offeringID, versionID, actorID, s.now().UTC())
}

func (s *OfferingService) buildVersion(req CreateOfferingVersionRequest, now time.Time) (ServiceOfferingVersion, error) {
	req.ActorID = strings.TrimSpace(req.ActorID)
	req.WorkflowType = strings.TrimSpace(req.WorkflowType)
	req.WorkflowVersion = strings.TrimSpace(req.WorkflowVersion)
	req.IntakeFormKey = strings.TrimSpace(req.IntakeFormKey)
	req.SLAPolicyRef = strings.TrimSpace(req.SLAPolicyRef)
	req.IntakeMode = strings.ToUpper(strings.TrimSpace(req.IntakeMode))
	if req.IntakeMode == "" {
		req.IntakeMode = IntakeModeBuiltinForm
	}
	req.MFERemoteName = strings.TrimSpace(req.MFERemoteName)
	req.MFERoutePath = strings.TrimSpace(req.MFERoutePath)
	req.ExternalURL = strings.TrimSpace(req.ExternalURL)
	req.IconKey = strings.TrimSpace(req.IconKey)
	if req.IconKey == "" {
		req.IconKey = "case"
	}
	if req.DisplayOrder <= 0 {
		req.DisplayOrder = 100
	}
	switch req.IntakeMode {
	case IntakeModeBuiltinForm:
	case IntakeModeFederatedMFE:
		if !validRemoteNamePattern.MatchString(req.MFERemoteName) {
			return ServiceOfferingVersion{}, ErrInvalid
		}
		if !strings.HasPrefix(req.MFERoutePath, "/") || strings.HasPrefix(req.MFERoutePath, "//") ||
			strings.Contains(req.MFERoutePath, "..") || strings.Contains(req.MFERoutePath, "://") ||
			len(req.MFERoutePath) > 256 {
			return ServiceOfferingVersion{}, ErrInvalid
		}
	case IntakeModeExternalURL:
		parsed, parseErr := url.Parse(req.ExternalURL)
		if parseErr != nil || strings.ToLower(parsed.Scheme) != "https" || parsed.Host == "" || len(req.ExternalURL) > 512 {
			return ServiceOfferingVersion{}, ErrInvalid
		}
	default:
		return ServiceOfferingVersion{}, ErrInvalid
	}
	cleanedCaps := make([]string, 0, len(req.RequiredCapabilities))
	for _, capVal := range req.RequiredCapabilities {
		if trimmed := strings.TrimSpace(capVal); trimmed != "" {
			cleanedCaps = append(cleanedCaps, trimmed)
		}
	}
	if req.TenantID == uuid.Nil || req.OfferingID == uuid.Nil || req.ActorID == "" ||
		req.WorkflowType == "" || req.WorkflowVersion == "" ||
		len(req.WorkflowType) > 128 || len(req.WorkflowVersion) > 128 ||
		len(req.IntakeFormKey) > 128 || len(req.SLAPolicyRef) > 128 {
		return ServiceOfferingVersion{}, ErrInvalid
	}
	intakeCfg, err := normalizeJSON(req.IntakeConfig, "{}")
	if err != nil {
		return ServiceOfferingVersion{}, err
	}
	docs, err := normalizeJSON(req.DocumentRequirements, "[]")
	if err != nil {
		return ServiceOfferingVersion{}, err
	}
	notif, err := normalizeJSON(req.NotificationConfig, "{}")
	if err != nil {
		return ServiceOfferingVersion{}, err
	}
	mdm, err := normalizeJSON(req.MDMMetadata, "{}")
	if err != nil {
		return ServiceOfferingVersion{}, err
	}
	return ServiceOfferingVersion{
		TenantID:             req.TenantID,
		ID:                   s.newID(),
		OfferingID:           req.OfferingID,
		Status:               "DRAFT",
		WorkflowType:         req.WorkflowType,
		WorkflowVersion:      req.WorkflowVersion,
		IntakeFormKey:        req.IntakeFormKey,
		SLAPolicyRef:         req.SLAPolicyRef,
		IntakeMode:           req.IntakeMode,
		MFERemoteName:        req.MFERemoteName,
		MFERoutePath:         req.MFERoutePath,
		ExternalURL:          req.ExternalURL,
		RequiredCapabilities: cleanedCaps,
		IconKey:              req.IconKey,
		DisplayOrder:         req.DisplayOrder,
		IntakeConfig:         intakeCfg,
		DocumentRequirements: docs,
		NotificationConfig:   notif,
		MDMMetadata:          mdm,
		CreatedAt:            now,
		CreatedBy:            req.ActorID,
	}, nil
}
