package pgtenant

import (
	"context"
	"errors"
	"testing"
)

type fakeTx struct {
	queries    []string
	args       [][]any
	committed  bool
	rolledBack bool
}

func (f *fakeTx) ExecContext(_ context.Context, query string, args ...any) error {
	f.queries = append(f.queries, query)
	f.args = append(f.args, args)
	return nil
}
func (f *fakeTx) Commit(context.Context) error   { f.committed = true; return nil }
func (f *fakeTx) Rollback(context.Context) error { f.rolledBack = true; return nil }

type fakeDB struct{ tx *fakeTx }

func (d *fakeDB) BeginTx(context.Context) (*fakeTx, error) { return d.tx, nil }

func TestSetLocalTenantEnforcesCanonicalUUIDAndTransactionScope(t *testing.T) {
	tx := &fakeTx{}
	if err := SetLocalTenant(context.Background(), tx, "not-a-uuid"); !errors.Is(err, ErrInvalidTenantID) {
		t.Fatalf("expected ErrInvalidTenantID, got %v", err)
	}
	if len(tx.queries) != 0 {
		t.Fatalf("expected zero SQL executions for invalid UUID, got %d", len(tx.queries))
	}

	const validID = "00000000-0000-4000-8000-000000000001"
	if err := SetLocalTenant(context.Background(), tx, " "+validID+" "); err != nil {
		t.Fatalf("SetLocalTenant failed: %v", err)
	}
	if len(tx.queries) != 1 || tx.queries[0] != `SELECT set_config('app.current_tenant', $1, true)` {
		t.Fatalf("unexpected query: %v", tx.queries)
	}
	if tx.args[0][0] != validID {
		t.Fatalf("expected normalized tenant %q, got %v", validID, tx.args[0][0])
	}
}

func TestWithTenantTxCommitsAndRollsBackCleanly(t *testing.T) {
	const validID = "00000000-0000-4000-8000-000000000001"

	okTx := &fakeTx{}
	if err := WithTenantTx(context.Background(), &fakeDB{tx: okTx}, validID, func(_ context.Context, _ *fakeTx) error {
		return nil
	}); err != nil {
		t.Fatalf("WithTenantTx commit path failed: %v", err)
	}
	if !okTx.committed || okTx.rolledBack || len(okTx.queries) != 1 {
		t.Fatalf("unexpected tx state on commit: %+v", okTx)
	}

	failTx := &fakeTx{}
	wantErr := errors.New("domain failure")
	if err := WithTenantTx(context.Background(), &fakeDB{tx: failTx}, validID, func(_ context.Context, _ *fakeTx) error {
		return wantErr
	}); !errors.Is(err, wantErr) {
		t.Fatalf("expected domain failure, got %v", err)
	}
	if failTx.committed || !failTx.rolledBack {
		t.Fatalf("expected rollback on error, got %+v", failTx)
	}
}
