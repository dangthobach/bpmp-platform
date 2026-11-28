import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { OdsThemeProvider } from "@ods/shared-ui";
import type { PlatformServices } from "@ods/mfe-contract";
import { route } from "./route";

describe("Admin MFE (MDM, Audit & Governance)", () => {
  it("renders MDM/Audit and supports Governance dual-control approval flow", async () => {
    const callApi = vi.fn().mockImplementation(async ({ path, method }: { path: string; method: string }) => {
      if (path === "/v1/mdm/datasets") {
        return {
          ok: true,
          requestId: "r1",
          correlationId: "c1",
          data: { datasets: [{ id: "mdm-1", code: "BRANCH_CODES", name: "Branch Codes", current_publication_version: 3, version: 3 }] },
        };
      }
      if (path.startsWith("/v1/audit/entries")) {
        return {
          ok: true,
          requestId: "r2",
          correlationId: "c2",
          data: {
            projection_generation: 2,
            as_of: "2026-11-27T12:00:00Z",
            entries: [{ event_id: "e1", source_service: "case-service", aggregate_type: "Case", aggregate_id: "case-1", action: "CaseCreated", actor_id: "u1", occurred_at: "2026-11-27T11:59:00Z", projection_generation: 2 }],
          },
        };
      }
      if (path === "/v1/governance/approvals" && method === "POST") {
        return {
          ok: true,
          requestId: "r3",
          correlationId: "c3",
          data: { approval: { request_id: "gov-req-001", status: "APPROVAL_REQUEST_STATUS_PENDING" } },
        };
      }
      if (path.endsWith("/submit") && method === "POST") {
        return {
          ok: true,
          requestId: "r4",
          correlationId: "c4",
          data: { approval: { request_id: "gov-req-001", status: "APPROVAL_REQUEST_STATUS_COMMITTED", committed_sequence: 42 } },
        };
      }
      return { ok: true, requestId: "r5", correlationId: "c5", data: {} };
    });

    const platform: PlatformServices = { callApi, navigate: vi.fn(), reportError: vi.fn() };
    const Component = route.Component;
    render(<OdsThemeProvider><Component platform={platform} /></OdsThemeProvider>);

    await waitFor(() => expect(screen.getByText(/Branch Codes/)).toBeInTheDocument());
    expect(screen.getByText(/Generation #2/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Governance Approvals" }));
    fireEvent.click(screen.getByRole("button", { name: "Create Approval" }));
    await waitFor(() => expect(screen.getByText("APPROVAL_REQUEST_STATUS_PENDING")).toBeInTheDocument());

    fireEvent.click(screen.getByRole("button", { name: "Submit to Engine" }));
    await waitFor(() => expect(screen.getByText("APPROVAL_REQUEST_STATUS_COMMITTED")).toBeInTheDocument());
  });
});
