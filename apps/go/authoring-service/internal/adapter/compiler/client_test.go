package compiler

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"testing"

	"github.com/dangthobach/bpmp-platform/apps/go/authoring-service/internal/application"
	compilerv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/compiler/v1"
	"google.golang.org/grpc"
)

type stubCompilerRPC struct {
	validateResp   *compilerv1.ValidateBpmnResponse
	compileResp    *compilerv1.CompileBpmnResponse
	lastValidateRq *compilerv1.ValidateBpmnRequest
	lastCompileRq  *compilerv1.CompileBpmnRequest
}

func (s *stubCompilerRPC) CompileBpmn(_ context.Context, req *compilerv1.CompileBpmnRequest, _ ...grpc.CallOption) (*compilerv1.CompileBpmnResponse, error) {
	s.lastCompileRq = req
	return s.compileResp, nil
}
func (s *stubCompilerRPC) GetWIRArtifact(context.Context, *compilerv1.GetWIRArtifactRequest, ...grpc.CallOption) (*compilerv1.GetWIRArtifactResponse, error) {
	return nil, nil
}
func (s *stubCompilerRPC) ValidateBpmn(_ context.Context, req *compilerv1.ValidateBpmnRequest, _ ...grpc.CallOption) (*compilerv1.ValidateBpmnResponse, error) {
	s.lastValidateRq = req
	return s.validateResp, nil
}
func (s *stubCompilerRPC) ValidateDmn(context.Context, *compilerv1.ValidateDmnRequest, ...grpc.CallOption) (*compilerv1.ValidateDmnResponse, error) {
	return nil, nil
}

func TestValidateBPMNAllowsWarningsAndInfoOnValidModel(t *testing.T) {
	stub := &stubCompilerRPC{
		validateResp: &compilerv1.ValidateBpmnResponse{
			Valid: true,
			Diagnostics: []*compilerv1.Diagnostic{
				{Code: "BPMN_W001", Severity: "WARNING", Message: "Missing SLA", ElementId: "task_1", Line: 10, Column: 4},
				{Code: "BPMN_I001", Severity: "INFO", Message: "Using Standard profile", ElementId: "proc_1", Line: 2, Column: 1},
			},
		},
	}
	client, err := New(stub)
	if err != nil {
		t.Fatalf("new client: %v", err)
	}
	diags, err := client.ValidateBPMN(context.Background(), "tenant-1", "model-1", 1, "<bpmn:definitions/>")
	if err != nil {
		t.Fatalf("expected valid model with WARNING/INFO to succeed, got error: %v", err)
	}
	if len(diags) != 2 || diags[0].Severity != "WARNING" || diags[1].Severity != "INFO" {
		t.Fatalf("unexpected diagnostics: %+v", diags)
	}
	if stub.lastValidateRq == nil || stub.lastValidateRq.GetProfile() != compilerv1.CompilerProfile_COMPILER_PROFILE_STANDARD {
		t.Fatalf("expected ValidateBpmn to default to STANDARD profile, got %v", stub.lastValidateRq.GetProfile())
	}
}

func TestValidateBPMNRejectsErrorDiagnosticOnValidModel(t *testing.T) {
	client, err := New(&stubCompilerRPC{
		validateResp: &compilerv1.ValidateBpmnResponse{
			Valid: true,
			Diagnostics: []*compilerv1.Diagnostic{
				{Code: "BPMN_E001", Severity: "ERROR", Message: "Invalid gateway"},
			},
		},
	})
	if err != nil {
		t.Fatalf("new client: %v", err)
	}
	if _, err := client.ValidateBPMN(context.Background(), "tenant-1", "model-1", 1, "<bpmn:definitions/>"); err == nil {
		t.Fatal("expected valid=true with ERROR diagnostic to fail closed")
	}
}

func TestCompileRuntimeArtifactPropagatesProfileAndDefaultsToStandard(t *testing.T) {
	signed := []byte("signed-wir-bytes")
	digest := sha256.Sum256(signed)
	stub := &stubCompilerRPC{
		compileResp: &compilerv1.CompileBpmnResponse{
			Valid:             true,
			SignedWirArtifact: signed,
			ArtifactSha256:    digest[:],
			ArtifactId:        hex.EncodeToString(digest[:]),
			WorkflowType:      "loan-approval",
		},
	}
	client, err := New(stub)
	if err != nil {
		t.Fatalf("new client: %v", err)
	}

	req := application.RuntimeArtifactRequest{
		TenantID:        "tenant-1",
		ProcessModelID:  "model-1",
		SourceRevision:  1,
		WorkflowVersion: "v1",
		BPMNSourceName:  "loan.bpmn",
		BPMNXML:         "<bpmn:definitions/>",
	}

	if _, err := client.CompileRuntimeArtifact(context.Background(), req); err != nil {
		t.Fatalf("compile with default profile: %v", err)
	}
	if stub.lastCompileRq.GetProfile() != compilerv1.CompilerProfile_COMPILER_PROFILE_STANDARD {
		t.Fatalf("expected STANDARD profile by default, got %v", stub.lastCompileRq.GetProfile())
	}

	req.Profile = application.CompilerProfileStrict
	if _, err := client.CompileRuntimeArtifact(context.Background(), req); err != nil {
		t.Fatalf("compile with strict profile: %v", err)
	}
	if stub.lastCompileRq.GetProfile() != compilerv1.CompilerProfile_COMPILER_PROFILE_STRICT {
		t.Fatalf("expected STRICT profile when requested, got %v", stub.lastCompileRq.GetProfile())
	}

	req.Profile = "unknown-profile"
	if _, err := client.CompileRuntimeArtifact(context.Background(), req); !errors.Is(err, application.ErrInvalidArgument) {
		t.Fatalf("expected ErrInvalidArgument for unknown profile, got %v", err)
	}
}
