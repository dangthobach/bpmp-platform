package config

import (
	"bytes"
	"encoding/json"
	"errors"
	"net"
	"net/url"
	"os"
	"path"
	"strings"
	"time"

	"github.com/dangthobach/bpmp-platform/go/platform/kafkaconfig"
)

type Config struct {
	ListenAddress         string         `json:"listen_address"`
	EngineAddress         string         `json:"engine_address"`
	HumanAddress          string         `json:"human_address"`
	ProjectionAddress     string         `json:"projection_address"`
	AuthoringAddress      string         `json:"authoring_address"`
	GovernanceAddress     string         `json:"governance_address"`
	ConfigurationURL      string         `json:"configuration_url"`
	AuthorizationURL      string         `json:"authorization_url"`
	AuthorizationAudience string         `json:"authorization_audience"`
	CockpitGatewayURL      string         `json:"cockpit_gateway_url"`
	CaseServiceURL         string         `json:"case_service_url"`
	NotificationServiceURL string         `json:"notification_service_url"`
	DocumentAdapterURL     string         `json:"document_adapter_url"`
	IntegrationHubURL      string         `json:"integration_hub_url"`
	MasterDataURL          string         `json:"master_data_url"`
	AuditProjectionURL     string         `json:"audit_projection_url"`
	OrganizationURL        string         `json:"organization_url"`
	PublicTLS              PublicTLS      `json:"public_tls"`
	UpstreamTLS           UpstreamTLS    `json:"upstream_tls"`
	Identity              Identity       `json:"identity"`
	Workload              Workload       `json:"workload"`
	RateLimit             RateLimit      `json:"rate_limit"`
	HTTP                  HTTP           `json:"http"`
	GRPC                  GRPC           `json:"grpc"`
	Health                Health         `json:"health"`
	Telemetry             Telemetry      `json:"telemetry"`
	APIDocs               APIDocs        `json:"api_docs"`
	RuntimeConfig         RuntimeConfig  `json:"runtime_configuration"`
	BrowserSession        BrowserSession `json:"browser_session"`
	OIDC                  OIDC           `json:"oidc"`
}

type PublicTLS struct {
	Certificate string `json:"certificate"`
	PrivateKey  string `json:"private_key"`
}
type UpstreamTLS struct {
	Certificate              string `json:"certificate"`
	PrivateKey               string `json:"private_key"`
	CA                       string `json:"ca"`
	EngineServerName         string `json:"engine_server_name"`
	HumanServerName          string `json:"human_server_name"`
	ProjectionServerName     string `json:"projection_server_name"`
	ConfigurationServerName  string `json:"configuration_server_name"`
	AuthorizationServerName  string `json:"authorization_server_name"`
	CockpitGatewayServerName      string `json:"cockpit_gateway_server_name"`
	CaseServiceServerName         string `json:"case_service_server_name"`
	NotificationServiceServerName string `json:"notification_service_server_name"`
	DocumentAdapterServerName     string `json:"document_adapter_server_name"`
	IntegrationHubServerName      string `json:"integration_hub_server_name"`
	MasterDataServerName          string `json:"master_data_server_name"`
	AuditProjectionServerName     string `json:"audit_projection_server_name"`
	OrganizationServerName        string `json:"organization_server_name"`
	AuthoringServerName           string `json:"authoring_server_name"`
	GovernanceServerName          string `json:"governance_server_name"`
}
type Identity struct {
	JWKSPath         string   `json:"jwks_path"`
	Issuers          []string `json:"issuers"`
	Audiences        []string `json:"audiences"`
	Algorithms       []string `json:"algorithms"`
	MaxTokenBytes    int      `json:"max_token_bytes"`
	MaxJWKSKeys      int      `json:"max_jwks_keys"`
	ClockSkewSeconds int64    `json:"clock_skew_seconds"`
}
type Workload struct {
	ID             string `json:"id"`
	SigningKeyID   string `json:"signing_key_id"`
	PrivateKeyPath string `json:"private_key_path"`
	ProofTTLMS     int64  `json:"proof_ttl_ms"`
}
type RateLimit struct {
	RedisAddress       string `json:"redis_address"`
	RedisUsername      string `json:"redis_username"`
	RedisPasswordFile  string `json:"redis_password_file"`
	RedisDatabase      int    `json:"redis_database"`
	RedisKeyPrefix     string `json:"redis_key_prefix"`
	OperationTimeoutMS int64  `json:"operation_timeout_ms"`
}
type BrowserSession struct {
	Enabled            bool   `json:"enabled"`
	CookieName         string `json:"cookie_name"`
	CSRFHeaderName     string `json:"csrf_header_name"`
	RedisKeyPrefix     string `json:"redis_key_prefix"`
	OperationTimeoutMS int64  `json:"operation_timeout_ms"`
	MaxTokenBytes      int    `json:"max_token_bytes"`
	MaxRecordBytes     int64  `json:"max_record_bytes"`
}
type OIDC struct {
	Enabled               bool     `json:"enabled"`
	Issuer                string   `json:"issuer"`
	AuthorizationEndpoint string   `json:"authorization_endpoint"`
	TokenEndpoint         string   `json:"token_endpoint"`
	JWKSURL               string   `json:"jwks_url"`
	CAFile                string   `json:"ca_file"`
	ClientID              string   `json:"client_id"`
	RedirectURI           string   `json:"redirect_uri"`
	FrontendURL           string   `json:"frontend_url"`
	AllowedReturnOrigins  []string `json:"allowed_return_origins"`
	Scopes                []string `json:"scopes"`
	OperationTimeoutMS    int64    `json:"operation_timeout_ms"`
	TransactionTTLMS      int64    `json:"transaction_ttl_ms"`
	SessionTTLMS          int64    `json:"session_ttl_ms"`
}
type HTTP struct {
	ReadHeaderTimeoutMS int64  `json:"read_header_timeout_ms"`
	RequestTimeoutMS    int64  `json:"request_timeout_ms"`
	ReadTimeoutMS       int64  `json:"read_timeout_ms"`
	WriteTimeoutMS      int64  `json:"write_timeout_ms"`
	IdleTimeoutMS       int64  `json:"idle_timeout_ms"`
	ShutdownTimeoutMS   int64  `json:"shutdown_timeout_ms"`
	MaxHeaderBytes      int    `json:"max_header_bytes"`
	AdmissionRateRPS    uint32 `json:"admission_rate_rps"`
	AdmissionBurst      uint32 `json:"admission_burst"`
}
type GRPC struct {
	MaxReceiveBytes int `json:"max_receive_bytes"`
	MaxSendBytes    int `json:"max_send_bytes"`
}
type Health struct {
	ReadinessTimeoutMS int64 `json:"readiness_timeout_ms"`
}
type Telemetry struct {
	ServiceName     string  `json:"service_name"`
	ServiceVersion  string  `json:"service_version"`
	Endpoint        string  `json:"endpoint"`
	Insecure        bool    `json:"insecure"`
	SampleRatio     float64 `json:"sample_ratio"`
	ExportTimeoutMS int64   `json:"export_timeout_ms"`
}
type APIDocs struct {
	Enabled         bool   `json:"enabled"`
	OpenAPIPath     string `json:"openapi_path"`
	ReferencePath   string `json:"reference_path"`
	ScalarScriptURL string `json:"scalar_script_url"`
}
type RuntimeConfig struct {
	ResolverAddress      string               `json:"resolver_address"`
	PlatformReference    string               `json:"platform_reference"`
	EnvironmentReference string               `json:"environment_reference"`
	InitialTenantIDs     []string             `json:"initial_tenant_ids"`
	ResolveTimeoutMS     int64                `json:"resolve_timeout_ms"`
	Kafka                kafkaconfig.Consumer `json:"kafka"`
}

func Load(path string) (Config, error) {
	var value Config
	data, err := os.ReadFile(path)
	if err != nil {
		return value, err
	}
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	if err = decoder.Decode(&value); err != nil {
		return value, err
	}
	if err = value.Validate(); err != nil {
		return value, err
	}
	return value, nil
}

func (c Config) Validate() error {
	if c.ListenAddress == "" || c.EngineAddress == "" || c.HumanAddress == "" ||
		c.ProjectionAddress == "" || c.UpstreamTLS.ProjectionServerName == "" ||
		c.ConfigurationURL == "" || c.UpstreamTLS.ConfigurationServerName == "" ||
		c.Identity.JWKSPath == "" || len(c.Identity.Issuers) == 0 ||
		len(c.Identity.Audiences) == 0 || len(c.Identity.Algorithms) == 0 ||
		c.Workload.ID == "" || c.Workload.SigningKeyID == "" ||
		c.Workload.PrivateKeyPath == "" {
		return errors.New("api-gateway configuration is incomplete")
	}
	if c.RuntimeConfig.ResolverAddress == "" ||
		c.RuntimeConfig.PlatformReference == "" ||
		c.RuntimeConfig.EnvironmentReference == "" ||
		len(c.RuntimeConfig.InitialTenantIDs) == 0 ||
		c.RuntimeConfig.ResolveTimeoutMS <= 0 ||
		c.RuntimeConfig.Kafka.Validate() != nil {
		return errors.New("api-gateway runtime configuration is invalid")
	}
	if _, _, err := net.SplitHostPort(c.ListenAddress); err != nil {
		return err
	}
	if c.Identity.MaxTokenBytes <= 0 || c.Identity.MaxJWKSKeys <= 0 ||
		c.Workload.ProofTTLMS <= 0 || c.RateLimit.RedisAddress == "" ||
		c.RateLimit.RedisKeyPrefix == "" || c.RateLimit.OperationTimeoutMS <= 0 ||
		c.HTTP.ReadHeaderTimeoutMS <= 0 || c.HTTP.RequestTimeoutMS <= 0 ||
		c.HTTP.ReadTimeoutMS <= 0 ||
		c.HTTP.WriteTimeoutMS <= 0 || c.HTTP.IdleTimeoutMS <= 0 ||
		c.HTTP.ShutdownTimeoutMS <= 0 || c.HTTP.MaxHeaderBytes <= 0 ||
		c.HTTP.AdmissionRateRPS == 0 || c.HTTP.AdmissionBurst == 0 ||
		c.GRPC.MaxReceiveBytes <= 0 || c.GRPC.MaxSendBytes <= 0 {
		return errors.New("api-gateway bounds must be positive")
	}
	if c.Health.ReadinessTimeoutMS <= 0 ||
		c.Telemetry.ServiceName == "" ||
		c.Telemetry.ServiceVersion == "" ||
		c.Telemetry.Endpoint == "" ||
		c.Telemetry.SampleRatio < 0 ||
		c.Telemetry.SampleRatio > 1 ||
		c.Telemetry.ExportTimeoutMS <= 0 {
		return errors.New("api-gateway health and telemetry configuration is invalid")
	}
	if err := c.APIDocs.Validate(); err != nil {
		return err
	}
	if err := c.BrowserSession.Validate(); err != nil {
		return err
	}
	if err := c.OIDC.Validate(c.BrowserSession); err != nil {
		return err
	}
	if c.OIDC.Enabled && (c.AuthorizationURL == "" || c.AuthorizationAudience == "" || c.UpstreamTLS.AuthorizationServerName == "") {
		return errors.New("OIDC login requires the Authz subject-resolution upstream")
	}
	if c.AuthorizationURL != "" || c.AuthorizationAudience != "" || c.UpstreamTLS.AuthorizationServerName != "" {
		endpoint, parseErr := url.Parse(c.AuthorizationURL)
		if parseErr != nil || endpoint.Scheme != "https" || endpoint.Host == "" || endpoint.User != nil || endpoint.RawQuery != "" || endpoint.Fragment != "" || c.AuthorizationAudience == "" || c.UpstreamTLS.AuthorizationServerName == "" {
			return errors.New("API Gateway authorization proxy configuration is invalid")
		}
	}
	if c.CockpitGatewayURL != "" || c.UpstreamTLS.CockpitGatewayServerName != "" {
		endpoint, parseErr := url.Parse(c.CockpitGatewayURL)
		if parseErr != nil || endpoint.Scheme != "https" || endpoint.Host == "" || endpoint.User != nil || endpoint.RawQuery != "" || endpoint.Fragment != "" || c.UpstreamTLS.CockpitGatewayServerName == "" {
			return errors.New("API Gateway Cockpit realtime configuration is invalid")
		}
	}
	if c.CaseServiceURL != "" || c.UpstreamTLS.CaseServiceServerName != "" {
		endpoint, parseErr := url.Parse(c.CaseServiceURL)
		if parseErr != nil || endpoint.Scheme != "https" || endpoint.Host == "" || endpoint.User != nil || endpoint.RawQuery != "" || endpoint.Fragment != "" || c.UpstreamTLS.CaseServiceServerName == "" {
			return errors.New("API Gateway Case Service configuration is invalid")
		}
	}
	if c.NotificationServiceURL != "" || c.UpstreamTLS.NotificationServiceServerName != "" {
		endpoint, parseErr := url.Parse(c.NotificationServiceURL)
		if parseErr != nil || endpoint.Scheme != "https" || endpoint.Host == "" || endpoint.User != nil || endpoint.Path != "" || endpoint.RawQuery != "" || endpoint.Fragment != "" || c.UpstreamTLS.NotificationServiceServerName == "" {
			return errors.New("API Gateway Notification Service configuration is invalid")
		}
	}
	for _, pair := range []struct {
		name       string
		rawURL     string
		serverName string
	}{
		{"Document Adapter", c.DocumentAdapterURL, c.UpstreamTLS.DocumentAdapterServerName},
		{"Integration Hub", c.IntegrationHubURL, c.UpstreamTLS.IntegrationHubServerName},
		{"Master Data Service", c.MasterDataURL, c.UpstreamTLS.MasterDataServerName},
		{"Audit Projection Service", c.AuditProjectionURL, c.UpstreamTLS.AuditProjectionServerName},
	} {
		if pair.rawURL != "" || pair.serverName != "" {
			endpoint, parseErr := url.Parse(pair.rawURL)
			if parseErr != nil || endpoint.Scheme != "https" || endpoint.Host == "" || endpoint.User != nil || endpoint.Path != "" || endpoint.RawQuery != "" || endpoint.Fragment != "" || pair.serverName == "" {
				return errors.New("API Gateway " + pair.name + " configuration is invalid")
			}
		}
	}
	if c.OrganizationURL != "" || c.UpstreamTLS.OrganizationServerName != "" {
		endpoint, parseErr := url.Parse(c.OrganizationURL)
		validScheme := parseErr == nil && (endpoint.Scheme == "https" || endpoint.Scheme == "http")
		if !validScheme || endpoint.Host == "" || endpoint.User != nil || endpoint.Path != "" || endpoint.RawQuery != "" || endpoint.Fragment != "" ||
			(endpoint.Scheme == "https" && c.UpstreamTLS.OrganizationServerName == "") {
			return errors.New("API Gateway Organization Service configuration is invalid")
		}
	}
	if c.AuthoringAddress != "" || c.UpstreamTLS.AuthoringServerName != "" {
		if c.AuthoringAddress == "" || c.UpstreamTLS.AuthoringServerName == "" {
			return errors.New("API Gateway Authoring upstream configuration is incomplete")
		}
	}
	if c.GovernanceAddress != "" || c.UpstreamTLS.GovernanceServerName != "" {
		if c.GovernanceAddress == "" || c.UpstreamTLS.GovernanceServerName == "" {
			return errors.New("API Gateway Governance upstream configuration is incomplete")
		}
	}
	return nil
}

func (c OIDC) Validate(session BrowserSession) error {
	if !c.Enabled {
		return nil
	}
	endpoint := func(raw string) bool {
		parsed, err := url.Parse(raw)
		return err == nil && parsed.Scheme == "https" && parsed.Host != "" &&
			parsed.User == nil && parsed.Fragment == ""
	}
	redirect, redirectErr := url.Parse(c.RedirectURI)
	issuer, issuerErr := url.Parse(c.Issuer)
	if !session.Enabled || c.Issuer == "" || len(c.Issuer) > 512 || issuerErr != nil ||
		issuer.Scheme != "https" || issuer.Host == "" || issuer.RawQuery != "" ||
		!endpoint(c.Issuer) || !endpoint(c.AuthorizationEndpoint) || !endpoint(c.TokenEndpoint) || !endpoint(c.JWKSURL) || c.CAFile == "" ||
		redirectErr != nil || redirect.Scheme != "https" || redirect.Host == "" ||
		redirect.User != nil || redirect.RawQuery != "" || redirect.Fragment != "" ||
		c.ClientID == "" || len(c.ClientID) > 256 ||
		c.OperationTimeoutMS <= 0 || c.OperationTimeoutMS > 10_000 ||
		c.TransactionTTLMS < 60_000 || c.TransactionTTLMS > 600_000 ||
		c.SessionTTLMS < 60_000 || c.SessionTTLMS > 28_800_000 {
		return errors.New("api-gateway OIDC configuration is invalid")
	}
	frontend, frontendErr := url.Parse(c.FrontendURL)
	localHTTPFrontend := frontendErr == nil && frontend.Scheme == "http" &&
		(frontend.Hostname() == "localhost" || frontend.Hostname() == "127.0.0.1")
	if c.FrontendURL != "" && (frontendErr != nil || (!localHTTPFrontend && frontend.Scheme != "https") ||
		frontend.Host == "" || frontend.User != nil || frontend.RawQuery != "" || frontend.Fragment != "" ||
		(frontend.Path != "" && frontend.Path != "/") || frontend.Hostname() != redirect.Hostname()) {
		return errors.New("api-gateway OIDC frontend URL is invalid")
	}
	if len(c.Scopes) == 0 {
		return errors.New("api-gateway OIDC scopes are invalid")
	}
	seen := make(map[string]struct{}, len(c.Scopes))
	openid := false
	for _, scope := range c.Scopes {
		if scope == "" || len(scope) > 64 || strings.ContainsAny(scope, " \t\r\n") {
			return errors.New("api-gateway OIDC scopes are invalid")
		}
		if _, exists := seen[scope]; exists {
			return errors.New("api-gateway OIDC scopes contain duplicates")
		}
		seen[scope] = struct{}{}
		openid = openid || scope == "openid"
	}
	if !openid {
		return errors.New("api-gateway OIDC scopes must include openid")
	}
	for _, rawOrigin := range c.AllowedReturnOrigins {
		origin, originErr := url.Parse(rawOrigin)
		localhostHTTP := originErr == nil && origin.Scheme == "http" && (origin.Hostname() == "localhost" || origin.Hostname() == "127.0.0.1")
		if originErr != nil || origin.Host == "" || origin.User != nil || origin.Path != "" || origin.RawQuery != "" || origin.Fragment != "" || (origin.Scheme != "https" && !localhostHTTP) {
			return errors.New("api-gateway OIDC allowed return origin is invalid")
		}
	}
	return nil
}
func (c BrowserSession) Validate() error {
	if !c.Enabled {
		return nil
	}
	if c.CookieName != "__Host-bpmp_session" || c.CSRFHeaderName != "X-CSRF-Token" ||
		!validHTTPToken(c.CookieName) || !validHTTPToken(c.CSRFHeaderName) ||
		c.RedisKeyPrefix == "" || c.OperationTimeoutMS <= 0 || c.OperationTimeoutMS > 5_000 ||
		c.MaxTokenBytes <= 0 || c.MaxTokenBytes > 4_096 ||
		c.MaxRecordBytes <= 0 || c.MaxRecordBytes > 65_536 {
		return errors.New("api-gateway browser session configuration is invalid")
	}
	return nil
}
func validHTTPToken(value string) bool {
	if value == "" {
		return false
	}
	for _, character := range value {
		if character <= 32 || character >= 127 || strings.ContainsRune("()<>@,;:\\\"/[]?={}\t", character) {
			return false
		}
	}
	return true
}
func (c APIDocs) Validate() error {
	if !c.Enabled {
		return nil
	}
	if !validDocumentationPath(c.OpenAPIPath) ||
		!validDocumentationPath(c.ReferencePath) ||
		c.OpenAPIPath == c.ReferencePath {
		return errors.New("api-gateway documentation paths are invalid")
	}
	scriptURL, err := url.Parse(c.ScalarScriptURL)
	if err != nil || scriptURL.Scheme != "https" || scriptURL.Host == "" ||
		scriptURL.User != nil || scriptURL.RawQuery != "" || scriptURL.Fragment != "" {
		return errors.New("api-gateway Scalar script URL must be an HTTPS resource")
	}
	return nil
}
func validDocumentationPath(value string) bool {
	if value == "" || value[0] != '/' || value == "/" ||
		strings.ContainsAny(value, "{}*") || path.Clean(value) != value {
		return false
	}
	return value != "/livez" && value != "/readyz" &&
		value != "/v1" && !strings.HasPrefix(value, "/v1/")
}
func (c HTTP) ReadHeaderTimeout() time.Duration {
	return time.Duration(c.ReadHeaderTimeoutMS) * time.Millisecond
}
func (c HTTP) RequestTimeout() time.Duration {
	return time.Duration(c.RequestTimeoutMS) * time.Millisecond
}
func (c HTTP) ReadTimeout() time.Duration  { return time.Duration(c.ReadTimeoutMS) * time.Millisecond }
func (c HTTP) WriteTimeout() time.Duration { return time.Duration(c.WriteTimeoutMS) * time.Millisecond }
func (c HTTP) IdleTimeout() time.Duration  { return time.Duration(c.IdleTimeoutMS) * time.Millisecond }
func (c HTTP) ShutdownTimeout() time.Duration {
	return time.Duration(c.ShutdownTimeoutMS) * time.Millisecond
}
func (c Health) ReadinessTimeout() time.Duration {
	return time.Duration(c.ReadinessTimeoutMS) * time.Millisecond
}
func (c Telemetry) ExportTimeout() time.Duration {
	return time.Duration(c.ExportTimeoutMS) * time.Millisecond
}
func (c RuntimeConfig) ResolveTimeout() time.Duration {
	return time.Duration(c.ResolveTimeoutMS) * time.Millisecond
}
