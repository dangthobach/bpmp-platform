package main

import (
	"bytes"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"
)

func TestLoadMigrationConfigRequiresOnlyDatabaseAndMigrationPath(t *testing.T) {
	for _, testCase := range []struct {
		name    string
		content string
		wantErr bool
	}{
		{
			name:    "minimal config",
			content: `{"postgres_dsn":"postgres://authoring:migration@postgres/authoring?sslmode=verify-full","migration_path":"/opt/bpmp/authoring/migrations"}`,
		},
		{
			name:    "missing database",
			content: `{"migration_path":"/migrations"}`,
			wantErr: true,
		},
		{
			name:    "missing migration path",
			content: `{"postgres_dsn":"postgres://authoring:migration@postgres/authoring"}`,
			wantErr: true,
		},
		{
			name:    "rejects unrelated runtime credentials",
			content: `{"postgres_dsn":"postgres://authoring:migration@postgres/authoring","migration_path":"/migrations","tls":{"server_private_key":"secret"}}`,
			wantErr: true,
		},
	} {
		t.Run(testCase.name, func(t *testing.T) {
			path := filepath.Join(t.TempDir(), "migration.json")
			if err := os.WriteFile(path, []byte(testCase.content), 0o600); err != nil {
				t.Fatal(err)
			}
			config, err := loadMigrationConfig(path)
			if (err != nil) != testCase.wantErr {
				t.Fatalf("loadMigrationConfig() error = %v, wantErr %v", err, testCase.wantErr)
			}
			if !testCase.wantErr && (config.PostgresDSN == "" || config.MigrationPath != "/opt/bpmp/authoring/migrations") {
				t.Fatalf("unexpected migration config: %+v", config)
			}
		})
	}
}

func TestLoadConfigDecisionHTTPAddress(t *testing.T) {
	baseJSON := `{
		"listen_address": "127.0.0.1:9090",
		"health_address": "127.0.0.1:9091",
		"postgres_dsn": "postgres://authoring@localhost/authoring",
		"owner_manifest_path": "/opt/bpmp/manifest.yaml",
		"owner_id": "authoring-service",
		"tls": {
			"authorized_client_sha256": ["0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"],
			"compiler_address": "127.0.0.1:9092",
			"compiler_server_name": "compiler.local",
			"engine_address": "127.0.0.1:9093",
			"engine_server_name": "engine.local"
		},
		"identity": {
			"issuers": ["https://issuer.local"],
			"audiences": ["authoring-service"],
			"algorithms": ["EdDSA"],
			"workload_id": "authoring-service",
			"internal_proof_public_keys": {"k1": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},
			"max_token_bytes": 4096,
			"max_jwks_keys": 8,
			"max_roles": 32,
			"max_capabilities": 64
		},
		"authorization": {
			"bundle_signing_public_keys": {"b1": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},
			"kafka_brokers": ["127.0.0.1:9092"],
			"bundle_topic": "bpmp.authorization.bundles.v1.test",
			"acknowledgement_topic": "bpmp.authorization.acks.v1.test",
			"consumer_group_prefix": "bpmp.authoring.bundles.v1.test"
		}`

	t.Run("omitted stays empty when env unset", func(t *testing.T) {
		t.Setenv("AUTHORING_DECISION_HTTP_ADDR", "")
		path := filepath.Join(t.TempDir(), "cfg.json")
		if err := os.WriteFile(path, []byte(baseJSON+"}"), 0o600); err != nil {
			t.Fatal(err)
		}
		cfg, err := loadConfig(path)
		if err != nil {
			t.Fatalf("loadConfig() error = %v", err)
		}
		if cfg.DecisionHTTPAddress != "" {
			t.Fatalf("expected empty DecisionHTTPAddress, got %q", cfg.DecisionHTTPAddress)
		}
	})

	t.Run("falls back to AUTHORING_DECISION_HTTP_ADDR", func(t *testing.T) {
		t.Setenv("AUTHORING_DECISION_HTTP_ADDR", "127.0.0.1:18085")
		path := filepath.Join(t.TempDir(), "cfg.json")
		if err := os.WriteFile(path, []byte(baseJSON+"}"), 0o600); err != nil {
			t.Fatal(err)
		}
		cfg, err := loadConfig(path)
		if err != nil {
			t.Fatalf("loadConfig() error = %v", err)
		}
		if cfg.DecisionHTTPAddress != "127.0.0.1:18085" {
			t.Fatalf("DecisionHTTPAddress = %q, want 127.0.0.1:18085", cfg.DecisionHTTPAddress)
		}
	})

	t.Run("json field takes precedence over env", func(t *testing.T) {
		t.Setenv("AUTHORING_DECISION_HTTP_ADDR", "127.0.0.1:18085")
		path := filepath.Join(t.TempDir(), "cfg.json")
		content := baseJSON + `,"decision_http_address":"127.0.0.1:18086"}`
		if err := os.WriteFile(path, []byte(content), 0o600); err != nil {
			t.Fatal(err)
		}
		cfg, err := loadConfig(path)
		if err != nil {
			t.Fatalf("loadConfig() error = %v", err)
		}
		if cfg.DecisionHTTPAddress != "127.0.0.1:18086" {
			t.Fatalf("DecisionHTTPAddress = %q, want 127.0.0.1:18086", cfg.DecisionHTTPAddress)
		}
	})

	t.Run("rejects invalid decision_http_address", func(t *testing.T) {
		t.Setenv("AUTHORING_DECISION_HTTP_ADDR", "")
		path := filepath.Join(t.TempDir(), "cfg.json")
		content := baseJSON + `,"decision_http_address":"not-a-host-port"}`
		if err := os.WriteFile(path, []byte(content), 0o600); err != nil {
			t.Fatal(err)
		}
		if _, err := loadConfig(path); err == nil {
			t.Fatal("expected error for invalid decision_http_address")
		}
	})
}

func TestNewDecisionHTTPServerMountsRoutes(t *testing.T) {
	srv := newDecisionHTTPServer("127.0.0.1:0", nil, nil)
	if srv.Handler == nil {
		t.Fatal("expected non-nil decision HTTP handler")
	}
	if srv.ReadHeaderTimeout <= 0 || srv.ReadTimeout <= 0 || srv.WriteTimeout <= 0 || srv.IdleTimeout <= 0 {
		t.Fatalf("expected positive timeouts on decision HTTP server: %+v", srv)
	}

	dmnXML := `<definitions xmlns="https://www.omg.org/spec/DMN/20191111/MODEL/">
		<decision id="loan" name="Loan">
			<decisionTable hitPolicy="FIRST">
				<input><inputExpression><text>score</text></inputExpression></input>
				<output name="tier"/>
				<rule id="r1">
					<inputEntry><text>&gt;= 700</text></inputEntry>
					<outputEntry><text>"PRIME"</text></outputEntry>
				</rule>
			</decisionTable>
		</decision>
	</definitions>`
	pubBody, _ := json.Marshal(map[string]any{"versionNum": 1, "dmnXml": dmnXML})
	pubReq := httptest.NewRequest(http.MethodPost, "/v1/decisions/loan/publish", bytes.NewReader(pubBody))
	pubReq.Header.Set("X-BPMP-Tenant-ID", "11111111-1111-1111-1111-111111111111")
	pubReq.Header.Set("X-BPMP-Actor-ID", "actor-1")
	pubRec := httptest.NewRecorder()
	srv.Handler.ServeHTTP(pubRec, pubReq)
	if pubRec.Code != http.StatusOK {
		t.Fatalf("publish status = %d, body = %s", pubRec.Code, pubRec.Body.String())
	}

	evalBody, _ := json.Marshal(map[string]any{"input": map[string]any{"score": 750}})
	evalReq := httptest.NewRequest(http.MethodPost, "/v1/decisions/loan/evaluate", bytes.NewReader(evalBody))
	evalReq.Header.Set("X-BPMP-Tenant-ID", "11111111-1111-1111-1111-111111111111")
	evalReq.Header.Set("X-BPMP-Actor-ID", "actor-1")
	evalRec := httptest.NewRecorder()
	srv.Handler.ServeHTTP(evalRec, evalReq)
	if evalRec.Code != http.StatusOK {
		t.Fatalf("evaluate status = %d, body = %s", evalRec.Code, evalRec.Body.String())
	}
}
