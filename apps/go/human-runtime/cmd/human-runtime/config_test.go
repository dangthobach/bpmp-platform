package main

import (
	"os"
	"path/filepath"
	"testing"
)

func TestLoadConfigAllowsOptionalAllocationHTTPAddress(t *testing.T) {
	baseJSON := `{
		"listen_address": "127.0.0.1:50051",
		"postgres_dsn": "postgres://user:pass@localhost:5432/human_db",
		"apply_migrations": false,
		"engine_address": "127.0.0.1:50052",
		"tls": {
			"server_certificate": "/tmp/s.crt",
			"server_private_key": "/tmp/s.key",
			"client_certificate": "/tmp/c.crt",
			"client_private_key": "/tmp/c.key",
			"client_ca": "/tmp/ca.crt",
			"engine_ca": "/tmp/eca.crt",
			"engine_server_name": "engine.local",
			"configuration_server_name": "config.local"
		},
		"kafka": {
			"brokers": ["localhost:9092"],
			"committed_event_topic": "bpmp.engine.committed-events.v1.dev",
			"escalation_topic": "bpmp.human.escalations.v1.dev",
			"work_item_change_topic": "bpmp.human.work-item-changes.v1.dev",
			"consumer_group": "bpmp.human.committed-events.v1.dev"
		},
		"identity": {
			"jwks_path": "/tmp/jwks.json",
			"internal_keys": {"k1": "/tmp/k1.pub"},
			"issuers": ["https://issuer.local"],
			"audiences": ["human-runtime"],
			"allowed_jwt_methods": ["EdDSA"],
			"workload_id": "human-runtime",
			"max_proof_bytes": 4096,
			"max_jwks_keys": 16,
			"max_roles": 32,
			"max_capabilities": 64,
			"clock_skew_ms": 5000
		},
		"workload": {
			"id": "human-runtime",
			"signing_key_id": "k1",
			"private_key_path": "/tmp/workload.key",
			"proof_ttl_ms": 30000
		},
		"grpc": {
			"max_receive_bytes": 4194304,
			"max_send_bytes": 4194304,
			"unary_timeout_ms": 5000,
			"authorized_client_certificate_sha256": ["deadbeef"],
			"authorized_methods": ["/bpmp.human.v1.HumanRuntimeService/GetWorkItem"],
			"admission_rate_rps": 100,
			"admission_burst": 200
		},
		"health": {
			"listen_address": "127.0.0.1:8081",
			"readiness_timeout_ms": 2000,
			"max_header_bytes": 16384
		},
		"telemetry": {
			"service_name": "human-runtime",
			"service_version": "1.0.0",
			"endpoint": "127.0.0.1:4317",
			"insecure": true,
			"sample_ratio": 1.0,
			"export_timeout_ms": 5000
		},
		"escalation": {
			"worker_id": "worker-1"
		},
		"runtime_configuration": {
			"tenant_id": "tenant-1",
			"resolver_address": "127.0.0.1:50053",
			"platform_reference": "platform/v1",
			"environment_reference": "env/dev",
			"resolve_timeout_ms": 5000,
			"kafka": {
				"batch_size": 64,
				"brokers": ["localhost:9092"],
				"client_id": "bpmp-human-runtime-configuration",
				"consumer_group": "bpmp.human-runtime.configuration-reloader.v1.dev",
				"dial_timeout_ms": 2000,
				"max_message_bytes": 1048576,
				"poll_timeout_ms": 250,
				"request_timeout_ms": 5000,
				"security_protocol": "PLAINTEXT",
				"session_timeout_ms": 6000,
				"topic": "bpmp.configuration.publications.v1.dev"
			}
		}
	}`

	dir := t.TempDir()
	withoutField := filepath.Join(dir, "without.json")
	if err := os.WriteFile(withoutField, []byte(baseJSON), 0o600); err != nil {
		t.Fatal(err)
	}
	cfg, err := loadConfig(withoutField)
	if err != nil {
		t.Fatalf("existing config without allocation_http_address failed: %v", err)
	}
	if cfg.AllocationHTTPAddress != "" {
		t.Fatalf("expected empty allocation_http_address, got %q", cfg.AllocationHTTPAddress)
	}

	withField := filepath.Join(dir, "with.json")
	withFieldJSON := baseJSON[:len(baseJSON)-2] + `, "allocation_http_address": "127.0.0.1:8085"}`
	if err := os.WriteFile(withField, []byte(withFieldJSON), 0o600); err != nil {
		t.Fatal(err)
	}
	cfg, err = loadConfig(withField)
	if err != nil {
		t.Fatalf("config with valid allocation_http_address failed: %v", err)
	}
	if cfg.AllocationHTTPAddress != "127.0.0.1:8085" {
		t.Fatalf("expected 127.0.0.1:8085, got %q", cfg.AllocationHTTPAddress)
	}

	invalidField := filepath.Join(dir, "invalid.json")
	invalidJSON := baseJSON[:len(baseJSON)-2] + `, "allocation_http_address": "not-a-host-port"}`
	if err := os.WriteFile(invalidField, []byte(invalidJSON), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err = loadConfig(invalidField); err == nil {
		t.Fatal("expected error for invalid allocation_http_address")
	}
}
