package authz

import (
	"fmt"
	"regexp"
	"strings"
)

// Canonical naming regexes aligned with contracts/authz/taxonomy.schema.json and Authorization.md §2.1.
var (
	TenantCodeRegex         = regexp.MustCompile(`^[a-z0-9][a-z0-9_-]{2,30}$`)
	ResourceURNRegex        = regexp.MustCompile(`^urn:[a-z0-9-]+:([a-z0-9_-]+|\*):[a-z0-9-]+:[a-z0-9_]+:[a-zA-Z0-9_/*-]+$`)
	PermissionRegex         = regexp.MustCompile(`^[a-z][a-z0-9_]{1,23}:[a-z][a-z0-9_]{1,31}:[a-z][a-z0-9_]{1,23}$`)
	PermissionWildcardRegex = regexp.MustCompile(`^(\*|[a-z][a-z0-9_]{1,23}):(\*|[a-z][a-z0-9_]{1,31}):(\*|[a-z][a-z0-9_]{1,23})$`)
	CapabilityRegex         = regexp.MustCompile(`^cap:[a-z0-9-]{2,24}:[a-z0-9_]{2,32}:[a-z0-9_]{2,24}$`)
	SystemRoleRegex         = regexp.MustCompile(`^sys:role:[a-z0-9_]+\.[a-z0-9_]+$`)
	CustomRoleRegex         = regexp.MustCompile(`^tnt:[a-z0-9_-]+:role:[a-z0-9_-]{3,40}$`)
	CandidateGroupRegex     = regexp.MustCompile(`^grp:[a-z0-9_-]+:[a-z0-9_.-]{2,48}$`)
)

// DataScope represents the 5 canonical orthogonal data scopes (Authorization.md §3.3).
type DataScope string

const (
	DataScopeSelf       DataScope = "SELF"
	DataScopeOrgUnit    DataScope = "ORG_UNIT"
	DataScopeOrgSubtree DataScope = "ORG_SUBTREE"
	DataScopeCustomSet  DataScope = "CUSTOM_SET"
	DataScopeTenantAll  DataScope = "TENANT_ALL"
)

// StandardVerbs is the canonical 5-group verb dictionary (Authorization.md §2.2).
var StandardVerbs = map[string]struct{}{
	// ODS CRUD
	"list": {}, "read": {}, "create": {}, "update": {}, "delete": {}, "export": {},
	// Business & Sensitive
	"approve": {}, "reject": {}, "submit": {}, "cancel": {}, "archive": {}, "reveal_pii": {},
	// BPMP Process Lifecycle
	"deploy": {}, "read_definition": {}, "start_instance": {}, "read_instance": {},
	"suspend_instance": {}, "cancel_instance": {}, "modify_instance": {},
	"read_user_task": {}, "claim_user_task": {}, "update_user_task": {}, "complete_user_task": {},
	// User Task Lifecycle
	"claim": {}, "unclaim": {}, "assign": {}, "delegate": {}, "resolve": {}, "complete": {}, "escalate": {},
	// IAM & Platform
	"manage": {}, "assign_role": {}, "impersonate": {}, "audit_read": {}, "audit_verify": {},
}

// BuildResourceURN constructs and validates a canonical Resource URN:
// urn:{platform}:{tenant_id}:{domain}:{res_type}:{res_id}
func BuildResourceURN(platform, tenantID, domain, resourceType, resourceID string) (string, error) {
	urn := fmt.Sprintf("urn:%s:%s:%s:%s:%s", platform, tenantID, domain, resourceType, resourceID)
	if !ResourceURNRegex.MatchString(urn) {
		return "", fmt.Errorf("invalid canonical resource URN: %q", urn)
	}
	return urn, nil
}

// ValidatePermission verifies canonical {domain}:{resource}:{verb} syntax and verb taxonomy.
func ValidatePermission(perm string) error {
	if !PermissionRegex.MatchString(perm) {
		return fmt.Errorf("invalid canonical permission %q", perm)
	}
	parts := strings.Split(perm, ":")
	if _, ok := StandardVerbs[parts[2]]; !ok {
		return fmt.Errorf("permission %q uses non-standard verb %q", perm, parts[2])
	}
	return nil
}

// ValidateWildcard enforces Wildcard Governance (§2.3):
//   - Mid-segment globbing (e.g. ods:inv*:delete) is always rejected.
//   - Wildcards in ALLOW are forbidden for custom_role and service_account principals.
func ValidateWildcard(pattern, effect, principalKind string) error {
	if !strings.Contains(pattern, "*") {
		return ValidatePermission(pattern)
	}
	if !PermissionWildcardRegex.MatchString(pattern) {
		return fmt.Errorf("mid-segment wildcard %q is forbidden", pattern)
	}
	if strings.EqualFold(effect, "ALLOW") &&
		(principalKind == "custom_role" || principalKind == "service_account") {
		return fmt.Errorf("wildcard %q is forbidden in ALLOW for %s", pattern, principalKind)
	}
	return nil
}

// LegacyPermissionAliases provides the Phase 1-2 dual-alias transition map (ADG-3).
var LegacyPermissionAliases = map[string]string{
	"workflow.start":                 "bpmp:process_def:start_instance",
	"workflow.suspend":               "bpmp:process_instance:suspend_instance",
	"workflow.resume":                "bpmp:process_instance:modify_instance",
	"workflow.cancel":                "bpmp:process_instance:cancel_instance",
	"workflow.query.all":             "bpmp:process_instance:list",
	"workflow.query.own":             "bpmp:process_instance:list",
	"process.read":                   "bpmp:process_instance:list",
	"task.read":                      "bpmp:user_task:read",
	"task.claim":                     "bpmp:user_task:claim",
	"task.unclaim":                   "bpmp:user_task:unclaim",
	"task.complete":                  "bpmp:user_task:complete",
	"task.delegate":                  "bpmp:user_task:delegate",
	"task.bulk":                      "bpmp:user_task:update",
	"authoring.listProcessModel":     "bpmp:process_def:list",
	"authoring.createProcessModel":   "bpmp:process_def:create",
	"authoring.getProcessModelDraft": "bpmp:process_def:read_definition",
	"authoring.saveProcessModelDraft": "bpmp:process_def:update",
	"authoring.deployProcessModel":   "bpmp:process_def:deploy",
	"case.read":                      "ods:customer_case:read",
	"case.create":                    "ods:customer_case:create",
	"document.read":                  "ods:document:read",
	"document.write":                 "ods:document:update",
	"document.download":              "ods:document:export",
	"document.hold":                  "ods:document:archive",
	"integration.endpoint.read":      "ods:integration_endpoint:read",
	"integration.endpoint.write":     "ods:integration_endpoint:update",
	"mdm.read":                       "ods:master_data:read",
	"mdm.write":                      "ods:master_data:update",
	"mdm.approve":                    "ods:master_data:approve",
	"mdm.publish":                    "ods:master_data:submit",
	"notification.read":              "ods:notification_template:read",
	"notification.manage":            "ods:notification_template:manage",
	"notification.send":              "ods:notification_message:submit",
	"notification.inbox":             "ods:notification_inbox:read",
	"configuration.read":             "platform:configuration:read",
	"configuration.manage":           "platform:configuration:manage",
	"audit.read":                     "platform:audit_log:audit_read",
	"authz.catalog.read":             "iam:policy_catalog:read",
	"authz.catalog.write":            "iam:policy_catalog:update",
	"authz.catalog.publish":          "iam:policy_catalog:deploy",
	"authz.rbac.manage":              "iam:role:manage",
	"tenant.read":                    "platform:tenant:read",
	"tenant.manage":                  "platform:tenant:manage",
	"platform.tenant.read":           "platform:tenant:read",
	"platform.tenant.manage":         "platform:tenant:manage",
	"organization.read":              "iam:org_unit:read",
	"organization.manage":            "iam:org_unit:manage",
}

// ResolveCanonicalPermission normalizes a legacy permission to its canonical form.
// Returns (canonical, wasLegacyAlias).
func ResolveCanonicalPermission(perm string) (string, bool) {
	if canonical, ok := LegacyPermissionAliases[perm]; ok {
		return canonical, true
	}
	return perm, false
}

// HasCanonicalPermission checks whether granted permissions satisfy the required
// canonical permission, supporting legacy aliases during the ADG-3 transition window.
// When onDeprecated is non-nil and a legacy alias matched, onDeprecated(legacyPerm, canonicalPerm) is invoked.
func HasCanonicalPermission(granted []string, requiredCanonical string, onDeprecated func(legacy, canonical string)) bool {
	for _, g := range granted {
		if g == requiredCanonical {
			return true
		}
		if resolved, wasLegacy := ResolveCanonicalPermission(g); wasLegacy && resolved == requiredCanonical {
			if onDeprecated != nil {
				onDeprecated(g, resolved)
			}
			return true
		}
	}
	return false
}
