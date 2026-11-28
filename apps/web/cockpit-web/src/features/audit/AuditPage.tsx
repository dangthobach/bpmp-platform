import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { ArrowLeft, ArrowRight, RefreshCw, Search, X } from "lucide-react";
import { useState, type FormEvent } from "react";
import { useApi } from "../../api/ApiContext";
import { Button } from "../../components/Button";
import { EmptyState, ErrorState, LoadingRows } from "../../components/Feedback";
import { IconButton } from "../../components/IconButton";
import { useRuntimeConfig } from "../../config/ConfigContext";
import { useDirectoryLabels } from "../../hooks/useDirectoryLabels";

function actionBadgeClass(action: string): string {
  const upper = action.toUpperCase();
  if (upper.includes("DELEGATE")) return "audit-action-badge audit-action-badge--delegated";
  if (upper.includes("ACTIVATE")) return "audit-action-badge audit-action-badge--activated";
  if (upper.includes("COMPLETE")) return "audit-action-badge audit-action-badge--completed";
  if (upper.includes("SLA") || upper.includes("ESCALAT")) return "audit-action-badge audit-action-badge--sla";
  if (upper.includes("CLAIM")) return "audit-action-badge audit-action-badge--claimed";
  return "audit-action-badge";
}

function formatTimestamp(epochMs: number): string {
  return new Date(epochMs).toLocaleString(undefined, {
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

function formatVersion(from?: number | null, to?: number | null): string {
  const hasFrom = typeof from === "number" && from > 0;
  const hasTo = typeof to === "number" && to > 0;
  if (hasFrom && hasTo) return `v${from} → v${to}`;
  if (hasTo) return `→ v${to}`;
  if (hasFrom) return `v${from} →`;
  return "—";
}

export function AuditPage() {
  const api = useApi();
  const config = useRuntimeConfig();
  const { formatActor } = useDirectoryLabels();
  const [draftWorkItem, setDraftWorkItem] = useState("");
  const [draftCase, setDraftCase] = useState("");
  const [filters, setFilters] = useState({ workItemId: "", caseId: "" });
  const [tokens, setTokens] = useState([""]);
  const token = tokens.at(-1) ?? "";
  const query = useQuery({
    queryKey: ["audit", filters, token],
    queryFn: () => api.listAuditRecords(filters, token, config.defaultPageSize),
    placeholderData: keepPreviousData,
    staleTime: config.staleTimeMs,
  });

  function apply(event: FormEvent) {
    event.preventDefault();
    setFilters({ workItemId: draftWorkItem.trim(), caseId: draftCase.trim() });
    setTokens([""]);
  }

  function clearFilters() {
    setDraftWorkItem("");
    setDraftCase("");
    setFilters({ workItemId: "", caseId: "" });
    setTokens([""]);
  }

  const hasActiveFilters = Boolean(filters.workItemId || filters.caseId);
  const records = query.data?.records ?? [];

  return (
    <>
      <header className="page-header">
        <div>
          <h1>Audit Log</h1>
          <p>Append-only human workflow history with version transitions and correlation trace IDs.</p>
        </div>
        <div className="header-actions">
          <Button icon={RefreshCw} onClick={() => void query.refetch()} disabled={query.isFetching}>
            {query.isFetching ? "Refreshing…" : "Refresh"}
          </Button>
        </div>
      </header>

      <form className="toolbar" onSubmit={apply}>
        <div className="search-input">
          <Search size={16} />
          <input
            value={draftWorkItem}
            onChange={(event) => setDraftWorkItem(event.target.value)}
            placeholder="Filter by Work item ID"
            aria-label="Work item ID"
          />
        </div>
        <div className="search-input">
          <Search size={16} />
          <input
            value={draftCase}
            onChange={(event) => setDraftCase(event.target.value)}
            placeholder="Filter by Case ID"
            aria-label="Case ID"
          />
        </div>
        <Button type="submit" variant="primary">Apply</Button>
        {hasActiveFilters ? (
          <Button type="button" icon={X} onClick={clearFilters}>Clear</Button>
        ) : null}
      </form>

      <section className="table-surface">
        {query.isPending ? <LoadingRows /> : null}
        {query.isError ? (
          <ErrorState message="Audit records could not be loaded. Check your connection or permissions and try again." retry={() => void query.refetch()} />
        ) : null}
        {query.isSuccess && records.length === 0 ? (
          <EmptyState
            title="No audit records"
            detail={hasActiveFilters ? "No records match the current Work item / Case filters." : "No human workflow audit entries have been recorded yet."}
          />
        ) : null}

        {records.length > 0 ? (
          <>
            <div className="table-scroll audit-table-desktop">
              <table className="audit-table">
                <thead>
                  <tr>
                    <th scope="col">Time</th>
                    <th scope="col">Action</th>
                    <th scope="col">Actor</th>
                    <th scope="col">Resource</th>
                    <th scope="col">Version</th>
                    <th scope="col">Correlation ID</th>
                  </tr>
                </thead>
                <tbody>
                  {records.map((record) => {
                    const resource = record.work_item_id || record.case_id || "—";
                    const actor = formatActor(record.actor_id);
                    return (
                      <tr key={record.audit_id}>
                        <td className="audit-col-time">{formatTimestamp(record.occurred_at_epoch_ms)}</td>
                        <td>
                          <span className={actionBadgeClass(record.action)}>{record.action}</span>
                        </td>
                        <td>
                          <div className={actor.isResolved ? "audit-actor-cell" : "audit-id-cell"} title={actor.title}>
                            {actor.label}
                          </div>
                        </td>
                        <td>
                          <div className="audit-id-cell" title={resource}>{resource}</div>
                        </td>
                        <td>
                          <span className="audit-version-pill">{formatVersion(record.from_version, record.to_version)}</span>
                        </td>
                        <td>
                          <div className="audit-id-cell" title={record.correlation_id || ""}>
                            {record.correlation_id || "—"}
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>

            <div className="audit-cards" aria-label="Audit records list">
              {records.map((record) => {
                const resource = record.work_item_id || record.case_id || "—";
                const actor = formatActor(record.actor_id);
                return (
                  <article className="audit-card" key={record.audit_id}>
                    <div className="audit-card__top">
                      <span className={actionBadgeClass(record.action)}>{record.action}</span>
                      <span className="audit-version-pill">{formatVersion(record.from_version, record.to_version)}</span>
                    </div>
                    <div className="audit-card__meta">
                      <span><strong>Time:</strong> {formatTimestamp(record.occurred_at_epoch_ms)}</span>
                      <span title={actor.title}><strong>Actor:</strong> {actor.label}</span>
                      <span className="mono"><strong>Resource:</strong> {resource}</span>
                      {record.correlation_id ? <span className="mono"><strong>Correlation:</strong> {record.correlation_id}</span> : null}
                    </div>
                  </article>
                );
              })}
            </div>
          </>
        ) : null}

        <footer className="pagination">
          <span>Page {tokens.length}{records.length ? ` · ${records.length} entries` : ""}</span>
          <div>
            <IconButton icon={ArrowLeft} label="Previous page" disabled={tokens.length === 1} onClick={() => setTokens((value) => value.slice(0, -1))} />
            <IconButton
              icon={ArrowRight}
              label="Next page"
              disabled={!query.data?.next_page_token}
              onClick={() => {
                const next = query.data?.next_page_token;
                if (next) setTokens((value) => [...value, next]);
              }}
            />
          </div>
        </footer>
      </section>
    </>
  );
}
