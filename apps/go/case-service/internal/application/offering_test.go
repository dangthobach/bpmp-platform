package application

import (
	"context"
	"testing"
	"time"

	"github.com/google/uuid"
)

type stubOfferingRepo struct {
	offering ServiceOffering
	version  ServiceOfferingVersion
	err      error
}

func (s *stubOfferingRepo) CreateOffering(context.Context, ServiceOffering, *ServiceOfferingVersion, string) (OfferingDetail, error) {
	return OfferingDetail{}, nil
}
func (s *stubOfferingRepo) ListOfferings(context.Context, uuid.UUID, string, string, int) ([]ServiceOffering, error) {
	return nil, nil
}
func (s *stubOfferingRepo) GetOfferingDetail(context.Context, uuid.UUID, uuid.UUID) (OfferingDetail, error) {
	return OfferingDetail{Offering: s.offering}, nil
}
func (s *stubOfferingRepo) CreateOfferingVersion(_ context.Context, v ServiceOfferingVersion) (ServiceOfferingVersion, error) {
	return v, nil
}
func (s *stubOfferingRepo) PublishOfferingVersion(context.Context, uuid.UUID, uuid.UUID, uuid.UUID, string, time.Time) (ServiceOfferingVersion, error) {
	return ServiceOfferingVersion{}, nil
}
func (s *stubOfferingRepo) RetireOfferingVersion(context.Context, uuid.UUID, uuid.UUID, uuid.UUID, string, time.Time) (ServiceOfferingVersion, error) {
	return ServiceOfferingVersion{}, nil
}
func (s *stubOfferingRepo) GetOfferingVersion(context.Context, uuid.UUID, uuid.UUID) (ServiceOfferingVersion, error) {
	return s.version, s.err
}

type captureCaseRepo struct {
	last CreateCommand
}

func (c *captureCaseRepo) Create(_ context.Context, cmd CreateCommand) (CreateResult, error) {
	c.last = cmd
	return CreateResult{Case: Case{
		TenantID:          cmd.Request.TenantID,
		ID:                cmd.CaseID,
		ProjectID:         cmd.Request.ProjectID,
		CustomerRef:       cmd.Request.CustomerRef,
		OfferingID:        cmd.Request.OfferingID,
		OfferingVersionID: cmd.Request.OfferingVersionID,
		WorkflowType:      cmd.Request.WorkflowType,
		WorkflowVersion:   cmd.Request.WorkflowVersion,
		IntakePayload:     cmd.Request.IntakePayload,
	}}, nil
}
func (c *captureCaseRepo) Get(context.Context, uuid.UUID, uuid.UUID) (Case, error) { return Case{}, nil }
func (c *captureCaseRepo) GetView(context.Context, uuid.UUID, uuid.UUID) (CaseView, error) {
	return CaseView{}, nil
}
func (c *captureCaseRepo) Timeline(context.Context, uuid.UUID, uuid.UUID, int64, int) ([]TimelineEntry, error) {
	return nil, nil
}
func (c *captureCaseRepo) ProcessEvents(context.Context, uuid.UUID, uuid.UUID, int64, int) (ProcessEventPage, error) {
	return ProcessEventPage{}, nil
}
func (c *captureCaseRepo) Search(context.Context, uuid.UUID, string, string, time.Time, uuid.UUID, int) (SearchPage, error) {
	return SearchPage{}, nil
}

func TestCreateCaseResolvesPublishedOfferingVersion(t *testing.T) {
	t.Parallel()
	tenantID := uuid.New()
	offeringID := uuid.New()
	versionID := uuid.New()
	repo := &captureCaseRepo{}
	svc, err := NewService(repo, time.Now, uuid.New)
	if err != nil {
		t.Fatal(err)
	}
	svc.WithOfferings(&stubOfferingRepo{
		offering: ServiceOffering{
			TenantID:  tenantID,
			ID:        offeringID,
			ProjectID: "proj-retail-loan",
		},
		version: ServiceOfferingVersion{
			TenantID:        tenantID,
			ID:              versionID,
			OfferingID:      offeringID,
			Status:          "PUBLISHED",
			WorkflowType:    "retail_loan_process",
			WorkflowVersion: "3",
		},
	})

	res, err := svc.Create(context.Background(), CreateRequest{
		TenantID:          tenantID,
		ActorID:           "actor-1",
		IdempotencyKey:    "idem-1",
		CorrelationID:     "corr-1",
		CustomerRef:       "cust-001",
		OfferingVersionID: &versionID,
		WorkflowType:      "client-spoofed",
		WorkflowVersion:   "999",
		IntakePayload:     []byte(`{"loan_amount":500000000,"currency":"VND"}`),
	})
	if err != nil {
		t.Fatalf("Create failed: %v", err)
	}
	if res.Case.ProjectID != "proj-retail-loan" {
		t.Fatalf("expected inherited project_id proj-retail-loan, got %q", res.Case.ProjectID)
	}
	if string(res.Case.IntakePayload) != `{"loan_amount":500000000,"currency":"VND"}` {
		t.Fatalf("unexpected intake_payload: %s", string(res.Case.IntakePayload))
	}
	if res.Case.WorkflowType != "retail_loan_process" || res.Case.WorkflowVersion != "3" {
		t.Fatalf("expected workflow resolved from offering, got %s@%s", res.Case.WorkflowType, res.Case.WorkflowVersion)
	}
	if res.Case.OfferingID == nil || *res.Case.OfferingID != offeringID {
		t.Fatalf("expected offering_id %s, got %v", offeringID, res.Case.OfferingID)
	}
}

func TestCreateCaseRejectsUnpublishedOfferingVersion(t *testing.T) {
	t.Parallel()
	tenantID := uuid.New()
	versionID := uuid.New()
	svc, _ := NewService(&captureCaseRepo{}, time.Now, uuid.New)
	svc.WithOfferings(&stubOfferingRepo{version: ServiceOfferingVersion{
		TenantID: tenantID,
		ID:       versionID,
		Status:   "DRAFT",
	}})

	_, err := svc.Create(context.Background(), CreateRequest{
		TenantID:          tenantID,
		ActorID:           "actor-1",
		IdempotencyKey:    "idem-2",
		CorrelationID:     "corr-2",
		CustomerRef:       "cust-002",
		OfferingVersionID: &versionID,
	})
	if err != ErrConflict {
		t.Fatalf("expected ErrConflict for draft offering, got %v", err)
	}
}

func TestOfferingIntakeModeValidationFailClosed(t *testing.T) {
	now := time.Now().UTC()
	svc, err := NewOfferingService(&stubOfferingRepo{}, func() time.Time { return now }, uuid.New)
	if err != nil {
		t.Fatal(err)
	}
	tenantID, offeringID := uuid.New(), uuid.New()

	// Valid FEDERATED_MFE
	ver, err := svc.CreateVersion(context.Background(), CreateOfferingVersionRequest{
		TenantID: tenantID, OfferingID: offeringID, ActorID: "admin",
		WorkflowType: "sme-loan", WorkflowVersion: "1",
		IntakeMode: IntakeModeFederatedMFE, MFERemoteName: "sme-loan-mfe", MFERoutePath: "/sme-loan/create",
		RequiredCapabilities: []string{"case.create"},
	})
	if err != nil || ver.IntakeMode != IntakeModeFederatedMFE {
		t.Fatalf("expected valid FEDERATED_MFE, got ver=%+v err=%v", ver, err)
	}

	// Open redirect attempt must fail closed
	for _, badPath := range []string{"//evil.example/phish", "/sme/../secret", "https://evil.example/create", "relative/path"} {
		if _, err = svc.CreateVersion(context.Background(), CreateOfferingVersionRequest{
			TenantID: tenantID, OfferingID: offeringID, ActorID: "admin",
			WorkflowType: "sme-loan", WorkflowVersion: "1",
			IntakeMode: IntakeModeFederatedMFE, MFERemoteName: "sme-loan-mfe", MFERoutePath: badPath,
		}); err != ErrInvalid {
			t.Fatalf("expected ErrInvalid for bad mfe_route_path %q, got %v", badPath, err)
		}
	}

	// Non-HTTPS EXTERNAL_URL must fail closed
	if _, err = svc.CreateVersion(context.Background(), CreateOfferingVersionRequest{
		TenantID: tenantID, OfferingID: offeringID, ActorID: "admin",
		WorkflowType: "legacy", WorkflowVersion: "1",
		IntakeMode: IntakeModeExternalURL, ExternalURL: "http://insecure.example/create",
	}); err != ErrInvalid {
		t.Fatalf("expected ErrInvalid for http external_url, got %v", err)
	}
}
