package application

import (
	"context"
	"encoding/json"
	"fmt"
	"strings"
	"time"
)

// DomainEvent represents a committed business/workflow event consumed from Kafka
// (e.g., CaseCreated, HumanTaskActivated, WorkflowCompleted) to evaluate active Trigger Rules.
type DomainEvent struct {
	TenantID      string         `json:"tenant_id"`
	EventID       string         `json:"event_id"`
	EventType     string         `json:"event_type"`
	WorkflowType  string         `json:"workflow_type,omitempty"`
	NodeID        string         `json:"node_id,omitempty"`
	AggregateID   string         `json:"aggregate_id,omitempty"`
	CorrelationID string         `json:"correlation_id,omitempty"`
	Payload       map[string]any `json:"payload,omitempty"`
}

// EvaluateDomainEvent matches active tenant trigger rules against an incoming domain event
// and submits idempotent notifications for each matched rule.
func (s *Service) EvaluateDomainEvent(ctx context.Context, evt DomainEvent) (int, error) {
	if strings.TrimSpace(evt.TenantID) == "" || strings.TrimSpace(evt.EventID) == "" || strings.TrimSpace(evt.EventType) == "" {
		return 0, fmt.Errorf("%w: tenant_id, event_id, and event_type are required", ErrInvalid)
	}
	rules, err := s.store.ListTriggerRules(ctx, evt.TenantID, "")
	if err != nil {
		return 0, err
	}
	triggered := 0
	for _, rule := range rules {
		if !strings.EqualFold(rule.Status, "ACTIVE") || rule.ActiveRevision == nil {
			continue
		}
		if rule.WorkflowType != "" && rule.WorkflowType != "*" && !strings.EqualFold(rule.WorkflowType, evt.WorkflowType) {
			continue
		}
		if rule.NodeID != "" && rule.NodeID != "*" && !strings.EqualFold(rule.NodeID, evt.NodeID) {
			continue
		}
		if rule.TriggerKind != "" && rule.TriggerKind != "*" && !strings.EqualFold(rule.TriggerKind, evt.EventType) {
			continue
		}
		tpl, tplErr := s.store.GetTemplate(ctx, evt.TenantID, rule.TemplateID)
		if tplErr != nil {
			continue
		}
		recipients := resolveRuleRecipients(rule.ActiveRevision.RecipientSpecJSON, evt.Payload)
		if len(recipients) == 0 {
			continue
		}
		data := mapRulePayload(rule.ActiveRevision.DataMappingCEL, evt)
		dataBytes, _ := json.Marshal(data)

		var sendAt time.Time
		if rule.ActiveRevision.DelaySeconds > 0 {
			sendAt = s.now().UTC().Add(time.Duration(rule.ActiveRevision.DelaySeconds) * time.Second)
		}
		_, submitErr := s.SubmitNotification(ctx, SubmitInput{
			TenantID:       evt.TenantID,
			ApplicationKey: "platform-trigger",
			IdempotencyKey: fmt.Sprintf("trigger:%s:%s", rule.ID, evt.EventID),
			CorrelationID:  nonEmpty(evt.CorrelationID, evt.EventID),
			TemplateKey:    tpl.TemplateKey,
			SchemaMajor:    rule.SchemaMajor,
			CategoryKey:    tpl.CategoryID,
			Priority:       1,
			DataJSON:       dataBytes,
			Recipients:     recipients,
			SendAt:         sendAt,
		})
		if submitErr != nil {
			continue
		}
		triggered++
	}
	return triggered, nil
}

func resolveRuleRecipients(specJSON []byte, payload map[string]any) []RecipientInput {
	if len(specJSON) > 0 {
		var list []RecipientInput
		if json.Unmarshal(specJSON, &list) == nil && len(list) > 0 {
			return list
		}
		var wrapper struct {
			Recipients []RecipientInput `json:"recipients"`
		}
		if json.Unmarshal(specJSON, &wrapper) == nil && len(wrapper.Recipients) > 0 {
			return wrapper.Recipients
		}
	}
	if payload != nil {
		for _, key := range []string{"recipient_id", "assignee_id", "actor_id", "customer_ref"} {
			if raw, ok := payload[key]; ok {
				if val, isStr := raw.(string); isStr && strings.TrimSpace(val) != "" {
					return []RecipientInput{{SubjectRef: strings.TrimSpace(val), Channel: "IN_APP"}}
				}
			}
		}
	}
	return nil
}

func mapRulePayload(mapping map[string]string, evt DomainEvent) map[string]any {
	out := make(map[string]any, len(mapping)+4)
	for k, v := range evt.Payload {
		out[k] = v
	}
	out["event_type"] = evt.EventType
	out["aggregate_id"] = evt.AggregateID
	out["workflow_type"] = evt.WorkflowType
	for targetKey, expr := range mapping {
		field := strings.TrimPrefix(strings.TrimSpace(expr), "vars.")
		if val, ok := evt.Payload[field]; ok {
			out[targetKey] = val
		}
	}
	return out
}

type MetricsSlice struct {
	Dimension string `json:"dimension"`
	Key       string `json:"key"`
	Accepted  int    `json:"accepted"`
	Sent      int    `json:"sent"`
	Delivered int    `json:"delivered"`
	Failed    int    `json:"failed"`
}

// MetricsSummary aggregates real delivery counts for POST /v1/notifications/metrics/query.
type MetricsSummary struct {
	TotalSent       int            `json:"total_sent"`
	Delivered       int            `json:"delivered"`
	Failed          int            `json:"failed"`
	Pending         int            `json:"pending"`
	DeliveryRatePct float64        `json:"delivery_rate_pct"`
	ByChannel       map[string]int `json:"by_channel"`
	ByStatus        map[string]int `json:"by_status"`
	Slices          []MetricsSlice `json:"slices"`
	AsOf            time.Time      `json:"as_of"`
}

func (s *Service) QueryMetrics(ctx context.Context, tenantID string) (MetricsSummary, error) {
	if strings.TrimSpace(tenantID) == "" {
		return MetricsSummary{}, ErrInvalid
	}
	items, _, _, err := s.store.QueryDeliveries(ctx, DeliveryQuery{TenantID: tenantID, Limit: 500})
	if err != nil {
		return MetricsSummary{}, err
	}
	summary := MetricsSummary{
		ByChannel: make(map[string]int),
		ByStatus:  make(map[string]int),
		Slices:    make([]MetricsSlice, 0),
		AsOf:      s.now().UTC(),
	}
	channelSlices := make(map[string]*MetricsSlice)
	for _, d := range items {
		summary.TotalSent++
		summary.ByChannel[d.Channel]++
		summary.ByStatus[d.Status]++
		sl, ok := channelSlices[d.Channel]
		if !ok {
			sl = &MetricsSlice{Dimension: "CHANNEL", Key: d.Channel}
			channelSlices[d.Channel] = sl
		}
		sl.Accepted++
		switch strings.ToUpper(d.Status) {
		case "DELIVERED", "SENT":
			summary.Delivered++
			sl.Sent++
			sl.Delivered++
		case "FAILED", "DEAD_LETTER", "BOUNCED", "SUPPRESSED":
			summary.Failed++
			sl.Failed++
		default:
			summary.Pending++
		}
	}
	for _, sl := range channelSlices {
		summary.Slices = append(summary.Slices, *sl)
	}
	if summary.TotalSent > 0 {
		summary.DeliveryRatePct = float64(summary.Delivered) * 100.0 / float64(summary.TotalSent)
	}
	return summary, nil
}
