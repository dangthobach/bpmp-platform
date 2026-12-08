package bpmp.authz

import rego.v1

# Canonical 3-dimensional Multi-Tenant Policy Engine (Authorization.md §3.3)
#  - Default Deny (Fail-Closed)
#  - Explicit DENY always overrides ALLOW
#  - Custom Roles are strictly clamped by Tenant Permission Boundary
#  - Orthogonal Data Scopes: SELF, ORG_UNIT, ORG_SUBTREE, CUSTOM_SET, TENANT_ALL
#  - ABAC Dynamic User Attributes + Task Elevation via active_task_id

default allow := false

decision := {
	"decision": allow,
	"context": decision_context,
}

allow if {
	tenant_isolation_ok
	not explicit_deny
	action_permitted
	scope_permitted
	abac_permitted
}

tenant_isolation_ok if {
	input.subject.properties.tenant_id != ""
	input.resource.properties.tenant_id == input.subject.properties.tenant_id
}

# Explicit DENY rule (wildcards allowed in DENY guardrails per §2.3)
explicit_deny if {
	some denied in object.get(input.subject.properties, "denied_permissions", [])
	permission_matches(denied, input.action.name)
}

explicit_deny if {
	tenant_id := input.subject.properties.tenant_id
	some denied in object.get(data.tenant_guardrails[tenant_id], "deny_permissions", [])
	permission_matches(denied, input.action.name)
}

# Permission Boundary clamping: Custom Roles cannot exceed Tenant Permission Boundary
within_tenant_boundary(perm) if {
	tenant_id := input.subject.properties.tenant_id
	boundary := object.get(data.tenant_boundaries, tenant_id, [])
	count(boundary) == 0
}

within_tenant_boundary(perm) if {
	tenant_id := input.subject.properties.tenant_id
	some allowed_bound in object.get(data.tenant_boundaries, tenant_id, [])
	permission_matches(allowed_bound, perm)
}

action_permitted if {
	some granted in object.get(input.subject.properties, "effective_permissions", [])
	granted == input.action.name
	within_tenant_boundary(input.action.name)
}

# Just-in-Time Task Elevation: allow temporary scoped access on bound ODS resource while task is CLAIMED
action_permitted if {
	task_id := object.get(input.context, "active_task_id", "")
	task_id != ""
	task := data.active_tasks[input.subject.properties.tenant_id][task_id]
	task.status == "CLAIMED"
	task.assignee_id == input.subject.id
	task.bound_resource_urn == input.resource.id
	input.action.name in task.elevated_permissions
}

# Orthogonal Data Scopes (§3.3)
scope_permitted if {
	scope := effective_scope
	scope == "TENANT_ALL"
}

scope_permitted if {
	scope := effective_scope
	scope == "SELF"
	input.resource.properties.created_by == input.subject.id
}

scope_permitted if {
	scope := effective_scope
	scope == "ORG_UNIT"
	input.resource.properties.owner_org_unit_id in object.get(input.subject.properties, "org_unit_ids", [])
}

scope_permitted if {
	scope := effective_scope
	scope == "ORG_SUBTREE"
	input.resource.properties.owner_org_unit_id in object.get(input.subject.properties, "subtree_org_unit_ids", [])
}

scope_permitted if {
	scope := effective_scope
	scope == "CUSTOM_SET"
	input.resource.id in object.get(input.subject.properties, "custom_resource_urns", [])
}

# If a resource does not declare ownership attributes (e.g. collection-level create/list),
# allow TENANT_ALL or fall back when no owner_org_unit_id / created_by exists on the resource.
scope_permitted if {
	not input.resource.properties.owner_org_unit_id
	not input.resource.properties.created_by
}

effective_scope := scope if {
	scopes := object.get(input.subject.properties, "data_scopes", {})
	scope := scopes[input.resource.type]
} else := "TENANT_ALL"

abac_permitted if {
	not amount_limit_exceeded
}

amount_limit_exceeded if {
	limit := object.get(input.subject.properties.attributes, "approval_limit_vnd", null)
	limit != null
	amount := object.get(input.resource.properties, "amount_vnd", 0)
	amount > limit
}

# Full-segment wildcard matcher only (never mid-segment globbing)
permission_matches(pattern, actual) if {
	pattern == actual
}

permission_matches(pattern, actual) if {
	p_parts := split(pattern, ":")
	a_parts := split(actual, ":")
	count(p_parts) == 3
	count(a_parts) == 3
	segment_match(p_parts[0], a_parts[0])
	segment_match(p_parts[1], a_parts[1])
	segment_match(p_parts[2], a_parts[2])
}

segment_match("*", _)
segment_match(x, x)

decision_context := {"reason_code": "ALLOWED"} if {
	allow
} else := {"reason_code": "TENANT_MISMATCH"} if {
	not tenant_isolation_ok
} else := {"reason_code": "EXPLICIT_DENY"} if {
	explicit_deny
} else := {"reason_code": "ABAC_LIMIT_EXCEEDED"} if {
	amount_limit_exceeded
} else := {"reason_code": "MISSING_PERMISSION_OR_SCOPE"}
