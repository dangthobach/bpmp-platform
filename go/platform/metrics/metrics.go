// Package metrics provides a zero-dependency Prometheus text-format metrics
// pipeline shared across all BPMP Go services (A-05).
package metrics

import (
	"fmt"
	"net/http"
	"sort"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

// Registry holds service-scoped counters, gauges, and HTTP request latency totals.
type Registry struct {
	service  string
	mu       sync.RWMutex
	counters map[string]*atomic.Uint64
	gauges   map[string]*atomic.Int64
}

// NewRegistry creates a new Prometheus metrics registry for a Go service.
func NewRegistry(service string) *Registry {
	return &Registry{
		service:  service,
		counters: make(map[string]*atomic.Uint64),
		gauges:   make(map[string]*atomic.Int64),
	}
}

func (r *Registry) IncCounter(name string, delta uint64) {
	r.mu.RLock()
	c, ok := r.counters[name]
	r.mu.RUnlock()
	if !ok {
		r.mu.Lock()
		c, ok = r.counters[name]
		if !ok {
			c = &atomic.Uint64{}
			r.counters[name] = c
		}
		r.mu.Unlock()
	}
	c.Add(delta)
}

func (r *Registry) SetGauge(name string, value int64) {
	r.mu.RLock()
	g, ok := r.gauges[name]
	r.mu.RUnlock()
	if !ok {
		r.mu.Lock()
		g, ok = r.gauges[name]
		if !ok {
			g = &atomic.Int64{}
			r.gauges[name] = g
		}
		r.mu.Unlock()
	}
	g.Store(value)
}

// ObserveDuration records a request count and cumulative latency in milliseconds.
func (r *Registry) ObserveDuration(operation string, d time.Duration) {
	r.IncCounter(operation+"_requests_total", 1)
	if ms := d.Milliseconds(); ms > 0 {
		r.IncCounter(operation+"_duration_ms_sum", uint64(ms))
	}
}

// Handler returns an http.Handler serving Prometheus exposition format at /metrics.
func (r *Registry) Handler() http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		r.mu.RLock()
		counterNames := make([]string, 0, len(r.counters))
		for k := range r.counters {
			counterNames = append(counterNames, k)
		}
		gaugeNames := make([]string, 0, len(r.gauges))
		for k := range r.gauges {
			gaugeNames = append(gaugeNames, k)
		}
		sort.Strings(counterNames)
		sort.Strings(gaugeNames)

		var b strings.Builder
		for _, k := range counterNames {
			fmt.Fprintf(&b, "# TYPE %s counter\n%s{service=%q} %d\n", k, k, r.service, r.counters[k].Load())
		}
		for _, k := range gaugeNames {
			fmt.Fprintf(&b, "# TYPE %s gauge\n%s{service=%q} %d\n", k, k, r.service, r.gauges[k].Load())
		}
		r.mu.RUnlock()

		w.Header().Set("Content-Type", "text/plain; version=0.0.4; charset=utf-8")
		w.WriteHeader(http.StatusOK)
		_, _ = w.Write([]byte(b.String()))
	})
}
