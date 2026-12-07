package application

import (
	"context"
	"encoding/json"
	"errors"
	"math/rand/v2"
	"sync"
	"time"

	"github.com/google/uuid"
)

var ErrLeaseLost = errors.New("workflow start lease was lost")
var ErrBeforeEngineSubmit = errors.New("workflow start failed before Engine submission")

type StartJob struct {
	TenantID        uuid.UUID
	CaseID          uuid.UUID
	ProjectID       string
	CommandID       uuid.UUID
	LeaseToken      uuid.UUID
	ActorID         string
	CorrelationID   string
	WorkflowType    string
	WorkflowVersion string
	IntakePayload   json.RawMessage
	Attempts        int
}

type StartRepository interface {
	ClaimStart(context.Context, time.Time, time.Duration, uuid.UUID) (StartJob, bool, error)
	CompleteStart(context.Context, StartJob, time.Time, uuid.UUID) error
	RetryStart(context.Context, StartJob, time.Time, time.Time, string) error
}

// StartPort must resolve a fresh trusted actor proof for job.ActorID and submit
// the same tenant, instance (= CaseID), command and idempotency keys on every retry.
// A nil error means the Engine committed or returned its prior receipt.
type StartPort interface {
	StartWorkflow(context.Context, StartJob) error
}

type StartRunner struct {
	repo                   StartRepository
	engine                 StartPort
	now                    func() time.Time
	newID                  func() uuid.UUID
	jitter                 bool
	maxInFlightPerWorkflow int
	inflightMu             sync.Mutex
	inflightByWorkflow     map[string]int
}

func NewStartRunner(repo StartRepository, engine StartPort, now func() time.Time, newID func() uuid.UUID) (*StartRunner, error) {
	if repo == nil || engine == nil || now == nil || newID == nil {
		return nil, ErrInvalid
	}
	return &StartRunner{
		repo:               repo,
		engine:             engine,
		now:                now,
		newID:              newID,
		inflightByWorkflow: make(map[string]int),
	}, nil
}

// WithWorkflowBulkhead caps concurrent Engine StartWorkflow calls per workflow_type
// so a slow or failing flow cannot starve healthy services in the same worker pool.
func (r *StartRunner) WithWorkflowBulkhead(maxPerWorkflow int) *StartRunner {
	if maxPerWorkflow > 0 {
		r.maxInFlightPerWorkflow = maxPerWorkflow
	}
	return r
}

// WithJitter enables full-jitter exponential backoff on retries to prevent
// thundering-herd retry storms across scaled pods.
func (r *StartRunner) WithJitter(enabled bool) *StartRunner {
	r.jitter = enabled
	return r
}

func (r *StartRunner) acquireWorkflowSlot(workflowType string) bool {
	if r.maxInFlightPerWorkflow <= 0 {
		return true
	}
	r.inflightMu.Lock()
	defer r.inflightMu.Unlock()
	if r.inflightByWorkflow[workflowType] >= r.maxInFlightPerWorkflow {
		return false
	}
	r.inflightByWorkflow[workflowType]++
	return true
}

func (r *StartRunner) releaseWorkflowSlot(workflowType string) {
	if r.maxInFlightPerWorkflow <= 0 {
		return
	}
	r.inflightMu.Lock()
	defer r.inflightMu.Unlock()
	if cur := r.inflightByWorkflow[workflowType]; cur > 1 {
		r.inflightByWorkflow[workflowType] = cur - 1
	} else {
		delete(r.inflightByWorkflow, workflowType)
	}
}

func jitteredBackoff(attempts int) time.Duration {
	base := time.Second << min(max(attempts-1, 0), 6)
	half := base / 2
	if half <= 0 {
		return base
	}
	return half + time.Duration(rand.Int64N(int64(half)+1))
}

func (r *StartRunner) RunOnce(ctx context.Context) (bool, error) {
	now := r.now().UTC()
	leaseID := r.newID()
	if leaseID == uuid.Nil {
		return false, ErrInvalid
	}
	job, found, err := r.repo.ClaimStart(ctx, now, 30*time.Second, leaseID)
	if err != nil || !found {
		return found, err
	}
	if job.CaseID == uuid.Nil || job.CommandID != job.CaseID || job.LeaseToken != leaseID || job.Attempts < 1 {
		return true, ErrInvalid
	}
	if !r.acquireWorkflowSlot(job.WorkflowType) {
		retryAt := r.now().UTC()
		_ = r.repo.RetryStart(ctx, job, retryAt, retryAt.Add(500*time.Millisecond), "START_INPUT_UNAVAILABLE")
		return true, nil
	}
	defer r.releaseWorkflowSlot(job.WorkflowType)

	if err = r.engine.StartWorkflow(ctx, job); err != nil {
		// An error may be an ambiguous commit. Reuse the exact Engine command on retry.
		backoff := time.Second << min(max(job.Attempts-1, 0), 6)
		if r.jitter {
			backoff = jitteredBackoff(job.Attempts)
		}
		retryAt := r.now().UTC()
		code := "ENGINE_OUTCOME_UNKNOWN"
		if errors.Is(err, ErrBeforeEngineSubmit) {
			code = "START_INPUT_UNAVAILABLE"
		}
		if retryErr := r.repo.RetryStart(ctx, job, retryAt, retryAt.Add(backoff), code); retryErr != nil {
			return true, errors.Join(err, retryErr)
		}
		return true, nil
	}
	if err = r.repo.CompleteStart(ctx, job, r.now().UTC(), r.newID()); err != nil {
		return true, err
	}
	return true, nil
}

// RunPool executes up to concurrency parallel start workers safely using
// Postgres SKIP LOCKED leases, eliminating single-thread head-of-line blocking.
func (r *StartRunner) RunPool(ctx context.Context, concurrency int, idlePoll time.Duration, onError func(error)) {
	if concurrency < 1 {
		concurrency = 1
	}
	if idlePoll <= 0 {
		idlePoll = 250 * time.Millisecond
	}
	var wg sync.WaitGroup
	for range concurrency {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for {
				if ctx.Err() != nil {
					return
				}
				found, err := r.RunOnce(ctx)
				if err != nil && onError != nil && ctx.Err() == nil {
					onError(err)
				}
				if found && err == nil {
					continue
				}
				delay := idlePoll
				if err != nil {
					delay = max(idlePoll, time.Second)
				}
				timer := time.NewTimer(delay)
				select {
				case <-ctx.Done():
					timer.Stop()
					return
				case <-timer.C:
				}
			}
		}()
	}
	wg.Wait()
}
