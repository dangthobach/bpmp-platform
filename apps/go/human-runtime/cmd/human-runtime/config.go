package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"net"
	"os"
	"time"

	"github.com/dangthobach/bpmp-platform/go/platform/kafkaconfig"
)

type runtimeConfig struct {
	ListenAddress               string                     `json:"listen_address"`
	PostgresDSN                 string                     `json:"postgres_dsn"`
	ApplyMigrations             bool                       `json:"apply_migrations"`
	MigrationPath               string                     `json:"migration_path"`
	WorkItemChangeMigrationPath string                     `json:"work_item_change_migration_path"`
	WorkItemChangeTopic         string                     `json:"work_item_change_topic"`
	EngineAddress               string                     `json:"engine_address"`
	TLS                         tlsConfig                  `json:"tls"`
	Kafka                       kafkaConfig                `json:"kafka"`
	Identity                    identityConfig             `json:"identity"`
	Workload                    workloadConfig             `json:"workload"`
	GRPC                        grpcConfig                 `json:"grpc"`
	Health                      healthConfig               `json:"health"`
	AllocationHTTPAddress       string                     `json:"allocation_http_address,omitempty"`
	Telemetry                   telemetryConfig            `json:"telemetry"`
	Escalation                  escalationConfig           `json:"escalation"`
	RuntimeConfig               dynamicConfigurationConfig `json:"runtime_configuration"`
}

type tlsConfig struct {
	ServerCertificate       string `json:"server_certificate"`
	ServerPrivateKey        string `json:"server_private_key"`
	ClientCertificate       string `json:"client_certificate"`
	ClientPrivateKey        string `json:"client_private_key"`
	ClientCA                string `json:"client_ca"`
	EngineCA                string `json:"engine_ca"`
	EngineServerName        string `json:"engine_server_name"`
	ConfigurationServerName string `json:"configuration_server_name"`
}

type dynamicConfigurationConfig struct {
	TenantID             string               `json:"tenant_id"`
	ResolverAddress      string               `json:"resolver_address"`
	PlatformReference    string               `json:"platform_reference"`
	EnvironmentReference string               `json:"environment_reference"`
	ResolveTimeoutMS     int64                `json:"resolve_timeout_ms"`
	Kafka                kafkaconfig.Consumer `json:"kafka"`
}

type kafkaConfig struct {
	Brokers             []string `json:"brokers"`
	CommittedEventTopic string   `json:"committed_event_topic"`
	EscalationTopic     string   `json:"escalation_topic"`
	WorkItemChangeTopic string   `json:"work_item_change_topic"`
	ConsumerGroup       string   `json:"consumer_group"`
}

type identityConfig struct {
	JWKSPath          string            `json:"jwks_path"`
	InternalKeys      map[string]string `json:"internal_keys"`
	Issuers           []string          `json:"issuers"`
	Audiences         []string          `json:"audiences"`
	AllowedJWTMethods []string          `json:"allowed_jwt_methods"`
	WorkloadID        string            `json:"workload_id"`
	MaxProofBytes     int               `json:"max_proof_bytes"`
	MaxJWKSKeys       int               `json:"max_jwks_keys"`
	MaxRoles          int               `json:"max_roles"`
	MaxCapabilities   int               `json:"max_capabilities"`
	ClockSkewMS       int64             `json:"clock_skew_ms"`
}

type workloadConfig struct {
	ID             string `json:"id"`
	SigningKeyID   string `json:"signing_key_id"`
	PrivateKeyPath string `json:"private_key_path"`
	ProofTTLMS     int64  `json:"proof_ttl_ms"`
}

type grpcConfig struct {
	MaxReceiveBytes                   int      `json:"max_receive_bytes"`
	MaxSendBytes                      int      `json:"max_send_bytes"`
	UnaryTimeoutMS                    int64    `json:"unary_timeout_ms"`
	AuthorizedClientCertificateSHA256 []string `json:"authorized_client_certificate_sha256"`
	AuthorizedMethods                 []string `json:"authorized_methods"`
	AdmissionRateRPS                  uint32   `json:"admission_rate_rps"`
	AdmissionBurst                    uint32   `json:"admission_burst"`
	ReflectionEnabled                 bool     `json:"reflection_enabled"`
}

type healthConfig struct {
	ListenAddress      string `json:"listen_address"`
	ReadinessTimeoutMS int64  `json:"readiness_timeout_ms"`
	MaxHeaderBytes     int    `json:"max_header_bytes"`
}

type telemetryConfig struct {
	ServiceName     string  `json:"service_name"`
	ServiceVersion  string  `json:"service_version"`
	Endpoint        string  `json:"endpoint"`
	Insecure        bool    `json:"insecure"`
	SampleRatio     float64 `json:"sample_ratio"`
	ExportTimeoutMS int64   `json:"export_timeout_ms"`
}

type escalationConfig struct {
	WorkerID string `json:"worker_id"`
}

func loadConfig(path string) (runtimeConfig, error) {
	var config runtimeConfig
	data, err := os.ReadFile(path)
	if err != nil {
		return config, err
	}
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	if err = decoder.Decode(&config); err != nil {
		return config, err
	}
	if config.Kafka.WorkItemChangeTopic == "" && config.WorkItemChangeTopic != "" {
		config.Kafka.WorkItemChangeTopic = config.WorkItemChangeTopic
	}
	if err = config.validate(); err != nil {
		return config, err
	}
	return config, nil
}

func (c runtimeConfig) validate() error {
	if c.ListenAddress == "" || c.PostgresDSN == "" || c.EngineAddress == "" || len(c.Kafka.Brokers) == 0 || c.Kafka.CommittedEventTopic == "" || c.Kafka.EscalationTopic == "" || c.Kafka.WorkItemChangeTopic == "" || c.Kafka.ConsumerGroup == "" || c.Identity.JWKSPath == "" || len(c.Identity.InternalKeys) == 0 || c.Workload.ID == "" || c.Workload.SigningKeyID == "" || c.Workload.PrivateKeyPath == "" || c.Escalation.WorkerID == "" {
		return errors.New("human-runtime configuration is incomplete")
	}
	if c.ApplyMigrations && (c.MigrationPath == "" || c.WorkItemChangeMigrationPath == "") {
		return errors.New("human-runtime migration paths are required when migrations are enabled")
	}
	if c.TLS.ConfigurationServerName == "" ||
		c.RuntimeConfig.TenantID == "" ||
		c.RuntimeConfig.ResolverAddress == "" ||
		c.RuntimeConfig.PlatformReference == "" ||
		c.RuntimeConfig.EnvironmentReference == "" ||
		c.RuntimeConfig.ResolveTimeoutMS <= 0 ||
		c.RuntimeConfig.Kafka.Validate() != nil {
		return errors.New("human-runtime dynamic configuration is invalid")
	}
	if kafkaconfig.ValidateTopic(c.Kafka.CommittedEventTopic) != nil ||
		kafkaconfig.ValidateTopic(c.Kafka.EscalationTopic) != nil ||
		kafkaconfig.ValidateTopic(c.Kafka.WorkItemChangeTopic) != nil ||
		kafkaconfig.ValidateConsumerGroup(c.Kafka.ConsumerGroup) != nil {
		return errors.New("human-runtime Kafka names are invalid")
	}
	if _, _, err := net.SplitHostPort(c.ListenAddress); err != nil {
		return err
	}
	if c.GRPC.MaxReceiveBytes <= 0 || c.GRPC.MaxSendBytes <= 0 ||
		c.GRPC.UnaryTimeoutMS <= 0 || len(c.GRPC.AuthorizedClientCertificateSHA256) == 0 ||
		len(c.GRPC.AuthorizedMethods) == 0 || c.GRPC.AdmissionRateRPS == 0 ||
		c.GRPC.AdmissionBurst == 0 || c.Workload.ProofTTLMS <= 0 {
		return errors.New("human-runtime bounds and durations must be positive")
	}
	if _, _, err := net.SplitHostPort(c.Health.ListenAddress); err != nil {
		return err
	}
	if c.AllocationHTTPAddress != "" {
		if _, _, err := net.SplitHostPort(c.AllocationHTTPAddress); err != nil {
			return err
		}
	}
	if c.Health.ReadinessTimeoutMS <= 0 || c.Health.MaxHeaderBytes <= 0 ||
		c.Telemetry.ServiceName == "" ||
		c.Telemetry.ServiceVersion == "" ||
		c.Telemetry.Endpoint == "" ||
		c.Telemetry.SampleRatio < 0 ||
		c.Telemetry.SampleRatio > 1 ||
		c.Telemetry.ExportTimeoutMS <= 0 {
		return errors.New("human-runtime reliability and health configuration is invalid")
	}
	return nil
}

func (c healthConfig) readinessTimeout() time.Duration {
	return time.Duration(c.ReadinessTimeoutMS) * time.Millisecond
}
func (c telemetryConfig) exportTimeout() time.Duration {
	return time.Duration(c.ExportTimeoutMS) * time.Millisecond
}
