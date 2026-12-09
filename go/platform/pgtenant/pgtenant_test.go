package pgtenant

import (
	"context"
	"errors"
	"testing"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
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

type fakePgxTx struct {
	pgx.Tx
	queries    []string
	args       [][]any
	committed  bool
	rolledBack bool
}

func (f *fakePgxTx) Exec(_ context.Context, sql string, arguments ...any) (pgconn.CommandTag, error) {
	f.queries = append(f.queries, sql)
	f.args = append(f.args, arguments)
	return pgconn.CommandTag{}, nil
}
func (f *fakePgxTx) Commit(context.Context) error   { f.committed = true; return nil }
func (f *fakePgxTx) Rollback(context.Context) error { f.rolledBack = true; return nil }

type fakePgxBeginner struct {
	tx       *fakePgxTx
	lastOpts pgx.TxOptions
}

func (b *fakePgxBeginner) BeginTx(_ context.Context, opts pgx.TxOptions) (pgx.Tx, error) {
	b.lastOpts = opts
	return b.tx, nil
}

func TestValidateTenantIdentifierAndPgxHelpers(t *testing.T) {
	if _, err := ValidateTenantIdentifier(""); !errors.Is(err, ErrInvalidTenantID) {
		t.Fatalf("expected ErrInvalidTenantID for empty identifier, got %v", err)
	}
	if _, err := ValidateTenantIdentifier("tenant; DROP TABLE users"); !errors.Is(err, ErrInvalidTenantID) {
		t.Fatalf("expected ErrInvalidTenantID for SQL-like identifier, got %v", err)
	}
	got, err := ValidateTenantIdentifier(" tenant-bank_01:vn ")
	if err != nil || got != "tenant-bank_01:vn" {
		t.Fatalf("unexpected ValidateTenantIdentifier result: %q, %v", got, err)
	}

	const validUUID = "00000000-0000-4000-8000-0000000000AB"
	gotUUID, err := ValidateTenantIdentifier(validUUID)
	if err != nil || gotUUID != "00000000-0000-4000-8000-0000000000ab" {
		t.Fatalf("expected lowercased UUID, got %q, %v", gotUUID, err)
	}

	tx := &fakePgxTx{}
	db := &fakePgxBeginner{tx: tx}
	if err := WithPgxTenantTx(context.Background(), db, validUUID, func(_ context.Context, _ pgx.Tx) error {
		return nil
	}); err != nil {
		t.Fatalf("WithPgxTenantTx failed: %v", err)
	}
	if !tx.committed || tx.rolledBack || len(tx.queries) != 1 || tx.queries[0] != SetLocalTenantSQL {
		t.Fatalf("unexpected pgx tx state: %+v", tx)
	}
	if tx.args[0][0] != "00000000-0000-4000-8000-0000000000ab" {
		t.Fatalf("unexpected bound tenant: %v", tx.args[0][0])
	}

	readTx := &fakePgxTx{}
	readDB := &fakePgxBeginner{tx: readTx}
	if err := WithPgxTenantIdentifierReadTx(context.Background(), readDB, "tenant-a", func(_ context.Context, _ pgx.Tx) error {
		return nil
	}); err != nil {
		t.Fatalf("WithPgxTenantIdentifierReadTx failed: %v", err)
	}
	if readDB.lastOpts.AccessMode != pgx.ReadOnly || !readTx.rolledBack || readTx.committed {
		t.Fatalf("expected ReadOnly tx rollback, opts=%+v tx=%+v", readDB.lastOpts, readTx)
	}
}
