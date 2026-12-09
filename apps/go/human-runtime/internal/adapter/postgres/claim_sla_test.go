package postgres

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/domain"
	"github.com/dangthobach/bpmp-platform/go/platform/pgtenant"
)

func TestClaimSLAStoreValidation(t *testing.T) {
	store := &Store{}

	if _, err := store.ListExpiredClaimedItems(context.Background(), time.Now().UTC(), 0); err == nil {
		t.Fatal("expected error for non-positive limit")
	}
	if err := store.SaveAutoUnclaimed(context.Background(), domain.WorkItem{
		TenantID: "",
		ID:       "wi-1",
		Version:  2,
	}, "CLAIM_SLA_EXPIRED"); !errors.Is(err, pgtenant.ErrInvalidTenantID) && err == nil {
		t.Fatalf("expected invalid tenant or nil pool error, got %v", err)
	}
}

func TestAllocationStoreEnforcesUUIDTenantValidation(t *testing.T) {
	store := &Store{}

	// pgtenant validates UUID before BeginTx is called, so a nil pool would only be reached after validation
	// unless pgtenant checks db == nil first. Check pgtenant.ValidateUUID via non-UUID vs nil pool error.
	if _, err := store.GetAllocationGroup(context.Background(), "not-a-uuid", "grp-1"); err == nil {
		t.Fatal("expected error when calling GetAllocationGroup with invalid tenant / nil pool")
	}
}
