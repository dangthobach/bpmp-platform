import { useEffect, useState, type ReactNode } from "react";
import type { RemoteRouteModule, RemoteRouteProps } from "@ods/mfe-contract";
import { Box, Button, Chip, Page, Paper, Stack, Typography } from "@ods/shared-ui";
import { AccessWorkspace } from "./AccessWorkspace";
import { AuthoringWorkspace } from "./AuthoringWorkspace";
import { ConfigurationWorkspace } from "./ConfigurationWorkspace";
import { DecisionRuntimeWorkspace } from "./DecisionRuntimeWorkspace";
import { ServiceOfferingsWorkspace } from "./ServiceOfferingsWorkspace";

type Area = "authoring" | "decisions" | "offerings" | "access" | "configuration";

function readStudioAreaFromSearch(): Area {
  if (typeof window === "undefined") return "authoring";
  const tab = new URLSearchParams(window.location.search).get("tab")?.trim().toLowerCase();
  if (tab === "rules" || tab === "decisions") return "decisions";
  if (tab === "modeler" || tab === "authoring") return "authoring";
  if (tab === "offerings") return "offerings";
  if (tab === "access") return "access";
  if (tab === "configuration" || tab === "config") return "configuration";
  return "authoring";
}

const AREAS: ReadonlyArray<{ id: Area; label: string; subtitle: string }> = [
  { id: "authoring", label: "Authoring & deployment", subtitle: "BPMN processes, DMN decisions, intake forms & immutable deployments" },
  { id: "decisions", label: "Decision Runtime", subtitle: "Hot-deploy DMN tables, evaluate rules & inspect deterministic ADR-001 evidence" },
  { id: "offerings", label: "Service Offerings", subtitle: "Pin tenant products to published workflows, forms, SLA policies & document rules" },
  { id: "access", label: "Access", subtitle: "Identity profiles, RBAC roles, authorization catalogs & assignment policies" },
  { id: "configuration", label: "Configuration", subtitle: "Versioned runtime profiles across platform, tenant & workflow scopes" },
];

function StudioRoute({ platform }: RemoteRouteProps): ReactNode {
  const [area, setArea] = useState<Area>(readStudioAreaFromSearch);
  useEffect(() => {
    const syncArea = () => setArea(readStudioAreaFromSearch());
    window.addEventListener("popstate", syncArea);
    return () => window.removeEventListener("popstate", syncArea);
  }, []);
  const activeMeta = AREAS.find((item) => item.id === area) ?? AREAS[0];
  const tenantLabel = platform.session?.tenantName ?? platform.session?.tenantCode ?? platform.session?.tenantId;

  return (
    <Page title="BPMP Studio">
      <Stack spacing={2.5}>
        <Paper
          variant="outlined"
          sx={{
            p: 1.25,
            borderRadius: 2.5,
            bgcolor: "#ffffff",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 2,
            flexWrap: "wrap",
          }}
        >
          <Stack direction="row" spacing={0.75} sx={{ flexWrap: "wrap", rowGap: 0.75 }}>
            {AREAS.map((item) => {
              const active = area === item.id;
              return (
                <Button
                  key={item.id}
                  type="button"
                  size="small"
                  variant={active ? "contained" : "text"}
                  onClick={() => setArea(item.id)}
                  sx={{
                    px: 2,
                    py: 0.9,
                    borderRadius: 2,
                    fontWeight: active ? 700 : 600,
                    color: active ? "#ffffff" : "text.secondary",
                    bgcolor: active ? "primary.main" : "transparent",
                    "&:hover": { bgcolor: active ? "primary.dark" : "#eef6f1", color: active ? "#ffffff" : "primary.dark" },
                  }}
                >
                  {item.label}
                </Button>
              );
            })}
          </Stack>
          <Stack direction="row" spacing={1} alignItems="center">
            {tenantLabel ? (
              <Chip
                size="small"
                variant="outlined"
                label={`Tenant: ${tenantLabel}`}
                sx={{ borderColor: "#b9dfca", bgcolor: "#eff9f3", color: "primary.dark", fontWeight: 650 }}
              />
            ) : null}
          </Stack>
        </Paper>

        <Box>
          <Typography variant="body2" color="text.secondary" sx={{ mb: 1.5 }}>
            {activeMeta?.subtitle ?? ""}
          </Typography>
          {area === "authoring" ? <AuthoringWorkspace platform={platform} /> : null}
          {area === "decisions" ? <DecisionRuntimeWorkspace platform={platform} /> : null}
          {area === "offerings" ? <ServiceOfferingsWorkspace platform={platform} /> : null}
          {area === "access" ? <AccessWorkspace platform={platform} /> : null}
          {area === "configuration" ? <ConfigurationWorkspace platform={platform} /> : null}
        </Box>
      </Stack>
    </Page>
  );
}

export const contractVersion = "1.0";
export const route = { path: "/studio", title: "BPMP Studio", Component: StudioRoute };
const moduleContract: RemoteRouteModule = { contractVersion, route };
export default moduleContract;
