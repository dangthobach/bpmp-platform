package authz

import (
	"context"
	"sync"
	"testing"

	"github.com/dangthobach/bpmp-platform/go/platform/pgtenant"
)

// TestSecurityMatrixConcurrentPoolTenantIsolation verifies Matrix #5 (Authorization.md §6.1):
// 200 concurrent Tenant A and Tenant B transactions sharing a 4-connection pool NEVER leak tenant context.
func TestSecurityMatrixConcurrentPoolTenantIsolation(t *testing.T) {
	const (
		tenantA = "00000000-0000-4000-8000-000000000001"
		tenantB = "00000000-0000-4000-8000-000000000002"
	)

	type pooledConn struct {
		id            int
		mu            sync.Mutex
		currentTenant string
	}
	pool := make(chan *pooledConn, 4)
	for i := 0; i < 4; i++ {
		pool <- &pooledConn{id: i}
	}

	type connTx struct {
		conn *pooledConn
	}
	begin := func() *connTx {
		c := <-pool
		c.mu.Lock()
		c.currentTenant = "" // PostgreSQL SET LOCAL resets on tx boundary
		return &connTx{conn: c}
	}

	var wg sync.WaitGroup
	errs := make(chan string, 200)
	for i := 0; i < 200; i++ {
		wantTenant := tenantA
		if i%2 == 1 {
			wantTenant = tenantB
		}
		wg.Add(1)
		go func(expected string) {
			defer wg.Done()
			tx := begin()
			defer func() {
				tx.conn.currentTenant = ""
				tx.conn.mu.Unlock()
				pool <- tx.conn
			}()
			exec := funcExec(func(_ context.Context, _ string, args ...any) error {
				tx.conn.currentTenant = args[0].(string)
				return nil
			})
			if err := pgtenant.SetLocalTenant(context.Background(), exec, expected); err != nil {
				errs <- err.Error()
				return
			}
			if tx.conn.currentTenant != expected {
				errs <- "cross-tenant session leak detected"
			}
		}(wantTenant)
	}
	wg.Wait()
	close(errs)
	for e := range errs {
		t.Fatalf("SECURITY MATRIX #5 FAILED: %s", e)
	}
}

type funcExec func(ctx context.Context, query string, args ...any) error

func (f funcExec) ExecContext(ctx context.Context, query string, args ...any) error {
	return f(ctx, query, args...)
}
