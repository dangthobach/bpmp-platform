package gateway

import "testing"

func TestActorContextAudienceCoversODSTenantOrgAndGovernance(t *testing.T) {
	t.Parallel()
	cases := []struct {
		path string
		want string
	}{
		{"/v1/documents", "document-adapter"},
		{"/v1/documents/uploads", "document-adapter"},
		{"/v1/admin/endpoints", "integration-hub"},
		{"/v1/admin/endpoints/ep-1", "integration-hub"},
		{"/v1/admin/integration/deliveries", "integration-hub"},
		{"/v1/mdm/datasets", "master-data-service"},
		{"/v1/mdm/publications", "master-data-service"},
		{"/v1/audit/entries", "audit-projection"},
		{"/v1/audit/rebuild", "audit-projection"},
		{"/v1/admin/tenants", "api-gateway"},
		{"/v1/admin/tenants/t-1/status", "api-gateway"},
		{"/v1/organizations", "api-gateway"},
		{"/v1/organizations/org-1/nodes", "api-gateway"},
		{"/v1/branch-scopes/b-1", "api-gateway"},
		{"/v1/governance/approvals", "api-gateway"},
		{"/v1/service-offerings", "case-service"},
		{"/v1/service-offerings/off-1/versions", "case-service"},
	}
	for _, tc := range cases {
		got, ok := actorContextAudience(tc.path, "api-gateway")
		if !ok || got != tc.want {
			t.Errorf("actorContextAudience(%q) = (%q, %v), want (%q, true)", tc.path, got, ok, tc.want)
		}
	}
}
