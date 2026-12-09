package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"os"
	"os/signal"
	"strings"
	"syscall"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/audit-projection/internal/application"
	"github.com/dangthobach/bpmp-platform/apps/go/audit-projection/internal/httpapi"
	"github.com/dangthobach/bpmp-platform/apps/go/audit-projection/internal/postgres"
	enginev1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/engine/v1"
	humanv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/human/v1"
	"github.com/dangthobach/bpmp-platform/go/platform/odsruntime"
	"google.golang.org/protobuf/proto"
)

func main() {
	logger := slog.New(slog.NewJSONHandler(os.Stdout, nil))
	ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
	defer stop()

	svc := application.NewService(nil)

	var pgStore *postgres.Store
	if dsn := strings.TrimSpace(os.Getenv("AUDIT_POSTGRES_DSN")); dsn != "" {
		var err error
		pgStore, err = postgres.Open(ctx, dsn)
		if err != nil {
			logger.Error("audit-projection postgres init failed", "error", err)
			os.Exit(1)
		}
		defer pgStore.Close()
		svc.SetReader(pgStore)
		logger.Info("audit-projection connected to PostgreSQL (read+write enabled)")
	}

	if brokers := splitNonEmpty(os.Getenv("AUDIT_KAFKA_BROKERS")); len(brokers) > 0 {
		topics := splitNonEmpty(envOr(
			"AUDIT_KAFKA_TOPICS",
			strings.Join([]string{
				"bpmp.case.events.v1.e2e",
				"bpmp.document.events.v1.e2e",
				"bpmp.integration.events.v1.e2e",
				"bpmp.mdm.events.v1.e2e",
				"bpmp.engine.committed-events",
				"bpmp.human.work-item-changes",
				"bpmp.authoring.deployments",
				"bpmp.notification.delivery-events",
				"bpmp.authz.audit",
			}, ","),
		))
		groupID := envOr("AUDIT_KAFKA_GROUP", "bpmp.audit-projection.v1.e2e")
		go func() {
			err := odsruntime.RunConsumer(ctx, logger, odsruntime.ConsumerConfig{
				Brokers:  brokers,
				GroupID:  groupID,
				Topics:   topics,
				ClientID: "audit-projection-consumer",
			}, func(hCtx context.Context, topic string, value []byte) error {
				evt, ok, err := decodeAuditKafkaRecord(topic, value)
				if err != nil {
					logger.Warn("skipping malformed audit envelope", "topic", topic, "error", err)
					return nil
				}
				if !ok {
					return nil
				}
				inserted, err := svc.Ingest(hCtx, evt)
				if err != nil {
					return err
				}
				if inserted && pgStore != nil {
					redacted := evt.Metadata
					if redacted == nil {
						redacted = map[string]string{}
					}
					return pgStore.UpsertEntry(hCtx, application.ProjectedEntry{
						EventID:              evt.EventID,
						TenantID:             evt.TenantID,
						SourceService:        evt.SourceService,
						AggregateType:        evt.AggregateType,
						AggregateID:          evt.AggregateID,
						Action:               evt.Action,
						ActorID:              evt.ActorID,
						CorrelationID:        evt.CorrelationID,
						OccurredAt:           evt.OccurredAt,
						RedactedMetadata:     redacted,
						LegalHold:            evt.LegalHold,
						ProjectionGeneration: 1,
					})
				}
				return nil
			})
			if err != nil && ctx.Err() == nil {
				logger.Error("audit-projection consumer stopped", "error", err)
			}
		}()
		logger.Info("audit-projection Kafka consumer started", "topics", topics)
	}

	baseHandler := httpapi.NewHandler(svc)
	verifier, err := odsruntime.LoadActorVerifier(
		os.Getenv("AUDIT_ACTOR_PROOF_KEY_ID"),
		envOr("AUDIT_ACTOR_WORKLOAD_ID", "audit-projection"),
		os.Getenv("AUDIT_ACTOR_PROOF_PUBLIC_KEY"),
	)
	if err != nil {
		logger.Error("audit-projection actor proof verifier init failed", "error", err)
		os.Exit(1)
	}
	metrics := odsruntime.NewMetricsCollector("audit-projection", nil)
	handler := metrics.Middleware(odsruntime.ActorProofMiddleware(verifier, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/readyz" && pgStore != nil {
			if err := pgStore.Ping(r.Context()); err != nil {
				w.Header().Set("Content-Type", "application/json")
				w.WriteHeader(http.StatusServiceUnavailable)
				_, _ = w.Write([]byte(`{"status":"degraded","dependency":"postgres"}`))
				return
			}
		}
		baseHandler.ServeHTTP(w, r)
	})))

	err = odsruntime.Serve(ctx, logger, odsruntime.ServerConfig{
		ListenAddress:  envOr("AUDIT_PROJECTION_ADDR", "0.0.0.0:8087"),
		ServerCertFile: os.Getenv("AUDIT_SERVER_CERTIFICATE"),
		ServerKeyFile:  os.Getenv("AUDIT_SERVER_PRIVATE_KEY"),
		ClientCAFile:   os.Getenv("AUDIT_CLIENT_CA"),
	}, handler)
	if err != nil {
		logger.Error("audit-projection stopped with error", "error", err)
		os.Exit(1)
	}
}

func envOr(key, fallback string) string {
	if v := strings.TrimSpace(os.Getenv(key)); v != "" {
		return v
	}
	return fallback
}

func splitNonEmpty(raw string) []string {
	var out []string
	for _, part := range strings.Split(raw, ",") {
		if t := strings.TrimSpace(part); t != "" {
			out = append(out, t)
		}
	}
	return out
}

// decodeAuditKafkaRecord decodes either a JSON odsruntime.OutboxEnvelope or a Protobuf
// Engine EventEnvelope / Human WorkItemChangedEvent into a CommittedOwnerEvent.
func decodeAuditKafkaRecord(topic string, value []byte) (application.CommittedOwnerEvent, bool, error) {
	trimmed := bytes.TrimSpace(value)
	if len(trimmed) == 0 {
		return application.CommittedOwnerEvent{}, false, errors.New("empty audit kafka payload")
	}

	if trimmed[0] == '{' {
		var env odsruntime.OutboxEnvelope
		if err := json.Unmarshal(trimmed, &env); err != nil {
			return application.CommittedOwnerEvent{}, false, fmt.Errorf("decode json audit envelope: %w", err)
		}
		if env.TenantID == "" || env.EventID == "" {
			return application.CommittedOwnerEvent{}, false, nil
		}
		src := env.Producer
		if src == "" {
			src = topic
		}
		evt := application.CommittedOwnerEvent{
			EventID:       env.EventID,
			TenantID:      env.TenantID,
			SourceService: src,
			AggregateType: env.AggregateType,
			AggregateID:   env.AggregateID,
			Action:        env.EventType,
			ActorID:       "system:" + src,
			CorrelationID: env.CorrelationID,
			OccurredAt:    env.OccurredAt,
		}
		if evt.OccurredAt.IsZero() {
			evt.OccurredAt = time.Now().UTC()
		}
		return evt, true, nil
	}

	lowerTopic := strings.ToLower(topic)
	preferHuman := strings.Contains(lowerTopic, "human") || strings.Contains(lowerTopic, "work-item")
	if preferHuman {
		if evt, ok := decodeHumanWorkItemProtobuf(value); ok {
			return evt, true, nil
		}
		if evt, ok := decodeEngineEventProtobuf(value); ok {
			return evt, true, nil
		}
	} else {
		if evt, ok := decodeEngineEventProtobuf(value); ok {
			return evt, true, nil
		}
		if evt, ok := decodeHumanWorkItemProtobuf(value); ok {
			return evt, true, nil
		}
	}
	return application.CommittedOwnerEvent{}, false, fmt.Errorf("malformed audit kafka payload on topic %q", topic)
}

func decodeEngineEventProtobuf(value []byte) (application.CommittedOwnerEvent, bool) {
	var envelope enginev1.EventEnvelope
	if err := proto.Unmarshal(value, &envelope); err != nil {
		return application.CommittedOwnerEvent{}, false
	}
	meta := envelope.GetMetadata()
	if meta == nil || meta.GetTenantId() == "" || meta.GetEventId() == "" || envelope.GetEvent() == nil {
		return application.CommittedOwnerEvent{}, false
	}
	action := "engine_event"
	if oneof := envelope.ProtoReflect().Descriptor().Oneofs().ByName("event"); oneof != nil {
		if fd := envelope.ProtoReflect().WhichOneof(oneof); fd != nil {
			action = string(fd.Name())
		}
	}
	actorID := meta.GetActorId()
	if actorID == "" {
		actorID = "system:workflow-engine"
	}
	occurredAt := time.Now().UTC()
	if ms := meta.GetOccurredAtEpochMs(); ms > 0 {
		occurredAt = time.UnixMilli(int64(ms)).UTC()
	}
	var metadata map[string]string
	if v := meta.GetWorkflowVersion(); v != "" {
		metadata = map[string]string{"version": v}
	}
	return application.CommittedOwnerEvent{
		EventID:       meta.GetEventId(),
		TenantID:      meta.GetTenantId(),
		SourceService: "workflow-engine",
		AggregateType: "WorkflowInstance",
		AggregateID:   meta.GetInstanceId(),
		Action:        action,
		ActorID:       actorID,
		CorrelationID: meta.GetCorrelationId(),
		OccurredAt:    occurredAt,
		Metadata:      metadata,
	}, true
}

func decodeHumanWorkItemProtobuf(value []byte) (application.CommittedOwnerEvent, bool) {
	var event humanv1.WorkItemChangedEvent
	if err := proto.Unmarshal(value, &event); err != nil {
		return application.CommittedOwnerEvent{}, false
	}
	if event.GetTenantId() == "" || event.GetEventId() == "" || event.GetWorkItemId() == "" || event.GetAction() == "" {
		return application.CommittedOwnerEvent{}, false
	}
	occurredAt := time.Now().UTC()
	if ms := event.GetOccurredAtEpochMs(); ms > 0 {
		occurredAt = time.UnixMilli(int64(ms)).UTC()
	}
	return application.CommittedOwnerEvent{
		EventID:       event.GetEventId(),
		TenantID:      event.GetTenantId(),
		SourceService: "human-runtime",
		AggregateType: "WorkItem",
		AggregateID:   event.GetWorkItemId(),
		Action:        event.GetAction(),
		ActorID:       "system:human-runtime",
		CorrelationID: event.GetCorrelationId(),
		OccurredAt:    occurredAt,
	}, true
}
