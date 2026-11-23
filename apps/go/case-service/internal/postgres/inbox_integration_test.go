package postgres

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"runtime"
	"sync"
	"testing"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/case-service/internal/application"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

func TestApplyInboxReceiptAndEffectsCommitTogether(t *testing.T) {
	dsn := os.Getenv("CASE_SERVICE_POSTGRES_DSN")
	if dsn == "" {
		t.Skip("CASE_SERVICE_POSTGRES_DSN is not configured")
	}
	ctx := context.Background()
	admin, err := pgxpool.New(ctx, dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer admin.Close()
	schema := "case_inbox_it_" + uuid.NewString()[:8]
	if _, err = admin.Exec(ctx, "CREATE SCHEMA "+schema); err != nil {
		t.Fatal(err)
	}
	defer func() { _, _ = admin.Exec(ctx, "DROP SCHEMA "+schema+" CASCADE") }()
	config, err := pgxpool.ParseConfig(dsn)
	if err != nil {
		t.Fatal(err)
	}
	config.ConnConfig.RuntimeParams["search_path"] = schema
	pool, err := pgxpool.NewWithConfig(ctx, config)
	if err != nil {
		t.Fatal(err)
	}
	defer pool.Close()
	_, filename, _, ok := runtime.Caller(0)
	if !ok {
		t.Fatal("resolve migration path")
	}
	migration := filepath.Clean(filepath.Join(filepath.Dir(filename), "../../../../../db/case-service/migrations/001_case_foundation.sql"))
	contents, err := os.ReadFile(migration)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = pool.Exec(ctx, string(contents)); err != nil {
		t.Fatal(err)
	}
	if _, err = pool.Exec(ctx, `CREATE TABLE inbox_effects (tenant_id uuid NOT NULL, event_id text NOT NULL)`); err != nil {
		t.Fatal(err)
	}
	store, err := New(pool)
	if err != nil {
		t.Fatal(err)
	}
	event := application.InboxEvent{TenantID: uuid.New(), Source: "engine", EventID: "event-1", Payload: []byte(`{"status":"ACTIVE"}`), AppliedAt: time.Now()}
	apply := func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `INSERT INTO inbox_effects (tenant_id,event_id) VALUES ($1,$2)`, event.TenantID, event.EventID)
		return err
	}
	const callers = 8
	var wg sync.WaitGroup
	applied := make([]bool, callers)
	errorsByCaller := make([]error, callers)
	for i := range applied {
		wg.Add(1)
		go func(i int) { defer wg.Done(); applied[i], errorsByCaller[i] = store.ApplyInbox(ctx, event, apply) }(i)
	}
	wg.Wait()
	fresh := 0
	for i := range applied {
		if errorsByCaller[i] != nil {
			t.Fatalf("caller %d: %v", i, errorsByCaller[i])
		}
		if applied[i] {
			fresh++
		}
	}
	if fresh != 1 {
		t.Fatalf("expected one effect, got %d", fresh)
	}
	var receipts, effects int
	if err = pool.QueryRow(ctx, `SELECT count(*) FROM case_inbox WHERE tenant_id=$1`, event.TenantID).Scan(&receipts); err != nil {
		t.Fatal(err)
	}
	if err = pool.QueryRow(ctx, `SELECT count(*) FROM inbox_effects WHERE tenant_id=$1`, event.TenantID).Scan(&effects); err != nil {
		t.Fatal(err)
	}
	if receipts != 1 || effects != 1 {
		t.Fatalf("receipt/effect counts: %d/%d", receipts, effects)
	}
	changed := event
	changed.Payload = []byte(`{"status":"CLOSED"}`)
	if _, err = store.ApplyInbox(ctx, changed, apply); !errors.Is(err, application.ErrConflict) {
		t.Fatalf("changed replay: %v", err)
	}
	failed := event
	failed.EventID = "event-2"
	want := errors.New("effect failed")
	if _, err = store.ApplyInbox(ctx, failed, func(context.Context, pgx.Tx) error { return want }); !errors.Is(err, want) {
		t.Fatalf("effect failure: %v", err)
	}
	if err = pool.QueryRow(ctx, `SELECT count(*) FROM case_inbox WHERE tenant_id=$1 AND event_id=$2`, failed.TenantID, failed.EventID).Scan(&receipts); err != nil {
		t.Fatal(err)
	}
	if receipts != 0 {
		t.Fatal("failed effect left an inbox receipt")
	}
	if appliedOnce, err := store.ApplyInbox(ctx, failed, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `INSERT INTO inbox_effects (tenant_id,event_id) VALUES ($1,$2)`, failed.TenantID, failed.EventID)
		return err
	}); err != nil || !appliedOnce {
		t.Fatalf("retry after rollback: applied=%v err=%v", appliedOnce, err)
	}
	otherTenant := event
	otherTenant.TenantID = uuid.New()
	if appliedOnce, err := store.ApplyInbox(ctx, otherTenant, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `INSERT INTO inbox_effects (tenant_id,event_id) VALUES ($1,$2)`, otherTenant.TenantID, otherTenant.EventID)
		return err
	}); err != nil || !appliedOnce {
		t.Fatalf("other tenant: applied=%v err=%v", appliedOnce, err)
	}
}
