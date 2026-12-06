package postgres

import (
	"context"
	"crypto/sha256"
	"os"
	"path/filepath"
	"sort"
	"testing"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/application"
	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/domain"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgxpool"
)

func TestHumanRuntimeProjectIsolationE2E(t *testing.T) {
	dsn := os.Getenv("HUMAN_RUNTIME_POSTGRES_DSN")
	if dsn == "" {
		t.Skip("HUMAN_RUNTIME_POSTGRES_DSN is not configured")
	}
	ctx := context.Background()
	admin, err := pgxpool.New(ctx, dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer admin.Close()
	schema := "human_proj_e2e_" + uuid.NewString()[:8]
	if _, err = admin.Exec(ctx, "CREATE SCHEMA "+schema); err != nil {
		t.Fatal(err)
	}
	defer func() { _, _ = admin.Exec(ctx, "DROP SCHEMA "+schema+" CASCADE") }()

	cfg, err := pgxpool.ParseConfig(dsn)
	if err != nil {
		t.Fatal(err)
	}
	cfg.ConnConfig.RuntimeParams["search_path"] = schema
	pool, err := pgxpool.NewWithConfig(ctx, cfg)
	if err != nil {
		t.Fatal(err)
	}
	defer pool.Close()

	migrations, err := filepath.Glob("../../../../../../db/human-runtime/migrations/*.sql")
	if err != nil {
		t.Fatal(err)
	}
	sort.Strings(migrations)
	for _, file := range migrations {
		sqlBytes, readErr := os.ReadFile(file)
		if readErr != nil {
			t.Fatal(readErr)
		}
		if _, err = pool.Exec(ctx, string(sqlBytes)); err != nil {
			t.Fatalf("apply %s: %v", filepath.Base(file), err)
		}
	}

	store, err := NewStore(pool)
	if err != nil {
		t.Fatal(err)
	}

	now := time.Now().UTC().Truncate(time.Microsecond)
	d1 := sha256.Sum256([]byte("pol-sme"))
	d2 := sha256.Sum256([]byte("pol-retail"))

	// 1. Upsert project-scoped Assignment Policies for 2 services in same tenant.
	_, _, err = store.UpsertAssignmentPolicy(ctx, domain.AssignmentPolicy{
		TenantID: "tenant-e2e", Reference: "review-sme", WorkflowType: "sme-loan", WorkflowVersion: "1",
		NodeID: "approve", Assignment: domain.Assignment{CandidateGroup: "credit-ops"},
		ConfigVersion: "cfg-1", ProjectID: "proj-sme",
	}, 0, "cmd-pol-1", "idem-pol-1", "corr-1", "admin", now, d1[:])
	if err != nil {
		t.Fatalf("upsert SME assignment policy: %v", err)
	}
	_, _, err = store.UpsertAssignmentPolicy(ctx, domain.AssignmentPolicy{
		TenantID: "tenant-e2e", Reference: "review-retail", WorkflowType: "retail-card", WorkflowVersion: "1",
		NodeID: "approve", Assignment: domain.Assignment{CandidateGroup: "credit-ops"},
		ConfigVersion: "cfg-1", ProjectID: "proj-retail",
	}, 0, "cmd-pol-2", "idem-pol-2", "corr-2", "admin", now, d2[:])
	if err != nil {
		t.Fatalf("upsert Retail assignment policy: %v", err)
	}

	smePolicies, _, err := store.ListAssignmentPolicies(ctx, "tenant-e2e", "", "", "proj-sme", 20, nil)
	if err != nil || len(smePolicies) != 1 || smePolicies[0].ProjectID != "proj-sme" {
		t.Fatalf("expected 1 SME policy, got len=%d err=%v", len(smePolicies), err)
	}

	// 2. Project UserTaskActivated events carrying distinct project_ids from Engine EventMetadata.
	w1, _, err := store.ProjectActivation(ctx, domain.Activation{
		TenantID: "tenant-e2e", EventID: "evt-sme-1", Sequence: 1, InstanceID: "inst-sme-1",
		WorkflowType: "sme-loan", WorkflowVersion: "1", NodeID: "approve", TaskType: "USER",
		AssignmentPolicyRef: "review-sme", ProjectID: "proj-sme", OccurredAt: now,
	})
	if err != nil || w1.ProjectID != "proj-sme" {
		t.Fatalf("project SME work item: project=%q err=%v", w1.ProjectID, err)
	}
	w2, _, err := store.ProjectActivation(ctx, domain.Activation{
		TenantID: "tenant-e2e", EventID: "evt-retail-1", Sequence: 1, InstanceID: "inst-retail-1",
		WorkflowType: "retail-card", WorkflowVersion: "1", NodeID: "approve", TaskType: "USER",
		AssignmentPolicyRef: "review-retail", ProjectID: "proj-retail", OccurredAt: now.Add(time.Second),
	})
	if err != nil || w2.ProjectID != "proj-retail" {
		t.Fatalf("project Retail work item: project=%q err=%v", w2.ProjectID, err)
	}

	// 3. Verify ListWorkItemsFiltered strictly isolates by project_id and GetWorkItemFacets reports ByProject.
	smeItems, _, totalCount, err := store.ListWorkItemsFiltered(
		ctx, "tenant-e2e", "officer-1", []string{"credit-ops"},
		application.WorkItemListScopeAll,
		application.WorkItemFilter{ProjectID: "proj-sme"},
		20, nil,
	)
	if err != nil || totalCount != 1 || len(smeItems) != 1 || smeItems[0].ID != w1.ID {
		t.Fatalf("expected 1 SME work item, got total=%d items=%+v err=%v", totalCount, smeItems, err)
	}
	facets, err := store.GetWorkItemFacets(ctx, "tenant-e2e", "officer-1", []string{"credit-ops"}, false)
	if err != nil || len(facets.ByProject) != 2 {
		t.Fatalf("expected 2 project facets, got %+v err=%v", facets.ByProject, err)
	}
}
