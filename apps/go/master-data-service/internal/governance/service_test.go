package governance

import (
	"errors"
	"strings"
	"testing"
)

func TestMDMGovernance_MakerCheckerSearchAndExport(t *testing.T) {
	svc := NewService()

	cr, err := svc.CreateChangeRequest("t1", "BRANCHES", "INSERT", "maker-1", "add HN branch", []map[string]any{
		{"code": "HN01", "name": "Hanoi Main", "limit": 500},
		{"code": "SG01", "name": "Saigon Central", "limit": 900},
	})
	if err != nil || cr.Status != "DRAFT" {
		t.Fatalf("expected DRAFT, got %+v err=%v", cr, err)
	}
	if _, err = svc.SubmitChangeRequest("t1", cr.ID, "maker-1"); err != nil {
		t.Fatalf("submit: %v", err)
	}
	// Self-approval must fail
	if _, err = svc.DecideChangeRequest("t1", cr.ID, "maker-1", "APPROVE", "self"); !errors.Is(err, ErrSelfApproval) {
		t.Fatalf("expected ErrSelfApproval, got %v", err)
	}
	// Checker approves -> records become live
	approved, err := svc.DecideChangeRequest("t1", cr.ID, "checker-1", "APPROVE", "ok")
	if err != nil || approved.Status != "APPROVED" {
		t.Fatalf("expected APPROVED, got %+v err=%v", approved, err)
	}

	// Advanced search
	found := svc.AdvancedSearch("t1", "BRANCHES", []SearchCondition{
		{Field: "name", Operator: "contains", Value: "saigon"},
		{Field: "limit", Operator: "gt", Value: 600},
	})
	if len(found) != 1 || found[0]["code"] != "SG01" {
		t.Fatalf("unexpected search results: %+v", found)
	}

	// Export CSV
	csvBytes, err := svc.ExportCSV("t1", "BRANCHES", nil)
	if err != nil || !strings.Contains(string(csvBytes), "HN01") || !strings.Contains(string(csvBytes), "SG01") {
		t.Fatalf("unexpected CSV export: %s err=%v", string(csvBytes), err)
	}
	if len(svc.ListAudit("t1", "BRANCHES")) != 1 {
		t.Fatalf("expected 1 audit record")
	}
}
