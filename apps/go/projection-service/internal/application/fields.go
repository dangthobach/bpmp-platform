package application

import "fmt"

// FieldNames is the versioned read-model vocabulary, not SQL column names.
var FieldNames = []string{"tenant_id", "instance_id", "workflow_type", "workflow_version", "status", "active_node_id", "last_event_sequence", "started_at_epoch_ms", "updated_at_epoch_ms", "completed_at_epoch_ms", "duration_ms", "event_count", "config_version", "policy_version", "is_deleted", "version", "initiator_actor_id", "event_type", "event_node_id", "event_actor_id", "event_sequence", "event_occurred_at", "event_config_version", "event_policy_version"}

func ProcessFieldName(field ProcessField) string {
	names := map[ProcessField]string{ProcessInstanceID: "instance_id", ProcessWorkflowType: "workflow_type", ProcessWorkflowVersion: "workflow_version", ProcessStatus: "status", ProcessActiveNodeID: "active_node_id", ProcessLastEventSequence: "last_event_sequence", ProcessStartedAt: "started_at_epoch_ms", ProcessUpdatedAt: "updated_at_epoch_ms", ProcessCompletedAt: "completed_at_epoch_ms", ProcessDurationMS: "duration_ms", ProcessConfigVersion: "config_version", ProcessPolicyVersion: "policy_version", ProcessVersion: "version", ProcessInitiatorActorID: "initiator_actor_id", ProcessEventCount: "event_count", ProcessIsDeleted: "is_deleted", ProcessRecordCode: "record_code", ProcessCustomAttribute: "custom_attributes_json", ProcessProjectID: "project_id"}
	return names[field]
}

func (f *FieldAuthorization) CanRead(name string) bool {
	if f == nil {
		return true
	}
	for _, v := range f.ReadFields {
		if v == name {
			return true
		}
	}
	if name == "record_code" || name == "custom_attributes_json" || name == "project_id" {
		for _, v := range f.ReadFields {
			if v == "workflow_type" {
				return true
			}
		}
	}
	return false
}
func validateFieldAccess(query ProcessQuery) error {
	if query.Fields == nil {
		return nil
	}
	allowed := make(map[string]bool, len(query.Fields.QueryFields))
	for _, f := range query.Fields.QueryFields {
		allowed[f] = true
	}
	if allowed["workflow_type"] {
		allowed["record_code"] = true
		allowed["custom_attributes_json"] = true
		allowed["project_id"] = true
	}
	if query.IncludeDeleted && !allowed["is_deleted"] {
		return ErrQueryForbidden
	}
	seenSelected := make(map[ProcessField]struct{}, len(query.SelectedFields))
	for _, field := range query.SelectedFields {
		name := ProcessFieldName(field)
		if name == "" || !query.Fields.CanRead(name) {
			return ErrQueryForbidden
		}
		if _, duplicate := seenSelected[field]; duplicate {
			return fmt.Errorf("%w: duplicate selected field", ErrInvalidQuery)
		}
		seenSelected[field] = struct{}{}
	}
	for _, sort := range query.Sort {
		if !allowed[ProcessFieldName(sort.Field)] {
			return ErrQueryForbidden
		}
	}
	if query.Collapse != 0 && !allowed[ProcessFieldName(query.Collapse)] {
		return ErrQueryForbidden
	}
	if query.ExpandEvents != nil {
		if err := validateEventFieldAccess(query.ExpandEvents.Filter, allowed); err != nil {
			return err
		}
	}
	// Stable keyset pagination also exposes the instance ID, including on Get.
	if !allowed["instance_id"] {
		return ErrQueryForbidden
	}
	if len(query.Sort) == 0 {
		defaultField := "updated_at_epoch_ms"
		if query.Scope == QueryScopeCompleted {
			defaultField = "completed_at_epoch_ms"
		}
		if !allowed[defaultField] {
			return ErrQueryForbidden
		}
	}
	var visit func(*ProcessExpression) error
	visit = func(e *ProcessExpression) error {
		if e == nil {
			return nil
		}
		if e.Predicate != nil && !allowed[ProcessFieldName(e.Predicate.Field)] {
			return ErrQueryForbidden
		}
		if e.EventRelation != nil {
			if err := validateEventFieldAccess(&e.EventRelation.Expression, allowed); err != nil {
				return err
			}
		}
		for i := range e.Children {
			if err := visit(&e.Children[i]); err != nil {
				return err
			}
		}
		return visit(e.Negated)
	}
	return visit(query.Filter)
}

func validateEventFieldAccess(e *EventExpression, allowed map[string]bool) error {
	if e == nil {
		return nil
	}
	names := map[EventField]string{EventType: "event_type", EventNodeID: "event_node_id", EventActorID: "event_actor_id", EventSequence: "event_sequence", EventOccurredAt: "event_occurred_at", EventConfigVersion: "event_config_version", EventPolicyVersion: "event_policy_version"}
	if e.Predicate != nil && !allowed[names[e.Predicate.Field]] {
		return ErrQueryForbidden
	}
	for i := range e.Children {
		if err := validateEventFieldAccess(&e.Children[i], allowed); err != nil {
			return err
		}
	}
	return validateEventFieldAccess(e.Negated, allowed)
}

func validateProcessFilterFieldAccess(expression *ProcessExpression, fields *FieldAuthorization) error {
	if fields == nil {
		return nil
	}
	allowed := make(map[string]bool, len(fields.QueryFields))
	for _, name := range fields.QueryFields {
		allowed[name] = true
	}
	if allowed["workflow_type"] {
		allowed["record_code"] = true
		allowed["custom_attributes_json"] = true
		allowed["project_id"] = true
	}
	var visit func(*ProcessExpression) error
	visit = func(e *ProcessExpression) error {
		if e == nil {
			return nil
		}
		if e.Predicate != nil && !allowed[ProcessFieldName(e.Predicate.Field)] {
			return ErrQueryForbidden
		}
		if e.EventRelation != nil {
			if err := validateEventFieldAccess(&e.EventRelation.Expression, allowed); err != nil {
				return err
			}
		}
		for i := range e.Children {
			if err := visit(&e.Children[i]); err != nil {
				return err
			}
		}
		return visit(e.Negated)
	}
	return visit(expression)
}
