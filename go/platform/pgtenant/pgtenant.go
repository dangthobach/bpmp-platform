package pgtenant

import (
	"context"
	"errors"
	"fmt"
	"regexp"
	"strings"
)

// SettingName is the canonical PostgreSQL session variable read by FORCE RLS policies.
const SettingName = "app.current_tenant"

// SetLocalTenantSQL binds SettingName transaction-locally so PgBouncer transaction pooling cannot leak tenant state.
const SetLocalTenantSQL = `SELECT set_config('app.current_tenant', $1, true)`

var (
	uuidRegex       = regexp.MustCompile(`^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$`)
	identifierRegex = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$`)
)

// ErrInvalidTenantID indicates a missing or malformed tenant identifier.
var ErrInvalidTenantID = errors.New("pgtenant: invalid tenant_id")

// Execer abstracts a transaction-scoped SQL executor (compatible with pgx.Tx, *sql.Tx, etc.).
type Execer interface {
	ExecContext(ctx context.Context, query string, args ...any) error
}

// ValidateUUID enforces canonical RFC 4122 UUID formatting for tenant_id.
func ValidateUUID(tenantID string) (string, error) {
	trimmed := strings.TrimSpace(tenantID)
	if !uuidRegex.MatchString(trimmed) {
		return "", fmt.Errorf("%w: %q is not a canonical UUID", ErrInvalidTenantID, tenantID)
	}
	return strings.ToLower(trimmed), nil
}

// ValidateTenantIdentifier validates a non-empty tenant identifier for services whose
// tenant_id column is TEXT (accepts canonical UUIDs lowercased as well as safe ASCII identifiers).
func ValidateTenantIdentifier(tenantID string) (string, error) {
	trimmed := strings.TrimSpace(tenantID)
	if uuidRegex.MatchString(trimmed) {
		return strings.ToLower(trimmed), nil
	}
	if !identifierRegex.MatchString(trimmed) {
		return "", fmt.Errorf("%w: %q is not a valid tenant identifier", ErrInvalidTenantID, tenantID)
	}
	return trimmed, nil
}

// SetLocalTenant binds app.current_tenant transaction-locally (`is_local = true`) so
// PgBouncer transaction-mode connection pooling can never leak tenant state across requests.
func SetLocalTenant(ctx context.Context, tx Execer, tenantID string) error {
	if tx == nil {
		return errors.New("pgtenant: transaction executor is nil")
	}
	normalized, err := ValidateUUID(tenantID)
	if err != nil {
		return err
	}
	return tx.ExecContext(ctx, SetLocalTenantSQL, normalized)
}

// SetLocalTenantIdentifier binds app.current_tenant transaction-locally for TEXT tenant_id schemas.
func SetLocalTenantIdentifier(ctx context.Context, tx Execer, tenantID string) error {
	if tx == nil {
		return errors.New("pgtenant: transaction executor is nil")
	}
	normalized, err := ValidateTenantIdentifier(tenantID)
	if err != nil {
		return err
	}
	return tx.ExecContext(ctx, SetLocalTenantSQL, normalized)
}

// TxStarter represents a database pool capable of starting a transaction.
type TxStarter[T any] interface {
	BeginTx(ctx context.Context) (T, error)
}

// TxLifecycle represents commit/rollback operations on a transaction.
type TxLifecycle interface {
	Execer
	Commit(ctx context.Context) error
	Rollback(ctx context.Context) error
}

// WithTenantTx starts a transaction, binds SET LOCAL app.current_tenant, invokes fn,
// and commits on success or rolls back on error/panic.
func WithTenantTx[T TxLifecycle](ctx context.Context, db TxStarter[T], tenantID string, fn func(ctx context.Context, tx T) error) (err error) {
	if db == nil {
		return errors.New("pgtenant: db starter is nil")
	}
	if _, err = ValidateUUID(tenantID); err != nil {
		return err
	}
	tx, err := db.BeginTx(ctx)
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
	if err = SetLocalTenant(ctx, tx, tenantID); err != nil {
		return err
	}
	if err = fn(ctx, tx); err != nil {
		return err
	}
	return tx.Commit(ctx)
}
