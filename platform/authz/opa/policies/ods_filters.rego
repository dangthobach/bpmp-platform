package ods.records.filters

import rego.v1

# METADATA
# scope: document
# compile:
#   unknowns: ["input.records"]
#   mask_rule: data.ods.records.filters.masks

default include := false

# Branch 1: Full tenant scope (still enforced by PostgreSQL FORCE RLS)
include if {
	input.action.name in input.user.effective_permissions
	input.user.data_scopes[input.resource.type] == "TENANT_ALL"
}

# Branch 2: Org Subtree scope (compiled into residual SQL WHERE IN (...))
include if {
	input.action.name in input.user.effective_permissions
	input.user.data_scopes[input.resource.type] == "ORG_SUBTREE"
	input.records.owner_org_unit_id in input.user.subtree_org_unit_ids
}

# Branch 3: Exact Org Unit scope
include if {
	input.action.name in input.user.effective_permissions
	input.user.data_scopes[input.resource.type] == "ORG_UNIT"
	input.records.owner_org_unit_id in input.user.org_unit_ids
}

# Branch 4: Self-created records only
include if {
	input.action.name in input.user.effective_permissions
	input.user.data_scopes[input.resource.type] == "SELF"
	input.records.created_by == input.user.sub
}

# Default-Deny Field Masking (Authorization.md §3.3)
default masks.records.tax_code := {"replace": {"value": "***REDACTED***"}}
default masks.records.national_id := {"replace": {"value": "***REDACTED***"}}
default masks.records.bank_account := {"replace": {"value": "****-****"}}
default masks.records.phone_number := {"replace": {"value": "***-***-****"}}

masks.records.tax_code := {} if {
	has_reveal_pii
}

masks.records.national_id := {} if {
	has_reveal_pii
}

masks.records.bank_account := {} if {
	has_reveal_pii
}

masks.records.phone_number := {} if {
	has_reveal_pii
}

has_reveal_pii if {
	reveal_perm := sprintf("%s:reveal_pii", [input.resource.type])
	reveal_perm in input.user.effective_permissions
}
