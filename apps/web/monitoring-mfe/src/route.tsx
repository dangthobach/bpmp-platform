import { useState, type ReactNode } from "react";
import type { RemoteRouteModule, RemoteRouteProps } from "@ods/mfe-contract";
import { Button, Page, Stack } from "@ods/shared-ui";
import { ProcessQueryWorkspace } from "./ProcessQueryWorkspace";
import { SavedQueriesDashboardsWorkspace } from "./SavedQueriesDashboardsWorkspace";
import { QueryExportsWorkspace } from "./QueryExportsWorkspace";

type MonitoringTab = "query" | "saved" | "exports";

function MonitoringWorkspace({ platform }: RemoteRouteProps): ReactNode {
  const [tab, setTab] = useState<MonitoringTab>("query");

  return (
    <Page title="Operations, Projection Query & Exports">
      <Stack spacing={2.5}>
        <Stack direction="row" spacing={1}>
          <Button variant={tab === "query" ? "contained" : "outlined"} onClick={() => setTab("query")}>
            Process Query & Events
          </Button>
          <Button variant={tab === "saved" ? "contained" : "outlined"} onClick={() => setTab("saved")}>
            Saved Queries & Dashboards
          </Button>
          <Button variant={tab === "exports" ? "contained" : "outlined"} onClick={() => setTab("exports")}>
            Async Exports
          </Button>
        </Stack>

        {tab === "query" ? <ProcessQueryWorkspace platform={platform} /> : null}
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
