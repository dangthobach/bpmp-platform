package tasklist

import rego.v1

# METADATA
# scope: document
# compile:
#   unknowns: ["input.task_projections"]
#   mask_rule: data.tasklist.masks

default include := false

# Tier 1: Process-Level Supervisor scope (PROCESS_DEFINITION:READ_USER_TASK)
include if {
	not explicit_deny
	input.task_projections.process_key in input.user.process_read_task_scopes
}

# Tier 2A: Task-Level Property-Based Access Control (assignee)
include if {
	not explicit_deny
	"USER_TASK:READ:assignee" in input.user.capabilities
	input.task_projections.assignee_id == input.user.id
}

# Tier 2B: Task-Level Property-Based Access Control (candidate groups)
include if {
	not explicit_deny
	"USER_TASK:READ:candidateGroups" in input.user.capabilities
	some g in input.user.groups
	g in input.task_projections.candidate_groups
}

# Tier 2C: Case Creator scope (view tasks belonging to cases created by current user)
include if {
	not explicit_deny
	"USER_TASK:READ:caseCreator" in input.user.capabilities
	input.task_projections.case_created_by == input.user.id
}

# Explicit Deny Wins (e.g. DSoD self-approval block on COMPLETE or restricted internal cases)
explicit_deny if {
	input.action == "USER_TASK:COMPLETE"
	"DSOD:NO_SELF_APPROVAL" in input.user.restrictions
	input.task_projections.case_created_by == input.user.id
}

# Default-Deny Column Masking for sensitive Key Profile attributes (PII / Financial)
default masks.task_projections.slot_num_1 := {"replace": {"value": "***"}}
default masks.task_projections.kp_customer_national_id := {"replace": {"value": "XXXX-XXXX"}}

masks.task_projections.slot_num_1 := {} if {
	"KEY_PROFILE:VIEW_FINANCIAL" in input.user.capabilities
}

masks.task_projections.kp_customer_national_id := {} if {
	"KEY_PROFILE:VIEW_PII" in input.user.capabilities
}
