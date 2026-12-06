package postgres

import (
	"context"
	"os"
	"path/filepath"
	"sort"
	"testing"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/projection-service/internal/application"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgxpool"
)

func TestProjectionProjectIsolationE2E(t *testing.T) {
	dsn := os.Getenv("BPMP_PROJECTION_TEST_DSN")
	if dsn == "" {
		t.Skip("BPMP_PROJECTION_TEST_DSN is not configured")
	}
	ctx := context.Background()
	admin, err := pgxpool.New(ctx, dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer admin.Close()
	schema := "proj_iso_e2e_" + uuid.NewString()[:8]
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

	migrations, err := filepath.Glob("../../../../../../db/projection-service/migrations/*.sql")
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

	store, err := New(pool)
	if err != nil {
		t.Fatal(err)
	}

	now := time.Now().UTC().Truncate(time.Millisecond)
	for idx, tc := range []struct {
		instanceID string
		projectID  string
		wfType     string
	}{
		{"inst-sme-1", "proj-sme", "sme-loan"},
		{"inst-retail-1", "proj-retail", "retail-card"},
	} {
		startEvt := application.InstanceEvent{
			EventID: tc.instanceID + "-1", TenantID: "tenant-e2e", ProjectID: tc.projectID,
			InstanceID: tc.instanceID, WorkflowType: tc.wfType, WorkflowVersion: "1",
			Sequence: 1, OccurredAt: now, ConfigVersion: "c1", PolicyVersion: "p1",
			ActorID: "alice", EventType: "workflow_started", Kind: application.EventStarted, NodeID: "start",
		}
		if _, err = store.Apply(ctx, application.KafkaPosition{ConsumerName: "e2e", Topic: "events", Partition: 0, Offset: int64(idx * 2)}, startEvt); err != nil {
			t.Fatalf("apply start %s: %v", tc.instanceID, err)
		}
		doneEvt := startEvt
		doneEvt.EventID = tc.instanceID + "-2"
		doneEvt.Sequence = 2
		doneEvt.OccurredAt = now.Add(time.Second)
		doneEvt.EventType = "workflow_completed"
		doneEvt.Kind = application.EventCompleted
		if _, err = store.Apply(ctx, application.KafkaPosition{ConsumerName: "e2e", Topic: "events", Partition: 0, Offset: int64(idx*2 + 1)}, doneEvt); err != nil {
			t.Fatalf("apply complete %s: %v", tc.instanceID, err)
		}
	}

	gotSME, err := store.Get(ctx, "tenant-e2e", "inst-sme-1")
	if err != nil || gotSME.ProjectID != "proj-sme" {
		t.Fatalf("Get SME instance: project=%q err=%v", gotSME.ProjectID, err)
	}

	rows, err := store.QueryInstances(ctx, application.ProcessQuery{
		TenantID: "tenant-e2e",
		Scope:    application.QueryScopeAll,
		Limit:    20,
		Filter: &application.ProcessExpression{
			Predicate: &application.ProcessPredicate{
				Field:    application.ProcessProjectID,
				Operator: application.CompareEqual,
				Values:   []application.QueryValue{{Kind: application.ValueString, String: "proj-sme"}},
			},
		},
		Sort: []application.ProcessSort{{Field: application.ProcessCompletedAt, Direction: application.SortDescending}},
	})
	if err != nil || len(rows) != 1 || rows[0].Instance.InstanceID != "inst-sme-1" || rows[0].Instance.ProjectID != "proj-sme" {
		t.Fatalf("expected 1 isolated SME process row, got %+v err=%v", rows, err)
	}
}
