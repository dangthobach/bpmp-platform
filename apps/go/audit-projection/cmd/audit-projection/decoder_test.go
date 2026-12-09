package main

import (
	"encoding/json"
	"testing"
	"time"

	enginev1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/engine/v1"
	humanv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/human/v1"
	"github.com/dangthobach/bpmp-platform/go/platform/odsruntime"
	"google.golang.org/protobuf/proto"
)

func TestDecodeAuditKafkaRecord_JSONEnvelope(t *testing.T) {
	ts := time.Date(2026, 12, 9, 10, 15, 30, 0, time.UTC)
	raw, err := json.Marshal(odsruntime.OutboxEnvelope{
		EventID:       "evt-json-1",
		TenantID:      "tenant-1",
		Producer:      "case-service",
		AggregateType: "Case",
		AggregateID:   "case-42",
		EventType:     "CaseCreated",
		CorrelationID: "corr-1",
		OccurredAt:    ts,
	})
	if err != nil {
		t.Fatalf("marshal json: %v", err)
	}

	evt, ok, err := decodeAuditKafkaRecord("bpmp.case.events.v1.e2e", raw)
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if !ok {
		t.Fatalf("expected ok=true")
	}
	if evt.EventID != "evt-json-1" || evt.TenantID != "tenant-1" {
		t.Fatalf("unexpected identity: %+v", evt)
	}
	if evt.SourceService != "case-service" || evt.AggregateType != "Case" || evt.AggregateID != "case-42" {
		t.Fatalf("unexpected aggregate metadata: %+v", evt)
	}
	if evt.Action != "CaseCreated" || evt.ActorID != "system:case-service" || evt.CorrelationID != "corr-1" {
		t.Fatalf("unexpected action/actor: %+v", evt)
	}
	if !evt.OccurredAt.Equal(ts) {
		t.Fatalf("expected OccurredAt %v, got %v", ts, evt.OccurredAt)
	}
}

func TestDecodeAuditKafkaRecord_JSONIncompleteSkipped(t *testing.T) {
	evt, ok, err := decodeAuditKafkaRecord("bpmp.case.events.v1.e2e", []byte(`{"event_type":"CaseCreated"}`))
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if ok || evt.EventID != "" {
		t.Fatalf("expected skipped event, got ok=%v evt=%+v", ok, evt)
	}
}

func TestDecodeAuditKafkaRecord_EngineProtobuf(t *testing.T) {
	occurred := time.Date(2026, 12, 9, 11, 0, 0, 0, time.UTC)
	pb := &enginev1.EventEnvelope{
		Metadata: &enginev1.EventMetadata{
			EventId:           "evt-eng-1",
			TenantId:          "tenant-eng",
			InstanceId:        "inst-123",
			Sequence:          7,
			CorrelationId:     "corr-eng",
			OccurredAtEpochMs: uint64(occurred.UnixMilli()),
			ActorId:           "user-alice",
			WorkflowType:      "loan_approval",
			WorkflowVersion:   "v2",
		},
		Event: &enginev1.EventEnvelope_WorkflowStarted{
			WorkflowStarted: &enginev1.WorkflowStarted{},
		},
	}
	raw, err := proto.Marshal(pb)
	if err != nil {
		t.Fatalf("marshal engine proto: %v", err)
	}

	evt, ok, err := decodeAuditKafkaRecord("bpmp.engine.committed-events", raw)
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if !ok {
		t.Fatalf("expected ok=true")
	}
	if evt.EventID != "evt-eng-1" || evt.TenantID != "tenant-eng" {
		t.Fatalf("unexpected identity: %+v", evt)
	}
	if evt.SourceService != "workflow-engine" || evt.AggregateType != "WorkflowInstance" || evt.AggregateID != "inst-123" {
		t.Fatalf("unexpected aggregate metadata: %+v", evt)
	}
	if evt.Action != "workflow_started" || evt.ActorID != "user-alice" || evt.CorrelationID != "corr-eng" {
		t.Fatalf("unexpected action/actor: %+v", evt)
	}
	if !evt.OccurredAt.Equal(occurred) {
		t.Fatalf("expected OccurredAt %v, got %v", occurred, evt.OccurredAt)
	}
	if evt.Metadata["version"] != "v2" {
		t.Fatalf("expected version metadata v2, got %+v", evt.Metadata)
	}
}

func TestDecodeAuditKafkaRecord_HumanWorkItemProtobuf(t *testing.T) {
	occurred := time.Date(2026, 12, 9, 12, 30, 0, 0, time.UTC)
	pb := &humanv1.WorkItemChangedEvent{
		EventId:           "evt-wi-1",
		TenantId:          "tenant-human",
		WorkItemId:        "wi-99",
		Version:           3,
		Action:            "CLAIMED",
		OccurredAtEpochMs: uint64(occurred.UnixMilli()),
		CorrelationId:     "corr-wi",
	}
	raw, err := proto.Marshal(pb)
	if err != nil {
		t.Fatalf("marshal human proto: %v", err)
	}

	evt, ok, err := decodeAuditKafkaRecord("bpmp.human.work-item-changes", raw)
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if !ok {
		t.Fatalf("expected ok=true")
	}
	if evt.EventID != "evt-wi-1" || evt.TenantID != "tenant-human" {
		t.Fatalf("unexpected identity: %+v", evt)
	}
	if evt.SourceService != "human-runtime" || evt.AggregateType != "WorkItem" || evt.AggregateID != "wi-99" {
		t.Fatalf("unexpected aggregate metadata: %+v", evt)
	}
	if evt.Action != "CLAIMED" || evt.ActorID != "system:human-runtime" || evt.CorrelationID != "corr-wi" {
		t.Fatalf("unexpected action/actor: %+v", evt)
	}
	if !evt.OccurredAt.Equal(occurred) {
		t.Fatalf("expected OccurredAt %v, got %v", occurred, evt.OccurredAt)
	}
}

func TestDecodeAuditKafkaRecord_MalformedBytes(t *testing.T) {
	cases := []struct {
		name  string
		topic string
		raw   []byte
	}{
		{name: "empty", topic: "bpmp.engine.committed-events", raw: nil},
		{name: "malformed json", topic: "bpmp.case.events.v1.e2e", raw: []byte(`{"tenant_id":`)},
		{name: "random garbage bytes", topic: "bpmp.engine.committed-events", raw: []byte{0xff, 0xfe, 0xfd, 0x00, 0x99}},
		{name: "random garbage on human topic", topic: "bpmp.human.work-item-changes", raw: []byte{0xff, 0xfe, 0x80, 0x81}},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			_, ok, err := decodeAuditKafkaRecord(tc.topic, tc.raw)
			if err == nil {
				t.Fatalf("expected error for %s, got ok=%v err=nil", tc.name, ok)
			}
			if ok {
				t.Fatalf("expected ok=false for %s", tc.name)
			}
		})
	}
}
