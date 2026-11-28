import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { OdsThemeProvider } from "@ods/shared-ui";
import type { PlatformServices } from "@ods/mfe-contract";
import { route } from "./route";

describe("Monitoring MFE (Projection Service 15/15 APIs)", () => {
  it("loads aggregate, query capabilities, process instances, saved views, and async exports", async () => {
    const callApi = vi.fn().mockImplementation(async ({ path, method }: { path: string; method: string }) => {
      if (path === "/v1/process-instances/query-capabilities") {
        return { ok: true, requestId: "r1", correlationId: "c1", data: { queryable_fields: ["workflow_type", "status"] } };
      }
      if (path === "/v1/process-instances/aggregate") {
        return { ok: true, requestId: "r2", correlationId: "c2", data: { buckets: [{ key: "ACTIVE", count: 12 }] } };
      }
      if (path === "/v1/process-instances/query" || path === "/v1/process-instances/completed/query") {
        return { ok: true, requestId: "r3", correlationId: "c3", data: { items: [{ instance_id: "wf-100", workflow_type: "loan_approval", status: "ACTIVE" }] } };
      }
      if (path === "/v1/process-events/query") {
        return { ok: true, requestId: "r4", correlationId: "c4", data: { events: [{ event_id: "e1", sequence: 1, event_type: "workflow_started" }] } };
      }
      if (path.startsWith("/v1/saved-queries")) {
        return { ok: true, requestId: "r5", correlationId: "c5", data: { items: [{ id: "sq-1", name: "Active Loans", version: 1 }] } };
      }
      if (path.startsWith("/v1/saved-dashboards")) {
        return { ok: true, requestId: "r6", correlationId: "c6", data: { items: [{ id: "db-1", name: "Ops Overview", version: 1 }] } };
      }
      if (path === "/v1/query-exports" && method === "POST") {
        return { ok: true, requestId: "r7", correlationId: "c7", data: { export: { export_id: "exp-1", status: "QUEUED" } } };
      }
      return { ok: true, requestId: "r8", correlationId: "c8", data: {} };
    });

    const platform: PlatformServices = { callApi, navigate: vi.fn(), reportError: vi.fn() };
    const Component = route.Component;
    render(<OdsThemeProvider><Component platform={platform} /></OdsThemeProvider>);

    await waitFor(() => expect(screen.getByText(/Active: 12/)).toBeInTheDocument());
    expect(screen.getByText(/Completion Rate: 0%/)).toBeInTheDocument();
    expect(screen.getByText(/wf-100/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "View Events" }));
    await waitFor(() => expect(screen.getByText(/workflow_started/)).toBeInTheDocument());

    fireEvent.click(screen.getByRole("button", { name: "Saved Queries & Dashboards" }));
    await waitFor(() => expect(screen.getByText(/Active Loans/)).toBeInTheDocument());
    expect(screen.getByText(/Ops Overview/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Async Exports" }));
    fireEvent.click(screen.getByRole("button", { name: "Create Export" }));
    await waitFor(() => expect(screen.getByText(/Job: exp-1/)).toBeInTheDocument());
  });
});
