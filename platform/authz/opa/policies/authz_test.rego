package bpmp.authz_test

import data.bpmp.authz
import data.ods.records.filters
import rego.v1

test_allow_same_tenant_with_org_subtree if {
	authz.allow with input as {
		"subject": {
			"type": "user",
			"id": "usr_1",
			"properties": {
				"tenant_id": "tnt_acme",
				"effective_permissions": ["ods:customer_case:read"],
				"data_scopes": {"ods:customer_case": "ORG_SUBTREE"},
				"subtree_org_unit_ids": ["ou_hq", "ou_hn"],
				"attributes": {},
			},
		},
		"action": {"name": "ods:customer_case:read"},
		"resource": {
			"type": "ods:customer_case",
			"id": "urn:bpmp:tnt_acme:ods:customer_case:case-1",
			"properties": {
				"tenant_id": "tnt_acme",
				"owner_org_unit_id": "ou_hn",
			},
		},
		"context": {},
	}
}

test_deny_cross_tenant if {
	not authz.allow with input as {
		"subject": {
			"type": "user",
			"id": "usr_1",
			"properties": {
				"tenant_id": "tnt_acme",
				"effective_permissions": ["ods:customer_case:read"],
				"data_scopes": {"ods:customer_case": "TENANT_ALL"},
				"attributes": {},
			},
		},
		"action": {"name": "ods:customer_case:read"},
		"resource": {
			"type": "ods:customer_case",
			"id": "urn:bpmp:tnt_beta:ods:customer_case:case-2",
			"properties": {"tenant_id": "tnt_beta"},
		},
		"context": {},
	}
}

test_explicit_deny_overrides_allow if {
	not authz.allow with input as {
		"subject": {
			"type": "user",
			"id": "usr_1",
			"properties": {
				"tenant_id": "tnt_acme",
				"effective_permissions": ["ods:customer_case:read"],
				"denied_permissions": ["ods:customer_case:*"],
				"data_scopes": {"ods:customer_case": "TENANT_ALL"},
				"attributes": {},
			},
		},
		"action": {"name": "ods:customer_case:read"},
		"resource": {
			"type": "ods:customer_case",
			"id": "urn:bpmp:tnt_acme:ods:customer_case:case-1",
			"properties": {"tenant_id": "tnt_acme"},
		},
		"context": {},
	}
}

test_default_deny_pii_masking if {
	m := filters.masks with input as {
		"resource": {"type": "ods:customer_case"},
		"user": {"effective_permissions": ["ods:customer_case:list"]},
	}
	m.records.tax_code.replace.value == "***REDACTED***"
}

test_reveal_pii_unmasks_fields if {
	m := filters.masks with input as {
		"resource": {"type": "ods:customer_case"},
		"user": {"effective_permissions": ["ods:customer_case:list", "ods:customer_case:reveal_pii"]},
	}
	count(m.records.tax_code) == 0
}
