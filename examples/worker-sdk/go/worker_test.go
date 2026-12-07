package workersdk

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestPollAndExecuteCompletesAndFailsJobs(t *testing.T) {
	completed := 0
	failed := 0
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/v1/management/jobs/activate":
			_ = json.NewEncoder(w).Encode(map[string]any{
				"jobs": []Job{
					{JobID: "j1", TaskType: "core-provision", Retries: 3, Variables: map[string]any{"ok": true}},
					{JobID: "j2", TaskType: "core-provision", Retries: 1, Variables: map[string]any{"ok": false}},
				},
			})
		case "/v1/management/jobs/j1/complete":
			completed++
			w.WriteHeader(http.StatusOK)
		case "/v1/management/jobs/j2/fail":
			failed++
			w.WriteHeader(http.StatusOK)
		default:
			w.WriteHeader(http.StatusNotFound)
		}
	}))
	defer srv.Close()

	client := NewClient(srv.URL, "worker-1")
	count, err := client.PollAndExecute(context.Background(), "core-provision", 5, func(_ context.Context, job Job) (map[string]any, error) {
		if job.JobID == "j2" {
			return nil, errors.New("downstream timeout")
		}
		return map[string]any{"provisioned": true}, nil
	})
	if err != nil {
		t.Fatalf("PollAndExecute error: %v", err)
	}
	if count != 1 || completed != 1 || failed != 1 {
		t.Fatalf("unexpected counts: count=%d completed=%d failed=%d", count, completed, failed)
	}
}
