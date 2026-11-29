package odsruntime

import "testing"

func TestLoadActorVerifierFailClosedInProduction(t *testing.T) {
	t.Setenv("BPMP_ENV", "production")
	t.Setenv("REQUIRE_ACTOR_PROOF", "")
	if _, err := LoadActorVerifier("k1", "master-data-service", ""); err == nil {
		t.Fatal("expected error when keyPath is empty in production")
	}

	t.Setenv("BPMP_ENV", "development")
	t.Setenv("REQUIRE_ACTOR_PROOF", "true")
	if _, err := LoadActorVerifier("k1", "master-data-service", ""); err == nil {
		t.Fatal("expected error when REQUIRE_ACTOR_PROOF=true and keyPath is empty")
	}

	t.Setenv("BPMP_ENV", "development")
	t.Setenv("REQUIRE_ACTOR_PROOF", "")
	v, err := LoadActorVerifier("k1", "master-data-service", "")
	if err != nil || v != nil {
		t.Fatalf("expected (nil, nil) in local dev mode, got (%v, %v)", v, err)
	}
}
