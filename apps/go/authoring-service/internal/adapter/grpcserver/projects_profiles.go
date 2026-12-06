package grpcserver

import (
	"context"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/authoring-service/internal/application"
	authoringv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/authoring/v1"
)

func (s *Server) ListProjects(ctx context.Context, req *authoringv1.ListProjectsRequest) (*authoringv1.ListProjectsResponse, error) {
	items, next, err := s.service.ListProjects(ctx, req.GetTenantId(), req.GetActorProof(), req.GetSearch(), req.GetIncludeArchived(), req.GetPageToken(), int(req.GetPageSize()))
	if err != nil {
		return nil, mapError(err)
	}
	resp := &authoringv1.ListProjectsResponse{Projects: make([]*authoringv1.AuthoringProject, 0, len(items)), NextPageToken: next}
	for _, item := range items {
		resp.Projects = append(resp.Projects, toProtoProject(item))
	}
	return resp, nil
}

func (s *Server) GetProject(ctx context.Context, req *authoringv1.GetProjectRequest) (*authoringv1.GetProjectResponse, error) {
	item, err := s.service.GetProject(ctx, req.GetTenantId(), req.GetProjectId(), req.GetActorProof())
	if err != nil {
		return nil, mapError(err)
	}
	return &authoringv1.GetProjectResponse{Project: toProtoProject(item)}, nil
}

func (s *Server) CreateProject(ctx context.Context, req *authoringv1.CreateProjectRequest) (*authoringv1.CreateProjectResponse, error) {
	item, replayed, err := s.service.CreateProject(ctx, application.CreateProjectRequest{
		TenantID: req.GetTenantId(), CommandID: req.GetCommandId(), IdempotencyKey: req.GetIdempotencyKey(), CorrelationID: req.GetCorrelationId(),
		ActorProof: req.GetActorProof(), ProjectKey: req.GetProjectKey(), Name: req.GetName(), Description: req.GetDescription(),
	})
	if err != nil {
		return nil, mapError(err)
	}
	return &authoringv1.CreateProjectResponse{Project: toProtoProject(item), Replayed: replayed}, nil
}

func (s *Server) UpdateProject(ctx context.Context, req *authoringv1.UpdateProjectRequest) (*authoringv1.UpdateProjectResponse, error) {
	item, replayed, err := s.service.UpdateProject(ctx, application.UpdateProjectRequest{
		TenantID: req.GetTenantId(), ProjectID: req.GetProjectId(), CommandID: req.GetCommandId(), IdempotencyKey: req.GetIdempotencyKey(), CorrelationID: req.GetCorrelationId(),
		ActorProof: req.GetActorProof(), ExpectedRevision: req.GetExpectedRevision(), Name: req.GetName(), Description: req.GetDescription(),
	})
	if err != nil {
		return nil, mapError(err)
	}
	return &authoringv1.UpdateProjectResponse{Project: toProtoProject(item), Replayed: replayed}, nil
}

func (s *Server) ArchiveProject(ctx context.Context, req *authoringv1.ArchiveProjectRequest) (*authoringv1.ArchiveProjectResponse, error) {
	item, replayed, err := s.service.ArchiveProject(ctx, application.ArchiveProjectRequest{
		TenantID: req.GetTenantId(), ProjectID: req.GetProjectId(), CommandID: req.GetCommandId(), IdempotencyKey: req.GetIdempotencyKey(), CorrelationID: req.GetCorrelationId(),
		ActorProof: req.GetActorProof(), ExpectedRevision: req.GetExpectedRevision(),
	})
	if err != nil {
		return nil, mapError(err)
	}
	return &authoringv1.ArchiveProjectResponse{Project: toProtoProject(item), Replayed: replayed}, nil
}

func (s *Server) ListKeywordProfiles(ctx context.Context, req *authoringv1.ListKeywordProfilesRequest) (*authoringv1.ListKeywordProfilesResponse, error) {
	items, next, err := s.service.ListKeywordProfiles(ctx, req.GetTenantId(), req.GetProjectId(), req.GetProcessModelId(), req.GetSearch(), req.GetPageToken(), int(req.GetPageSize()), req.GetActorProof())
	if err != nil {
		return nil, mapError(err)
	}
	resp := &authoringv1.ListKeywordProfilesResponse{Profiles: make([]*authoringv1.KeywordProfile, 0, len(items)), NextPageToken: next}
	for _, item := range items {
		resp.Profiles = append(resp.Profiles, toProtoKeywordProfile(item))
	}
	return resp, nil
}

func (s *Server) GetKeywordProfile(ctx context.Context, req *authoringv1.GetKeywordProfileRequest) (*authoringv1.GetKeywordProfileResponse, error) {
	item, err := s.service.GetKeywordProfile(ctx, req.GetTenantId(), req.GetProfileId(), req.GetActorProof())
	if err != nil {
		return nil, mapError(err)
	}
	return &authoringv1.GetKeywordProfileResponse{Profile: toProtoKeywordProfile(item)}, nil
}

func (s *Server) CreateKeywordProfile(ctx context.Context, req *authoringv1.CreateKeywordProfileRequest) (*authoringv1.CreateKeywordProfileResponse, error) {
	item, replayed, err := s.service.CreateKeywordProfile(ctx, application.CreateKeywordProfileRequest{
		TenantID: req.GetTenantId(), CommandID: req.GetCommandId(), IdempotencyKey: req.GetIdempotencyKey(), CorrelationID: req.GetCorrelationId(),
		ActorProof: req.GetActorProof(), ProjectID: req.GetProjectId(), ProcessModelID: req.GetProcessModelId(), Name: req.GetName(), Description: req.GetDescription(),
		ContentMaxLine: req.GetContentMaxLine(), Items: fromProtoKeywordProfileItems(req.GetItems()),
	})
	if err != nil {
		return nil, mapError(err)
	}
	return &authoringv1.CreateKeywordProfileResponse{Profile: toProtoKeywordProfile(item), Replayed: replayed}, nil
}

func (s *Server) UpdateKeywordProfile(ctx context.Context, req *authoringv1.UpdateKeywordProfileRequest) (*authoringv1.UpdateKeywordProfileResponse, error) {
	item, replayed, err := s.service.UpdateKeywordProfile(ctx, application.UpdateKeywordProfileRequest{
		TenantID: req.GetTenantId(), ProfileID: req.GetProfileId(), CommandID: req.GetCommandId(), IdempotencyKey: req.GetIdempotencyKey(), CorrelationID: req.GetCorrelationId(),
		ActorProof: req.GetActorProof(), ExpectedRevision: req.GetExpectedRevision(), ProjectID: req.GetProjectId(), ProcessModelID: req.GetProcessModelId(),
		Name: req.GetName(), Description: req.GetDescription(), ContentMaxLine: req.GetContentMaxLine(), Items: fromProtoKeywordProfileItems(req.GetItems()),
	})
	if err != nil {
		return nil, mapError(err)
	}
	return &authoringv1.UpdateKeywordProfileResponse{Profile: toProtoKeywordProfile(item), Replayed: replayed}, nil
}

func (s *Server) DeleteKeywordProfile(ctx context.Context, req *authoringv1.DeleteKeywordProfileRequest) (*authoringv1.DeleteKeywordProfileResponse, error) {
	deleted, replayed, err := s.service.DeleteKeywordProfile(ctx, application.DeleteKeywordProfileRequest{
		TenantID: req.GetTenantId(), ProfileID: req.GetProfileId(), CommandID: req.GetCommandId(), IdempotencyKey: req.GetIdempotencyKey(), CorrelationID: req.GetCorrelationId(), ActorProof: req.GetActorProof(),
	})
	if err != nil {
		return nil, mapError(err)
	}
	return &authoringv1.DeleteKeywordProfileResponse{Deleted: deleted, Replayed: replayed}, nil
}

func (s *Server) ListKeywordProfileAssignments(ctx context.Context, req *authoringv1.ListKeywordProfileAssignmentsRequest) (*authoringv1.ListKeywordProfileAssignmentsResponse, error) {
	items, next, err := s.service.ListKeywordProfileAssignments(ctx, req.GetTenantId(), req.GetProfileId(), req.GetScopeType(), req.GetSearchScopeId(), req.GetPageToken(), int(req.GetPageSize()), req.GetActorProof())
	if err != nil {
		return nil, mapError(err)
	}
	resp := &authoringv1.ListKeywordProfileAssignmentsResponse{Assignments: make([]*authoringv1.KeywordProfileAssignment, 0, len(items)), NextPageToken: next}
	for _, item := range items {
		resp.Assignments = append(resp.Assignments, toProtoKeywordProfileAssignment(item))
	}
	return resp, nil
}

func (s *Server) CreateKeywordProfileAssignment(ctx context.Context, req *authoringv1.CreateKeywordProfileAssignmentRequest) (*authoringv1.CreateKeywordProfileAssignmentResponse, error) {
	item, replayed, err := s.service.CreateKeywordProfileAssignment(ctx, application.CreateKeywordProfileAssignmentRequest{
		TenantID: req.GetTenantId(), CommandID: req.GetCommandId(), IdempotencyKey: req.GetIdempotencyKey(), CorrelationID: req.GetCorrelationId(),
		ActorProof: req.GetActorProof(), ProfileID: req.GetProfileId(), ScopeType: req.GetScopeType(), ScopeID: req.GetScopeId(),
	})
	if err != nil {
		return nil, mapError(err)
	}
	return &authoringv1.CreateKeywordProfileAssignmentResponse{Assignment: toProtoKeywordProfileAssignment(item), Replayed: replayed}, nil
}

func (s *Server) UpdateKeywordProfileAssignment(ctx context.Context, req *authoringv1.UpdateKeywordProfileAssignmentRequest) (*authoringv1.UpdateKeywordProfileAssignmentResponse, error) {
	item, replayed, err := s.service.UpdateKeywordProfileAssignment(ctx, application.UpdateKeywordProfileAssignmentRequest{
		TenantID: req.GetTenantId(), AssignmentID: req.GetAssignmentId(), CommandID: req.GetCommandId(), IdempotencyKey: req.GetIdempotencyKey(), CorrelationID: req.GetCorrelationId(),
		ActorProof: req.GetActorProof(), ProfileID: req.GetProfileId(), ScopeType: req.GetScopeType(), ScopeID: req.GetScopeId(),
	})
	if err != nil {
		return nil, mapError(err)
	}
	return &authoringv1.UpdateKeywordProfileAssignmentResponse{Assignment: toProtoKeywordProfileAssignment(item), Replayed: replayed}, nil
}

func (s *Server) DeleteKeywordProfileAssignment(ctx context.Context, req *authoringv1.DeleteKeywordProfileAssignmentRequest) (*authoringv1.DeleteKeywordProfileAssignmentResponse, error) {
	deleted, replayed, err := s.service.DeleteKeywordProfileAssignment(ctx, application.DeleteKeywordProfileAssignmentRequest{
		TenantID: req.GetTenantId(), AssignmentID: req.GetAssignmentId(), CommandID: req.GetCommandId(), IdempotencyKey: req.GetIdempotencyKey(), CorrelationID: req.GetCorrelationId(), ActorProof: req.GetActorProof(),
	})
	if err != nil {
		return nil, mapError(err)
	}
	return &authoringv1.DeleteKeywordProfileAssignmentResponse{Deleted: deleted, Replayed: replayed}, nil
}

func (s *Server) ResolveKeywordProfile(ctx context.Context, req *authoringv1.ResolveKeywordProfileRequest) (*authoringv1.ResolveKeywordProfileResponse, error) {
	resolved, err := s.service.ResolveKeywordProfile(ctx, application.ResolveKeywordProfileRequest{
		TenantID: req.GetTenantId(), ActorProof: req.GetActorProof(), ProjectID: req.GetProjectId(), ProcessModelID: req.GetProcessModelId(),
		WorkflowType: req.GetWorkflowType(), UserID: req.GetUserId(), GroupIDs: req.GetGroupIds(),
	})
	if err != nil {
		return nil, mapError(err)
	}
	return &authoringv1.ResolveKeywordProfileResponse{
		Profile:          toProtoKeywordProfile(resolved.Profile),
		MatchedScopeType: resolved.MatchedScopeType,
		MatchedScopeId:   resolved.MatchedScopeID,
	}, nil
}

func epochMS(t time.Time) uint64 {
	if t.IsZero() || t.UnixMilli() < 0 {
		return 0
	}
	return uint64(t.UnixMilli())
}

func toProtoProject(p application.AuthoringProject) *authoringv1.AuthoringProject {
	return &authoringv1.AuthoringProject{
		Id: p.ID, TenantId: p.TenantID, ProjectKey: p.ProjectKey, Name: p.Name, Description: p.Description,
		Status: p.Status, Revision: p.Revision, ProcessModelCount: p.ProcessModelCount, DecisionModelCount: p.DecisionModelCount,
		FormCount: p.FormCount, KeywordProfileCount: p.KeywordProfileCount, CreatedAtEpochMs: epochMS(p.CreatedAt), UpdatedAtEpochMs: epochMS(p.UpdatedAt),
	}
}

func toProtoKeywordProfile(p application.KeywordProfile) *authoringv1.KeywordProfile {
	items := make([]*authoringv1.KeywordProfileItem, 0, len(p.Items))
	for _, it := range p.Items {
		items = append(items, &authoringv1.KeywordProfileItem{
			Keyword: it.Keyword, Label: it.Label, Format: it.Format, WidthPx: it.WidthPx,
			Align: it.Align, Order: it.Order, Visible: it.Visible, Sortable: it.Sortable, Searchable: it.Searchable,
		})
	}
	return &authoringv1.KeywordProfile{
		Id: p.ID, TenantId: p.TenantID, ProjectId: p.ProjectID, ProcessModelId: p.ProcessModelID,
		Name: p.Name, Description: p.Description, ContentMaxLine: p.ContentMaxLine, Items: items,
		Revision: p.Revision, CreatedAtEpochMs: epochMS(p.CreatedAt), UpdatedAtEpochMs: epochMS(p.UpdatedAt),
	}
}

func fromProtoKeywordProfileItems(raw []*authoringv1.KeywordProfileItem) []application.KeywordProfileItem {
	items := make([]application.KeywordProfileItem, 0, len(raw))
	for _, it := range raw {
		if it == nil {
			continue
		}
		items = append(items, application.KeywordProfileItem{
			Keyword: it.GetKeyword(), Label: it.GetLabel(), Format: it.GetFormat(), WidthPx: it.GetWidthPx(),
			Align: it.GetAlign(), Order: it.GetOrder(), Visible: it.GetVisible(), Sortable: it.GetSortable(), Searchable: it.GetSearchable(),
		})
	}
	return items
}

func toProtoKeywordProfileAssignment(a application.KeywordProfileAssignment) *authoringv1.KeywordProfileAssignment {
	return &authoringv1.KeywordProfileAssignment{
		Id: a.ID, TenantId: a.TenantID, ProfileId: a.ProfileID, ProfileName: a.ProfileName,
		ScopeType: a.ScopeType, ScopeId: a.ScopeID, CreatedAtEpochMs: epochMS(a.CreatedAt), UpdatedAtEpochMs: epochMS(a.UpdatedAt),
	}
}
