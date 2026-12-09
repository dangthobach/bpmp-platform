package gateway

import (
	"bytes"
	"context"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"net/http"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/api-gateway/internal/config"
	"github.com/dangthobach/bpmp-platform/apps/go/api-gateway/internal/core/ports"
	authoringv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/authoring/v1"
	authv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/authorization/v1"
	enginev1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/engine/v1"
	governancev1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/governance/v1"
	humanv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/human/v1"
	projectionv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/projection/v1"
	platformauthz "github.com/dangthobach/bpmp-platform/go/platform/authz"
	"github.com/dangthobach/bpmp-platform/go/platform/authzen"
	"github.com/dangthobach/bpmp-platform/go/platform/metrics"
	"github.com/dangthobach/bpmp-platform/go/platform/requestmeta"
	"github.com/dangthobach/bpmp-platform/go/platform/txntoken"
	"google.golang.org/genproto/googleapis/rpc/errdetails"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/encoding/protojson"
	"google.golang.org/protobuf/proto"
)

type Handler struct {
	engine             ports.Engine
	engineManagement   enginev1.EngineManagementServiceClient
	human              ports.HumanRuntime
	projection         ports.Projection
	authoring          ports.Authoring
	governance         governancev1.GovernanceApprovalServiceClient
	verifier           *verifier
	workload           *workloadSigner
	limiter            ports.RateLimiter
	now                func() time.Time
	configurationProxy *configurationProxy
	authorizationProxy *authorizationProxy
	realtimeProxy      *realtimeProxy
	caseProxy            *caseProxy
	notificationProxy    *notificationProxy
	documentProxy        *httpsOriginProxy
	integrationProxy     *httpsOriginProxy
	masterDataProxy      *httpsOriginProxy
	auditProjectionProxy *httpsOriginProxy
	organizationProxy    *httpsOriginProxy
	allocationProxy      *httpsOriginProxy
	decisionProxy        *httpsOriginProxy
	policyProvider       PolicyProvider
	upstreams          *upstreamController
	sessionStore       ports.BrowserSessionStore
	sessionConfig      config.BrowserSession
	oidcConfig          config.OIDC
	oidcClient          httpDoer
	oidcJWKSMu          sync.RWMutex
	oidcVerifier        *verifier
	oidcJWKSRefreshedAt time.Time
	oidcTransactions    ports.OIDCTransactionStore
	runtimeV1Backend    RuntimeV1Backend
	metricsRegistry     *metrics.Registry
	entitlementProvider TenantEntitlementProvider
	membershipProvider  TenantMembershipProvider
	txnSigner           *txntoken.Signer
	ttsService          *TTSService
	authzenClient       *authzen.Client
}

type RuntimePolicy struct {
	ConfigVersion                  string
	PolicyVersion                  string
	ContentETag                    string
	RateLimitRequests              uint32
	RateLimitWindow                time.Duration
	UpstreamTimeout                time.Duration
	CircuitBreakerFailureThreshold uint32
	CircuitBreakerOpen             time.Duration
	BulkheadMaxConcurrency         uint32
	MaxRequestBodyBytes            int64
	MaxUpstreamResponseBytes       int64
	BatchChunkSize                 uint32
	BatchConcurrency               uint32
	UpstreamRetry                  RetryPolicy
	EncryptionKeyScope             string
}

type RetryPolicy struct {
	MaxAttempts      uint32
	InitialBackoff   time.Duration
	MaxBackoff       time.Duration
	MultiplierMillis uint32
}

type PolicyProvider interface {
	Policy(string) (RuntimePolicy, error)
}

type instancePolicyProvider interface {
	PolicyForInstance(string, string) (RuntimePolicy, error)
}

type dynamicRateLimiter interface {
	AllowPolicy(context.Context, string, uint32, time.Duration) (bool, error)
}

func NewWithPolicy(
	engine ports.Engine,
	human ports.HumanRuntime,
	projection ports.Projection,
	limiter ports.RateLimiter,
	configurationClient httpDoer,
	value config.Config,
	policyProvider PolicyProvider,
	options ...HandlerOption,
) (*Handler, error) {
	if projection == nil {
		return nil, errors.New("projection client is required")
	}
	identity, err := newVerifier(value.Identity)
	if err != nil {
		return nil, err
	}
	workload, err := newWorkloadSigner(value.Workload)
	if err != nil {
		return nil, err
	}
	handler, err := NewHandler(
		engine,
		human,
		identity,
		workload,
		limiter,
		policyProvider,
		options...,
	)
	if err != nil {
		return nil, err
	}
	handler.projection = projection
	handler.configurationProxy, err = newConfigurationProxy(
		configurationClient,
		value.ConfigurationURL,
	)
	if err != nil {
		return nil, err
	}
	return handler, nil
}

func NewHandler(
	engine ports.Engine,
	human ports.HumanRuntime,
	verifier *verifier,
	workload *workloadSigner,
	limiter ports.RateLimiter,
	policyProvider PolicyProvider,
	options ...HandlerOption,
) (*Handler, error) {
	if engine == nil || human == nil || verifier == nil || workload == nil ||
		limiter == nil || policyProvider == nil {
		return nil, errors.New("gateway dependencies are incomplete")
	}
	handler := &Handler{
		engine: engine, human: human, verifier: verifier, workload: workload,
		limiter: limiter, policyProvider: policyProvider,
		upstreams: newUpstreamController(), now: time.Now,
	}
	for _, option := range options {
		if option == nil {
			return nil, errors.New("gateway option is nil")
		}
		if err := option(handler); err != nil {
			return nil, err
		}
	}
	return handler, nil
}

func (h *Handler) Routes() http.Handler {
	mux := http.NewServeMux()
	if h.sessionStore != nil {
		mux.HandleFunc("GET /auth/session", h.getBrowserSession)
		mux.HandleFunc("POST /auth/session/logout", h.logoutBrowserSession)
		mux.HandleFunc("GET /bff/session/manifest", h.getDynamicCapabilityManifest)
		mux.HandleFunc("GET /bff/session/tenants", h.listSessionTenants)
		mux.HandleFunc("POST /bff/session/switch-tenant", h.switchSessionTenant)
	}
	if h.metricsRegistry != nil {
		mux.Handle("GET /metrics", h.metricsRegistry.Handler())
	}
	if h.txnSigner != nil && h.ttsService != nil {
		mux.HandleFunc("POST "+ttsExchangePath, h.handleTTSExchange)
	}
	if h.runtimeV1Backend != nil {
		mux.HandleFunc("POST /v1/runtime/messages/correlate", h.correlateRuntimeMessage)
		mux.HandleFunc("GET /v1/management/incidents", h.listRuntimeIncidents)
		mux.HandleFunc("POST /v1/management/incidents/{incidentId}/resolve", h.resolveRuntimeIncident)
	}
	if h.oidcClient != nil {
		mux.HandleFunc("GET /auth/oidc/login", h.startOIDCLogin)
		mux.HandleFunc("GET /auth/oidc/callback", h.completeOIDCLogin)
	}
	if h.realtimeProxy != nil {
		mux.HandleFunc("GET /realtime/v1/events", h.proxyRealtime)
	}
	if h.caseProxy != nil {
		mux.HandleFunc("GET /v1/customer-cases", h.proxyCase)
		mux.HandleFunc("GET /v1/customer-cases/{rest...}", h.proxyCase)
		mux.HandleFunc("POST /v1/customer-cases", h.proxyCase)
		mux.HandleFunc("GET /v1/service-offerings", h.proxyCase)
		mux.HandleFunc("GET /v1/service-offerings/{rest...}", h.proxyCase)
		mux.HandleFunc("POST /v1/service-offerings", h.proxyCase)
		mux.HandleFunc("POST /v1/service-offerings/{rest...}", h.proxyCase)
	}
	if h.notificationProxy != nil {
		for _, method := range []string{http.MethodGet, http.MethodPost, http.MethodPut, http.MethodPatch, http.MethodDelete} {
			mux.HandleFunc(method+" /v1/notifications", h.proxyNotification)
			mux.HandleFunc(method+" /v1/notifications/{rest...}", h.proxyNotification)
		}
	}
	if h.documentProxy != nil {
		for _, method := range []string{http.MethodGet, http.MethodPost, http.MethodDelete} {
			mux.HandleFunc(method+" /v1/documents", h.proxyDocument)
			mux.HandleFunc(method+" /v1/documents/{rest...}", h.proxyDocument)
			mux.HandleFunc(method+" /v1/document-templates", h.proxyDocument)
			mux.HandleFunc(method+" /v1/document-templates/{rest...}", h.proxyDocument)
		}
	}
	if h.integrationProxy != nil {
		for _, method := range []string{http.MethodGet, http.MethodPost, http.MethodPatch, http.MethodDelete} {
			mux.HandleFunc(method+" /v1/admin/endpoints", h.proxyIntegration)
			mux.HandleFunc(method+" /v1/admin/endpoints/{rest...}", h.proxyIntegration)
			mux.HandleFunc(method+" /v1/admin/integration/{rest...}", h.proxyIntegration)
			mux.HandleFunc(method+" /v1/data-transform/{rest...}", h.proxyIntegration)
			mux.HandleFunc(method+" /v1/admin/data-transform/{rest...}", h.proxyIntegration)
		}
	}
	if h.masterDataProxy != nil {
		for _, method := range []string{http.MethodGet, http.MethodPost} {
			mux.HandleFunc(method+" /v1/mdm/{rest...}", h.proxyMasterData)
		}
	}
	if h.auditProjectionProxy != nil {
		mux.HandleFunc("GET /v1/audit/entries", h.proxyAuditProjection)
		mux.HandleFunc("POST /v1/audit/rebuild", h.proxyAuditProjection)
	}
	if h.allocationProxy != nil {
		for _, method := range []string{http.MethodGet, http.MethodPost, http.MethodPut, http.MethodPatch, http.MethodDelete} {
			mux.HandleFunc(method+" /v1/allocations", h.proxyAllocation)
			mux.HandleFunc(method+" /v1/allocations/{rest...}", h.proxyAllocation)
		}
	}
	if h.decisionProxy != nil {
		for _, method := range []string{http.MethodGet, http.MethodPost, http.MethodPut} {
			mux.HandleFunc(method+" /v1/decisions/{rest...}", h.proxyDecision)
		}
	}
	if h.authorizationProxy != nil {
		mux.HandleFunc("GET /v1/admin/tenants", h.proxyTenantAdmin)
		mux.HandleFunc("POST /v1/admin/tenants", h.proxyTenantAdmin)
		mux.HandleFunc("GET /v1/admin/tenants/{tenantID}", h.proxyTenantAdmin)
		mux.HandleFunc("PUT /v1/admin/tenants/{tenantID}", h.proxyTenantAdmin)
		mux.HandleFunc("DELETE /v1/admin/tenants/{tenantID}", h.proxyTenantAdmin)
		mux.HandleFunc("PUT /v1/admin/tenants/{tenantID}/status", h.proxyTenantAdmin)
	}
	if h.organizationProxy != nil {
		mux.HandleFunc("GET /v1/organizations", h.proxyOrganization)
		mux.HandleFunc("POST /v1/organizations", h.proxyOrganization)
		mux.HandleFunc("GET /v1/organizations/{orgID}", h.proxyOrganization)
		mux.HandleFunc("POST /v1/organizations/{orgID}/nodes", h.proxyOrganization)
		mux.HandleFunc("POST /v1/organizations/{orgID}/nodes/{nodeID}/move", h.proxyOrganization)
		mux.HandleFunc("GET /v1/branch-scopes/{branchID}", h.proxyOrganization)
	}
	if h.governance != nil {
		mux.HandleFunc("POST /v1/governance/approvals", h.createGovernanceApproval)
		mux.HandleFunc("POST /v1/governance/approvals/{requestID}/decisions", h.recordGovernanceApproval)
		mux.HandleFunc("POST /v1/governance/approvals/{requestID}/submit", h.submitGovernanceApproval)
		mux.HandleFunc("GET /v1/governance/approvals/{requestID}", h.getGovernanceApproval)
	}
	for _, definition := range publicOperationDefinitions {
		if definition.configuration && h.configurationProxy == nil {
			continue
		}
		if (strings.HasPrefix(definition.Path, "/v1/access/") || strings.HasPrefix(definition.Path, "/v1/me/")) && h.authorizationProxy == nil {
			continue
		}
		if strings.HasPrefix(definition.Path, "/v1/authoring/") && h.authoring == nil {
			continue
		}
		definition := definition
		mux.HandleFunc(
			definition.Method+" "+definition.Path,
			func(w http.ResponseWriter, r *http.Request) {
				definition.handler(h, w, r)
			},
		)
	}
	return mux
}

type PublicOperation struct {
	Method      string
	Path        string
	OperationID string
}

type publicOperationDefinition struct {
	PublicOperation
	handler       func(*Handler, http.ResponseWriter, *http.Request)
	configuration bool
}

var publicOperationDefinitions = []publicOperationDefinition{
	{PublicOperation{http.MethodGet, "/v1/runtime/browser-configuration", "getBrowserConfiguration"}, (*Handler).browserConfiguration, false},
	{PublicOperation{http.MethodGet, "/v1/access/catalog/versions", "listAuthorizationCatalogVersions"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodGet, "/v1/access/catalog/entries", "listAuthorizationCatalogEntries"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodGet, "/v1/access/catalog/roles", "listAuthorizationRoles"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodGet, "/v1/access/users", "listIdentityUsers"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodGet, "/v1/access/roles", "listAuthorizationRolesDirect"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodGet, "/v1/access/permissions", "listAuthorizationPermissions"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodGet, "/v1/access/resources", "listAuthorizationResources"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodPost, "/v1/access/identity/profiles", "provisionIdentityProfile"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodPut, "/v1/access/identity/profiles/{userID}", "updateIdentityProfile"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodPost, "/v1/access/users/{userID}/roles/{roleID}", "assignIdentityRole"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodDelete, "/v1/access/users/{userID}/roles/{roleID}", "revokeIdentityRole"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodGet, "/v1/access/users/{userID}/effective-permissions", "getUserEffectivePermissions"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodPost, "/v1/access/users/{userID}/reset-password", "resetUserPassword"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodGet, "/v1/access/users/{userID}/sessions", "listUserSessions"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodDelete, "/v1/access/users/{userID}/sessions/{sessionID}", "revokeUserSession"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodGet, "/v1/me/preferences", "getMyPreferences"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodPut, "/v1/me/preferences", "putMyPreferences"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodGet, "/v1/access/users/{userID}/attributes", "getUserAttributes"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodPut, "/v1/access/users/{userID}/attributes", "replaceUserAttributes"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodGet, "/v1/access/users/by-attribute", "lookupUsersByAttribute"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodGet, "/v1/access/attribute-definitions", "listAttributeDefinitions"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodPost, "/v1/access/attribute-definitions", "upsertAttributeDefinition"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodPost, "/v1/access/revoke", "revokeUserAccess"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodDelete, "/v1/access/revoke/{userID}", "clearUserRevocation"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodPost, "/v1/access/roles", "createAuthorizationRole"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodPost, "/v1/access/permissions", "createAuthorizationPermission"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodGet, "/v1/access/catalog/audit", "listAuthorizationCatalogAudit"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodGet, "/v1/access/catalog/acknowledgements", "listAuthorizationCatalogAcknowledgements"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodGet, "/v1/access/queues", "listAccessQueues"}, (*Handler).listAccessQueues, false},
	{PublicOperation{http.MethodGet, "/v1/assignment-policies", "listAssignmentPolicies"}, (*Handler).listAssignmentPolicies, false},
	{PublicOperation{http.MethodPut, "/v1/assignment-policies", "upsertAssignmentPolicy"}, (*Handler).upsertAssignmentPolicy, false},
	{PublicOperation{http.MethodPost, "/v1/access/catalog/versions", "createAuthorizationCatalogDraft"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodPut, "/v1/access/catalog/versions/{versionID}", "updateAuthorizationCatalogDraft"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodPost, "/v1/access/catalog/versions/{versionID}/validate", "validateAuthorizationCatalog"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodPost, "/v1/access/catalog/versions/{versionID}/publish", "publishAuthorizationCatalog"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodGet, "/v1/access/catalog/versions/{versionID}/bundle", "downloadAuthorizationBundle"}, (*Handler).authorizationCatalog, false},
	{PublicOperation{http.MethodPost, "/v1/workflows/{workflowType}/instances", "startWorkflow"}, (*Handler).startWorkflow, false},
	{PublicOperation{http.MethodPost, "/v1/engine/batches", "createBatchOperation"}, (*Handler).createBatchOperation, false},
	{PublicOperation{http.MethodGet, "/v1/engine/batches", "listBatchOperations"}, (*Handler).listBatchOperations, false},
	{PublicOperation{http.MethodGet, "/v1/engine/batches/{batchID}", "getBatchOperation"}, (*Handler).getBatchOperation, false},
	{PublicOperation{http.MethodPost, "/v1/engine/batches/{batchID}/cancel", "cancelBatchOperation"}, (*Handler).cancelBatchOperation, false},
	{PublicOperation{http.MethodPost, "/v1/engine/instances/{instanceID}/modify", "modifyWorkflowInstance"}, (*Handler).modifyWorkflowInstance, false},
	{PublicOperation{http.MethodPost, "/v1/engine/instances/{instanceID}/migrate", "migrateProcessInstance"}, (*Handler).migrateProcessInstance, false},
	{PublicOperation{http.MethodPost, "/v1/engine/signals/broadcast", "broadcastSignal"}, (*Handler).broadcastSignal, false},
	{PublicOperation{http.MethodGet, "/v1/engine/timers", "listActiveTimers"}, (*Handler).listActiveTimers, false},
	{PublicOperation{http.MethodPost, "/v1/engine/timers/reschedule", "rescheduleTimer"}, (*Handler).rescheduleTimer, false},
	{PublicOperation{http.MethodGet, "/v1/work-items", "listWorkItems"}, (*Handler).listWorkItems, false},
	{PublicOperation{http.MethodGet, "/v1/work-items/facets", "getWorkItemFacets"}, (*Handler).getWorkItemFacets, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/process-models", "listProcessModels"}, (*Handler).listProcessModels, false},
	{PublicOperation{http.MethodPost, "/v1/authoring/process-models", "createProcessModel"}, (*Handler).createProcessModel, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/process-models/{processModelID}", "getProcessModel"}, (*Handler).getProcessModel, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/process-models/{processModelID}/readiness", "getProcessModelReadiness"}, (*Handler).getProcessModelReadiness, false},
	{PublicOperation{http.MethodPut, "/v1/authoring/process-models/{processModelID}/draft", "saveProcessModelDraft"}, (*Handler).saveProcessModelDraft, false},
	{PublicOperation{http.MethodPost, "/v1/authoring/process-models/{processModelID}/draft/validate", "validateProcessModelDraft"}, (*Handler).validateProcessModelDraft, false},
	{PublicOperation{http.MethodPost, "/v1/authoring/process-models/{processModelID}/versions", "checkinProcessModel"}, (*Handler).checkinProcessModel, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/process-models/{processModelID}/versions", "listProcessModelVersions"}, (*Handler).listProcessModelVersions, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/process-models/{processModelID}/versions/{versionID}", "getProcessModelVersion"}, (*Handler).getProcessModelVersion, false},
	{PublicOperation{http.MethodPost, "/v1/authoring/process-models/{processModelID}/deployments", "deployProcessModel"}, (*Handler).deployProcessModel, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/process-models/{processModelID}/deployments", "listRuntimeDeployments"}, (*Handler).listRuntimeDeployments, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/deployments/{deploymentID}", "getRuntimeDeployment"}, (*Handler).getRuntimeDeployment, false},
	{PublicOperation{http.MethodPost, "/v1/authoring/deployments/{deploymentID}/rollback", "rollbackRuntimeDeployment"}, (*Handler).rollbackRuntimeDeployment, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/decision-models", "listDecisionModels"}, (*Handler).listDecisionModels, false},
	{PublicOperation{http.MethodPost, "/v1/authoring/decision-models", "createDecisionModel"}, (*Handler).createDecisionModel, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/decision-models/{decisionModelID}", "getDecisionModel"}, (*Handler).getDecisionModel, false},
	{PublicOperation{http.MethodPut, "/v1/authoring/decision-models/{decisionModelID}/draft", "saveDecisionModelDraft"}, (*Handler).saveDecisionModelDraft, false},
	{PublicOperation{http.MethodPost, "/v1/authoring/decision-models/{decisionModelID}/draft/validate", "validateDecisionModelDraft"}, (*Handler).validateDecisionModelDraft, false},
	{PublicOperation{http.MethodPost, "/v1/authoring/decision-models/{decisionModelID}/versions", "checkinDecisionModel"}, (*Handler).checkinDecisionModel, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/decision-models/{decisionModelID}/versions", "listDecisionModelVersions"}, (*Handler).listDecisionModelVersions, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/decision-models/{decisionModelID}/versions/{versionID}", "getDecisionModelVersion"}, (*Handler).getDecisionModelVersion, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/forms", "listForms"}, (*Handler).listForms, false},
	{PublicOperation{http.MethodPost, "/v1/authoring/forms", "createForm"}, (*Handler).createForm, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/published-forms/{formKey}", "getPublishedFormByKey"}, (*Handler).getPublishedFormByKey, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/forms/{formID}", "getForm"}, (*Handler).getForm, false},
	{PublicOperation{http.MethodPut, "/v1/authoring/forms/{formID}/draft", "saveFormDraft"}, (*Handler).saveFormDraft, false},
	{PublicOperation{http.MethodPost, "/v1/authoring/forms/{formID}/draft/validate", "validateFormDraft"}, (*Handler).validateFormDraft, false},
	{PublicOperation{http.MethodPost, "/v1/authoring/forms/{formID}/versions", "publishForm"}, (*Handler).publishForm, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/forms/{formID}/versions", "listFormVersions"}, (*Handler).listFormVersions, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/forms/{formID}/versions/{versionID}", "getFormVersion"}, (*Handler).getFormVersion, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/projects", "listProjects"}, (*Handler).listProjects, false},
	{PublicOperation{http.MethodPost, "/v1/authoring/projects", "createProject"}, (*Handler).createProject, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/projects/{projectID}", "getProject"}, (*Handler).getProject, false},
	{PublicOperation{http.MethodPut, "/v1/authoring/projects/{projectID}", "updateProject"}, (*Handler).updateProject, false},
	{PublicOperation{http.MethodDelete, "/v1/authoring/projects/{projectID}", "archiveProject"}, (*Handler).archiveProject, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/keyword-profiles/resolve", "resolveKeywordProfile"}, (*Handler).resolveKeywordProfile, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/keyword-profiles", "listKeywordProfiles"}, (*Handler).listKeywordProfiles, false},
	{PublicOperation{http.MethodPost, "/v1/authoring/keyword-profiles", "createKeywordProfile"}, (*Handler).createKeywordProfile, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/keyword-profiles/{profileID}", "getKeywordProfile"}, (*Handler).getKeywordProfile, false},
	{PublicOperation{http.MethodPut, "/v1/authoring/keyword-profiles/{profileID}", "updateKeywordProfile"}, (*Handler).updateKeywordProfile, false},
	{PublicOperation{http.MethodDelete, "/v1/authoring/keyword-profiles/{profileID}", "deleteKeywordProfile"}, (*Handler).deleteKeywordProfile, false},
	{PublicOperation{http.MethodGet, "/v1/authoring/keyword-profile-assignments", "listKeywordProfileAssignments"}, (*Handler).listKeywordProfileAssignments, false},
	{PublicOperation{http.MethodPost, "/v1/authoring/keyword-profile-assignments", "createKeywordProfileAssignment"}, (*Handler).createKeywordProfileAssignment, false},
	{PublicOperation{http.MethodPut, "/v1/authoring/keyword-profile-assignments/{assignmentID}", "updateKeywordProfileAssignment"}, (*Handler).updateKeywordProfileAssignment, false},
	{PublicOperation{http.MethodDelete, "/v1/authoring/keyword-profile-assignments/{assignmentID}", "deleteKeywordProfileAssignment"}, (*Handler).deleteKeywordProfileAssignment, false},
	{PublicOperation{http.MethodGet, "/v1/process-instances/{instanceID}", "getProcessInstance"}, (*Handler).getProcessInstance, false},
	{PublicOperation{http.MethodGet, "/v1/work-items/{workItemID}", "getWorkItem"}, (*Handler).getWorkItem, false},
	{PublicOperation{http.MethodGet, "/v1/work-items/{workItemID}/history", "getWorkItemHistory"}, (*Handler).getWorkItemHistory, false},
	{PublicOperation{http.MethodPost, "/v1/work-items/bulk", "bulkMutateWorkItems"}, (*Handler).bulkMutateWorkItems, false},
	{PublicOperation{http.MethodPost, "/v1/work-items/{workItemID}/complete", "completeWorkItem"}, (*Handler).completeWorkItem, false},
	{PublicOperation{http.MethodPost, "/v1/work-items/{workItemID}/delegate", "delegateWorkItem"}, (*Handler).delegateWorkItem, false},
	{PublicOperation{http.MethodPost, "/v1/work-items/{workItemID}/claim", "claimWorkItem"}, (*Handler).claimWorkItem, false},
	{PublicOperation{http.MethodPost, "/v1/work-items/{workItemID}/unclaim", "unclaimWorkItem"}, (*Handler).unclaimWorkItem, false},
	{PublicOperation{http.MethodGet, "/v1/cases/{caseID}", "getCase"}, (*Handler).getCase, false},
	{PublicOperation{http.MethodGet, "/v1/audit-records", "listAuditRecords"}, (*Handler).listAuditRecords, false},
	{PublicOperation{http.MethodPost, "/v1/process-instances/completed/query", "queryCompletedProcesses"}, (*Handler).queryCompletedProcesses, false},
	{PublicOperation{http.MethodPost, "/v1/process-instances/query", "queryProcesses"}, (*Handler).queryProcesses, false},
	{PublicOperation{http.MethodGet, "/v1/process-instances/query-capabilities", "getProcessQueryCapabilities"}, (*Handler).getProcessQueryCapabilities, false},
	{PublicOperation{http.MethodPost, "/v1/process-instances/aggregate", "aggregateProcesses"}, (*Handler).aggregateProcesses, false},
	{PublicOperation{http.MethodPost, "/v1/process-events/query", "queryProcessEvents"}, (*Handler).queryProcessEvents, false},
	{PublicOperation{http.MethodPost, "/v1/saved-queries", "saveProcessQuery"}, (*Handler).saveProcessQuery, false},
	{PublicOperation{http.MethodGet, "/v1/saved-queries", "listSavedQueries"}, (*Handler).listSavedQueries, false},
	{PublicOperation{http.MethodDelete, "/v1/saved-queries/{savedQueryID}", "deleteSavedQuery"}, (*Handler).deleteSavedQuery, false},
	{PublicOperation{http.MethodPost, "/v1/saved-dashboards", "saveDashboard"}, (*Handler).saveDashboard, false},
	{PublicOperation{http.MethodGet, "/v1/saved-dashboards", "listDashboards"}, (*Handler).listDashboards, false},
	{PublicOperation{http.MethodDelete, "/v1/saved-dashboards/{dashboardID}", "deleteDashboard"}, (*Handler).deleteDashboard, false},
	{PublicOperation{http.MethodPost, "/v1/query-exports", "createQueryExport"}, (*Handler).createQueryExport, false},
	{PublicOperation{http.MethodGet, "/v1/query-exports/{exportID}", "getQueryExport"}, (*Handler).getQueryExport, false},
	{PublicOperation{http.MethodDelete, "/v1/query-exports/{exportID}", "cancelQueryExport"}, (*Handler).cancelQueryExport, false},
	{PublicOperation{http.MethodPost, "/v1/ops/query-plan", "explainQueryPlan"}, (*Handler).explainQueryPlan, false},
	{PublicOperation{http.MethodGet, "/v1/configuration/profiles", "listConfigurationProfiles"}, (*Handler).configuration, true},
	{PublicOperation{http.MethodPost, "/v1/configuration/profiles", "createConfigurationProfile"}, (*Handler).configuration, true},
	{PublicOperation{http.MethodGet, "/v1/configuration/profiles/{profileID}", "getConfigurationProfile"}, (*Handler).configuration, true},
	{PublicOperation{http.MethodPost, "/v1/configuration/profiles/{profileID}/versions", "addConfigurationDraft"}, (*Handler).configuration, true},
	{PublicOperation{http.MethodPost, "/v1/configuration/profiles/{profileID}/versions/{versionID}/publish", "publishConfigurationVersion"}, (*Handler).configuration, true},
	{PublicOperation{http.MethodPost, "/v1/configuration/profiles/{profileID}/versions/{versionID}/rollback", "rollbackConfigurationVersion"}, (*Handler).configuration, true},
	{PublicOperation{http.MethodPost, "/v1/configuration/profiles/{profileID}/versions/{versionID}/restore", "restoreConfigurationVersion"}, (*Handler).configuration, true},
	{PublicOperation{http.MethodPost, "/v1/configuration/profiles/{profileID}/retire", "retireConfigurationProfile"}, (*Handler).configuration, true},
	{PublicOperation{http.MethodGet, "/v1/configuration/profiles/{profileID}/diff", "diffConfigurationVersions"}, (*Handler).configuration, true},
}

func (h *Handler) queryCompletedProcesses(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if h.projection == nil {
		writeError(w, errUpstream)
		return
	}
	request := &projectionv1.QueryCompletedProcessesRequest{}
	if err = decodeProtoBody(w, r, request, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	request.TenantId = scope.tenantID
	request.ActorProof = actorProof(scope)
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, projectionDependency,
		func(ctx context.Context) (*projectionv1.QueryCompletedProcessesResponse, error) {
			return h.projection.QueryCompletedProcesses(ctx, request)
		})
	if err != nil {
		writeProjectionError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, response)
}

func (h *Handler) queryProcesses(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if h.projection == nil {
		writeError(w, errUpstream)
		return
	}
	request := &projectionv1.QueryProcessesRequest{}
	if err = decodeProtoBody(w, r, request, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	request.TenantId = scope.tenantID
	request.ActorProof = actorProof(scope)
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, projectionDependency,
		func(ctx context.Context) (*projectionv1.QueryProcessesResponse, error) {
			return h.projection.QueryProcesses(ctx, request)
		})
	if err != nil {
		writeProjectionError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, response)
}

func (h *Handler) getProcessQueryCapabilities(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if h.projection == nil {
		writeError(w, errUpstream)
		return
	}
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, projectionDependency,
		func(ctx context.Context) (*projectionv1.GetQueryCapabilitiesResponse, error) {
			return h.projection.GetQueryCapabilities(ctx, &projectionv1.GetQueryCapabilitiesRequest{
				TenantId: scope.tenantID, ActorProof: actorProof(scope),
			})
		})
	if err != nil {
		writeProjectionError(w, err)
		return
	}
	w.Header().Set("Cache-Control", "private, no-cache")
	writeJSON(w, http.StatusOK, response)
}

func (h *Handler) aggregateProcesses(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if h.projection == nil {
		writeError(w, errUpstream)
		return
	}
	request := &projectionv1.AggregateProcessesRequest{}
	if err = decodeProtoBody(w, r, request, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	request.TenantId, request.ActorProof = scope.tenantID, actorProof(scope)
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, projectionDependency,
		func(ctx context.Context) (*projectionv1.AggregateProcessesResponse, error) {
			return h.projection.AggregateProcesses(ctx, request)
		})
	if err != nil {
		writeProjectionError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, response)
}

func (h *Handler) queryProcessEvents(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if h.projection == nil {
		writeError(w, errUpstream)
		return
	}
	request := &projectionv1.QueryEventsRequest{}
	if err = decodeProtoBody(w, r, request, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	request.TenantId, request.ActorProof = scope.tenantID, actorProof(scope)
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, projectionDependency, func(ctx context.Context) (*projectionv1.QueryEventsResponse, error) {
		return h.projection.QueryEvents(ctx, request)
	})
	if err != nil {
		writeProjectionError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, response)
}

func (h *Handler) saveProcessQuery(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if h.projection == nil {
		writeError(w, errUpstream)
		return
	}
	request := &projectionv1.SaveQueryRequest{}
	if err = decodeProtoBody(w, r, request, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	request.TenantId, request.ActorProof = scope.tenantID, actorProof(scope)
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, projectionDependency, func(ctx context.Context) (*projectionv1.SaveQueryResponse, error) {
		return h.projection.SaveQuery(ctx, request)
	})
	if err != nil {
		writeProjectionError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, response)
}

func (h *Handler) listSavedQueries(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if h.projection == nil {
		writeError(w, errUpstream)
		return
	}
	pageSize, err := positiveUint32Query(r, "page_size")
	if err != nil {
		writeError(w, errInvalid)
		return
	}
	request := &projectionv1.ListSavedQueriesRequest{TenantId: scope.tenantID, ActorProof: actorProof(scope), PageSize: pageSize, PageToken: r.URL.Query().Get("page_token")}
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, projectionDependency, func(ctx context.Context) (*projectionv1.ListSavedQueriesResponse, error) {
		return h.projection.ListSavedQueries(ctx, request)
	})
	if err != nil {
		writeProjectionError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, response)
}

func (h *Handler) deleteSavedQuery(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if h.projection == nil {
		writeError(w, errUpstream)
		return
	}
	version, err := strconv.ParseUint(r.URL.Query().Get("expected_version"), 10, 64)
	if err != nil || version == 0 {
		writeError(w, errInvalid)
		return
	}
	request := &projectionv1.DeleteSavedQueryRequest{TenantId: scope.tenantID, Id: r.PathValue("savedQueryID"), ExpectedVersion: version, ActorProof: actorProof(scope)}
	_, err = invokeUpstream(h, upstreamContext(r, scope), scope, projectionDependency, func(ctx context.Context) (*projectionv1.DeleteSavedQueryResponse, error) {
		return h.projection.DeleteSavedQuery(ctx, request)
	})
	if err != nil {
		writeProjectionError(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (h *Handler) createQueryExport(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if h.projection == nil {
		writeError(w, errUpstream)
		return
	}
	request := &projectionv1.CreateQueryExportRequest{}
	if err = decodeProtoBody(w, r, request, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	request.TenantId, request.ActorProof = scope.tenantID, actorProof(scope)
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, projectionDependency, func(ctx context.Context) (*projectionv1.CreateQueryExportResponse, error) {
		return h.projection.CreateQueryExport(ctx, request)
	})
	if err != nil {
		writeProjectionError(w, err)
		return
	}
	writeJSON(w, http.StatusAccepted, response)
}

func (h *Handler) getQueryExport(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if h.projection == nil {
		writeError(w, errUpstream)
		return
	}
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, projectionDependency, func(ctx context.Context) (*projectionv1.GetQueryExportResponse, error) {
		return h.projection.GetQueryExport(ctx, &projectionv1.GetQueryExportRequest{TenantId: scope.tenantID, Id: r.PathValue("exportID"), ActorProof: actorProof(scope)})
	})
	if err != nil {
		writeProjectionError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, response)
}

func (h *Handler) cancelQueryExport(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if h.projection == nil {
		writeError(w, errUpstream)
		return
	}
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, projectionDependency, func(ctx context.Context) (*projectionv1.CancelQueryExportResponse, error) {
		return h.projection.CancelQueryExport(ctx, &projectionv1.CancelQueryExportRequest{TenantId: scope.tenantID, Id: r.PathValue("exportID"), ActorProof: actorProof(scope)})
	})
	if err != nil {
		writeProjectionError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, response)
}

func (h *Handler) explainQueryPlan(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	if h.projection == nil {
		writeError(w, errUpstream)
		return
	}
	request := &projectionv1.ExplainQueryPlanRequest{}
	if err = decodeProtoBody(w, r, request, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, errInvalid)
		return
	}
	request.TenantId, request.ActorProof = scope.tenantID, actorProof(scope)
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, projectionDependency, func(ctx context.Context) (*projectionv1.ExplainQueryPlanResponse, error) {
		return h.projection.ExplainQueryPlan(ctx, request)
	})
	if err != nil {
		writeProjectionError(w, err)
		return
	}
	w.Header().Set("Cache-Control", "no-store")
	writeJSON(w, http.StatusOK, response)
}

type browserConfigurationResponse struct {
	ConfigVersion    string `json:"config_version"`
	PolicyVersion    string `json:"policy_version"`
	BatchChunkSize   uint32 `json:"batch_chunk_size"`
	BatchConcurrency uint32 `json:"batch_concurrency"`
}

func (h *Handler) browserConfiguration(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	etag := `"` + scope.runtimePolicy.ContentETag + `"`
	w.Header().Set("Cache-Control", "private, no-cache")
	w.Header().Set("ETag", etag)
	if r.Header.Get("If-None-Match") == etag {
		w.WriteHeader(http.StatusNotModified)
		return
	}
	writeJSON(w, http.StatusOK, browserConfigurationResponse{
		ConfigVersion:    scope.runtimePolicy.ConfigVersion,
		PolicyVersion:    scope.runtimePolicy.PolicyVersion,
		BatchChunkSize:   scope.runtimePolicy.BatchChunkSize,
		BatchConcurrency: scope.runtimePolicy.BatchConcurrency,
	})
}

func PublicOperations() []PublicOperation {
	operations := make([]PublicOperation, 0, len(publicOperationDefinitions)+3)
	for _, definition := range publicOperationDefinitions {
		operations = append(operations, definition.PublicOperation)
	}
	operations = append(operations,
		PublicOperation{Method: http.MethodGet, Path: "/auth/oidc/login", OperationID: "startOIDCLogin"},
		PublicOperation{Method: http.MethodGet, Path: "/auth/oidc/callback", OperationID: "completeOIDCLogin"},
		PublicOperation{Method: http.MethodPost, Path: "/auth/session/logout", OperationID: "logoutBrowserSession"},
		PublicOperation{Method: http.MethodGet, Path: "/auth/session", OperationID: "getBrowserSession"},
	)
	return operations
}

type requestScope struct {
	tenantID, commandID, idempotencyKey, correlationID, actorID string
	traceParent, traceState                                     string
	zookie                                                      string
	authzEpoch                                                  uint64
	actorProofType                                              authv1.ActorProofType
	signedActorProof                                            []byte
	roles                                                       []string
	capabilities                                                []string
	occurredAt                                                  time.Time
	sessionBound                                                bool
	sessionExpiresAt                                            time.Time
	runtimePolicy                                               RuntimePolicy
}

func (h *Handler) authenticate(r *http.Request) (requestScope, error) {
	return h.authenticateRequest(r, true)
}

func (h *Handler) authenticateQuery(r *http.Request) (requestScope, error) {
	return h.authenticateRequest(r, false)
}

func (h *Handler) authenticateRequest(r *http.Request, commandRequired bool) (requestScope, error) {
	tenant := r.Header.Get("X-BPMP-Tenant-ID")
	command := r.Header.Get("X-Command-ID")
	idempotency := r.Header.Get("Idempotency-Key")
	correlation := r.Header.Get("X-Correlation-ID")
	traceParent := r.Header.Get("traceparent")
	traceState := r.Header.Get("tracestate")
	zookie := strings.TrimSpace(r.Header.Get(platformauthz.HeaderZookie))
	var authzEpoch uint64
	if zookie != "" {
		if _, zErr := platformauthz.ParseZookie(zookie); zErr != nil {
			return requestScope{}, errInvalid
		}
	}
	if rawEpoch := strings.TrimSpace(r.Header.Get("X-Authz-Epoch")); rawEpoch != "" {
		parsedEpoch, epochErr := strconv.ParseUint(rawEpoch, 10, 64)
		if epochErr != nil {
			return requestScope{}, errInvalid
		}
		authzEpoch = parsedEpoch
	}
	if (tenant != "" && !validID(tenant)) || !validID(correlation) ||
		(commandRequired && (!validID(command) || !validID(idempotency))) {
		return requestScope{}, errors.New("request scope headers are invalid")
	}
	if len(traceParent) > 512 || len(traceState) > 512 || strings.ContainsAny(traceParent+traceState, "\r\n") {
		return requestScope{}, errors.New("trace propagation headers are invalid")
	}
	now := h.now().UTC()
	identity, err := h.authenticateActor(r, tenant, now)
	if err != nil {
		return requestScope{}, err
	}
	tenant = identity.tenantID
	requestmeta.Enrich(r.Context(), requestmeta.Values{
		TenantID: tenant, CommandID: command, ActorID: identity.actorID,
	})
	policy, err := h.policyProvider.Policy(tenant)
	if err != nil {
		return requestScope{}, errUpstream
	}
	subject := tenant + "\x00" + identity.actorID
	allowed := false
	if limiter, dynamic := h.limiter.(dynamicRateLimiter); dynamic {
		allowed, err = limiter.AllowPolicy(
			r.Context(),
			subject,
			policy.RateLimitRequests,
			policy.RateLimitWindow,
		)
	} else {
		allowed, err = h.limiter.Allow(r.Context(), subject)
	}
	if err != nil {
		return requestScope{}, errUpstream
	}
	if !allowed {
		return requestScope{}, errRateLimited
	}
	caseRoute := r.URL.Path == "/v1/customer-cases" || strings.HasPrefix(r.URL.Path, "/v1/customer-cases/") ||
		r.URL.Path == "/v1/service-offerings" || strings.HasPrefix(r.URL.Path, "/v1/service-offerings/")
	notificationRoute := r.URL.Path == notificationPath || strings.HasPrefix(r.URL.Path, notificationPath+"/")
	documentRoute := r.URL.Path == "/v1/documents" || strings.HasPrefix(r.URL.Path, "/v1/documents/") ||
		r.URL.Path == "/v1/document-templates" || strings.HasPrefix(r.URL.Path, "/v1/document-templates/")
	integrationRoute := r.URL.Path == "/v1/admin/endpoints" || strings.HasPrefix(r.URL.Path, "/v1/admin/endpoints/") ||
		strings.HasPrefix(r.URL.Path, "/v1/admin/integration/") ||
		strings.HasPrefix(r.URL.Path, "/v1/data-transform/") ||
		strings.HasPrefix(r.URL.Path, "/v1/admin/data-transform/")
	mdmRoute := r.URL.Path == "/v1/mdm" || strings.HasPrefix(r.URL.Path, "/v1/mdm/")
	auditRoute := r.URL.Path == "/v1/audit" || strings.HasPrefix(r.URL.Path, "/v1/audit/")
	allocationRoute := r.URL.Path == "/v1/allocations" || strings.HasPrefix(r.URL.Path, "/v1/allocations/")
	decisionRoute := strings.HasPrefix(r.URL.Path, "/v1/decisions/")
	contextAudienceRequired := identity.fromBrowserSession || strings.HasPrefix(r.URL.Path, "/realtime/") || caseRoute || notificationRoute || documentRoute || integrationRoute || mdmRoute || auditRoute || allocationRoute || decisionRoute
	if contextAudienceRequired && (identity.proofType != authv1.ActorProofType_ACTOR_PROOF_TYPE_SIGNED_INTERNAL_CONTEXT || len(identity.signedProof) == 0) {
		audience, audienceOK := actorContextAudience(r.URL.Path, h.workload.id)
		if !audienceOK || h.authorizationProxy == nil {
			return requestScope{}, errUpstream
		}
		proofCommandID := command
		if proofCommandID == "" {
			proofCommandID = correlation
		}
		signedContext, err := h.authorizationProxy.issueActorContext(
			r.Context(), h.workload, tenant, identity.actorID, audience,
			proofCommandID, policy, now,
		)
		if err != nil {
			return requestScope{}, err
		}
		identity.signedProof = signedContext.proof
		identity.capabilities = signedContext.capabilities
		identity.roles = signedContext.roles
		identity.proofType = authv1.ActorProofType_ACTOR_PROOF_TYPE_SIGNED_INTERNAL_CONTEXT
	}
	requestmeta.Enrich(r.Context(), requestmeta.Values{PolicyVersion: policy.PolicyVersion})
	return requestScope{
		tenantID: tenant, commandID: command, idempotencyKey: idempotency,
		correlationID: correlation, actorID: identity.actorID,
		actorProofType:   identity.proofType,
		signedActorProof: append([]byte(nil), identity.signedProof...),
		roles:            append([]string(nil), identity.roles...),
		capabilities:     append([]string(nil), identity.capabilities...),
		traceParent:      traceParent, traceState: traceState,
		zookie:           zookie, authzEpoch: authzEpoch,
		occurredAt: now, runtimePolicy: policy,
		sessionBound: identity.fromBrowserSession, sessionExpiresAt: identity.sessionExpiresAt,
	}, nil
}

func actorProof(scope requestScope) *authv1.ActorProof {
	return &authv1.ActorProof{
		Type:        scope.actorProofType,
		SignedProof: append([]byte(nil), scope.signedActorProof...),
	}
}

func (h *Handler) listWorkItems(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	pageSize, err := positiveUint32Query(r, "page_size")
	if err != nil {
		writeError(w, errInvalid)
		return
	}
	var listScope humanv1.WorkItemListScope
	switch strings.ToLower(strings.TrimSpace(r.URL.Query().Get("scope"))) {
	case "", "all":
		listScope = humanv1.WorkItemListScope_WORK_ITEM_LIST_SCOPE_ALL
	case "mine", "assigned_to_me":
		listScope = humanv1.WorkItemListScope_WORK_ITEM_LIST_SCOPE_ASSIGNED_TO_ME
	case "group", "group_queue":
		listScope = humanv1.WorkItemListScope_WORK_ITEM_LIST_SCOPE_GROUP_QUEUE
	default:
		writeError(w, errInvalid)
		return
	}
	q := r.URL.Query()
	var fromEpochMS, toEpochMS uint64
	if rawFrom := strings.TrimSpace(q.Get("from_epoch_ms")); rawFrom != "" {
		parsed, parseErr := strconv.ParseUint(rawFrom, 10, 64)
		if parseErr != nil {
			writeError(w, errInvalid)
			return
		}
		fromEpochMS = parsed
	}
	if rawTo := strings.TrimSpace(q.Get("to_epoch_ms")); rawTo != "" {
		parsed, parseErr := strconv.ParseUint(rawTo, 10, 64)
		if parseErr != nil {
			writeError(w, errInvalid)
			return
		}
		toEpochMS = parsed
	}
	includeCompleted := strings.EqualFold(strings.TrimSpace(q.Get("include_completed")), "true")
	var keywordFields []string
	for _, rawField := range q["keyword_fields"] {
		for _, part := range strings.Split(rawField, ",") {
			if trimmed := strings.TrimSpace(part); trimmed != "" {
				keywordFields = append(keywordFields, trimmed)
			}
		}
	}

	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, humanDependency,
		func(ctx context.Context) (*humanv1.ListWorkItemsResponse, error) {
			return h.human.ListWorkItems(ctx, &humanv1.ListWorkItemsRequest{
				TenantId:         scope.tenantID,
				PageSize:         pageSize,
				PageToken:        q.Get("page_token"),
				ActorProof:       actorProof(scope),
				Scope:            listScope,
				ProjectId:        strings.TrimSpace(q.Get("project_id")),
				ProductCode:      strings.TrimSpace(q.Get("product_code")),
				ApplicationCode:  strings.TrimSpace(q.Get("application_code")),
				WorkflowType:     strings.TrimSpace(q.Get("workflow_type")),
				WorkflowVersion:  strings.TrimSpace(q.Get("workflow_version")),
				NodeId:           strings.TrimSpace(q.Get("node_id")),
				Status:           strings.TrimSpace(q.Get("status")),
				AssigneeId:       strings.TrimSpace(q.Get("assignee_id")),
				CandidateGroup:   strings.TrimSpace(q.Get("candidate_group")),
				TimeType:         strings.TrimSpace(q.Get("time_type")),
				FromEpochMs:      fromEpochMS,
				ToEpochMs:        toEpochMS,
				Keyword:          strings.TrimSpace(q.Get("keyword")),
				KeywordFields:    keywordFields,
				IncludeCompleted: includeCompleted,
				SortBy:           strings.TrimSpace(q.Get("sort_by")),
				SortDir:          strings.TrimSpace(q.Get("sort_dir")),
			})
		})
	if err != nil {
		writeHumanRuntimeError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, response)
}

func (h *Handler) getWorkItemFacets(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	includeCompleted := strings.EqualFold(strings.TrimSpace(r.URL.Query().Get("include_completed")), "true")
	if client, ok := h.human.(humanv1.HumanRuntimeServiceClient); ok {
		response, callErr := invokeUpstream(h, upstreamContext(r, scope), scope, humanDependency,
			func(ctx context.Context) (*humanv1.GetWorkItemFacetsResponse, error) {
				return client.GetWorkItemFacets(ctx, &humanv1.GetWorkItemFacetsRequest{
					TenantId:         scope.tenantID,
					ActorProof:       actorProof(scope),
					IncludeCompleted: includeCompleted,
				})
			})
		if callErr != nil {
			writeHumanRuntimeError(w, callErr)
			return
		}
		writeJSON(w, http.StatusOK, response)
		return
	}
	writeJSON(w, http.StatusOK, &humanv1.GetWorkItemFacetsResponse{})
}

func (h *Handler) getWorkItem(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	id := r.PathValue("workItemID")
	if !validID(id) {
		writeError(w, errInvalid)
		return
	}
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, humanDependency,
		func(ctx context.Context) (*humanv1.GetWorkItemResponse, error) {
			return h.human.GetWorkItem(ctx, &humanv1.GetWorkItemRequest{
				TenantId:   scope.tenantID,
				WorkItemId: id,
				ActorProof: actorProof(scope),
			})
		})
	if err != nil {
		writeHumanRuntimeError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, response)
}

func (h *Handler) getWorkItemHistory(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	id := r.PathValue("workItemID")
	if !validID(id) {
		writeError(w, errInvalid)
		return
	}
	pageSize, err := positiveUint32Query(r, "page_size")
	if err != nil {
		writeError(w, errInvalid)
		return
	}
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, humanDependency,
		func(ctx context.Context) (*humanv1.GetWorkItemHistoryResponse, error) {
			return h.human.GetWorkItemHistory(ctx, &humanv1.GetWorkItemHistoryRequest{
				TenantId: scope.tenantID, WorkItemId: id, PageSize: pageSize,
				PageToken: r.URL.Query().Get("page_token"), ActorProof: actorProof(scope),
			})
		})
	if err != nil {
		writeHumanRuntimeError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, response)
}

type bulkWorkItemMutationBody struct {
	WorkItemID      string            `json:"work_item_id"`
	ExpectedVersion int64             `json:"expected_version"`
	Decision        string            `json:"decision"`
	FormVersionID   string            `json:"form_version_id"`
	Outputs         []json.RawMessage `json:"outputs"`
	AssigneeID      string            `json:"assignee_id"`
	CandidateGroup  string            `json:"candidate_group"`
	Reason          string            `json:"reason"`
}

type bulkWorkItemMutationBodyRequest struct {
	Mode   string                     `json:"mode"`
	Action string                     `json:"action"`
	Items  []bulkWorkItemMutationBody `json:"items"`
}

func (h *Handler) bulkMutateWorkItems(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	var body bulkWorkItemMutationBodyRequest
	if err = decodeBody(w, r, &body, scope.runtimePolicy.MaxRequestBodyBytes); err != nil || len(body.Items) == 0 || len(body.Items) > 20 {
		writeError(w, errInvalid)
		return
	}
	request := &humanv1.BulkMutateWorkItemsRequest{
		TenantId: scope.tenantID, OperationId: scope.commandID, IdempotencyKey: scope.idempotencyKey,
		CorrelationId: scope.correlationID, ActorProof: actorProof(scope),
	}
	switch strings.ToUpper(body.Mode) {
	case "PARTIAL":
		request.Mode = humanv1.WorkItemBulkMode_WORK_ITEM_BULK_MODE_PARTIAL
	case "ATOMIC":
		request.Mode = humanv1.WorkItemBulkMode_WORK_ITEM_BULK_MODE_ATOMIC
	default:
		writeError(w, errInvalid)
		return
	}
	switch strings.ToUpper(body.Action) {
	case "CLAIM":
		request.Action = humanv1.WorkItemBulkAction_WORK_ITEM_BULK_ACTION_CLAIM
	case "UNCLAIM":
		request.Action = humanv1.WorkItemBulkAction_WORK_ITEM_BULK_ACTION_UNCLAIM
	case "COMPLETE":
		request.Action = humanv1.WorkItemBulkAction_WORK_ITEM_BULK_ACTION_COMPLETE
	case "DELEGATE":
		request.Action = humanv1.WorkItemBulkAction_WORK_ITEM_BULK_ACTION_DELEGATE
	default:
		writeError(w, errInvalid)
		return
	}
	request.Items = make([]*humanv1.BulkWorkItemMutation, 0, len(body.Items))
	for _, input := range body.Items {
		if !validID(input.WorkItemID) || input.ExpectedVersion < 1 {
			writeError(w, errInvalid)
			return
		}
		item := &humanv1.BulkWorkItemMutation{
			WorkItemId: input.WorkItemID, ExpectedVersion: input.ExpectedVersion,
			Decision: input.Decision, FormVersionId: input.FormVersionID,
			AssigneeId: input.AssigneeID, CandidateGroup: input.CandidateGroup, Reason: input.Reason,
		}
		for _, rawOutput := range input.Outputs {
			variable := &enginev1.WorkflowVariable{}
			if err = (protojson.UnmarshalOptions{DiscardUnknown: false}).Unmarshal(rawOutput, variable); err != nil {
				writeError(w, errInvalid)
				return
			}
			item.Outputs = append(item.Outputs, variable)
		}
		request.Items = append(request.Items, item)
	}
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, humanDependency,
		func(ctx context.Context) (*humanv1.BulkMutateWorkItemsResponse, error) {
			return h.human.BulkMutateWorkItems(ctx, request)
		})
	if err != nil {
		writeHumanRuntimeError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, response)
}

func (h *Handler) getCase(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	id := r.PathValue("caseID")
	if !validID(id) {
		writeError(w, errInvalid)
		return
	}
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, humanDependency,
		func(ctx context.Context) (*humanv1.GetCaseResponse, error) {
			return h.human.GetCase(ctx, &humanv1.GetCaseRequest{
				TenantId:   scope.tenantID,
				CaseId:     id,
				ActorProof: actorProof(scope),
			})
		})
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	writeJSON(w, http.StatusOK, response)
}

func (h *Handler) listAuditRecords(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	pageSize, err := positiveUint32Query(r, "page_size")
	if err != nil {
		writeError(w, errInvalid)
		return
	}
	workItemID := r.URL.Query().Get("work_item_id")
	caseID := r.URL.Query().Get("case_id")
	if (workItemID != "" && !validID(workItemID)) || (caseID != "" && !validID(caseID)) {
		writeError(w, errInvalid)
		return
	}
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, humanDependency,
		func(ctx context.Context) (*humanv1.ListAuditRecordsResponse, error) {
			return h.human.ListAuditRecords(ctx, &humanv1.ListAuditRecordsRequest{
				TenantId:   scope.tenantID,
				WorkItemId: workItemID,
				CaseId:     caseID,
				PageSize:   pageSize,
				PageToken:  r.URL.Query().Get("page_token"),
				ActorProof: actorProof(scope),
			})
		})
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	writeJSON(w, http.StatusOK, response)
}

func positiveUint32Query(r *http.Request, name string) (uint32, error) {
	value := r.URL.Query().Get(name)
	if value == "" {
		return 0, nil
	}
	parsed, err := strconv.ParseUint(value, 10, 32)
	if err != nil || parsed == 0 {
		return 0, errInvalid
	}
	return uint32(parsed), nil
}

type startRequest struct {
	ProjectID       string                     `json:"project_id,omitempty"`
	InstanceID      string                     `json:"instance_id"`
	WorkflowVersion string                     `json:"workflow_version"`
	StartNodeID     string                     `json:"start_node_id"`
	Variables       map[string]json.RawMessage `json:"variables,omitempty"`
}

func (h *Handler) startWorkflow(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	var body startRequest
	if err = decodeBody(w, r, &body, scope.runtimePolicy.MaxRequestBodyBytes); err != nil {
		writeError(w, err)
		return
	}
	workflowType := r.PathValue("workflowType")
	if !validID(workflowType) || !validID(body.InstanceID) || !validID(body.WorkflowVersion) || !validID(body.StartNodeID) {
		writeError(w, errInvalid)
		return
	}
	initialVariables, err := mapInitialWorkflowVariables(body.Variables)
	if err != nil {
		writeError(w, errInvalid)
		return
	}
	if provider, ok := h.policyProvider.(instancePolicyProvider); ok {
		scope.runtimePolicy, err = provider.PolicyForInstance(scope.tenantID, body.InstanceID)
		if err != nil {
			writeError(w, errUpstream)
			return
		}
	}
	workload, err := h.workload.sign(scope.tenantID, scope.commandID, scope.occurredAt)
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	envelope := &enginev1.CommandEnvelope{TenantId: scope.tenantID, ProjectId: strings.TrimSpace(body.ProjectID), InstanceId: body.InstanceID, CommandId: scope.commandID, IdempotencyKey: scope.idempotencyKey, CorrelationId: scope.correlationID, ActorId: scope.actorID, WorkflowType: workflowType, WorkflowVersion: body.WorkflowVersion, OccurredAtEpochMs: uint64(scope.occurredAt.UnixMilli()), EncryptionKeyScope: scope.runtimePolicy.EncryptionKeyScope, Command: &enginev1.CommandEnvelope_StartWorkflow{StartWorkflow: &enginev1.StartWorkflow{InitialVariables: initialVariables}}, AuthorizationContext: &authv1.AuthorizationContext{TenantId: scope.tenantID, CommandId: scope.commandID, CorrelationId: scope.correlationID, EvaluatedAtEpochMs: uint64(scope.occurredAt.UnixMilli()), ActorProof: actorProof(scope), WorkloadProof: &authv1.WorkloadProof{SignedProof: workload}, Resource: &authv1.TransitionResource{WorkflowType: workflowType, WorkflowVersion: body.WorkflowVersion, InstanceId: body.InstanceID, ActiveNodeId: body.StartNodeID, Action: "START", ProjectId: strings.TrimSpace(body.ProjectID)}}}
	receipt, err := invokeUpstream(h, upstreamContext(r, scope), scope, engineDependency,
		func(ctx context.Context) (*enginev1.CommandReceipt, error) {
			return h.engine.HandleCommand(ctx, envelope)
		})
	if err != nil {
		slog.Error(
			"engine command failed",
			"error", err,
			"tenant_id", scope.tenantID,
			"correlation_id", scope.correlationID,
			"command_id", scope.commandID,
			"workflow_type", workflowType,
		)
		writeError(w, errUpstream)
		return
	}
	writeJSON(w, http.StatusAccepted, receipt)
}

type completeRequest struct {
	Decision        string                     `json:"decision"`
	ExpectedVersion int64                      `json:"expected_version"`
	Outputs         map[string]json.RawMessage `json:"outputs"`
	FormVersionID   string                     `json:"form_version_id"`
}

func (h *Handler) completeWorkItem(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	id := r.PathValue("workItemID")
	var body completeRequest
	if err = decodeBody(w, r, &body, scope.runtimePolicy.MaxRequestBodyBytes); err != nil || !validID(id) || strings.TrimSpace(body.Decision) == "" {
		writeError(w, errInvalid)
		return
	}
	outputs, err := mapInitialWorkflowVariables(body.Outputs)
	if err != nil {
		writeError(w, errInvalid)
		return
	}
	workItemResponse, err := invokeUpstream(h, upstreamContext(r, scope), scope, humanDependency, func(ctx context.Context) (*humanv1.GetWorkItemResponse, error) {
		return h.human.GetWorkItem(ctx, &humanv1.GetWorkItemRequest{TenantId: scope.tenantID, WorkItemId: id, ActorProof: actorProof(scope)})
	})
	if err != nil || workItemResponse.GetWorkItem() == nil {
		writeError(w, errUpstream)
		return
	}
	formVersionID := ""
	formKey := workItemResponse.GetWorkItem().GetFormKey()
	if formKey != "" {
		if h.authoring == nil || !hasCapability(scope.capabilities, "authoring.getPublishedForm") || body.FormVersionID == "" {
			writeError(w, errInvalid)
			return
		}
		form, formErr := invokeUpstream(h, upstreamContext(r, scope), scope, authoringDependency, func(ctx context.Context) (*authoringv1.GetFormByKeyResponse, error) {
			return h.authoring.GetFormByKey(ctx, &authoringv1.GetFormByKeyRequest{TenantId: scope.tenantID, FormKey: formKey, ActorProof: actorProof(scope)})
		})
		if formErr != nil || form.GetPublishedVersion().GetId() != body.FormVersionID || !validFormOutputs(form.GetPublishedVersion().GetSchemaJson(), body.Outputs) {
			writeError(w, errInvalid)
			return
		}
		formVersionID = body.FormVersionID
	} else if body.FormVersionID != "" {
		writeError(w, errInvalid)
		return
	}
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, humanDependency,
		func(ctx context.Context) (*humanv1.CompleteWorkItemResponse, error) {
			return h.human.CompleteWorkItem(ctx, &humanv1.CompleteWorkItemRequest{TenantId: scope.tenantID, WorkItemId: id, CommandId: scope.commandID, IdempotencyKey: scope.idempotencyKey, CorrelationId: scope.correlationID, Decision: body.Decision, ExpectedVersion: body.ExpectedVersion, ActorProof: actorProof(scope), Outputs: outputs, FormVersionId: formVersionID})
		})
	if err != nil {
		writeHumanRuntimeError(w, err)
		return
	}
	writeJSON(w, http.StatusAccepted, response)
}

type delegateRequest struct {
	ExpectedVersion int64  `json:"expected_version"`
	AssigneeID      string `json:"assignee_id"`
	CandidateGroup  string `json:"candidate_group"`
	Reason          string `json:"reason"`
}

func (h *Handler) delegateWorkItem(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	id := r.PathValue("workItemID")
	var body delegateRequest
	if err = decodeBody(w, r, &body, scope.runtimePolicy.MaxRequestBodyBytes); err != nil || !validID(id) || (body.AssigneeID == "") == (body.CandidateGroup == "") {
		writeError(w, errInvalid)
		return
	}
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, humanDependency,
		func(ctx context.Context) (*humanv1.DelegateWorkItemResponse, error) {
			return h.human.DelegateWorkItem(ctx, &humanv1.DelegateWorkItemRequest{TenantId: scope.tenantID, WorkItemId: id, CommandId: scope.commandID, IdempotencyKey: scope.idempotencyKey, CorrelationId: scope.correlationID, ExpectedVersion: body.ExpectedVersion, AssigneeId: body.AssigneeID, CandidateGroup: body.CandidateGroup, Reason: body.Reason, ActorProof: actorProof(scope)})
		})
	if err != nil {
		writeHumanRuntimeError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, response)
}

type claimRequest struct {
	ExpectedVersion int64 `json:"expected_version"`
}

func (h *Handler) claimWorkItem(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	id := r.PathValue("workItemID")
	var body claimRequest
	if err = decodeBody(w, r, &body, scope.runtimePolicy.MaxRequestBodyBytes); err != nil || !validID(id) || scope.actorID == "" {
		writeError(w, errInvalid)
		return
	}
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, humanDependency,
		func(ctx context.Context) (*humanv1.DelegateWorkItemResponse, error) {
			return h.human.DelegateWorkItem(ctx, &humanv1.DelegateWorkItemRequest{
				TenantId: scope.tenantID, WorkItemId: id,
				CommandId: scope.commandID, IdempotencyKey: scope.idempotencyKey,
				CorrelationId: scope.correlationID, ExpectedVersion: body.ExpectedVersion,
				AssigneeId: scope.actorID, CandidateGroup: "",
				ActorProof: actorProof(scope),
			})
		})
	if err != nil {
		writeHumanRuntimeError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, response)
}

type unclaimRequest struct {
	ExpectedVersion int64  `json:"expected_version"`
	CandidateGroup  string `json:"candidate_group"`
}

func (h *Handler) unclaimWorkItem(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	scope, err := h.authenticate(r)
	if err != nil {
		writeError(w, err)
		return
	}
	id := r.PathValue("workItemID")
	var body unclaimRequest
	if err = decodeBody(w, r, &body, scope.runtimePolicy.MaxRequestBodyBytes); err != nil || !validID(id) || strings.TrimSpace(body.CandidateGroup) == "" {
		writeError(w, errInvalid)
		return
	}
	response, err := invokeUpstream(h, upstreamContext(r, scope), scope, humanDependency,
		func(ctx context.Context) (*humanv1.DelegateWorkItemResponse, error) {
			return h.human.DelegateWorkItem(ctx, &humanv1.DelegateWorkItemRequest{
				TenantId: scope.tenantID, WorkItemId: id,
				CommandId: scope.commandID, IdempotencyKey: scope.idempotencyKey,
				CorrelationId: scope.correlationID, ExpectedVersion: body.ExpectedVersion,
				AssigneeId: "", CandidateGroup: strings.TrimSpace(body.CandidateGroup),
				ActorProof: actorProof(scope),
			})
		})
	if err != nil {
		writeHumanRuntimeError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, response)
}

func decodeBody(w http.ResponseWriter, r *http.Request, target any, max int64) error {
	r.Body = http.MaxBytesReader(w, r.Body, max)
	decoder := json.NewDecoder(r.Body)
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(target); err != nil {
		return err
	}
	if err := decoder.Decode(&struct{}{}); !errors.Is(err, io.EOF) {
		return errors.New("request body must contain exactly one JSON value")
	}
	return nil
}

func decodeProtoBody(w http.ResponseWriter, r *http.Request, target proto.Message, max int64) error {
	r.Body = http.MaxBytesReader(w, r.Body, max)
	data, err := io.ReadAll(r.Body)
	if err != nil {
		return err
	}
	return (protojson.UnmarshalOptions{DiscardUnknown: false}).Unmarshal(data, target)
}
func validID(value string) bool {
	return requestmeta.ValidID(value)
}

func upstreamContext(r *http.Request, scope requestScope) context.Context {
	return requestmeta.OutgoingContext(r.Context(), requestmeta.Values{
		CorrelationID: scope.correlationID,
		TenantID:      scope.tenantID,
		CommandID:     scope.commandID,
		TraceParent:   scope.traceParent,
		TraceState:    scope.traceState,
	})
}

// projectionScopeContext adds a short-lived, command-bound proof for Projection
// to resolve current organization hierarchy without trusting browser scope data.
func (h *Handler) projectionScopeContext(ctx context.Context, scope requestScope) (context.Context, error) {
	commandID := scope.correlationID
	proof, err := h.workload.sign(scope.tenantID, commandID, h.now().UTC())
	if err != nil {
		return nil, err
	}
	return metadata.AppendToOutgoingContext(ctx,
		"x-bpmp-workload-proof", hex.EncodeToString(proof),
		"x-bpmp-command-id", commandID,
	), nil
}

var (
	errInvalid      = errors.New("invalid request")
	errUnauthorized = errors.New("unauthorized")
	errForbidden    = errors.New("tenant is not configured")
	errRateLimited  = errors.New("rate limit exceeded")
	errUpstream     = errors.New("upstream unavailable")
)

func writeError(w http.ResponseWriter, err error) {
	status := http.StatusBadRequest
	code := "invalid_request"
	message := "Invalid request"
	retryable := false
	switch {
	case errors.Is(err, errUnauthorized):
		status = http.StatusUnauthorized
		code, message = "unauthorized", "Unauthorized"
		w.Header().Set("WWW-Authenticate", "Bearer")
	case errors.Is(err, errForbidden):
		status = http.StatusForbidden
		code, message = "forbidden", "Forbidden"
	case errors.Is(err, errRateLimited):
		status = http.StatusTooManyRequests
		code, message, retryable = "rate_limit_exceeded", "Rate limit exceeded", true
	case errors.Is(err, errUpstream):
		status = http.StatusBadGateway
		code, message, retryable = "upstream_unavailable", "Upstream unavailable", true
	}
	requestmeta.WriteProblemResponse(w, status, code, message, "", retryable)
}

type queryViolationResponse struct {
	Path    string `json:"path"`
	Rule    string `json:"rule"`
	Message string `json:"message"`
}

type queryProblemResponse struct {
	requestmeta.Problem
	Violations []queryViolationResponse `json:"violations,omitempty"`
}

func writeProjectionError(w http.ResponseWriter, err error) {
	grpcStatus, ok := status.FromError(err)
	if !ok {
		writeError(w, errUpstream)
		return
	}
	if grpcStatus.Code() == codes.PermissionDenied || grpcStatus.Code() == codes.Unauthenticated {
		writeError(w, errForbidden)
		return
	}
	if grpcStatus.Code() == codes.NotFound {
		requestmeta.WriteProblemResponse(w, http.StatusNotFound, "not_found", "Not found", grpcStatus.Message(), false)
		return
	}
	if grpcStatus.Code() == codes.Aborted {
		requestmeta.WriteProblemResponse(w, http.StatusConflict, "version_conflict", "Version conflict", grpcStatus.Message(), false)
		return
	}
	if grpcStatus.Code() == codes.DeadlineExceeded {
		requestmeta.WriteProblemResponse(w, http.StatusGatewayTimeout, "query_timeout", "Query timed out", grpcStatus.Message(), true)
		return
	}
	if grpcStatus.Code() != codes.InvalidArgument {
		writeError(w, errUpstream)
		return
	}
	violations := make([]queryViolationResponse, 0)
	for _, detail := range grpcStatus.Details() {
		badRequest, valid := detail.(*errdetails.BadRequest)
		if !valid {
			continue
		}
		for _, violation := range badRequest.GetFieldViolations() {
			rule, message := "invalid", violation.GetDescription()
			if before, after, found := strings.Cut(message, ": "); found {
				rule, message = before, after
			}
			violations = append(violations, queryViolationResponse{Path: violation.GetField(), Rule: rule, Message: message})
		}
	}
	problem := queryProblemResponse{Problem: requestmeta.Problem{
		Type: "https://docs.bpmp.dev/problems/query_validation_failed", Title: "Query validation failed",
		Status: http.StatusBadRequest, Detail: grpcStatus.Message(), Code: "query_validation_failed",
		RequestID: w.Header().Get(requestmeta.HTTPHeaderRequestID), CorrelationID: w.Header().Get(requestmeta.HTTPHeaderCorrelationID),
	}, Violations: violations}
	w.Header().Set("Content-Type", "application/problem+json")
	writeJSON(w, http.StatusBadRequest, problem)
}

func setCorrelationHeader(w http.ResponseWriter, r *http.Request) {
	if values, ok := requestmeta.FromContext(r.Context()); ok {
		w.Header().Set(requestmeta.HTTPHeaderCorrelationID, values.CorrelationID)
		return
	}
	if correlationID := r.Header.Get(requestmeta.HTTPHeaderCorrelationID); requestmeta.ValidID(correlationID) {
		w.Header().Set(requestmeta.HTTPHeaderCorrelationID, correlationID)
	}
}
func writeJSON(w http.ResponseWriter, status int, value any) {
	var body bytes.Buffer
	if err := json.NewEncoder(&body).Encode(value); err != nil {
		slog.Error("encode HTTP response", "error", err)
		requestmeta.WriteProblemResponse(w, http.StatusInternalServerError, "response_encoding_failed", "Response encoding failed", "response could not be encoded", false)
		return
	}
	if w.Header().Get("Content-Type") == "" {
		w.Header().Set("Content-Type", "application/json")
	}
	w.WriteHeader(status)
	if _, err := w.Write(body.Bytes()); err != nil {
		slog.Warn("write HTTP response", "error", err)
	}
}
