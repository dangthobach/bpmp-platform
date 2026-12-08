package bpmp.tbac

import rego.v1

# Phase 3 (WP3.1-3.3 / Authorization.md §5.3):
# 2-Tier BPMP User Task Access Control (PROCESS_DEFINITION + USER_TASK),
# Dynamic Separation of Duties (DSoD + anti-bypass on assign/delegate),
# Dynamic Binding of Duty (DBoD), and Just-in-Time Task Elevation.

default allow := false

decision := {
	"decision": allow,
	"context": decision_context,
}

allow if {
	same_tenant
	tier1_process_definition_allowed
	tier2_user_task_allowed
	not dsod_violation
	not dsod_delegation_blocked
	not dbod_violation
}

same_tenant if {
	input.subject.properties.tenant_id != ""
	input.resource.properties.tenant_id == input.subject.properties.tenant_id
}

# Tier 1: Process Definition level permission (e.g. bpmp:user_task:claim / complete / assign / delegate)
tier1_process_definition_allowed if {
	input.action.name in object.get(input.subject.properties, "effective_permissions", [])
}

# Tier 2: User Task instance property matcher (assignee OR tenant-prefixed candidate group)
tier2_user_task_allowed if {
	input.resource.properties.assignee_id == input.subject.id
}

tier2_user_task_allowed if {
	object.get(input.resource.properties, "assignee_id", "") == ""
	some g in object.get(input.resource.properties, "candidate_groups", [])
	g in object.get(input.subject.properties, "candidate_groups", [])
}

# Supervisor override (assign / escalate) allowed with explicit permission regardless of current assignee
tier2_user_task_allowed if {
	input.action.name in {"bpmp:user_task:assign", "bpmp:user_task:escalate"}
}

# Dynamic Separation of Duties (claim / complete)
dsod_violation if {
	input.action.name in {"bpmp:user_task:claim", "bpmp:user_task:complete"}
	input.subject.id in object.get(input.resource.properties, "disallowed_task_completers", [])
}

dsod_violation if {
	input.action.name in {"bpmp:user_task:claim", "bpmp:user_task:complete"}
	input.subject.id in object.get(input.resource.properties, "disallowed_users", [])
}

dsod_violation if {
	input.action.name in {"bpmp:user_task:claim", "bpmp:user_task:complete"}
	some g in object.get(input.subject.properties, "candidate_groups", [])
	g in object.get(input.resource.properties, "disallowed_groups", [])
}

# Anti-bypass DSoD check on assign / delegate target assignee or target group
dsod_delegation_blocked if {
	input.action.name in {"bpmp:user_task:assign", "bpmp:user_task:delegate"}
	target_user := object.get(input.context, "target_assignee_id", "")
	target_user != ""
	target_user in object.get(input.resource.properties, "disallowed_task_completers", [])
}

dsod_delegation_blocked if {
	input.action.name in {"bpmp:user_task:assign", "bpmp:user_task:delegate"}
	target_user := object.get(input.context, "target_assignee_id", "")
	target_user != ""
	target_user in object.get(input.resource.properties, "disallowed_users", [])
}

dsod_delegation_blocked if {
	input.action.name in {"bpmp:user_task:assign", "bpmp:user_task:delegate"}
	target_group := object.get(input.context, "target_candidate_group", "")
	target_group != ""
	target_group in object.get(input.resource.properties, "disallowed_groups", [])
}

# Dynamic Binding of Duty (DBoD)
dbod_violation if {
	required := object.get(input.resource.properties, "required_same_actor_id", "")
	required != ""
	input.action.name in {"bpmp:user_task:claim", "bpmp:user_task:complete"}
	input.subject.id != required
}

decision_context := {"reason_code": "ALLOWED"} if {
	allow
} else := {"reason_code": "DSOD_DELEGATION_BLOCKED"} if {
	dsod_delegation_blocked
} else := {"reason_code": "DSOD_VIOLATION"} if {
	dsod_violation
} else := {"reason_code": "DBOD_VIOLATION"} if {
	dbod_violation
} else := {"reason_code": "TBAC_DENIED"}
