package application

import (
	"context"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/google/uuid"
)

type poolStartRepo struct {
	mu        sync.Mutex
	jobs      []StartJob
	completed atomic.Int32
	retried   atomic.Int32
}

func (p *poolStartRepo) ClaimStart(_ context.Context, _ time.Time, _ time.Duration, token uuid.UUID) (StartJob, bool, error) {
	p.mu.Lock()
	defer p.mu.Unlock()
	if len(p.jobs) == 0 {
		return StartJob{}, false, nil
	}
	job := p.jobs[0]
	p.jobs = p.jobs[1:]
	job.LeaseToken = token
	job.Attempts++
	return job, true, nil
}

func (p *poolStartRepo) CompleteStart(_ context.Context, _ StartJob, _ time.Time, _ uuid.UUID) error {
	p.completed.Add(1)
	return nil
}

func (p *poolStartRepo) RetryStart(_ context.Context, _ StartJob, _, _ time.Time, _ string) error {
	p.retried.Add(1)
	return nil
}

type bulkheadEngine struct {
	blockFlow string
	release   chan struct{}
	started   chan string
}

func (b *bulkheadEngine) StartWorkflow(ctx context.Context, job StartJob) error {
	if b.started != nil {
		b.started <- job.WorkflowType
	}
	if job.WorkflowType == b.blockFlow {
		select {
		case <-b.release:
		case <-ctx.Done():
			return ctx.Err()
		}
	}
	return nil
}

func TestStartRunnerPoolIsolatesSlowWorkflowViaBulkhead(t *testing.T) {
	id1, id2, id3 := uuid.New(), uuid.New(), uuid.New()
	repo := &poolStartRepo{
		jobs: []StartJob{
			{TenantID: uuid.New(), CaseID: id1, CommandID: id1, WorkflowType: "slow-flow"},
			{TenantID: uuid.New(), CaseID: id2, CommandID: id2, WorkflowType: "slow-flow"},
			{TenantID: uuid.New(), CaseID: id3, CommandID: id3, WorkflowType: "fast-flow"},
		},
	}
	release := make(chan struct{})
	engine := &bulkheadEngine{blockFlow: "slow-flow", release: release}
	runner, err := NewStartRunner(repo, engine, time.Now, uuid.New)
	if err != nil {
		t.Fatalf("NewStartRunner: %v", err)
	}
	runner.WithWorkflowBulkhead(1)

	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() {
		defer close(done)
		runner.RunPool(ctx, 3, 5*time.Millisecond, nil)
	}()

	// Fast flow must complete even while slow-flow is blocked and capped at 1 in-flight.
	deadline := time.Now().Add(2 * time.Second)
	for repo.completed.Load() < 1 && time.Now().Before(deadline) {
		time.Sleep(10 * time.Millisecond)
	}
	if repo.completed.Load() < 1 {
		close(release)
		cancel()
		<-done
		t.Fatal("expected fast-flow to complete without being starved by slow-flow")
	}

	close(release)
	deadline = time.Now().Add(2 * time.Second)
	for repo.completed.Load()+repo.retried.Load() < 3 && time.Now().Before(deadline) {
		time.Sleep(10 * time.Millisecond)
	}
	cancel()
	<-done

	if repo.completed.Load() < 2 {
		t.Fatalf("expected at least 2 completed jobs after releasing slow-flow, got completed=%d retried=%d", repo.completed.Load(), repo.retried.Load())
	}
	if repo.retried.Load() < 1 {
		t.Fatalf("expected second slow-flow job to be deferred by bulkhead, got retried=%d", repo.retried.Load())
	}
}
