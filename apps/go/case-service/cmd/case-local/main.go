// case-local is a loopback-only development boundary for the Case MFE.
// Production traffic must pass the authenticated Portal BFF.
package main

import (
	"context"
	"crypto/ed25519"
	"crypto/tls"
	"crypto/x509"
	"encoding/base64"
	"encoding/json"
	"errors"
	"flag"
	"log/slog"
	"net"
	"net/http"
	"os"
	"os/signal"
	"strconv"
	"strings"
	"syscall"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/case-service/internal/application"
	"github.com/dangthobach/bpmp-platform/apps/go/case-service/internal/postgres"
	"github.com/dangthobach/bpmp-platform/go/platform/actorcontext"
	"github.com/dangthobach/bpmp-platform/go/platform/authz"
	"github.com/dangthobach/bpmp-platform/go/platform/odsruntime"
	"github.com/dangthobach/bpmp-platform/go/platform/txntoken"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgxpool"
)

type zookieContextKey struct{}

func withZookie(ctx context.Context, zookie string) context.Context {
	if zookie == "" {
		return ctx
	}
	return context.WithValue(ctx, zookieContextKey{}, zookie)
}

func zookieFromContext(ctx context.Context) string {
	if ctx == nil {
		return ""
	}
	v, _ := ctx.Value(zookieContextKey{}).(string)
	return v
}

type handler struct {
	service     *application.Service
	offerings   *application.OfferingService
	proof       *actorcontext.Verifier
	txnVerifier *txntoken.Verifier
}

func main() {
	listen := flag.String("listen", "127.0.0.1:8085", "loopback listen address")
	flag.Parse()
	if err := run(*listen); err != nil {
		slog.Error("Case local service stopped", "error", err)
		os.Exit(1)
	}
}

func run(address string) error {
	host, _, err := net.SplitHostPort(address)
	if err != nil || net.ParseIP(host) == nil || net.ParseIP(host).IsLoopback() || !net.ParseIP(host).IsUnspecified() {
		return errors.New("authenticated Case API must bind a Docker-network interface")
	}
	dsn := os.Getenv("CASE_LOCAL_POSTGRES_DSN")
	if dsn == "" {
		return errors.New("CASE_LOCAL_POSTGRES_DSN is required")
	}
	ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
	defer stop()
	pool, err := pgxpool.New(ctx, dsn)
	if err != nil {
		return err
	}
	defer pool.Close()
	if err = pool.Ping(ctx); err != nil {
		return err
	}
	store, err := postgres.New(pool)
	if err != nil {
		return err
	}
	service, err := application.NewService(store, time.Now, uuid.New)
	if err != nil {
		return err
	}
	service.WithOfferings(store)
	offeringService, err := application.NewOfferingService(store, time.Now, uuid.New)
	if err != nil {
		return err
	}
	keyID, workloadID := os.Getenv("CASE_ACTOR_PROOF_KEY_ID"), os.Getenv("CASE_ACTOR_WORKLOAD_ID")
	proofBytes, err := os.ReadFile(os.Getenv("CASE_ACTOR_PROOF_PUBLIC_KEY"))
	if err != nil || len(proofBytes) != ed25519.PublicKeySize || keyID == "" || workloadID != "case-service" {
		return errors.New("Case actor proof trust configuration is invalid")
	}
	proofVerifier, err := actorcontext.New(actorcontext.Config{WorkloadID: workloadID, MaxBytes: 1 << 20, MaxRoles: 256, MaxCaps: 512,
		ClockSkew: 30 * time.Second, Keys: map[string]ed25519.PublicKey{keyID: ed25519.PublicKey(proofBytes)}})
	if err != nil {
		return err
	}
	txnVerifier, err := loadTxnTokenVerifierFromEnv()
	if err != nil {
		return err
	}
	h := &handler{service: service, offerings: offeringService, proof: proofVerifier, txnVerifier: txnVerifier}
	httpHandler := newHTTPHandler(h)
	certificate, err := tls.LoadX509KeyPair(os.Getenv("CASE_SERVER_CERTIFICATE"), os.Getenv("CASE_SERVER_PRIVATE_KEY"))
	if err != nil {
		return errors.New("Case API TLS identity is invalid")
	}
	caBytes, err := os.ReadFile(os.Getenv("CASE_CLIENT_CA"))
	if err != nil {
		return errors.New("Case API client CA is unavailable")
	}
	clientRoots := x509.NewCertPool()
	if !clientRoots.AppendCertsFromPEM(caBytes) {
		return errors.New("Case API client CA is invalid")
	}
	server := &http.Server{Addr: address, Handler: httpHandler, ReadHeaderTimeout: 5 * time.Second,
		TLSConfig: &tls.Config{MinVersion: tls.VersionTLS13, Certificates: []tls.Certificate{certificate}, ClientAuth: tls.RequireAndVerifyClientCert, ClientCAs: clientRoots}}
	listener, err := net.Listen("tcp", address)
	if err != nil {
		return err
	}
	defer listener.Close()
	go func() {
		<-ctx.Done()
		shutdownCtx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		_ = server.Shutdown(shutdownCtx)
	}()
	slog.Info("authenticated Case API listening", "address", address)
	err = server.ServeTLS(listener, "", "")
	if errors.Is(err, http.ErrServerClosed) {
		return nil
	}
	return err
}

// loadTxnTokenVerifierFromEnv loads the optional EdDSA Transaction Token public key from
// CASE_TXN_TOKEN_PUBLIC_KEY. It is backward-compatible when unset (returning nil, nil) and
// strictly fail-closed when set to a missing, unreadable, or malformed public key.
func loadTxnTokenVerifierFromEnv() (*txntoken.Verifier, error) {
	keyPath := strings.TrimSpace(os.Getenv("CASE_TXN_TOKEN_PUBLIC_KEY"))
	if keyPath == "" {
		return nil, nil
	}
	pubBytes, err := os.ReadFile(keyPath)
	if err != nil || len(pubBytes) != ed25519.PublicKeySize {
		return nil, errors.New("Case Txn-Token public key configuration is invalid")
	}
	keyID := defaultValue(strings.TrimSpace(os.Getenv("CASE_TXN_TOKEN_KEY_ID")), "tts-primary")
	issuer := defaultValue(strings.TrimSpace(os.Getenv("CASE_TXN_TOKEN_ISSUER")), "https://tts.internal.platform.io")
	trustDomain := defaultValue(strings.TrimSpace(os.Getenv("CASE_TXN_TOKEN_TRUST_DOMAIN")), "urn:platform:trust-domain:bpmp")
	return txntoken.NewEdDSAVerifier(
		issuer,
		trustDomain,
		map[string]ed25519.PublicKey{keyID: ed25519.PublicKey(pubBytes)},
		30*time.Second,
	)
}

func newHTTPHandler(h *handler) http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("GET /healthz", func(w http.ResponseWriter, _ *http.Request) {
		writeJSON(w, http.StatusOK, map[string]string{"status": "ok"})
	})
	mux.HandleFunc("GET /v1/customer-cases", h.search)
	mux.HandleFunc("POST /v1/customer-cases", h.create)
	mux.HandleFunc("GET /v1/customer-cases/{caseID}", h.get)
	mux.HandleFunc("GET /v1/customer-cases/{caseID}/timeline", h.timeline)
	mux.HandleFunc("GET /v1/customer-cases/{caseID}/process-events", h.processEvents)
	mux.HandleFunc("GET /v1/service-offerings", h.listOfferings)
	mux.HandleFunc("POST /v1/service-offerings", h.createOffering)
	mux.HandleFunc("GET /v1/service-offerings/{offeringID}", h.getOffering)
	mux.HandleFunc("POST /v1/service-offerings/{offeringID}/versions", h.createOfferingVersion)
	mux.HandleFunc("POST /v1/service-offerings/{offeringID}/versions/{versionID}/publish", h.publishOfferingVersion)
	mux.HandleFunc("POST /v1/service-offerings/{offeringID}/versions/{versionID}/retire", h.retireOfferingVersion)
	return odsruntime.DualActorProofMiddleware(h.txnVerifier, h.proof, zookieContextMiddleware(mux))
}

func zookieContextMiddleware(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		rawZookie := strings.TrimSpace(r.Header.Get(authz.HeaderZookie))
		if rawZookie != "" {
			if _, err := authz.ParseZookie(rawZookie); err != nil {
				writeProblem(w, http.StatusBadRequest, "invalid_zookie")
				return
			}
			w.Header().Set(authz.HeaderZookie, rawZookie)
			r = r.WithContext(withZookie(r.Context(), rawZookie))
		}
		next.ServeHTTP(w, r)
	})
}

func (h *handler) processEvents(w http.ResponseWriter, r *http.Request) {
	tenant, _, ok := h.authenticateProof(w, r, "", "case.read")
	if !ok {
		return
	}
	id, err := uuid.Parse(r.PathValue("caseID"))
	if err != nil {
		writeProblem(w, http.StatusBadRequest, "invalid_case_id")
		return
	}
	after, err := strconv.ParseInt(defaultValue(r.URL.Query().Get("after_sequence"), "0"), 10, 64)
	if err != nil {
		writeProblem(w, http.StatusBadRequest, "invalid_after_sequence")
		return
	}
	limit, err := strconv.Atoi(defaultValue(r.URL.Query().Get("limit"), "50"))
	if err != nil {
		writeProblem(w, http.StatusBadRequest, "invalid_limit")
		return
	}
	page, err := h.service.ProcessEvents(r.Context(), tenant, id, after, limit)
	if err != nil {
		writeServiceError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, page)
}

func (h *handler) create(w http.ResponseWriter, r *http.Request) {
	tenant, actor, ok := h.authenticateProof(w, r, r.Header.Get("X-Command-ID"), "case.create")
	if !ok {
		return
	}
	if r.Header.Get("Idempotency-Key") == "" || r.Header.Get("X-Command-ID") == "" {
		writeProblem(w, http.StatusBadRequest, "command_identity_required")
		return
	}
	r.Body = http.MaxBytesReader(w, r.Body, 64<<10)
	var body struct {
		ProjectID         string          `json:"project_id"`
		CustomerRef       string          `json:"customer_ref"`
		OfferingVersionID string          `json:"offering_version_id"`
		BranchRef         string          `json:"branch_ref"`
		WorkflowType      string          `json:"workflow_type"`
		WorkflowVersion   string          `json:"workflow_version"`
		IntakePayload     json.RawMessage `json:"intake_payload"`
	}
	decoder := json.NewDecoder(r.Body)
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(&body); err != nil {
		writeProblem(w, http.StatusBadRequest, "invalid_body")
		return
	}
	var offeringVersionID *uuid.UUID
	if strings.TrimSpace(body.OfferingVersionID) != "" {
		parsed, parseErr := uuid.Parse(strings.TrimSpace(body.OfferingVersionID))
		if parseErr != nil {
			writeProblem(w, http.StatusBadRequest, "invalid_offering_version_id")
			return
		}
		offeringVersionID = &parsed
	}
	result, err := h.service.Create(r.Context(), application.CreateRequest{
		TenantID: tenant, ActorID: actor, IdempotencyKey: r.Header.Get("Idempotency-Key"),
		CorrelationID: r.Header.Get("X-Correlation-ID"), ProjectID: body.ProjectID, CustomerRef: body.CustomerRef,
		OfferingVersionID: offeringVersionID, BranchRef: body.BranchRef,
		WorkflowType: body.WorkflowType, WorkflowVersion: body.WorkflowVersion,
		IntakePayload: body.IntakePayload,
	})
	if err != nil {
		writeServiceError(w, err)
		return
	}
	writeJSON(w, http.StatusAccepted, result)
}

func (h *handler) get(w http.ResponseWriter, r *http.Request) {
	tenant, _, ok := h.authenticateProof(w, r, "", "case.read")
	if !ok {
		return
	}
	id, err := uuid.Parse(r.PathValue("caseID"))
	if err != nil {
		writeProblem(w, http.StatusBadRequest, "invalid_case_id")
		return
	}
	view, err := h.service.GetView(r.Context(), tenant, id)
	if err != nil {
		writeServiceError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, view)
}

func (h *handler) timeline(w http.ResponseWriter, r *http.Request) {
	tenant, _, ok := h.authenticateProof(w, r, "", "case.read")
	if !ok {
		return
	}
	id, err := uuid.Parse(r.PathValue("caseID"))
	if err != nil {
		writeProblem(w, http.StatusBadRequest, "invalid_case_id")
		return
	}
	after, err := strconv.ParseInt(defaultValue(r.URL.Query().Get("after_version"), "0"), 10, 64)
	if err != nil {
		writeProblem(w, http.StatusBadRequest, "invalid_after_version")
		return
	}
	entries, err := h.service.Timeline(r.Context(), tenant, id, after, 50)
	if err != nil {
		writeServiceError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"entries": entries})
}

func (h *handler) search(w http.ResponseWriter, r *http.Request) {
	tenant, _, ok := h.authenticateProof(w, r, "", "case.read")
	if !ok {
		return
	}
	var beforeAt time.Time
	var beforeID uuid.UUID
	var err error
	if raw := r.URL.Query().Get("before_created_at"); raw != "" {
		beforeAt, err = time.Parse(time.RFC3339Nano, raw)
		if err != nil {
			writeProblem(w, http.StatusBadRequest, "invalid_cursor")
			return
		}
		beforeID, err = uuid.Parse(r.URL.Query().Get("before_id"))
		if err != nil {
			writeProblem(w, http.StatusBadRequest, "invalid_cursor")
			return
		}
	} else if r.URL.Query().Has("before_id") {
		writeProblem(w, http.StatusBadRequest, "invalid_cursor")
		return
	}
	limit, err := strconv.Atoi(defaultValue(r.URL.Query().Get("limit"), "25"))
	if err != nil {
		writeProblem(w, http.StatusBadRequest, "invalid_limit")
		return
	}
	page, err := h.service.Search(r.Context(), tenant, r.URL.Query().Get("customer_ref"), r.URL.Query().Get("project_id"), beforeAt, beforeID, limit)
	if err != nil {
		writeServiceError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, page)
}

func (h *handler) authenticateProof(w http.ResponseWriter, r *http.Request, commandID, capability string) (uuid.UUID, string, bool) {
	if rawTxn := strings.TrimSpace(r.Header.Get(txntoken.HeaderName)); rawTxn != "" {
		if h.txnVerifier == nil {
			writeProblem(w, http.StatusUnauthorized, "txn_token_verifier_unavailable")
			return uuid.Nil, "", false
		}
		claims, err := h.txnVerifier.Verify(rawTxn, time.Now().UTC())
		if err != nil {
			writeProblem(w, http.StatusUnauthorized, "txn_token_invalid")
			return uuid.Nil, "", false
		}
		tenant, parseErr := uuid.Parse(claims.Tctx.TenantID)
		if parseErr != nil || tenant == uuid.Nil {
			writeProblem(w, http.StatusUnauthorized, "txn_token_invalid")
			return uuid.Nil, "", false
		}
		if !contains(claims.Scopes(), capability) && !contains(claims.Tctx.Capabilities, capability) {
			writeProblem(w, http.StatusForbidden, "capability_required")
			return uuid.Nil, "", false
		}
		if zookie := strings.TrimSpace(claims.Tctx.Zookie); zookie != "" && w.Header().Get(authz.HeaderZookie) == "" {
			if _, zErr := authz.ParseZookie(zookie); zErr == nil {
				w.Header().Set(authz.HeaderZookie, zookie)
			}
		}
		return tenant, claims.Subject, true
	}
	tenantText := r.Header.Get("X-BPMP-Tenant-ID")
	tenant, err := uuid.Parse(tenantText)
	proofBytes, decodeErr := base64.StdEncoding.Strict().DecodeString(r.Header.Get("X-BPMP-Signed-Actor-Context"))
	if err != nil || tenant == uuid.Nil || decodeErr != nil {
		writeProblem(w, http.StatusUnauthorized, "actor_context_required")
		return uuid.Nil, "", false
	}
	if h.proof == nil {
		writeProblem(w, http.StatusUnauthorized, "actor_context_invalid")
		return uuid.Nil, "", false
	}
	identity, err := h.proof.Verify(proofBytes, tenantText, commandID, time.Now().UTC())
	if err != nil {
		writeProblem(w, http.StatusUnauthorized, "actor_context_invalid")
		return uuid.Nil, "", false
	}
	if !contains(identity.Capabilities, capability) {
		writeProblem(w, http.StatusForbidden, "capability_required")
		return uuid.Nil, "", false
	}
	return tenant, identity.ActorID, true
}

func contains(values []string, expected string) bool {
	for _, value := range values {
		if value == expected {
			return true
		}
	}
	return false
}

func defaultValue(value, fallback string) string {
	if value == "" {
		return fallback
	}
	return value
}

func writeJSON(w http.ResponseWriter, status int, value any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(value)
}

func writeProblem(w http.ResponseWriter, status int, code string) {
	w.Header().Set("Content-Type", "application/problem+json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(map[string]any{"type": "about:blank", "title": strings.ReplaceAll(code, "_", " "),
		"status": status, "code": code, "retryable": status >= 500})
}

func writeServiceError(w http.ResponseWriter, err error) {
	switch {
	case errors.Is(err, application.ErrInvalid):
		writeProblem(w, http.StatusBadRequest, "invalid_case_request")
	case errors.Is(err, application.ErrConflict):
		writeProblem(w, http.StatusConflict, "case_conflict")
	case errors.Is(err, application.ErrNotFound):
		writeProblem(w, http.StatusNotFound, "case_not_found")
	default:
		slog.Error("Case local request failed", "error", err)
		writeProblem(w, http.StatusServiceUnavailable, "case_unavailable")
	}
}
