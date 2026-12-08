package main

import (
	"bytes"
	"context"
	"crypto/tls"
	"crypto/x509"
	"errors"
	"flag"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/url"
	"os"
	"os/signal"
	"sort"
	"strings"
	"syscall"
	"time"

	"github.com/redis/go-redis/v9"
	"google.golang.org/grpc"
	"google.golang.org/grpc/connectivity"
	"google.golang.org/grpc/credentials"

	"github.com/dangthobach/bpmp-platform/apps/go/api-gateway/internal/adapter/redislimit"
	"github.com/dangthobach/bpmp-platform/apps/go/api-gateway/internal/adapter/redissession"
	"github.com/dangthobach/bpmp-platform/apps/go/api-gateway/internal/adapter/runtimepolicy"
	"github.com/dangthobach/bpmp-platform/apps/go/api-gateway/internal/apidocs"
	"github.com/dangthobach/bpmp-platform/apps/go/api-gateway/internal/config"
	"github.com/dangthobach/bpmp-platform/apps/go/api-gateway/internal/gateway"
	authoringv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/authoring/v1"
	configurationv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/configuration/v1"
	enginev1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/engine/v1"
	governancev1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/governance/v1"
	humanv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/human/v1"
	projectionv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/projection/v1"
	platformhealth "github.com/dangthobach/bpmp-platform/go/platform/health"
	platformmetrics "github.com/dangthobach/bpmp-platform/go/platform/metrics"
	"github.com/dangthobach/bpmp-platform/go/platform/requestmeta"
	"github.com/dangthobach/bpmp-platform/go/platform/runtimeconfig"
	"github.com/dangthobach/bpmp-platform/go/platform/servermiddleware"
	platformtelemetry "github.com/dangthobach/bpmp-platform/go/platform/telemetry"
)

func main() {
	path := flag.String("config", os.Getenv("API_GATEWAY_CONFIG"), "path to API gateway JSON configuration")
	flag.Parse()
	if *path == "" {
		slog.Error("configuration path is required")
		os.Exit(2)
	}
	if err := run(*path); err != nil {
		slog.Error("api-gateway stopped", "error", err)
		os.Exit(1)
	}
}
func run(path string) error {
	value, err := config.Load(path)
	if err != nil {
		return err
	}
	ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
	defer stop()
	tracerProvider, err := platformtelemetry.Start(ctx, platformtelemetry.Config{
		ServiceName:    value.Telemetry.ServiceName,
		ServiceVersion: value.Telemetry.ServiceVersion,
		Endpoint:       value.Telemetry.Endpoint,
		Insecure:       value.Telemetry.Insecure,
		SampleRatio:    value.Telemetry.SampleRatio,
		ExportTimeout:  value.Telemetry.ExportTimeout(),
	})
	if err != nil {
		return err
	}
	defer func() {
		shutdownCtx, cancel := context.WithTimeout(context.Background(), value.Telemetry.ExportTimeout())
		defer cancel()
		if shutdownErr := tracerProvider.Shutdown(shutdownCtx); shutdownErr != nil {
			slog.Error("flush OpenTelemetry", "error", shutdownErr)
		}
	}()
	clientCertificate, err := tls.LoadX509KeyPair(value.UpstreamTLS.Certificate, value.UpstreamTLS.PrivateKey)
	if err != nil {
		return err
	}
	roots, err := certPool(value.UpstreamTLS.CA)
	if err != nil {
		return err
	}
	engineConn, err := grpc.NewClient(value.EngineAddress, grpc.WithTransportCredentials(credentials.NewTLS(&tls.Config{MinVersion: tls.VersionTLS13, ServerName: value.UpstreamTLS.EngineServerName, RootCAs: roots, Certificates: []tls.Certificate{clientCertificate}})), grpc.WithUnaryInterceptor(requestmeta.UnaryClientInterceptor()), grpc.WithStreamInterceptor(requestmeta.StreamClientInterceptor()), grpc.WithStatsHandler(platformtelemetry.GRPCClientStatsHandler()), grpc.WithDefaultCallOptions(grpc.MaxCallRecvMsgSize(value.GRPC.MaxReceiveBytes), grpc.MaxCallSendMsgSize(value.GRPC.MaxSendBytes)))
	if err != nil {
		return err
	}
	defer engineConn.Close()
	humanConn, err := grpc.NewClient(value.HumanAddress, grpc.WithTransportCredentials(credentials.NewTLS(&tls.Config{MinVersion: tls.VersionTLS13, ServerName: value.UpstreamTLS.HumanServerName, RootCAs: roots, Certificates: []tls.Certificate{clientCertificate}})), grpc.WithUnaryInterceptor(requestmeta.UnaryClientInterceptor()), grpc.WithStreamInterceptor(requestmeta.StreamClientInterceptor()), grpc.WithStatsHandler(platformtelemetry.GRPCClientStatsHandler()), grpc.WithDefaultCallOptions(grpc.MaxCallRecvMsgSize(value.GRPC.MaxReceiveBytes), grpc.MaxCallSendMsgSize(value.GRPC.MaxSendBytes)))
	if err != nil {
		return err
	}
	defer humanConn.Close()
	projectionConn, err := grpc.NewClient(value.ProjectionAddress, grpc.WithTransportCredentials(credentials.NewTLS(&tls.Config{MinVersion: tls.VersionTLS13, ServerName: value.UpstreamTLS.ProjectionServerName, RootCAs: roots, Certificates: []tls.Certificate{clientCertificate}})), grpc.WithUnaryInterceptor(requestmeta.UnaryClientInterceptor()), grpc.WithStreamInterceptor(requestmeta.StreamClientInterceptor()), grpc.WithStatsHandler(platformtelemetry.GRPCClientStatsHandler()), grpc.WithDefaultCallOptions(grpc.MaxCallRecvMsgSize(value.GRPC.MaxReceiveBytes), grpc.MaxCallSendMsgSize(value.GRPC.MaxSendBytes)))
	if err != nil {
		return err
	}
	defer projectionConn.Close()
	var authoringConn *grpc.ClientConn
	if value.AuthoringAddress != "" {
		authoringConn, err = grpc.NewClient(value.AuthoringAddress, grpc.WithTransportCredentials(credentials.NewTLS(&tls.Config{MinVersion: tls.VersionTLS13, ServerName: value.UpstreamTLS.AuthoringServerName, RootCAs: roots, Certificates: []tls.Certificate{clientCertificate}})), grpc.WithUnaryInterceptor(requestmeta.UnaryClientInterceptor()), grpc.WithStreamInterceptor(requestmeta.StreamClientInterceptor()), grpc.WithStatsHandler(platformtelemetry.GRPCClientStatsHandler()), grpc.WithDefaultCallOptions(grpc.MaxCallRecvMsgSize(value.GRPC.MaxReceiveBytes), grpc.MaxCallSendMsgSize(value.GRPC.MaxSendBytes)))
		if err != nil {
			return fmt.Errorf("connect Authoring service: %w", err)
		}
		defer authoringConn.Close()
	}
	var governanceConn *grpc.ClientConn
	if value.GovernanceAddress != "" {
		governanceConn, err = grpc.NewClient(value.GovernanceAddress, grpc.WithTransportCredentials(credentials.NewTLS(&tls.Config{MinVersion: tls.VersionTLS13, ServerName: value.UpstreamTLS.GovernanceServerName, RootCAs: roots, Certificates: []tls.Certificate{clientCertificate}})), grpc.WithUnaryInterceptor(requestmeta.UnaryClientInterceptor()), grpc.WithStreamInterceptor(requestmeta.StreamClientInterceptor()), grpc.WithStatsHandler(platformtelemetry.GRPCClientStatsHandler()), grpc.WithDefaultCallOptions(grpc.MaxCallRecvMsgSize(value.GRPC.MaxReceiveBytes), grpc.MaxCallSendMsgSize(value.GRPC.MaxSendBytes)))
		if err != nil {
			return fmt.Errorf("connect Governance service: %w", err)
		}
		defer governanceConn.Close()
	}
	configurationConn, err := grpc.NewClient(
		value.RuntimeConfig.ResolverAddress,
		grpc.WithTransportCredentials(credentials.NewTLS(&tls.Config{
			MinVersion: tls.VersionTLS13, ServerName: value.UpstreamTLS.ConfigurationServerName,
			RootCAs: roots, Certificates: []tls.Certificate{clientCertificate},
		})),
		grpc.WithUnaryInterceptor(requestmeta.UnaryClientInterceptor()),
		grpc.WithStreamInterceptor(requestmeta.StreamClientInterceptor()),
		grpc.WithStatsHandler(platformtelemetry.GRPCClientStatsHandler()),
		grpc.WithDefaultCallOptions(
			grpc.MaxCallRecvMsgSize(value.GRPC.MaxReceiveBytes),
			grpc.MaxCallSendMsgSize(value.GRPC.MaxSendBytes),
		),
	)
	if err != nil {
		return err
	}
	defer configurationConn.Close()
	configurationConn.Connect()
	configurationKafka, err := runtimeconfig.NewKafkaClient(value.RuntimeConfig.Kafka)
	if err != nil {
		return err
	}
	defer configurationKafka.Close()
	configurationCache, err := runtimeconfig.NewCache(
		configurationv1.ConfigurationOwner_CONFIGURATION_OWNER_API_GATEWAY,
	)
	if err != nil {
		return err
	}
	tenantIDs := append([]string(nil), value.RuntimeConfig.InitialTenantIDs...)
	sort.Strings(tenantIDs)
	configurationReloader, err := runtimeconfig.New(runtimeconfig.Config{
		Owner:                configurationv1.ConfigurationOwner_CONFIGURATION_OWNER_API_GATEWAY,
		PlatformReference:    value.RuntimeConfig.PlatformReference,
		EnvironmentReference: value.RuntimeConfig.EnvironmentReference,
		InitialTenantIDs:     tenantIDs,
		ResolveTimeout:       value.RuntimeConfig.ResolveTimeout(),
		Kafka:                value.RuntimeConfig.Kafka,
	}, configurationv1.NewConfigurationResolverServiceClient(configurationConn),
		configurationKafka, configurationCache)
	if err != nil {
		return err
	}
	bootstrapStarted := time.Now()
	slog.Info("bootstrapping API Gateway runtime configuration", "tenant_count", len(tenantIDs))
	if err = configurationReloader.Bootstrap(ctx); err != nil {
		return err
	}
	slog.Info("API Gateway runtime configuration ready", "elapsed", time.Since(bootstrapStarted))
	policyProvider, err := runtimepolicy.New(configurationCache)
	if err != nil {
		return err
	}
	configurationClient := &http.Client{
		Transport: platformtelemetry.HTTPTransport(&http.Transport{
			ForceAttemptHTTP2: true,
			TLSClientConfig: &tls.Config{
				MinVersion:   tls.VersionTLS13,
				ServerName:   value.UpstreamTLS.ConfigurationServerName,
				RootCAs:      roots,
				Certificates: []tls.Certificate{clientCertificate},
			},
		}),
		CheckRedirect: func(*http.Request, []*http.Request) error {
			return http.ErrUseLastResponse
		},
	}
	redisPassword, err := readOptionalSecret(value.RateLimit.RedisPasswordFile)
	if err != nil {
		return fmt.Errorf("read Redis password: %w", err)
	}
	redisClient := redis.NewClient(&redis.Options{
		Addr:     value.RateLimit.RedisAddress,
		Username: value.RateLimit.RedisUsername,
		Password: redisPassword,
		DB:       value.RateLimit.RedisDatabase,
	})
	defer redisClient.Close()
	rateLimitTimeout := time.Duration(value.RateLimit.OperationTimeoutMS) * time.Millisecond
	rateLimiter, err := redislimit.NewDynamic(
		redisClient,
		value.RateLimit.RedisKeyPrefix,
		rateLimitTimeout,
	)
	if err != nil {
		return err
	}
	pingCtx, cancelPing := context.WithTimeout(ctx, rateLimitTimeout)
	err = redisClient.Ping(pingCtx).Err()
	cancelPing()
	if err != nil {
		return fmt.Errorf("ping rate-limit Redis: %w", err)
	}
	var handlerOptions []gateway.HandlerOption
	var sessionStore *redissession.Store
	if authoringConn != nil {
		handlerOptions = append(handlerOptions, gateway.WithAuthoring(authoringv1.NewAuthoringServiceClient(authoringConn)))
	}
	if governanceConn != nil {
		handlerOptions = append(handlerOptions, gateway.WithGovernanceApproval(governancev1.NewGovernanceApprovalServiceClient(governanceConn)))
	}
	if value.BrowserSession.Enabled {
		var sessionErr error
		sessionStore, sessionErr = redissession.New(redisClient, redissession.Config{
			Prefix:           value.BrowserSession.RedisKeyPrefix,
			OperationTimeout: time.Duration(value.BrowserSession.OperationTimeoutMS) * time.Millisecond,
			MaxTokenBytes:    value.BrowserSession.MaxTokenBytes,
			MaxRecordBytes:   value.BrowserSession.MaxRecordBytes,
		})
		if sessionErr != nil {
			return sessionErr
		}
		handlerOptions = append(
			handlerOptions,
			gateway.WithBrowserSessions(sessionStore, value.BrowserSession),
		)
	}
	if value.AuthorizationURL != "" {
		authorizationClient := &http.Client{
			Transport: platformtelemetry.HTTPTransport(&http.Transport{
				ForceAttemptHTTP2: true,
				TLSClientConfig: &tls.Config{
					MinVersion: tls.VersionTLS13, ServerName: value.UpstreamTLS.AuthorizationServerName,
					RootCAs: roots, Certificates: []tls.Certificate{clientCertificate},
				},
			}),
			CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
		}
		handlerOptions = append(handlerOptions, gateway.WithAuthorizationAdmin(
			authorizationClient, value.AuthorizationURL, value.AuthorizationAudience,
		))
	}
	if value.CockpitGatewayURL != "" {
		realtimeClient := &http.Client{
			Transport: platformtelemetry.HTTPTransport(&http.Transport{
				ForceAttemptHTTP2: true,
				TLSClientConfig: &tls.Config{
					MinVersion: tls.VersionTLS13, ServerName: value.UpstreamTLS.CockpitGatewayServerName,
					RootCAs: roots, Certificates: []tls.Certificate{clientCertificate},
				},
				ResponseHeaderTimeout: 10 * time.Second,
			}),
			CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
		}
		handlerOptions = append(handlerOptions, gateway.WithRealtimeProxy(realtimeClient, value.CockpitGatewayURL))
	}
	if value.CaseServiceURL != "" {
		caseClient := &http.Client{
			Transport: platformtelemetry.HTTPTransport(&http.Transport{
				ForceAttemptHTTP2: true,
				TLSClientConfig: &tls.Config{
					MinVersion: tls.VersionTLS13, ServerName: value.UpstreamTLS.CaseServiceServerName,
					RootCAs: roots, Certificates: []tls.Certificate{clientCertificate},
				},
				ResponseHeaderTimeout: 10 * time.Second,
			}),
			CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
		}
		handlerOptions = append(handlerOptions, gateway.WithCaseServiceProxy(caseClient, value.CaseServiceURL))
	}
	if value.NotificationServiceURL != "" {
		notificationClient := &http.Client{
			Transport: platformtelemetry.HTTPTransport(&http.Transport{
				ForceAttemptHTTP2: true,
				TLSClientConfig: &tls.Config{
					MinVersion: tls.VersionTLS13, ServerName: value.UpstreamTLS.NotificationServiceServerName,
					RootCAs: roots, Certificates: []tls.Certificate{clientCertificate},
				},
				ResponseHeaderTimeout: 10 * time.Second,
			}),
			CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
		}
		handlerOptions = append(handlerOptions, gateway.WithNotificationServiceProxy(notificationClient, value.NotificationServiceURL))
	}
	newMTLSHTTPClient := func(serverName string) *http.Client {
		return &http.Client{
			Transport: platformtelemetry.HTTPTransport(&http.Transport{
				ForceAttemptHTTP2:     true,
				MaxIdleConnsPerHost:   64,
				IdleConnTimeout:       60 * time.Second,
				ResponseHeaderTimeout: 10 * time.Second,
				TLSClientConfig: &tls.Config{
					MinVersion:   tls.VersionTLS13,
					ServerName:   serverName,
					RootCAs:      roots,
					Certificates: []tls.Certificate{clientCertificate},
				},
			}),
			CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
		}
	}
	if value.DocumentAdapterURL != "" {
		handlerOptions = append(handlerOptions, gateway.WithDocumentAdapterProxy(newMTLSHTTPClient(value.UpstreamTLS.DocumentAdapterServerName), value.DocumentAdapterURL))
	}
	if value.IntegrationHubURL != "" {
		handlerOptions = append(handlerOptions, gateway.WithIntegrationHubProxy(newMTLSHTTPClient(value.UpstreamTLS.IntegrationHubServerName), value.IntegrationHubURL))
	}
	if value.MasterDataURL != "" {
		handlerOptions = append(handlerOptions, gateway.WithMasterDataProxy(newMTLSHTTPClient(value.UpstreamTLS.MasterDataServerName), value.MasterDataURL))
	}
	if value.AuditProjectionURL != "" {
		handlerOptions = append(handlerOptions, gateway.WithAuditProjectionProxy(newMTLSHTTPClient(value.UpstreamTLS.AuditProjectionServerName), value.AuditProjectionURL))
	}
	if value.OrganizationURL != "" {
		var orgClient *http.Client
		if strings.HasPrefix(value.OrganizationURL, "https://") {
			orgClient = newMTLSHTTPClient(value.UpstreamTLS.OrganizationServerName)
		} else {
			orgClient = &http.Client{
				Transport:     platformtelemetry.HTTPTransport(&http.Transport{MaxIdleConnsPerHost: 64, IdleConnTimeout: 60 * time.Second, ResponseHeaderTimeout: 10 * time.Second}),
				CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
			}
		}
		handlerOptions = append(handlerOptions, gateway.WithOrganizationProxy(orgClient, value.OrganizationURL))
	}
	if value.OIDC.Enabled {
		oidcRoots, rootErr := certPool(value.OIDC.CAFile)
		if rootErr != nil {
			return fmt.Errorf("load OIDC provider CA: %w", rootErr)
		}
		oidcClient := &http.Client{
			Transport: platformtelemetry.HTTPTransport(&http.Transport{
				ForceAttemptHTTP2: true,
				TLSClientConfig:   &tls.Config{MinVersion: tls.VersionTLS12, RootCAs: oidcRoots},
			}),
			Timeout: time.Duration(value.OIDC.OperationTimeoutMS) * time.Millisecond,
			CheckRedirect: func(*http.Request, []*http.Request) error {
				return http.ErrUseLastResponse
			},
		}
		issuerJWKS, jwksErr := loadOIDCJWKS(ctx, oidcClient, value.OIDC.JWKSURL, value.OIDC.Issuer)
		if jwksErr != nil {
			return fmt.Errorf("load Keycloak JWKS: %w", jwksErr)
		}
		handlerOptions = append(handlerOptions,
			gateway.WithOIDCLogin(value.OIDC, oidcClient, sessionStore, issuerJWKS),
		)
	}
	handlerOptions = append(handlerOptions,
		gateway.WithEngineManagement(enginev1.NewEngineManagementServiceClient(engineConn)),
		gateway.WithRuntimeV1Backend(gateway.NewDefaultRuntimeV1Backend()),
		gateway.WithMetricsRegistry(platformmetrics.NewRegistry("api-gateway")),
	)
	handler, err := gateway.NewWithPolicy(
		enginev1.NewEngineCommandServiceClient(engineConn),
		humanv1.NewHumanRuntimeServiceClient(humanConn),
		projectionv1.NewProjectionQueryServiceClient(projectionConn),
		rateLimiter,
		configurationClient,
		value,
		policyProvider,
		handlerOptions...,
	)
	if err != nil {
		return err
	}
	engineConn.Connect()
	humanConn.Connect()
	projectionConn.Connect()
	readinessChecks := []platformhealth.Check{
		connectionReady(engineConn),
		connectionReady(humanConn),
		connectionReady(projectionConn),
		func(ctx context.Context) error { return redisClient.Ping(ctx).Err() },
		httpReady(configurationClient, value.ConfigurationURL+"/readyz"),
		func(context.Context) error { return configurationCache.Ready(tenantIDs) },
		func(ctx context.Context) error { return configurationKafka.Ping(ctx) },
	}
	if authoringConn != nil {
		authoringConn.Connect()
		readinessChecks = append(readinessChecks, connectionReady(authoringConn))
	}
	healthHandler := platformhealth.Handler(value.Health.ReadinessTimeout(), readinessChecks...)
	routes := http.NewServeMux()
	routes.Handle("/livez", healthHandler)
	routes.Handle("/readyz", healthHandler)
	if value.APIDocs.Enabled {
		apiReference, docsErr := apidocs.New(apidocs.Config{
			OpenAPIPath:     value.APIDocs.OpenAPIPath,
			ReferencePath:   value.APIDocs.ReferencePath,
			ScalarScriptURL: value.APIDocs.ScalarScriptURL,
		})
		if docsErr != nil {
			return docsErr
		}
		apiReference.Register(routes)
	}
	routes.Handle("/", handler.Routes())
	admissionLimiter, err := servermiddleware.NewTokenBucket(
		value.HTTP.AdmissionRateRPS, value.HTTP.AdmissionBurst,
	)
	if err != nil {
		return err
	}
	transportHandler, err := servermiddleware.NewHTTP(servermiddleware.HTTPConfig{
		Service: value.Telemetry.ServiceName, RequestTimeout: value.HTTP.RequestTimeout(),
		TimeoutExempt:   func(request *http.Request) bool { return request.URL.Path == "/realtime/v1/events" },
		SecurityHeaders: true, RateLimiter: admissionLimiter,
	}, routes)
	if err != nil {
		return err
	}
	server := &http.Server{
		Addr:              value.ListenAddress,
		Handler:           platformtelemetry.HTTPHandler(value.Telemetry.ServiceName, transportHandler),
		ReadHeaderTimeout: value.HTTP.ReadHeaderTimeout(), ReadTimeout: value.HTTP.ReadTimeout(),
		WriteTimeout: value.HTTP.WriteTimeout(), IdleTimeout: value.HTTP.IdleTimeout(),
		MaxHeaderBytes: value.HTTP.MaxHeaderBytes,
	}
	errorsChannel := make(chan error, 2)
	go func() {
		errorsChannel <- server.ListenAndServeTLS(value.PublicTLS.Certificate, value.PublicTLS.PrivateKey)
	}()
	go func() {
		errorsChannel <- configurationReloader.Run(ctx)
	}()
	slog.Info("api-gateway started", "listen_address", value.ListenAddress)
	select {
	case <-ctx.Done():
		shutdownCtx, cancel := context.WithTimeout(context.Background(), value.HTTP.ShutdownTimeout())
		defer cancel()
		return server.Shutdown(shutdownCtx)
	case runErr := <-errorsChannel:
		if errors.Is(runErr, http.ErrServerClosed) {
			return nil
		}
		return runErr
	}
}

func loadOIDCJWKS(ctx context.Context, client *http.Client, endpoint, issuer string) ([]byte, error) {
	deadline, cancel := context.WithTimeout(ctx, time.Minute)
	defer cancel()
	issuerURL, err := url.Parse(issuer)
	if err != nil || issuerURL.Host == "" {
		return nil, errors.New("OIDC issuer URL is invalid")
	}
	ticker := time.NewTicker(time.Second)
	defer ticker.Stop()
	var lastErr error
	for {
		request, err := http.NewRequestWithContext(deadline, http.MethodGet, endpoint, nil)
		if err == nil {
			request.Host = issuerURL.Host
			request.Header.Set("Accept", "application/json")
			var response *http.Response
			response, err = client.Do(request)
			if err == nil {
				body, readErr := io.ReadAll(io.LimitReader(response.Body, (1<<20)+1))
				contentType := response.Header.Get("Content-Type")
				response.Body.Close()
				if readErr == nil && response.StatusCode == http.StatusOK &&
					len(body) <= 1<<20 && strings.Contains(strings.ToLower(contentType), "json") {
					return body, nil
				}
				lastErr = fmt.Errorf("JWKS endpoint returned status %d or an invalid bounded JSON document", response.StatusCode)
			} else {
				lastErr = err
			}
		} else {
			lastErr = err
		}
		select {
		case <-deadline.Done():
			return nil, fmt.Errorf("JWKS endpoint did not become available: %w (last error: %v)", deadline.Err(), lastErr)
		case <-ticker.C:
		}
	}
}

func httpReady(client *http.Client, endpoint string) platformhealth.Check {
	return func(ctx context.Context) error {
		request, err := http.NewRequestWithContext(ctx, http.MethodGet, endpoint, nil)
		if err != nil {
			return err
		}
		response, err := client.Do(request)
		if err != nil {
			return err
		}
		defer response.Body.Close()
		if response.StatusCode != http.StatusOK {
			return fmt.Errorf("configuration upstream health returned %s", response.Status)
		}
		return nil
	}
}

func readOptionalSecret(path string) (string, error) {
	if path == "" {
		return "", nil
	}
	value, err := os.ReadFile(path)
	if err != nil {
		return "", err
	}
	value = bytes.TrimSuffix(value, []byte("\n"))
	value = bytes.TrimSuffix(value, []byte("\r"))
	return string(value), nil
}

func connectionReady(connection *grpc.ClientConn) platformhealth.Check {
	return func(context.Context) error {
		state := connection.GetState()
		// grpc.ClientConn may enter IDLE after its idle timeout when no RPC is
		// active. Readiness must restart connection establishment instead of
		// leaving the whole Gateway unready until a business request happens to
		// use this upstream.
		if state == connectivity.Idle {
			connection.Connect()
			state = connection.GetState()
		}
		if state != connectivity.Ready {
			return fmt.Errorf("upstream connection state is %s", state)
		}
		return nil
	}
}

func certPool(path string) (*x509.CertPool, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	pool := x509.NewCertPool()
	if !pool.AppendCertsFromPEM(data) {
		return nil, errors.New("upstream CA contains no certificates")
	}
	return pool, nil
}
