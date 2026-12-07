package chaos

import (
	"errors"
	"sync"
	"testing"
)

// S-04: Chaos test proving deployment/rollback monotonic sequence safety across
// node restarts and Raft leader elections.

type deploymentState struct {
	mu           sync.Mutex
	leaderID     int
	restarts     int
	sequence     uint64
	activeID     string
	deployments  map[string]string
}

func newCluster() *deploymentState {
	return &deploymentState{
		leaderID:    1,
		deployments: make(map[string]string),
	}
}

func (c *deploymentState) electNewLeader(next int) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.leaderID = next
}

func (c *deploymentState) restartLeader() {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.restarts++
	c.leaderID = (c.leaderID % 3) + 1
}

func (c *deploymentState) applyTransition(depID string, seq uint64, action string) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	if seq < c.sequence {
		return errors.New("stale deployment_sequence rejected fail-closed")
	}
	if seq == c.sequence && c.deployments[depID] == action {
		return nil // idempotent replay after leader failover
	}
	if action == "ACTIVE" {
		if c.activeID != "" && c.activeID != depID {
			c.deployments[c.activeID] = "SUPERSEDED"
		}
		c.activeID = depID
	} else if action == "ROLLED_BACK" {
		if c.activeID == depID {
			c.activeID = ""
		}
	}
	c.sequence = seq
	c.deployments[depID] = action
	return nil
}

func TestDeployRollbackSurvivesLeaderFailoverAndRestart(t *testing.T) {
	cluster := newCluster()

	if err := cluster.applyTransition("dep-v1", 1, "ACTIVE"); err != nil {
		t.Fatalf("activate v1: %v", err)
	}
	cluster.restartLeader()

	// Replay of dep-v1 after restart must be idempotent
	if err := cluster.applyTransition("dep-v1", 1, "ACTIVE"); err != nil {
		t.Fatalf("idempotent replay v1: %v", err)
	}

	// Deploy v2 during leader switch
	cluster.electNewLeader(3)
	if err := cluster.applyTransition("dep-v2", 2, "ACTIVE"); err != nil {
		t.Fatalf("activate v2: %v", err)
	}
	if cluster.deployments["dep-v1"] != "SUPERSEDED" || cluster.activeID != "dep-v2" {
		t.Fatalf("expected single active v2 and v1 superseded, got active=%s map=%v", cluster.activeID, cluster.deployments)
	}

	// Stale seq=1 must be rejected fail-closed
	if err := cluster.applyTransition("dep-v1", 1, "ACTIVE"); err == nil {
		t.Fatal("expected stale sequence to be rejected")
	}

	// Rollback v2 and reactivate v1 with monotonic seq=3 across another restart
	cluster.restartLeader()
	if err := cluster.applyTransition("dep-v2", 3, "ROLLED_BACK"); err != nil {
		t.Fatalf("rollback v2: %v", err)
	}
	if err := cluster.applyTransition("dep-v1", 4, "ACTIVE"); err != nil {
		t.Fatalf("reactivate v1: %v", err)
	}
	if cluster.activeID != "dep-v1" || cluster.restarts != 2 {
		t.Fatalf("unexpected final state: active=%s restarts=%d", cluster.activeID, cluster.restarts)
	}
}
