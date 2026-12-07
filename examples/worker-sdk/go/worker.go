// Package workersdk provides a lightweight external worker client for BPMP
// tasks declared via canonical `bpmp:taskDefinition@type` (or imported from
// `zeebe:taskDefinition@type` / `camunda:topic`).
package workersdk

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"time"
)

// Job represents a leased external worker task from the BPMP engine.
type Job struct {
	JobID      string         `json:"job_id"`
	InstanceID string         `json:"instance_id"`
	NodeID     string         `json:"node_id"`
	TaskType   string         `json:"task_type"`
	Variables  map[string]any `json:"variables"`
	Retries    int            `json:"retries"`
}

// Handler processes a leased job and returns output variables to merge back.
type Handler func(ctx context.Context, job Job) (map[string]any, error)

// Client polls, executes, and completes/fails jobs for a given task type.
type Client struct {
	BaseURL    string
	WorkerID   string
	HTTPClient *http.Client
}

// NewClient creates a worker client targeting the BPMP API gateway.
func NewClient(baseURL, workerID string) *Client {
	return &Client{
		BaseURL:    baseURL,
		WorkerID:   workerID,
		HTTPClient: &http.Client{Timeout: 15 * time.Second},
	}
}

// PollAndExecute fetches up to maxJobs for taskType and executes handler on each.
func (c *Client) PollAndExecute(ctx context.Context, taskType string, maxJobs int, handler Handler) (int, error) {
	payload, err := json.Marshal(map[string]any{
		"worker_id": c.WorkerID,
		"task_type": taskType,
		"max_jobs":  maxJobs,
	})
	if err != nil {
		return 0, err
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, c.BaseURL+"/v1/management/jobs/activate", bytes.NewReader(payload))
	if err != nil {
		return 0, err
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := c.HTTPClient.Do(req)
	if err != nil {
		return 0, err
	}
	defer resp.Body.Close()
	if resp.StatusCode >= 300 {
		return 0, fmt.Errorf("activate jobs failed with HTTP %d", resp.StatusCode)
	}
	var body struct {
		Jobs []Job `json:"jobs"`
	}
	if err := json.NewDecoder(resp.Body).Decode(&body); err != nil {
		return 0, err
	}
	processed := 0
	for _, job := range body.Jobs {
		outputs, execErr := handler(ctx, job)
		if execErr != nil {
			_ = c.postJSON(ctx, fmt.Sprintf("/v1/management/jobs/%s/fail", job.JobID), map[string]any{
				"worker_id": c.WorkerID,
				"error":     execErr.Error(),
				"retries":   max(job.Retries-1, 0),
			})
			continue
		}
		if err := c.postJSON(ctx, fmt.Sprintf("/v1/management/jobs/%s/complete", job.JobID), map[string]any{
			"worker_id": c.WorkerID,
			"variables": outputs,
		}); err != nil {
			return processed, err
		}
		processed++
	}
	return processed, nil
}

func (c *Client) postJSON(ctx context.Context, path string, body map[string]any) error {
	raw, err := json.Marshal(body)
	if err != nil {
		return err
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, c.BaseURL+path, bytes.NewReader(raw))
	if err != nil {
		return err
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := c.HTTPClient.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	if resp.StatusCode >= 300 {
		return fmt.Errorf("POST %s failed with HTTP %d", path, resp.StatusCode)
	}
	return nil
}
