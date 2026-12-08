package application

import (
	"context"
	"encoding/xml"
	"errors"
	"fmt"
	"regexp"
	"sort"
	"strings"
	"time"

	authv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/authorization/v1"
)

const (
	MaxKeywordProfileItems = 100
	MinKeywordWidthPx      = 40
	MaxKeywordWidthPx      = 800
	DefaultContentMaxLine  = 8
	MaxContentMaxLine      = 50
)

var keywordKeyPattern = regexp.MustCompile(`^[a-zA-Z][a-zA-Z0-9_.-]{0,63}$`)

type AuthoringProject struct {
	ID                  string
	TenantID            string
	ProjectKey          string
	Name                string
	Description         string
	Status              string
	Revision            int64
	ProcessModelCount   uint64
	DecisionModelCount  uint64
	FormCount           uint64
	KeywordProfileCount uint64
	CreatedAt           time.Time
	UpdatedAt           time.Time
}

type KeywordProfileItem struct {
	Keyword    string `json:"keyword"`
	Label      string `json:"label"`
	Format     string `json:"format"`
	WidthPx    uint32 `json:"width_px"`
	Align      string `json:"align"`
	Order      uint32 `json:"order"`
	Visible    bool   `json:"visible"`
	Sortable   bool   `json:"sortable"`
	Searchable bool   `json:"searchable"`
}

type KeywordProfile struct {
	ID             string
	TenantID       string
	ProjectID      string
	ProcessModelID string
	Name           string
	Description    string
	ContentMaxLine uint32
	Items          []KeywordProfileItem
	Revision       int64
	CreatedAt      time.Time
	UpdatedAt      time.Time
}

type KeywordProfileAssignment struct {
	ID          string
	TenantID    string
	ProfileID   string
	ProfileName string
	ScopeType   string
	ScopeID     string
	CreatedAt   time.Time
	UpdatedAt   time.Time
}

type ResolvedKeywordProfile struct {
	Profile          KeywordProfile
	MatchedScopeType string
	MatchedScopeID   string
}

type CreateProjectRequest struct {
	TenantID, CommandID, IdempotencyKey, CorrelationID string
	ActorProof                                         *authv1.ActorProof
	ProjectKey, Name, Description                      string
}

type UpdateProjectRequest struct {
	TenantID, ProjectID, CommandID, IdempotencyKey, CorrelationID string
	ActorProof                                                    *authv1.ActorProof
	ExpectedRevision                                              int64
	Name, Description                                             string
}

type ArchiveProjectRequest struct {
	TenantID, ProjectID, CommandID, IdempotencyKey, CorrelationID string
	ActorProof                                                    *authv1.ActorProof
	ExpectedRevision                                              int64
}

type CreateKeywordProfileRequest struct {
	TenantID, CommandID, IdempotencyKey, CorrelationID string
	ActorProof                                         *authv1.ActorProof
	ProjectID, ProcessModelID, Name, Description       string
	ContentMaxLine                                     uint32
	Items                                              []KeywordProfileItem
}

type UpdateKeywordProfileRequest struct {
	TenantID, ProfileID, CommandID, IdempotencyKey, CorrelationID string
	ActorProof                                                    *authv1.ActorProof
	ExpectedRevision                                              int64
	ProjectID, ProcessModelID, Name, Description                  string
	ContentMaxLine                                                uint32
	Items                                                         []KeywordProfileItem
}

type DeleteKeywordProfileRequest struct {
	TenantID, ProfileID, CommandID, IdempotencyKey, CorrelationID string
	ActorProof                                                    *authv1.ActorProof
}

type CreateKeywordProfileAssignmentRequest struct {
	TenantID, CommandID, IdempotencyKey, CorrelationID string
	ActorProof                                         *authv1.ActorProof
	ProfileID, ScopeType, ScopeID                      string
}

type UpdateKeywordProfileAssignmentRequest struct {
	TenantID, AssignmentID, CommandID, IdempotencyKey, CorrelationID string
	ActorProof                                                       *authv1.ActorProof
	ProfileID, ScopeType, ScopeID                                    string
}

type DeleteKeywordProfileAssignmentRequest struct {
	TenantID, AssignmentID, CommandID, IdempotencyKey, CorrelationID string
	ActorProof                                                       *authv1.ActorProof
}

type ResolveKeywordProfileRequest struct {
	TenantID       string
	ActorProof     *authv1.ActorProof
	ProjectID      string
	ProcessModelID string
	WorkflowType   string
	UserID         string
	GroupIDs       []string
}

type projectProfileRepository interface {
	ListProjects(ctx context.Context, tenantID, search string, includeArchived bool, pageToken string, limit int) ([]AuthoringProject, string, error)
	GetProject(ctx context.Context, tenantID, projectID string) (AuthoringProject, error)
	CreateProject(ctx context.Context, project AuthoringProject, actorID, commandID, idempotencyKey, correlationID string, digest []byte) (AuthoringProject, bool, error)
	UpdateProject(ctx context.Context, tenantID, projectID string, expectedRevision int64, name, description, actorID, commandID, idempotencyKey, correlationID string, digest []byte, now time.Time) (AuthoringProject, bool, error)
	ArchiveProject(ctx context.Context, tenantID, projectID string, expectedRevision int64, actorID, commandID, idempotencyKey, correlationID string, digest []byte, now time.Time) (AuthoringProject, bool, error)

	ListModelsInProject(ctx context.Context, tenantID, projectID, search, pageToken string, limit int) ([]Model, string, error)
	ListDecisionModelsInProject(ctx context.Context, tenantID, projectID, search, pageToken string, limit int) ([]DecisionModel, string, error)
	ListFormsInProject(ctx context.Context, tenantID, projectID, search, pageToken string, limit int) ([]FormDefinition, string, error)

	ListKeywordProfiles(ctx context.Context, tenantID, projectID, processModelID, search, pageToken string, limit int) ([]KeywordProfile, string, error)
	GetKeywordProfile(ctx context.Context, tenantID, profileID string) (KeywordProfile, error)
	CreateKeywordProfile(ctx context.Context, profile KeywordProfile, actorID, commandID, idempotencyKey, correlationID string, digest []byte) (KeywordProfile, bool, error)
	UpdateKeywordProfile(ctx context.Context, profile KeywordProfile, expectedRevision int64, actorID, commandID, idempotencyKey, correlationID string, digest []byte) (KeywordProfile, bool, error)
	DeleteKeywordProfile(ctx context.Context, tenantID, profileID, actorID, commandID, idempotencyKey, correlationID string, digest []byte) (bool, bool, error)

	ListKeywordProfileAssignments(ctx context.Context, tenantID, profileID, scopeType, searchScopeID, pageToken string, limit int) ([]KeywordProfileAssignment, string, error)
	CreateKeywordProfileAssignment(ctx context.Context, assignment KeywordProfileAssignment, actorID, commandID, idempotencyKey, correlationID string, digest []byte) (KeywordProfileAssignment, bool, error)
	UpdateKeywordProfileAssignment(ctx context.Context, assignment KeywordProfileAssignment, actorID, commandID, idempotencyKey, correlationID string, digest []byte) (KeywordProfileAssignment, bool, error)
	DeleteKeywordProfileAssignment(ctx context.Context, tenantID, assignmentID, actorID, commandID, idempotencyKey, correlationID string, digest []byte) (bool, bool, error)
	ResolveKeywordProfile(ctx context.Context, tenantID, projectID, processModelID, workflowType, userID string, groupIDs []string) (ResolvedKeywordProfile, bool, error)
}

func (s *Service) ListModelsInProject(ctx context.Context, tenantID, projectID string, proof *authv1.ActorProof, search, pageToken string, pageSize int) ([]Model, string, error) {
	if strings.TrimSpace(projectID) == "" {
		return s.ListModels(ctx, tenantID, proof, search, pageToken, pageSize)
	}
	repo, ok := s.repository.(projectProfileRepository)
	if !ok {
		return nil, "", ErrUnavailable
	}
	if pageSize == 0 {
		pageSize = 50
	}
	if tenantID == "" || pageSize < 1 || pageSize > 100 || len(search) > 4096 || len(pageToken) > 4096 {
		return nil, "", ErrInvalidArgument
	}
	actor, err := s.actor(ctx, tenantID, "", proof)
	if err != nil {
		return nil, "", err
	}
	if err = s.authorizer.Authorize(ctx, tenantID, actor, "authoring.listProcessModel", "", AuthorizationRequirements{ReadFields: []string{"id", "model_key", "name", "category", "description", "status", "revision", "latest_version_id", "created_at", "updated_at"}}); err != nil {
		return nil, "", ErrForbidden
	}
	return repo.ListModelsInProject(ctx, tenantID, strings.TrimSpace(projectID), search, pageToken, pageSize)
}

func (s *Service) ListDecisionModelsInProject(ctx context.Context, tenantID, projectID string, proof *authv1.ActorProof, search, pageToken string, pageSize int) ([]DecisionModel, string, error) {
	if strings.TrimSpace(projectID) == "" {
		return s.ListDecisionModels(ctx, tenantID, proof, search, pageToken, pageSize)
	}
	repo, ok := s.repository.(projectProfileRepository)
	if !ok {
		return nil, "", ErrUnavailable
	}
	if pageSize == 0 {
		pageSize = 50
	}
	if tenantID == "" || pageSize < 1 || pageSize > 100 || len(search) > 4096 || len(pageToken) > 4096 {
		return nil, "", ErrInvalidArgument
	}
	actor, err := s.actor(ctx, tenantID, "", proof)
	if err != nil {
		return nil, "", err
	}
	if err = s.authorizer.Authorize(ctx, tenantID, actor, "authoring.listDecisionModel", "", AuthorizationRequirements{ReadFields: []string{"id", "model_key", "name", "description", "status", "revision", "latest_version_source_revision", "created_at", "updated_at"}}); err != nil {
		return nil, "", ErrForbidden
	}
	return repo.ListDecisionModelsInProject(ctx, tenantID, strings.TrimSpace(projectID), search, pageToken, pageSize)
}

func (s *Service) ListFormsInProject(ctx context.Context, tenantID, projectID string, proof *authv1.ActorProof, search, pageToken string, pageSize int) ([]FormDefinition, string, error) {
	if strings.TrimSpace(projectID) == "" {
		return s.ListForms(ctx, tenantID, proof, search, pageToken, pageSize)
	}
	repo, ok := s.repository.(projectProfileRepository)
	if !ok {
		return nil, "", ErrUnavailable
	}
	if pageSize == 0 {
		pageSize = 50
	}
	if tenantID == "" || pageSize < 1 || pageSize > 100 || len(search) > 4096 || len(pageToken) > 4096 {
		return nil, "", ErrInvalidArgument
	}
	actor, err := s.actor(ctx, tenantID, "", proof)
	if err != nil {
		return nil, "", err
	}
	if err = s.authorizer.Authorize(ctx, tenantID, actor, "authoring.listForm", "", AuthorizationRequirements{ReadFields: []string{"id", "form_key", "name", "status", "revision", "latest_version_id", "updated_at"}}); err != nil {
		return nil, "", ErrForbidden
	}
	return repo.ListFormsInProject(ctx, tenantID, strings.TrimSpace(projectID), search, pageToken, pageSize)
}

func (s *Service) ListProjects(ctx context.Context, tenantID string, proof *authv1.ActorProof, search string, includeArchived bool, pageToken string, pageSize int) ([]AuthoringProject, string, error) {
	repo, ok := s.repository.(projectProfileRepository)
	if !ok {
		return nil, "", ErrUnavailable
	}
	if pageSize == 0 {
		pageSize = 50
	}
	if tenantID == "" || pageSize < 1 || pageSize > 100 || len(search) > 4096 || len(pageToken) > 4096 {
		return nil, "", ErrInvalidArgument
	}
	actor, err := s.actor(ctx, tenantID, "", proof)
	if err != nil {
		return nil, "", err
	}
	if err = s.authorizer.Authorize(ctx, tenantID, actor, "authoring.listProcessModel", "", AuthorizationRequirements{}); err != nil {
		return nil, "", ErrForbidden
	}
	return repo.ListProjects(ctx, tenantID, search, includeArchived, pageToken, pageSize)
}

func (s *Service) GetProject(ctx context.Context, tenantID, projectID string, proof *authv1.ActorProof) (AuthoringProject, error) {
	repo, ok := s.repository.(projectProfileRepository)
	if !ok {
		return AuthoringProject{}, ErrUnavailable
	}
	if tenantID == "" || strings.TrimSpace(projectID) == "" {
		return AuthoringProject{}, ErrInvalidArgument
	}
	actor, err := s.actor(ctx, tenantID, "", proof)
	if err != nil {
		return AuthoringProject{}, err
	}
	if err = s.authorizer.Authorize(ctx, tenantID, actor, "authoring.listProcessModel", projectID, AuthorizationRequirements{}); err != nil {
		return AuthoringProject{}, ErrForbidden
	}
	return repo.GetProject(ctx, tenantID, strings.TrimSpace(projectID))
}

func (s *Service) CreateProject(ctx context.Context, req CreateProjectRequest) (AuthoringProject, bool, error) {
	repo, ok := s.repository.(projectProfileRepository)
	if !ok {
		return AuthoringProject{}, false, ErrUnavailable
	}
	if req.TenantID == "" || req.CommandID == "" || req.IdempotencyKey == "" || req.CorrelationID == "" ||
		!validText(req.ProjectKey, 256) || !validText(req.Name, 512) || len(req.Description) > 4096 {
		return AuthoringProject{}, false, ErrInvalidArgument
	}
	actor, err := s.actor(ctx, req.TenantID, req.CommandID, req.ActorProof)
	if err != nil {
		return AuthoringProject{}, false, err
	}
	if err = s.authorizer.Authorize(ctx, req.TenantID, actor, "authoring.createProcessModel", req.ProjectKey, AuthorizationRequirements{}); err != nil {
		return AuthoringProject{}, false, ErrForbidden
	}
	now := s.now().UTC()
	project := AuthoringProject{
		TenantID:    req.TenantID,
		ProjectKey:  strings.TrimSpace(req.ProjectKey),
		Name:        strings.TrimSpace(req.Name),
		Description: strings.TrimSpace(req.Description),
		Status:      "ACTIVE",
		Revision:    1,
		CreatedAt:   now,
		UpdatedAt:   now,
	}
	digest, err := digestIntent(struct {
		Operation   string `json:"operation"`
		TenantID    string `json:"tenant_id"`
		ProjectKey  string `json:"project_key"`
		Name        string `json:"name"`
		Description string `json:"description"`
	}{"create_project", req.TenantID, project.ProjectKey, project.Name, project.Description})
	if err != nil {
		return AuthoringProject{}, false, err
	}
	return repo.CreateProject(ctx, project, actor.ID, req.CommandID, req.IdempotencyKey, req.CorrelationID, digest)
}

func (s *Service) UpdateProject(ctx context.Context, req UpdateProjectRequest) (AuthoringProject, bool, error) {
	repo, ok := s.repository.(projectProfileRepository)
	if !ok {
		return AuthoringProject{}, false, ErrUnavailable
	}
	if req.TenantID == "" || strings.TrimSpace(req.ProjectID) == "" || req.CommandID == "" || req.IdempotencyKey == "" || req.CorrelationID == "" ||
		req.ExpectedRevision < 1 || !validText(req.Name, 512) || len(req.Description) > 4096 {
		return AuthoringProject{}, false, ErrInvalidArgument
	}
	actor, err := s.actor(ctx, req.TenantID, req.CommandID, req.ActorProof)
	if err != nil {
		return AuthoringProject{}, false, err
	}
	if err = s.authorizer.Authorize(ctx, req.TenantID, actor, "authoring.saveProcessModelDraft", req.ProjectID, AuthorizationRequirements{}); err != nil {
		return AuthoringProject{}, false, ErrForbidden
	}
	name := strings.TrimSpace(req.Name)
	desc := strings.TrimSpace(req.Description)
	digest, err := digestIntent(struct {
		Operation        string `json:"operation"`
		TenantID         string `json:"tenant_id"`
		ProjectID        string `json:"project_id"`
		ExpectedRevision int64  `json:"expected_revision"`
		Name             string `json:"name"`
		Description      string `json:"description"`
	}{"update_project", req.TenantID, req.ProjectID, req.ExpectedRevision, name, desc})
	if err != nil {
		return AuthoringProject{}, false, err
	}
	return repo.UpdateProject(ctx, req.TenantID, strings.TrimSpace(req.ProjectID), req.ExpectedRevision, name, desc, actor.ID, req.CommandID, req.IdempotencyKey, req.CorrelationID, digest, s.now().UTC())
}

func (s *Service) ArchiveProject(ctx context.Context, req ArchiveProjectRequest) (AuthoringProject, bool, error) {
	repo, ok := s.repository.(projectProfileRepository)
	if !ok {
		return AuthoringProject{}, false, ErrUnavailable
	}
	if req.TenantID == "" || strings.TrimSpace(req.ProjectID) == "" || req.CommandID == "" || req.IdempotencyKey == "" || req.CorrelationID == "" || req.ExpectedRevision < 1 {
		return AuthoringProject{}, false, ErrInvalidArgument
	}
	actor, err := s.actor(ctx, req.TenantID, req.CommandID, req.ActorProof)
	if err != nil {
		return AuthoringProject{}, false, err
	}
	if err = s.authorizer.Authorize(ctx, req.TenantID, actor, "authoring.saveProcessModelDraft", req.ProjectID, AuthorizationRequirements{}); err != nil {
		return AuthoringProject{}, false, ErrForbidden
	}
	digest, err := digestIntent(struct {
		Operation        string `json:"operation"`
		TenantID         string `json:"tenant_id"`
		ProjectID        string `json:"project_id"`
		ExpectedRevision int64  `json:"expected_revision"`
	}{"archive_project", req.TenantID, req.ProjectID, req.ExpectedRevision})
	if err != nil {
		return AuthoringProject{}, false, err
	}
	return repo.ArchiveProject(ctx, req.TenantID, strings.TrimSpace(req.ProjectID), req.ExpectedRevision, actor.ID, req.CommandID, req.IdempotencyKey, req.CorrelationID, digest, s.now().UTC())
}

func (s *Service) ListKeywordProfiles(ctx context.Context, tenantID, projectID, processModelID, search, pageToken string, pageSize int, proof *authv1.ActorProof) ([]KeywordProfile, string, error) {
	repo, ok := s.repository.(projectProfileRepository)
	if !ok {
		return nil, "", ErrUnavailable
	}
	if pageSize == 0 {
		pageSize = 50
	}
	if tenantID == "" || pageSize < 1 || pageSize > 100 || len(search) > 4096 || len(pageToken) > 4096 {
		return nil, "", ErrInvalidArgument
	}
	actor, err := s.actor(ctx, tenantID, "", proof)
	if err != nil {
		return nil, "", err
	}
	if err = s.authorizer.Authorize(ctx, tenantID, actor, "authoring.listProcessModel", "", AuthorizationRequirements{}); err != nil {
		return nil, "", ErrForbidden
	}
	return repo.ListKeywordProfiles(ctx, tenantID, strings.TrimSpace(projectID), strings.TrimSpace(processModelID), search, pageToken, pageSize)
}

func (s *Service) GetKeywordProfile(ctx context.Context, tenantID, profileID string, proof *authv1.ActorProof) (KeywordProfile, error) {
	repo, ok := s.repository.(projectProfileRepository)
	if !ok {
		return KeywordProfile{}, ErrUnavailable
	}
	if tenantID == "" || strings.TrimSpace(profileID) == "" {
		return KeywordProfile{}, ErrInvalidArgument
	}
	actor, err := s.actor(ctx, tenantID, "", proof)
	if err != nil {
		return KeywordProfile{}, err
	}
	if err = s.authorizer.Authorize(ctx, tenantID, actor, "authoring.listProcessModel", profileID, AuthorizationRequirements{}); err != nil {
		return KeywordProfile{}, ErrForbidden
	}
	return repo.GetKeywordProfile(ctx, tenantID, strings.TrimSpace(profileID))
}

func (s *Service) CreateKeywordProfile(ctx context.Context, req CreateKeywordProfileRequest) (KeywordProfile, bool, error) {
	repo, ok := s.repository.(projectProfileRepository)
	if !ok {
		return KeywordProfile{}, false, ErrUnavailable
	}
	if req.TenantID == "" || req.CommandID == "" || req.IdempotencyKey == "" || req.CorrelationID == "" ||
		!validText(req.Name, 256) || len(req.Description) > 2048 {
		return KeywordProfile{}, false, ErrInvalidArgument
	}
	maxLine := req.ContentMaxLine
	if maxLine == 0 {
		maxLine = DefaultContentMaxLine
	}
	if maxLine > MaxContentMaxLine {
		return KeywordProfile{}, false, ErrInvalidArgument
	}
	items, err := normalizeAndValidateKeywordItems(req.Items)
	if err != nil {
		return KeywordProfile{}, false, err
	}
	actor, err := s.actor(ctx, req.TenantID, req.CommandID, req.ActorProof)
	if err != nil {
		return KeywordProfile{}, false, err
	}
	if err = s.authorizer.Authorize(ctx, req.TenantID, actor, "authoring.createProcessModel", req.Name, AuthorizationRequirements{}); err != nil {
		return KeywordProfile{}, false, ErrForbidden
	}
	now := s.now().UTC()
	profile := KeywordProfile{
		TenantID:       req.TenantID,
		ProjectID:      strings.TrimSpace(req.ProjectID),
		ProcessModelID: strings.TrimSpace(req.ProcessModelID),
		Name:           strings.TrimSpace(req.Name),
		Description:    strings.TrimSpace(req.Description),
		ContentMaxLine: maxLine,
		Items:          items,
		Revision:       1,
		CreatedAt:      now,
		UpdatedAt:      now,
	}
	digest, err := digestIntent(struct {
		Operation      string               `json:"operation"`
		TenantID       string               `json:"tenant_id"`
		ProjectID      string               `json:"project_id,omitempty"`
		ProcessModelID string               `json:"process_model_id,omitempty"`
		Name           string               `json:"name"`
		Description    string               `json:"description"`
		ContentMaxLine uint32               `json:"content_max_line"`
		Items          []KeywordProfileItem `json:"items"`
	}{"create_keyword_profile", req.TenantID, profile.ProjectID, profile.ProcessModelID, profile.Name, profile.Description, profile.ContentMaxLine, profile.Items})
	if err != nil {
		return KeywordProfile{}, false, err
	}
	return repo.CreateKeywordProfile(ctx, profile, actor.ID, req.CommandID, req.IdempotencyKey, req.CorrelationID, digest)
}

func (s *Service) UpdateKeywordProfile(ctx context.Context, req UpdateKeywordProfileRequest) (KeywordProfile, bool, error) {
	repo, ok := s.repository.(projectProfileRepository)
	if !ok {
		return KeywordProfile{}, false, ErrUnavailable
	}
	if req.TenantID == "" || strings.TrimSpace(req.ProfileID) == "" || req.CommandID == "" || req.IdempotencyKey == "" || req.CorrelationID == "" ||
		req.ExpectedRevision < 1 || !validText(req.Name, 256) || len(req.Description) > 2048 {
		return KeywordProfile{}, false, ErrInvalidArgument
	}
	maxLine := req.ContentMaxLine
	if maxLine == 0 {
		maxLine = DefaultContentMaxLine
	}
	if maxLine > MaxContentMaxLine {
		return KeywordProfile{}, false, ErrInvalidArgument
	}
	items, err := normalizeAndValidateKeywordItems(req.Items)
	if err != nil {
		return KeywordProfile{}, false, err
	}
	actor, err := s.actor(ctx, req.TenantID, req.CommandID, req.ActorProof)
	if err != nil {
		return KeywordProfile{}, false, err
	}
	if err = s.authorizer.Authorize(ctx, req.TenantID, actor, "authoring.saveProcessModelDraft", req.ProfileID, AuthorizationRequirements{}); err != nil {
		return KeywordProfile{}, false, ErrForbidden
	}
	now := s.now().UTC()
	profile := KeywordProfile{
		ID:             strings.TrimSpace(req.ProfileID),
		TenantID:       req.TenantID,
		ProjectID:      strings.TrimSpace(req.ProjectID),
		ProcessModelID: strings.TrimSpace(req.ProcessModelID),
		Name:           strings.TrimSpace(req.Name),
		Description:    strings.TrimSpace(req.Description),
		ContentMaxLine: maxLine,
		Items:          items,
		UpdatedAt:      now,
	}
	digest, err := digestIntent(struct {
		Operation        string               `json:"operation"`
		TenantID         string               `json:"tenant_id"`
		ProfileID        string               `json:"profile_id"`
		ExpectedRevision int64                `json:"expected_revision"`
		ProjectID        string               `json:"project_id,omitempty"`
		ProcessModelID   string               `json:"process_model_id,omitempty"`
		Name             string               `json:"name"`
		Description      string               `json:"description"`
		ContentMaxLine   uint32               `json:"content_max_line"`
		Items            []KeywordProfileItem `json:"items"`
	}{"update_keyword_profile", req.TenantID, profile.ID, req.ExpectedRevision, profile.ProjectID, profile.ProcessModelID, profile.Name, profile.Description, profile.ContentMaxLine, profile.Items})
	if err != nil {
		return KeywordProfile{}, false, err
	}
	return repo.UpdateKeywordProfile(ctx, profile, req.ExpectedRevision, actor.ID, req.CommandID, req.IdempotencyKey, req.CorrelationID, digest)
}

func (s *Service) DeleteKeywordProfile(ctx context.Context, req DeleteKeywordProfileRequest) (bool, bool, error) {
	repo, ok := s.repository.(projectProfileRepository)
	if !ok {
		return false, false, ErrUnavailable
	}
	if req.TenantID == "" || strings.TrimSpace(req.ProfileID) == "" || req.CommandID == "" || req.IdempotencyKey == "" || req.CorrelationID == "" {
		return false, false, ErrInvalidArgument
	}
	actor, err := s.actor(ctx, req.TenantID, req.CommandID, req.ActorProof)
	if err != nil {
		return false, false, err
	}
	if err = s.authorizer.Authorize(ctx, req.TenantID, actor, "authoring.saveProcessModelDraft", req.ProfileID, AuthorizationRequirements{}); err != nil {
		return false, false, ErrForbidden
	}
	digest, err := digestIntent(struct {
		Operation string `json:"operation"`
		TenantID  string `json:"tenant_id"`
		ProfileID string `json:"profile_id"`
	}{"delete_keyword_profile", req.TenantID, strings.TrimSpace(req.ProfileID)})
	if err != nil {
		return false, false, err
	}
	return repo.DeleteKeywordProfile(ctx, req.TenantID, strings.TrimSpace(req.ProfileID), actor.ID, req.CommandID, req.IdempotencyKey, req.CorrelationID, digest)
}

func (s *Service) ListKeywordProfileAssignments(ctx context.Context, tenantID, profileID, scopeType, searchScopeID, pageToken string, pageSize int, proof *authv1.ActorProof) ([]KeywordProfileAssignment, string, error) {
	repo, ok := s.repository.(projectProfileRepository)
	if !ok {
		return nil, "", ErrUnavailable
	}
	if pageSize == 0 {
		pageSize = 50
	}
	if tenantID == "" || pageSize < 1 || pageSize > 100 || len(searchScopeID) > 256 || len(pageToken) > 4096 {
		return nil, "", ErrInvalidArgument
	}
	normalizedScope := ""
	if strings.TrimSpace(scopeType) != "" {
		var scopeErr error
		normalizedScope, scopeErr = normalizeScopeType(scopeType)
		if scopeErr != nil {
			return nil, "", scopeErr
		}
	}
	actor, err := s.actor(ctx, tenantID, "", proof)
	if err != nil {
		return nil, "", err
	}
	if err = s.authorizer.Authorize(ctx, tenantID, actor, "authoring.listProcessModel", "", AuthorizationRequirements{}); err != nil {
		return nil, "", ErrForbidden
	}
	return repo.ListKeywordProfileAssignments(ctx, tenantID, strings.TrimSpace(profileID), normalizedScope, strings.TrimSpace(searchScopeID), pageToken, pageSize)
}

func (s *Service) CreateKeywordProfileAssignment(ctx context.Context, req CreateKeywordProfileAssignmentRequest) (KeywordProfileAssignment, bool, error) {
	repo, ok := s.repository.(projectProfileRepository)
	if !ok {
		return KeywordProfileAssignment{}, false, ErrUnavailable
	}
	scopeType, err := normalizeScopeType(req.ScopeType)
	if err != nil {
		return KeywordProfileAssignment{}, false, err
	}
	scopeID := strings.TrimSpace(req.ScopeID)
	if scopeType == "TENANT" && scopeID == "" {
		scopeID = req.TenantID
	}
	if req.TenantID == "" || strings.TrimSpace(req.ProfileID) == "" || !validText(scopeID, 256) ||
		req.CommandID == "" || req.IdempotencyKey == "" || req.CorrelationID == "" {
		return KeywordProfileAssignment{}, false, ErrInvalidArgument
	}
	actor, err := s.actor(ctx, req.TenantID, req.CommandID, req.ActorProof)
	if err != nil {
		return KeywordProfileAssignment{}, false, err
	}
	if err = s.authorizer.Authorize(ctx, req.TenantID, actor, "authoring.createProcessModel", req.ProfileID, AuthorizationRequirements{}); err != nil {
		return KeywordProfileAssignment{}, false, ErrForbidden
	}
	now := s.now().UTC()
	assignment := KeywordProfileAssignment{
		TenantID:  req.TenantID,
		ProfileID: strings.TrimSpace(req.ProfileID),
		ScopeType: scopeType,
		ScopeID:   scopeID,
		CreatedAt: now,
		UpdatedAt: now,
	}
	digest, err := digestIntent(struct {
		Operation string `json:"operation"`
		TenantID  string `json:"tenant_id"`
		ProfileID string `json:"profile_id"`
		ScopeType string `json:"scope_type"`
		ScopeID   string `json:"scope_id"`
	}{"create_keyword_profile_assignment", req.TenantID, assignment.ProfileID, assignment.ScopeType, assignment.ScopeID})
	if err != nil {
		return KeywordProfileAssignment{}, false, err
	}
	return repo.CreateKeywordProfileAssignment(ctx, assignment, actor.ID, req.CommandID, req.IdempotencyKey, req.CorrelationID, digest)
}

func (s *Service) UpdateKeywordProfileAssignment(ctx context.Context, req UpdateKeywordProfileAssignmentRequest) (KeywordProfileAssignment, bool, error) {
	repo, ok := s.repository.(projectProfileRepository)
	if !ok {
		return KeywordProfileAssignment{}, false, ErrUnavailable
	}
	scopeType, err := normalizeScopeType(req.ScopeType)
	if err != nil {
		return KeywordProfileAssignment{}, false, err
	}
	scopeID := strings.TrimSpace(req.ScopeID)
	if scopeType == "TENANT" && scopeID == "" {
		scopeID = req.TenantID
	}
	if req.TenantID == "" || strings.TrimSpace(req.AssignmentID) == "" || strings.TrimSpace(req.ProfileID) == "" || !validText(scopeID, 256) ||
		req.CommandID == "" || req.IdempotencyKey == "" || req.CorrelationID == "" {
		return KeywordProfileAssignment{}, false, ErrInvalidArgument
	}
	actor, err := s.actor(ctx, req.TenantID, req.CommandID, req.ActorProof)
	if err != nil {
		return KeywordProfileAssignment{}, false, err
	}
	if err = s.authorizer.Authorize(ctx, req.TenantID, actor, "authoring.saveProcessModelDraft", req.AssignmentID, AuthorizationRequirements{}); err != nil {
		return KeywordProfileAssignment{}, false, ErrForbidden
	}
	assignment := KeywordProfileAssignment{
		ID:        strings.TrimSpace(req.AssignmentID),
		TenantID:  req.TenantID,
		ProfileID: strings.TrimSpace(req.ProfileID),
		ScopeType: scopeType,
		ScopeID:   scopeID,
		UpdatedAt: s.now().UTC(),
	}
	digest, err := digestIntent(struct {
		Operation    string `json:"operation"`
		TenantID     string `json:"tenant_id"`
		AssignmentID string `json:"assignment_id"`
		ProfileID    string `json:"profile_id"`
		ScopeType    string `json:"scope_type"`
		ScopeID      string `json:"scope_id"`
	}{"update_keyword_profile_assignment", req.TenantID, assignment.ID, assignment.ProfileID, assignment.ScopeType, assignment.ScopeID})
	if err != nil {
		return KeywordProfileAssignment{}, false, err
	}
	return repo.UpdateKeywordProfileAssignment(ctx, assignment, actor.ID, req.CommandID, req.IdempotencyKey, req.CorrelationID, digest)
}

func (s *Service) DeleteKeywordProfileAssignment(ctx context.Context, req DeleteKeywordProfileAssignmentRequest) (bool, bool, error) {
	repo, ok := s.repository.(projectProfileRepository)
	if !ok {
		return false, false, ErrUnavailable
	}
	if req.TenantID == "" || strings.TrimSpace(req.AssignmentID) == "" || req.CommandID == "" || req.IdempotencyKey == "" || req.CorrelationID == "" {
		return false, false, ErrInvalidArgument
	}
	actor, err := s.actor(ctx, req.TenantID, req.CommandID, req.ActorProof)
	if err != nil {
		return false, false, err
	}
	if err = s.authorizer.Authorize(ctx, req.TenantID, actor, "authoring.saveProcessModelDraft", req.AssignmentID, AuthorizationRequirements{}); err != nil {
		return false, false, ErrForbidden
	}
	digest, err := digestIntent(struct {
		Operation    string `json:"operation"`
		TenantID     string `json:"tenant_id"`
		AssignmentID string `json:"assignment_id"`
	}{"delete_keyword_profile_assignment", req.TenantID, strings.TrimSpace(req.AssignmentID)})
	if err != nil {
		return false, false, err
	}
	return repo.DeleteKeywordProfileAssignment(ctx, req.TenantID, strings.TrimSpace(req.AssignmentID), actor.ID, req.CommandID, req.IdempotencyKey, req.CorrelationID, digest)
}

func (s *Service) ResolveKeywordProfile(ctx context.Context, req ResolveKeywordProfileRequest) (ResolvedKeywordProfile, error) {
	if req.TenantID == "" {
		return ResolvedKeywordProfile{}, ErrInvalidArgument
	}
	actor, err := s.actor(ctx, req.TenantID, "", req.ActorProof)
	if err != nil {
		return ResolvedKeywordProfile{}, err
	}
	if err = s.authorizer.Authorize(ctx, req.TenantID, actor, "authoring.listProcessModel", strings.TrimSpace(req.ProjectID), AuthorizationRequirements{}); err != nil {
		return ResolvedKeywordProfile{}, ErrForbidden
	}
	userID := strings.TrimSpace(req.UserID)
	if userID == "" {
		userID = actor.ID
	}
	if repo, ok := s.repository.(projectProfileRepository); ok {
		resolved, found, resolveErr := repo.ResolveKeywordProfile(ctx, req.TenantID, strings.TrimSpace(req.ProjectID), strings.TrimSpace(req.ProcessModelID), strings.TrimSpace(req.WorkflowType), userID, req.GroupIDs)
		if resolveErr != nil {
			return ResolvedKeywordProfile{}, resolveErr
		}
		if found {
			return resolved, nil
		}
	}
	return ResolvedKeywordProfile{
		Profile:          DefaultSystemKeywordProfile(req.TenantID),
		MatchedScopeType: "SYSTEM_DEFAULT",
		MatchedScopeID:   "default",
	}, nil
}

func DefaultSystemKeywordProfile(tenantID string) KeywordProfile {
	return KeywordProfile{
		ID:             "system-default",
		TenantID:       tenantID,
		Name:           "Default System Profile",
		Description:    "Built-in default columns when no custom Keyword Profile assignment matches.",
		ContentMaxLine: DefaultContentMaxLine,
		Revision:       1,
		Items: []KeywordProfileItem{
			{Keyword: "recordCode", Label: "Mã hồ sơ", Format: "TEXT", WidthPx: 140, Align: "LEFT", Order: 0, Visible: true, Sortable: true, Searchable: true},
			{Keyword: "processInstanceKey", Label: "Instance ID", Format: "TEXT", WidthPx: 160, Align: "LEFT", Order: 1, Visible: true, Sortable: false, Searchable: true},
			{Keyword: "currentStep", Label: "Bước hiện tại", Format: "TEXT", WidthPx: 180, Align: "LEFT", Order: 2, Visible: true, Sortable: true, Searchable: true},
			{Keyword: "status", Label: "Trạng thái", Format: "BADGE", WidthPx: 130, Align: "CENTER", Order: 3, Visible: true, Sortable: true, Searchable: false},
			{Keyword: "assignee", Label: "Người xử lý", Format: "TEXT", WidthPx: 150, Align: "LEFT", Order: 4, Visible: true, Sortable: false, Searchable: true},
			{Keyword: "startedBy", Label: "Người khởi tạo", Format: "TEXT", WidthPx: 150, Align: "LEFT", Order: 5, Visible: true, Sortable: true, Searchable: true},
			{Keyword: "createdAt", Label: "Thời gian tạo", Format: "DATETIME", WidthPx: 170, Align: "LEFT", Order: 6, Visible: true, Sortable: true, Searchable: false},
		},
	}
}

func normalizeAndValidateKeywordItems(raw []KeywordProfileItem) ([]KeywordProfileItem, error) {
	if len(raw) > MaxKeywordProfileItems {
		return nil, ErrInvalidArgument
	}
	items := make([]KeywordProfileItem, 0, len(raw))
	seen := make(map[string]struct{}, len(raw))
	for index, item := range raw {
		key := strings.TrimSpace(item.Keyword)
		label := strings.TrimSpace(item.Label)
		if !keywordKeyPattern.MatchString(key) || label == "" || len(label) > 256 {
			return nil, ErrInvalidArgument
		}
		lowerKey := strings.ToLower(key)
		if _, dup := seen[lowerKey]; dup {
			return nil, ErrInvalidArgument
		}
		seen[lowerKey] = struct{}{}
		format, err := normalizeKeywordFormat(item.Format)
		if err != nil {
			return nil, err
		}
		align, err := normalizeKeywordAlign(item.Align)
		if err != nil {
			return nil, err
		}
		width := item.WidthPx
		if width == 0 {
			width = 140
		}
		if width < MinKeywordWidthPx || width > MaxKeywordWidthPx {
			return nil, ErrInvalidArgument
		}
		order := item.Order
		if order == 0 && index > 0 {
			order = uint32(index)
		}
		items = append(items, KeywordProfileItem{
			Keyword:    key,
			Label:      label,
			Format:     format,
			WidthPx:    width,
			Align:      align,
			Order:      order,
			Visible:    item.Visible,
			Sortable:   item.Sortable,
			Searchable: item.Searchable,
		})
	}
	sort.SliceStable(items, func(i, j int) bool {
		return items[i].Order < items[j].Order
	})
	return items, nil
}

func normalizeScopeType(value string) (string, error) {
	switch strings.ToUpper(strings.TrimSpace(value)) {
	case "TENANT":
		return "TENANT", nil
	case "PROJECT":
		return "PROJECT", nil
	case "PROCESS", "APP_MODEL":
		return "PROCESS", nil
	case "USER":
		return "USER", nil
	case "GROUP":
		return "GROUP", nil
	default:
		return "", ErrInvalidArgument
	}
}

func normalizeKeywordFormat(value string) (string, error) {
	switch strings.ToUpper(strings.TrimSpace(value)) {
	case "", "TEXT", "STRING":
		return "TEXT", nil
	case "NUMBER", "INTEGER", "DECIMAL":
		return "NUMBER", nil
	case "DATETIME", "TIMESTAMP":
		return "DATETIME", nil
	case "DATE":
		return "DATE", nil
	case "CURRENCY":
		return "CURRENCY", nil
	case "BOOLEAN", "BOOL":
		return "BOOLEAN", nil
	case "BADGE", "STATUS":
		return "BADGE", nil
	default:
		return "", ErrInvalidArgument
	}
}

func normalizeKeywordAlign(value string) (string, error) {
	switch strings.ToUpper(strings.TrimSpace(value)) {
	case "", "LEFT":
		return "LEFT", nil
	case "CENTER":
		return "CENTER", nil
	case "RIGHT":
		return "RIGHT", nil
	default:
		return "", ErrInvalidArgument
	}
}

func appendProcessKeyWarning(diagnostics []Diagnostic, modelKey, bpmnXML string) []Diagnostic {
	processID := extractBPMNProcessID(bpmnXML)
	if processID == "" || strings.TrimSpace(modelKey) == "" || processID == strings.TrimSpace(modelKey) {
		return diagnostics
	}
	return append(diagnostics, Diagnostic{
		Code:      "AUTHORING_PROCESS_KEY_MISMATCH",
		Severity:  "WARNING",
		Message:   fmt.Sprintf("BPMN process id %q differs from model_key %q; runtime deployments and queries will use workflow_type %q.", processID, modelKey, processID),
		ElementID: processID,
	})
}

func extractBPMNProcessID(raw string) string {
	decoder := xml.NewDecoder(strings.NewReader(raw))
	for {
		tok, err := decoder.Token()
		if err != nil {
			if errors.Is(err, context.Canceled) {
				return ""
			}
			return ""
		}
		start, ok := tok.(xml.StartElement)
		if !ok || start.Name.Local != "process" {
			continue
		}
		for _, attr := range start.Attr {
			if attr.Name.Local == "id" && strings.TrimSpace(attr.Value) != "" {
				return strings.TrimSpace(attr.Value)
			}
		}
	}
}
