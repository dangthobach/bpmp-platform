package authz

import "testing"

func TestCanonicalValidatorsAndWildcardGovernance(t *testing.T) {
	if err := ValidatePermission("ods:invoice:read"); err != nil {
		t.Fatalf("expected valid permission, got %v", err)
	}
	if err := ValidatePermission("ods:invoice:fetch"); err == nil {
		t.Fatal("expected non-standard verb 'fetch' to be rejected")
	}
	if err := ValidatePermission("authoring.listProcessModel"); err == nil {
		t.Fatal("expected legacy dot/camelCase permission to be rejected by strict validator")
	}

	// Wildcard Governance (§2.3)
	if err := ValidateWildcard("ods:inv*:delete", "DENY", "system_role"); err == nil {
		t.Fatal("expected mid-segment globbing to be rejected")
	}
	if err := ValidateWildcard("ods:invoice:*", "ALLOW", "custom_role"); err == nil {
		t.Fatal("expected wildcard in ALLOW for custom_role to be rejected")
	}
	if err := ValidateWildcard("ods:invoice:*", "ALLOW", "service_account"); err == nil {
		t.Fatal("expected wildcard in ALLOW for service_account to be rejected")
	}
	if err := ValidateWildcard("ods:billing:*", "DENY", "custom_role"); err != nil {
		t.Fatalf("expected wildcard in DENY to be allowed, got %v", err)
	}

	urn, err := BuildResourceURN("bpmp", "tnt_acme_vn", "ods", "invoice", "inv-9981")
	if err != nil || urn != "urn:bpmp:tnt_acme_vn:ods:invoice:inv-9981" {
		t.Fatalf("unexpected URN result: %q err=%v", urn, err)
	}
	if !CapabilityRegex.MatchString("cap:mfe-tasklist:inbox:claim") {
		t.Fatal("expected valid capability")
	}
	if !SystemRoleRegex.MatchString("sys:role:tenant.admin") {
		t.Fatal("expected valid system role")
	}
	if !CustomRoleRegex.MatchString("tnt:tnt_acme:role:fin_checker_l2") {
		t.Fatal("expected valid custom role")
	}
	if !CandidateGroupRegex.MatchString("grp:tnt_acme:dept.finance.approvers") {
		t.Fatal("expected valid candidate group")
	}
}

func TestDualAliasPermissionResolution(t *testing.T) {
	var deprecatedSeen string
	ok := HasCanonicalPermission([]string{"authoring.listProcessModel"}, "bpmp:process_def:list", func(legacy, canonical string) {
		deprecatedSeen = legacy + "->" + canonical
	})
	if !ok || deprecatedSeen != "authoring.listProcessModel->bpmp:process_def:list" {
		t.Fatalf("expected legacy alias match, ok=%v seen=%q", ok, deprecatedSeen)
	}
	if HasCanonicalPermission([]string{"task.read"}, "ods:customer_case:create", nil) {
		t.Fatal("expected unrelated permission to be denied")
	}
}
