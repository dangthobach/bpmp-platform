package outbound

import (
	"bytes"
	"context"
	"crypto/tls"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/http"
	"strings"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/integration-hub/internal/application"
)

// HTTPDispatcher executes outbound integration deliveries over HTTPS with SSRF IP guards,
// disabled redirects, strict timeouts, and deterministic response-class mapping.
type HTTPDispatcher struct {
	client *http.Client
}

func NewHTTPDispatcher(allowPrivateIPs bool) *HTTPDispatcher {
	dialer := &net.Dialer{Timeout: 5 * time.Second, KeepAlive: 30 * time.Second}
	transport := &http.Transport{
		TLSClientConfig: &tls.Config{MinVersion: tls.VersionTLS12},
		DialContext: func(ctx context.Context, network, addr string) (net.Conn, error) {
			if !allowPrivateIPs {
				host, _, err := net.SplitHostPort(addr)
				if err != nil {
					return nil, err
				}
				ips, err := net.DefaultResolver.LookupIPAddr(ctx, host)
				if err != nil {
					return nil, err
				}
				for _, ip := range ips {
					if isBlockedIP(ip.IP) {
						return nil, application.ErrSSRFBlocked
					}
				}
			}
			return dialer.DialContext(ctx, network, addr)
		},
	}
	return &HTTPDispatcher{
		client: &http.Client{
			Transport: transport,
			CheckRedirect: func(*http.Request, []*http.Request) error {
				return http.ErrUseLastResponse
			},
		},
	}
}

func (d *HTTPDispatcher) Dispatch(ctx context.Context, ep application.Endpoint, del application.Delivery) application.DispatchOutcome {
	payload, _ := json.Marshal(map[string]any{
		"delivery_id":    del.ID,
		"tenant_id":      del.TenantID,
		"endpoint_id":    ep.ID,
		"correlation_id": del.CorrelationID,
		"payload_digest": del.PayloadDigest,
		"summary":        del.RedactedSummary,
	})
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, strings.TrimSpace(ep.BaseURL), bytes.NewReader(payload))
	if err != nil {
		return application.DispatchOutcome{ResponseClass: "4xx", Err: err}
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Accept", "application/json")
	req.Header.Set("Idempotency-Key", del.DownstreamIdempotencyKey)
	req.Header.Set("X-Correlation-ID", del.CorrelationID)
	req.Header.Set("X-BPMP-Tenant-ID", del.TenantID)
	req.Header.Set("X-BPMP-Delivery-ID", del.ID)

	resp, err := d.client.Do(req)
	if err != nil {
		if errors.Is(err, application.ErrSSRFBlocked) {
			return application.DispatchOutcome{ResponseClass: "4xx", Err: application.ErrSSRFBlocked}
		}
		if errors.Is(err, context.DeadlineExceeded) || ctx.Err() != nil {
			return application.DispatchOutcome{ResponseClass: "TIMEOUT", Ambiguous: true, Err: err}
		}
		return application.DispatchOutcome{ResponseClass: "5xx", Ambiguous: true, Err: err}
	}
	defer resp.Body.Close()
	_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 64<<10))

	switch {
	case resp.StatusCode >= 200 && resp.StatusCode < 300:
		return application.DispatchOutcome{ResponseClass: "2xx"}
	case resp.StatusCode == http.StatusTooManyRequests:
		return application.DispatchOutcome{ResponseClass: "429", Err: errors.New("downstream rate limited")}
	case resp.StatusCode >= 400 && resp.StatusCode < 500:
		return application.DispatchOutcome{ResponseClass: "4xx", Err: errors.New("downstream client error")}
	default:
		return application.DispatchOutcome{ResponseClass: "5xx", Err: errors.New("downstream server error")}
	}
}

func isBlockedIP(ip net.IP) bool {
	if ip == nil {
		return true
	}
	return ip.IsLoopback() || ip.IsPrivate() || ip.IsLinkLocalUnicast() || ip.IsLinkLocalMulticast() || ip.IsUnspecified() || ip.IsMulticast()
}
