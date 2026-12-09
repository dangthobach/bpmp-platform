package pgtenant

import (
	"context"
	"errors"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
	"github.com/jackc/pgx/v5/pgxpool"
)

// PgxExecer matches pgx.Tx and *pgxpool.Conn for transaction-local RLS binding.
type PgxExecer interface {
	Exec(ctx context.Context, sql string, arguments ...any) (pgconn.CommandTag, error)
}

// PgxBeginner matches *pgxpool.Pool and *pgx.Conn.
type PgxBeginner interface {
	BeginTx(ctx context.Context, txOptions pgx.TxOptions) (pgx.Tx, error)
}

var _ PgxBeginner = (*pgxpool.Pool)(nil)

// BindPgxTenant binds a canonical UUID tenant_id to an active pgx transaction via SET LOCAL.
func BindPgxTenant(ctx context.Context, tx PgxExecer, tenantID string) error {
	if tx == nil {
		return errors.New("pgtenant: pgx transaction is nil")
	}
	normalized, err := ValidateUUID(tenantID)
	if err != nil {
		return err
	}
	_, err = tx.Exec(ctx, SetLocalTenantSQL, normalized)
	return err
}

// BindPgxTenantIdentifier binds a validated tenant identifier (UUID or safe text) to an active pgx transaction.
func BindPgxTenantIdentifier(ctx context.Context, tx PgxExecer, tenantID string) error {
	if tx == nil {
		return errors.New("pgtenant: pgx transaction is nil")
	}
	normalized, err := ValidateTenantIdentifier(tenantID)
	if err != nil {
		return err
	}
	_, err = tx.Exec(ctx, SetLocalTenantSQL, normalized)
	return err
}

// BeginPgxTenantTx begins a pgx transaction and binds a canonical UUID tenant_id via SET LOCAL.
func BeginPgxTenantTx(ctx context.Context, db PgxBeginner, tenantID string, opts pgx.TxOptions) (pgx.Tx, error) {
	if db == nil {
		return nil, errors.New("pgtenant: pgx pool is nil")
	}
	normalized, err := ValidateUUID(tenantID)
	if err != nil {
		return nil, err
	}
	tx, err := db.BeginTx(ctx, opts)
	if err != nil {
		return nil, err
	}
	if _, err = tx.Exec(ctx, SetLocalTenantSQL, normalized); err != nil {
		_ = tx.Rollback(ctx)
		return nil, err
	}
	return tx, nil
}

// BeginPgxTenantIdentifierTx begins a pgx transaction and binds a validated tenant identifier via SET LOCAL.
func BeginPgxTenantIdentifierTx(ctx context.Context, db PgxBeginner, tenantID string, opts pgx.TxOptions) (pgx.Tx, error) {
	if db == nil {
		return nil, errors.New("pgtenant: pgx pool is nil")
	}
	normalized, err := ValidateTenantIdentifier(tenantID)
	if err != nil {
		return nil, err
	}
	tx, err := db.BeginTx(ctx, opts)
	if err != nil {
		return nil, err
	}
	if _, err = tx.Exec(ctx, SetLocalTenantSQL, normalized); err != nil {
		_ = tx.Rollback(ctx)
		return nil, err
	}
	return tx, nil
}

// WithPgxTenantTx executes fn inside a pgx transaction bound to a canonical UUID tenant_id.
func WithPgxTenantTx(ctx context.Context, db PgxBeginner, tenantID string, fn func(ctx context.Context, tx pgx.Tx) error) (err error) {
	tx, err := BeginPgxTenantTx(ctx, db, tenantID, pgx.TxOptions{})
	if err != nil {
		return err
	}
	defer func() {
		if r := recover(); r != nil {
			_ = tx.Rollback(ctx)
			panic(r)
		}
		if err != nil {
			_ = tx.Rollback(ctx)
		}
	}()
	if err = fn(ctx, tx); err != nil {
		return err
	}
	return tx.Commit(ctx)
}

// WithPgxTenantReadTx executes fn inside a read-only pgx transaction bound to a canonical UUID tenant_id.
func WithPgxTenantReadTx(ctx context.Context, db PgxBeginner, tenantID string, fn func(ctx context.Context, tx pgx.Tx) error) (err error) {
	tx, err := BeginPgxTenantTx(ctx, db, tenantID, pgx.TxOptions{AccessMode: pgx.ReadOnly})
	if err != nil {
		return err
	}
	defer func() {
		_ = tx.Rollback(ctx)
	}()
	return fn(ctx, tx)
}

// WithPgxTenantIdentifierTx executes fn inside a pgx transaction bound to a TEXT tenant identifier.
func WithPgxTenantIdentifierTx(ctx context.Context, db PgxBeginner, tenantID string, fn func(ctx context.Context, tx pgx.Tx) error) (err error) {
	tx, err := BeginPgxTenantIdentifierTx(ctx, db, tenantID, pgx.TxOptions{})
	if err != nil {
		return err
	}
	defer func() {
		if r := recover(); r != nil {
			_ = tx.Rollback(ctx)
			panic(r)
		}
		if err != nil {
			_ = tx.Rollback(ctx)
		}
	}()
	if err = fn(ctx, tx); err != nil {
		return err
	}
	return tx.Commit(ctx)
}

// WithPgxTenantIdentifierReadTx executes fn inside a read-only pgx transaction bound to a TEXT tenant identifier.
func WithPgxTenantIdentifierReadTx(ctx context.Context, db PgxBeginner, tenantID string, fn func(ctx context.Context, tx pgx.Tx) error) (err error) {
	tx, err := BeginPgxTenantIdentifierTx(ctx, db, tenantID, pgx.TxOptions{AccessMode: pgx.ReadOnly})
	if err != nil {
		return err
	}
	defer func() {
		_ = tx.Rollback(ctx)
	}()
	return fn(ctx, tx)
}
