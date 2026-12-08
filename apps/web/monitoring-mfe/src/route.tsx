import { useEffect, useState, type ReactNode } from "react";
import type { RemoteRouteModule, RemoteRouteProps } from "@ods/mfe-contract";
import { Button, Page, Stack } from "@ods/shared-ui";
import { ProcessQueryWorkspace } from "./ProcessQueryWorkspace";
import { SavedQueriesDashboardsWorkspace } from "./SavedQueriesDashboardsWorkspace";
import { QueryExportsWorkspace } from "./QueryExportsWorkspace";
import { EngineOperationsWorkspace, type OperationPrefill } from "./EngineOperationsWorkspace";

type MonitoringTab = "query" | "operations" | "saved" | "exports";

function readMonitoringTabFromSearch(): MonitoringTab {
  if (typeof window === "undefined") return "query";
  const tab = new URLSearchParams(window.location.search).get("tab")?.trim().toLowerCase();
  if (tab === "optimization" || tab === "saved" || tab === "analytics") return "saved";
  if (tab === "operations" || tab === "incidents") return "operations";
  if (tab === "exports") return "exports";
  return "query";
}

function MonitoringWorkspace({ platform }: RemoteRouteProps): ReactNode {
  const [tab, setTab] = useState<MonitoringTab>(readMonitoringTabFromSearch);
  const [prefill, setPrefill] = useState<OperationPrefill | undefined>(undefined);

  useEffect(() => {
    const syncTab = () => setTab(readMonitoringTabFromSearch());
    window.addEventListener("popstate", syncTab);
    return () => window.removeEventListener("popstate", syncTab);
  }, []);

  function handleOpenOperations(next: OperationPrefill): void {
    setPrefill(next);
    setTab("operations");
  }

  return (
    <Page title="Operations, Projection Query & Exports">
      <Stack spacing={2.5}>
        <Stack direction="row" spacing={1} sx={{ flexWrap: "wrap", rowGap: 1 }}>
          <Button variant={tab === "query" ? "contained" : "outlined"} onClick={() => setTab("query")}>
            Process Query & Events
          </Button>
          <Button variant={tab === "operations" ? "contained" : "outlined"} onClick={() => setTab("operations")}>
            Runtime Operations
          </Button>
          <Button variant={tab === "saved" ? "contained" : "outlined"} onClick={() => setTab("saved")}>
            Saved Queries & Dashboards
          </Button>
          <Button variant={tab === "exports" ? "contained" : "outlined"} onClick={() => setTab("exports")}>
            Async Exports
          </Button>
        </Stack>

        {tab === "query" ? <ProcessQueryWorkspace platform={platform} onOpenOperations={handleOpenOperations} /> : null}
        {tab === "operations" ? <EngineOperationsWorkspace platform={platform} prefill={prefill} /> : null}
        {tab === "saved" ? <SavedQueriesDashboardsWorkspace platform={platform} /> : null}
        {tab === "exports" ? <QueryExportsWorkspace platform={platform} /> : null}
      </Stack>
    </Page>
  );
}

export const contractVersion = "1.0";
export const route = { path: "/monitoring", title: "Monitoring", Component: MonitoringWorkspace };
const moduleContract: RemoteRouteModule = { contractVersion, route };
export default moduleContract;
