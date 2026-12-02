import {
  ArrowDown,
  ArrowUp,
  ArrowUpDown,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Columns3,
  Download,
  Rows3,
  Search,
  X,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Button } from "../Button";
import { EmptyState, ErrorState } from "../Feedback";
import { TableSkeleton } from "./Loading";

export interface DataTableColumn<T> {
  id: string;
  header: string;
  accessor?: (row: T) => ReactNode;
  sortValue?: (row: T) => string | number | boolean | null | undefined;
  searchValue?: (row: T) => string;
  csvValue?: (row: T) => string;
  width?: string | number;
  minWidth?: string | number;
  align?: "left" | "center" | "right";
  sortable?: boolean;
  hideable?: boolean;
  defaultHidden?: boolean;
}

export interface DataTableFilter<T> {
  id: string;
  label: string;
  options: Array<{ value: string; label: string }>;
  predicate: (row: T, selectedValue: string) => boolean;
}

export interface CursorPaginationProps {
  pageNumber: number;
  hasPrevious: boolean;
  hasNext: boolean;
  onPrevious: () => void;
  onNext: () => void;
  summary?: string;
}

export interface DataTableProps<T> {
  title?: string;
  subtitle?: string;
  headerActions?: ReactNode;
  data: T[];
  columns: DataTableColumn<T>[];
  getRowId: (row: T) => string;
  loading?: boolean;
  error?: string | null;
  onRetry?: () => void;
  emptyTitle?: string;
  emptyDetail?: string;
  emptyAction?: ReactNode;
  searchable?: boolean;
  searchPlaceholder?: string;
  filters?: DataTableFilter<T>[];
  selectable?: boolean;
  selectedIds?: Set<string>;
  onSelectionChange?: (ids: Set<string>) => void;
  bulkActions?: (selectedRows: T[], clearSelection: () => void) => ReactNode;
  renderExpandedRow?: (row: T) => ReactNode;
  onRowClick?: (row: T) => void;
  exportFileName?: string;
  defaultDensity?: "compact" | "comfortable" | "spacious";
  defaultPageSize?: number;
  pageSizeOptions?: number[];
  cursorPagination?: CursorPaginationProps;
  toolbarExtra?: ReactNode;
  className?: string;
}

export function DataTable<T>({
  title,
  subtitle,
  headerActions,
  data,
  columns,
  getRowId,
  loading = false,
  error = null,
  onRetry,
  emptyTitle = "No records found",
  emptyDetail = "Adjust your search or filters, or create a new record.",
  emptyAction,
  searchable = true,
  searchPlaceholder = "Search...",
  filters = [],
  selectable = false,
  selectedIds,
  onSelectionChange,
  bulkActions,
  renderExpandedRow,
  onRowClick,
  exportFileName,
  defaultDensity = "comfortable",
  defaultPageSize = 10,
  pageSizeOptions = [10, 25, 50, 100],
  cursorPagination,
  toolbarExtra,
  className = "",
}: DataTableProps<T>) {
  const [search, setSearch] = useState("");
  const [filterValues, setFilterValues] = useState<Record<string, string>>({});
  const [sortState, setSortState] = useState<{ id: string; dir: "asc" | "desc" } | null>(null);
  const [density, setDensity] = useState<"compact" | "comfortable" | "spacious">(defaultDensity);
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(defaultPageSize);
  const [hiddenCols, setHiddenCols] = useState<Set<string>>(
    () => new Set(columns.filter((c) => c.defaultHidden).map((c) => c.id)),
  );
  const [internalSelected, setInternalSelected] = useState<Set<string>>(new Set());
  const [expandedIds, setExpandedIds] = useState<Set<string>>(new Set());
  const [colMenuOpen, setColMenuOpen] = useState(false);
  const colMenuRef = useRef<HTMLDivElement>(null);

  const activeSelected = selectedIds ?? internalSelected;
  const setSelected = (next: Set<string>) => {
    if (onSelectionChange) onSelectionChange(next);
    else setInternalSelected(next);
  };

  useEffect(() => {
    if (!colMenuOpen) return;
    const onDown = (event: MouseEvent) => {
      if (colMenuRef.current && !colMenuRef.current.contains(event.target as Node)) {
        setColMenuOpen(false);
      }
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [colMenuOpen]);

  const visibleColumns = useMemo(
    () => columns.filter((col) => !hiddenCols.has(col.id)),
    [columns, hiddenCols],
  );

  const filteredData = useMemo(() => {
    const q = search.trim().toLowerCase();
    return data.filter((row) => {
      for (const filter of filters) {
        const val = filterValues[filter.id];
        if (val && val !== "__all__" && !filter.predicate(row, val)) {
          return false;
        }
      }
      if (!q) return true;
      return columns.some((col) => {
        const raw = col.searchValue
          ? col.searchValue(row)
          : col.sortValue
            ? String(col.sortValue(row) ?? "")
            : "";
        return raw.toLowerCase().includes(q);
      });
    });
  }, [columns, data, filterValues, filters, search]);

  const sortedData = useMemo(() => {
    if (!sortState) return filteredData;
    const col = columns.find((c) => c.id === sortState.id);
    if (!col?.sortValue) return filteredData;
    const dir = sortState.dir === "asc" ? 1 : -1;
    return [...filteredData].sort((a, b) => {
      const av = col.sortValue?.(a) ?? "";
      const bv = col.sortValue?.(b) ?? "";
      if (typeof av === "number" && typeof bv === "number") return (av - bv) * dir;
      return String(av).localeCompare(String(bv), undefined, { numeric: true, sensitivity: "base" }) * dir;
    });
  }, [columns, filteredData, sortState]);

  const totalPages = Math.max(1, Math.ceil(sortedData.length / pageSize));
  const safePage = Math.min(page, totalPages);
  const pageData = cursorPagination
    ? sortedData
    : sortedData.slice((safePage - 1) * pageSize, safePage * pageSize);

  const selectedRows = useMemo(
    () => data.filter((row) => activeSelected.has(getRowId(row))),
    [activeSelected, data, getRowId],
  );

  const allPageSelected =
    pageData.length > 0 && pageData.every((row) => activeSelected.has(getRowId(row)));

  function toggleAllOnPage() {
    const next = new Set(activeSelected);
    if (allPageSelected) {
      for (const row of pageData) next.delete(getRowId(row));
    } else {
      for (const row of pageData) next.add(getRowId(row));
    }
    setSelected(next);
  }

  function toggleRow(id: string) {
    const next = new Set(activeSelected);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    setSelected(next);
  }

  function toggleExpand(id: string) {
    setExpandedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  function cycleSort(col: DataTableColumn<T>) {
    if (!col.sortable && !col.sortValue) return;
    setSortState((prev) => {
      if (!prev || prev.id !== col.id) return { id: col.id, dir: "asc" };
      if (prev.dir === "asc") return { id: col.id, dir: "desc" };
      return null;
    });
  }

  function exportCsv() {
    const exportCols = visibleColumns.filter((col) => col.csvValue || col.sortValue || col.searchValue);
    const escapeCell = (value: string) => `"${value.replaceAll('"', '""')}"`;
    const headerRow = exportCols.map((c) => escapeCell(c.header)).join(",");
    const bodyRows = sortedData.map((row) =>
      exportCols
        .map((c) => {
          const val = c.csvValue
            ? c.csvValue(row)
            : c.searchValue
              ? c.searchValue(row)
              : String(c.sortValue?.(row) ?? "");
          return escapeCell(val);
        })
        .join(","),
    );
    const blob = new Blob([[headerRow, ...bodyRows].join("\n")], { type: "text/csv;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = `${exportFileName ?? "export"}.csv`;
    link.click();
    URL.revokeObjectURL(url);
  }

  const totalColSpan =
    visibleColumns.length + (selectable ? 1 : 0) + (renderExpandedRow ? 1 : 0);

  return (
    <section className={`dt-container ${className}`.trim()}>
      {(title || subtitle || headerActions) ? (
        <div className="dt-header">
          <div className="dt-header__title-wrap">
            {title ? <h2>{title}</h2> : null}
            {subtitle ? <p>{subtitle}</p> : null}
          </div>
          {headerActions ? <div className="ui-card__actions">{headerActions}</div> : null}
        </div>
      ) : null}

      {(searchable || filters.length > 0 || exportFileName || toolbarExtra || columns.some((c) => c.hideable !== false)) ? (
        <div className="dt-toolbar">
          <div className="dt-toolbar__left">
            {searchable ? (
              <div className="dt-search">
                <Search size={14} className="dt-search__icon" aria-hidden="true" />
                <input
                  type="search"
                  value={search}
                  onChange={(e) => {
                    setSearch(e.target.value);
                    setPage(1);
                  }}
                  placeholder={searchPlaceholder}
                  aria-label={searchPlaceholder}
                />
                {search ? (
                  <button
                    type="button"
                    className="dt-search__clear"
                    onClick={() => {
                      setSearch("");
                      setPage(1);
                    }}
                    aria-label="Clear search"
                  >
                    <X size={13} />
                  </button>
                ) : null}
              </div>
            ) : null}

            {filters.map((filter) => (
              <select
                key={filter.id}
                className="dt-filter-select"
                aria-label={filter.label}
                value={filterValues[filter.id] ?? "__all__"}
                onChange={(e) => {
                  setFilterValues((prev) => ({ ...prev, [filter.id]: e.target.value }));
                  setPage(1);
                }}
              >
                <option value="__all__">{filter.label}: All</option>
                {filter.options.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            ))}

            {toolbarExtra}
          </div>

          <div className="dt-toolbar__right">
            <button
              type="button"
              className="topbar-v2__icon-btn"
              title={`Row density: ${density}`}
              aria-label="Cycle table density"
              onClick={() =>
                setDensity((d) =>
                  d === "comfortable" ? "compact" : d === "compact" ? "spacious" : "comfortable",
                )
              }
            >
              <Rows3 size={15} />
            </button>

            <div className="ui-popover-anchor" ref={colMenuRef}>
              <button
                type="button"
                className="topbar-v2__icon-btn"
                title="Toggle columns"
                aria-label="Toggle visible columns"
                onClick={() => setColMenuOpen((open) => !open)}
              >
                <Columns3 size={15} />
              </button>
              {colMenuOpen ? (
                <div className="ui-popover" style={{ minWidth: 210 }}>
                  <div className="ui-popover__header">
                    <strong>Columns</strong>
                    <button
                      type="button"
                      className="link-button"
                      style={{ color: "var(--green-600)" }}
                      onClick={() => setHiddenCols(new Set())}
                    >
                      Show all
                    </button>
                  </div>
                  <div className="ui-popover__body">
                    {columns
                      .filter((c) => c.hideable !== false)
                      .map((col) => {
                        const visible = !hiddenCols.has(col.id);
                        return (
                          <label
                            key={col.id}
                            style={{ display: "flex", alignItems: "center", gap: 8, fontSize: 12.5, cursor: "pointer" }}
                          >
                            <input
                              type="checkbox"
                              checked={visible}
                              onChange={() =>
                                setHiddenCols((prev) => {
                                  const next = new Set(prev);
                                  if (next.has(col.id)) next.delete(col.id);
                                  else if (visibleColumns.length > 1) next.add(col.id);
                                  return next;
                                })
                              }
                            />
                            <span>{col.header}</span>
                          </label>
                        );
                      })}
                  </div>
                </div>
              ) : null}
            </div>

            {exportFileName ? (
              <Button icon={Download} size="sm" onClick={exportCsv} disabled={sortedData.length === 0}>
                Export CSV
              </Button>
            ) : null}
          </div>
        </div>
      ) : null}

      {selectable && selectedRows.length > 0 && bulkActions ? (
        <div className="dt-bulk-bar">
          <span>{selectedRows.length} selected</span>
          <div className="ui-card__actions">
            {bulkActions(selectedRows, () => setSelected(new Set()))}
          </div>
        </div>
      ) : null}

      {loading ? (
        <TableSkeleton rows={Math.min(pageSize, 6)} columns={Math.min(visibleColumns.length, 6)} />
      ) : error ? (
        <ErrorState message={error} retry={onRetry} />
      ) : pageData.length === 0 ? (
        <EmptyState title={emptyTitle} detail={emptyDetail} action={emptyAction} />
      ) : (
        <div className="dt-scroll">
          <table className={`dt-table dt-table--${density}`}>
            <thead>
              <tr>
                {renderExpandedRow ? <th style={{ width: 38 }} aria-label="Expand" /> : null}
                {selectable ? (
                  <th className="selection-cell">
                    <input
                      type="checkbox"
                      checked={allPageSelected}
                      onChange={toggleAllOnPage}
                      aria-label="Select all rows on this page"
                    />
                  </th>
                ) : null}
                {visibleColumns.map((col) => {
                  const isSortable = Boolean(col.sortable || col.sortValue);
                  const activeSort = sortState?.id === col.id ? sortState.dir : null;
                  return (
                    <th
                      key={col.id}
                      style={{
                        width: col.width,
                        minWidth: col.minWidth,
                        textAlign: col.align ?? "left",
                      }}
                    >
                      {isSortable ? (
                        <button type="button" className="dt-th__btn" onClick={() => cycleSort(col)}>
                          <span>{col.header}</span>
                          {activeSort === "asc" ? (
                            <ArrowUp size={12} />
                          ) : activeSort === "desc" ? (
                            <ArrowDown size={12} />
                          ) : (
                            <ArrowUpDown size={12} style={{ opacity: 0.45 }} />
                          )}
                        </button>
                      ) : (
                        col.header
                      )}
                    </th>
                  );
                })}
              </tr>
            </thead>
            <tbody>
              {pageData.map((row) => {
                const rowId = getRowId(row);
                const isSelected = activeSelected.has(rowId);
                const isExpanded = expandedIds.has(rowId);
                return (
                  <FragmentRow
                    key={rowId}
                    row={row}
                    rowId={rowId}
                    columns={visibleColumns}
                    selectable={selectable}
                    isSelected={isSelected}
                    onToggleSelect={() => toggleRow(rowId)}
                    expandable={Boolean(renderExpandedRow)}
                    isExpanded={isExpanded}
                    onToggleExpand={() => toggleExpand(rowId)}
                    onRowClick={onRowClick}
                    totalColSpan={totalColSpan}
                    expandedContent={isExpanded && renderExpandedRow ? renderExpandedRow(row) : null}
                  />
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      {!loading && !error && (cursorPagination || sortedData.length > 0) ? (
        <div className="dt-footer">
          <span>
            {cursorPagination
              ? cursorPagination.summary ?? `Page ${cursorPagination.pageNumber} · ${sortedData.length} item(s)`
              : `Showing ${(safePage - 1) * pageSize + 1}–${Math.min(safePage * pageSize, sortedData.length)} of ${sortedData.length}`}
          </span>

          <div className="dt-footer__controls">
            {cursorPagination ? (
              <>
                <Button
                  icon={ChevronLeft}
                  size="sm"
                  onClick={cursorPagination.onPrevious}
                  disabled={!cursorPagination.hasPrevious}
                >
                  Previous
                </Button>
                <Button
                  icon={ChevronRight}
                  size="sm"
                  onClick={cursorPagination.onNext}
                  disabled={!cursorPagination.hasNext}
                >
                  Next
                </Button>
              </>
            ) : (
              <>
                <select
                  className="dt-filter-select"
                  aria-label="Rows per page"
                  value={pageSize}
                  onChange={(e) => {
                    setPageSize(Number(e.target.value));
                    setPage(1);
                  }}
                >
                  {pageSizeOptions.map((size) => (
                    <option key={size} value={size}>
                      {size} / page
                    </option>
                  ))}
                </select>
                <Button
                  icon={ChevronLeft}
                  size="sm"
                  onClick={() => setPage((p) => Math.max(1, p - 1))}
                  disabled={safePage <= 1}
                >
                  Prev
                </Button>
                <span style={{ fontSize: 12, fontWeight: 600 }}>
                  {safePage} / {totalPages}
                </span>
                <Button
                  icon={ChevronRight}
                  size="sm"
                  onClick={() => setPage((p) => Math.min(totalPages, p + 1))}
                  disabled={safePage >= totalPages}
                >
                  Next
                </Button>
              </>
            )}
          </div>
        </div>
      ) : null}
    </section>
  );
}

function FragmentRow<T>({
  row,
  columns,
  selectable,
  isSelected,
  onToggleSelect,
  expandable,
  isExpanded,
  onToggleExpand,
  onRowClick,
  totalColSpan,
  expandedContent,
}: {
  row: T;
  rowId: string;
  columns: DataTableColumn<T>[];
  selectable: boolean;
  isSelected: boolean;
  onToggleSelect: () => void;
  expandable: boolean;
  isExpanded: boolean;
  onToggleExpand: () => void;
  onRowClick?: ((row: T) => void) | undefined;
  totalColSpan: number;
  expandedContent: ReactNode;
}) {
  return (
    <>
      <tr
        className={`${isSelected ? "is-selected" : ""} ${onRowClick ? "is-clickable" : ""}`.trim()}
        onClick={onRowClick ? () => onRowClick(row) : undefined}
      >
        {expandable ? (
          <td
            style={{ width: 38, textAlign: "center" }}
            onClick={(e) => {
              e.stopPropagation();
              onToggleExpand();
            }}
          >
            <button
              type="button"
              className="topbar-v2__icon-btn"
              style={{ width: 26, height: 26 }}
              aria-label={isExpanded ? "Collapse row" : "Expand row"}
            >
              {isExpanded ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
            </button>
          </td>
        ) : null}
        {selectable ? (
          <td className="selection-cell" onClick={(e) => e.stopPropagation()}>
            <input
              type="checkbox"
              checked={isSelected}
              onChange={onToggleSelect}
              aria-label="Select row"
            />
          </td>
        ) : null}
        {columns.map((col) => (
          <td key={col.id} style={{ textAlign: col.align ?? "left" }}>
            {col.accessor ? col.accessor(row) : String(col.sortValue?.(row) ?? "—")}
          </td>
        ))}
      </tr>
      {expandedContent ? (
        <tr className="dt-expand-row">
          <td colSpan={totalColSpan}>{expandedContent}</td>
        </tr>
      ) : null}
    </>
  );
}
