import { QueryClient, QueryClientProvider, useQuery } from "@tanstack/react-query";
import { LogOut, RefreshCw } from "lucide-react";
import { useEffect, useState, type PropsWithChildren } from "react";
import { ApiProvider, useApi } from "./api/ApiContext";
import { ApiError } from "./api/client";
import { AuthProvider, useAuth } from "./auth/AuthContext";
import { Button } from "./components/Button";
import { ConnectionDialog } from "./components/ConnectionDialog";
import { GlobalTopProgressBar, PageLoader } from "./components/ui/Loading";
import { ToastProvider } from "./components/ui/Toast";
import { ConfigProvider, useBrowserConfigurationUpdater } from "./config/ConfigContext";
import type { RuntimeConfig } from "./config/runtime";
import { AuditPage } from "./features/audit/AuditPage";
import { CasesPage } from "./features/cases/CasesPage";
import { StartWorkflowPage } from "./features/start/StartWorkflowPage";
import { WorkItemsPage } from "./features/work-items/WorkItemsPage";
import { OrganizationsPage } from "./features/organizations/OrganizationsPage";
import { ConfigurationPage } from "./features/configuration/ConfigurationPage";
import { ProcessQueryPage } from "./features/process-query/ProcessQueryPage";
import { AccessPage } from "./features/access/AccessPage";
import { AppShell } from "./layout/AppShell";
import { usePathname } from "./routing/router";
import { RealtimeProvider } from "./realtime/RealtimeContext";
import { ClientPortalPage } from "./features/portal/ClientPortalPage";
import { OptimizeDashboardPage } from "./features/optimize/OptimizeDashboardPage";
import { IdentityDirectoryPage } from "./features/identity/IdentityDirectoryPage";
import { TaskManagementPage } from "./features/task-management/TaskManagementPage";
import { ModelerPage } from "./features/modeler/ModelerPage";

export function App({ config }: { config: RuntimeConfig }) {
  const [queryClient] = useState(
    () =>
      new QueryClient({
        defaultOptions: {
          queries: { retry: 1, refetchOnWindowFocus: false },
          mutations: { retry: false },
        },
      }),
  );
  return (
    <ConfigProvider config={config}>
      <AuthProvider>
        <QueryClientProvider client={queryClient}>
          <ToastProvider>
            <GlobalTopProgressBar />
            <ApiProvider>
              <BrowserConfigurationBoundary>
                <RealtimeProvider>
                  <AuthenticatedApp />
                </RealtimeProvider>
              </BrowserConfigurationBoundary>
            </ApiProvider>
          </ToastProvider>
        </QueryClientProvider>
      </AuthProvider>
    </ConfigProvider>
  );
}

function BrowserConfigurationBoundary({ children }: PropsWithChildren) {
  const api = useApi();
  const { identity, disconnect } = useAuth();
  const apply = useBrowserConfigurationUpdater();
  const configuration = useQuery({
    queryKey: ["browser-configuration", identity?.tenantId],
    queryFn: () => api.getBrowserConfiguration(),
    enabled: Boolean(identity),
    staleTime: 0,
  });
  useEffect(() => {
    if (!configuration.data) return;
    apply({
      batchChunkSize: configuration.data.batch_chunk_size,
      batchConcurrency: configuration.data.batch_concurrency,
    });
  }, [apply, configuration.data]);
  if (identity && configuration.isPending) {
    return (
      <PageLoader
        fullscreen
        label="Loading runtime configuration"
        sublabel="Connecting to BPMP platform services..."
      />
    );
  }
  if (identity && configuration.isError) {
    const error = configuration.error;
    const correlation = error instanceof ApiError && error.correlationId
      ? ` Correlation ID: ${error.correlationId}.`
      : "";
    return (
      <main className="connection-screen">
        <section className="connection-panel" role="alert">
          <h1>Runtime configuration unavailable</h1>
          <p className="form-error">
            {error instanceof Error ? error.message : "Request failed"}.{correlation}
          </p>
          <div className="connection-panel__actions">
            <Button
              icon={RefreshCw}
              variant="primary"
              onClick={() => void configuration.refetch()}
              disabled={configuration.isFetching}
            >
              Retry
            </Button>
            <Button icon={LogOut} onClick={disconnect}>Disconnect</Button>
          </div>
        </section>
      </main>
    );
  }
  return children;
}

function AuthenticatedApp() {
  const { identity } = useAuth();
  const pathname = usePathname();
  if (!identity) return <ConnectionDialog />;
  const page = (() => {
    switch (pathname) {
      case "/start":
        return <StartWorkflowPage />;
      case "/portal":
        return <ClientPortalPage />;
      case "/modeler":
        return <ModelerPage />;
      case "/operation":
        return <ProcessQueryPage />;
      case "/identity":
        return <IdentityDirectoryPage />;
      case "/task-management":
        return <TaskManagementPage />;
      case "/optimize":
        return <OptimizeDashboardPage />;
      case "/foundation":
        return <ConfigurationPage />;
      case "/tasklist":
        return <WorkItemsPage />;
      case "/cases":
        return <CasesPage />;
      case "/audit":
        return <AuditPage />;
      case "/organizations":
        return <OrganizationsPage />;
      case "/configuration":
        return <ConfigurationPage />;
      case "/processes":
        return <ProcessQueryPage />;
      case "/access":
        return <AccessPage />;
      default:
        return <WorkItemsPage />;
    }
  })();
  return (
    <AppShell>
      {page}
    </AppShell>
  );
}
