package decision

import (
	"context"
	"testing"
)

const tierDMN = `<?xml version="1.0" encoding="UTF-8"?>
<definitions xmlns="https://www.omg.org/spec/DMN/20191111/MODEL/">
  <decision id="credit_tier" name="Credit Tier">
    <decisionTable hitPolicy="FIRST">
      <input label="Score"><inputExpression><text>score</text></inputExpression></input>
      <output name="tier"/>
      <rule id="r1">
        <inputEntry><text>&gt;= 750</text></inputEntry>
        <outputEntry><text>"GOLD"</text></outputEntry>
      </rule>
      <rule id="r2">
        <inputEntry><text>[600..750)</text></inputEntry>
        <outputEntry><text>"SILVER"</text></outputEntry>
      </rule>
      <rule id="r3">
        <inputEntry><text>-</text></inputEntry>
        <outputEntry><text>"STANDARD"</text></outputEntry>
      </rule>
    </decisionTable>
  </decision>
</definitions>`

const rateDMN = `<?xml version="1.0" encoding="UTF-8"?>
<definitions xmlns="https://www.omg.org/spec/DMN/20191111/MODEL/">
  <decision id="loan_rate" name="Loan Interest Rate">
    <decisionTable hitPolicy="UNIQUE">
      <input label="Tier"><inputExpression><text>tier</text></inputExpression></input>
      <output name="interestRate"/>
      <rule id="r1">
        <inputEntry><text>"GOLD"</text></inputEntry>
        <outputEntry><text>7.5</text></outputEntry>
      </rule>
      <rule id="r2">
        <inputEntry><text>"SILVER","STANDARD"</text></inputEntry>
        <outputEntry><text>9.2</text></outputEntry>
      </rule>
    </decisionTable>
  </decision>
</definitions>`

func TestDecisionRuntime_PublishChainAndRollback(t *testing.T) {
	rt := NewRuntimeService()
	ctx := context.Background()

	if _, err := rt.Publish(ctx, "t1", "credit_tier", 1, tierDMN, "admin"); err != nil {
		t.Fatalf("publish tier: %v", err)
	}
	if _, err := rt.Publish(ctx, "t1", "loan_rate", 1, rateDMN, "admin"); err != nil {
		t.Fatalf("publish rate: %v", err)
	}
	rt.RegisterChain("t1", "credit_pricing", []string{"credit_tier", "loan_rate"})

	evs, merged, err := rt.EvaluateChain(ctx, "t1", "credit_pricing", "worker", "corr-1", map[string]any{"score": 780})
	if err != nil {
		t.Fatalf("evaluate chain: %v", err)
	}
	if len(evs) != 2 || merged["tier"] != "GOLD" || merged["interestRate"] != 7.5 {
		t.Fatalf("unexpected chain output: merged=%+v evs=%+v", merged, evs)
	}
	if evs[0].ContentHash == "" || evs[0].InputDigest == "" {
		t.Fatalf("expected deterministic digests in DecisionEvidence: %+v", evs[0])
	}
	if len(rt.ListAudit("t1", "")) != 2 {
		t.Fatalf("expected 2 audit records")
	}

	// Rollback monotonic release sequence
	pub2, err := rt.Publish(ctx, "t1", "credit_tier", 2, tierDMN, "admin")
	if err != nil || pub2.ReleaseSeq != 2 {
		t.Fatalf("expected releaseSeq 2, got %+v err=%v", pub2, err)
	}
	rb, err := rt.Rollback(ctx, "t1", "credit_tier", 1, "admin")
	if err != nil || rb.ReleaseSeq != 3 || rb.VersionNum != 1 {
		t.Fatalf("expected rollback releaseSeq 3 version 1, got %+v err=%v", rb, err)
	}
}
