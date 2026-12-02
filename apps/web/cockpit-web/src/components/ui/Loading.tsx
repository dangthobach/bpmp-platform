import { useIsFetching, useIsMutating } from "@tanstack/react-query";

export interface BpmpLoaderProps {
  size?: "sm" | "md" | "lg";
  label?: string | undefined;
  sublabel?: string | undefined;
  className?: string | undefined;
}

/**
 * Signature BPMP Workflow-Node Pulse Loader.
 * Animated interconnected BPMN-inspired nodes with traveling emerald energy pulse.
 */
export function BpmpLoader({
  size = "md",
  label,
  sublabel,
  className = "",
}: BpmpLoaderProps) {
  return (
    <div
      className={`bpmp-loader bpmp-loader--${size} ${className}`.trim()}
      role="status"
      aria-live="polite"
      aria-busy="true"
    >
      <div className="bpmp-loader__visual" aria-hidden="true">
        <svg viewBox="0 0 96 42" className="bpmp-loader__svg">
          {/* Base connector track */}
          <path d="M 14 21 L 48 21 L 82 21" className="bpmp-loader__track" />
          {/* Animated energy flow */}
          <path d="M 14 21 L 48 21 L 82 21" className="bpmp-loader__flow" />
          {/* Node 1: Start Event (Circle) */}
          <g className="bpmp-loader__node bpmp-loader__node--1">
            <circle cx="14" cy="21" r="8" fill="var(--green-100)" stroke="var(--green-600)" strokeWidth="2.2" />
            <circle cx="14" cy="21" r="3" fill="var(--green-600)" />
          </g>
          {/* Node 2: Gateway (Diamond) */}
          <g className="bpmp-loader__node bpmp-loader__node--2">
            <rect
              x="40"
              y="13"
              width="16"
              height="16"
              rx="3"
              transform="rotate(45 48 21)"
              fill="var(--green-600)"
            />
            <circle cx="48" cy="21" r="2.6" fill="#ffffff" />
          </g>
          {/* Node 3: End Event (Task / Double ring) */}
          <g className="bpmp-loader__node bpmp-loader__node--3">
            <circle cx="82" cy="21" r="8" fill="var(--green-100)" stroke="var(--green-700)" strokeWidth="2.8" />
            <circle cx="82" cy="21" r="3.2" fill="var(--green-700)" />
          </g>
        </svg>
      </div>
      {label ? <span className="bpmp-loader__label">{label}</span> : null}
      {sublabel ? <span className="bpmp-loader__sublabel">{sublabel}</span> : null}
    </div>
  );
}

/**
 * Full-page or section loading state using the unified BpmpLoader.
 */
export function PageLoader({
  label = "Loading workspace...",
  sublabel,
  fullscreen = false,
}: {
  label?: string;
  sublabel?: string;
  fullscreen?: boolean;
}) {
  return (
    <div className={`bpmp-page-loader ${fullscreen ? "bpmp-page-loader--fullscreen" : ""}`}>
      <div className="bpmp-page-loader__card">
        <BpmpLoader size="lg" label={label} sublabel={sublabel} />
      </div>
    </div>
  );
}

/**
 * Global top indeterminate progress bar synced automatically with React Query activity.
 */
export function GlobalTopProgressBar({ active }: { active?: boolean }) {
  const fetching = useIsFetching();
  const mutating = useIsMutating();
  const isVisible = active ?? (fetching > 0 || mutating > 0);
  if (!isVisible) return null;
  return (
    <div className="bpmp-top-progress" role="progressbar" aria-label="Loading">
      <div className="bpmp-top-progress__bar" />
    </div>
  );
}

/**
 * Crisp inline spinner for buttons, badges, and compact status regions.
 */
export function InlineSpinner({ size = "sm" }: { size?: "xs" | "sm" | "md" }) {
  return <span className={`bpmp-spinner bpmp-spinner--${size}`} aria-hidden="true" />;
}

/**
 * Shimmer Skeleton primitive.
 */
export function Skeleton({
  width = "100%",
  height = 14,
  variant = "rect",
  className = "",
}: {
  width?: number | string;
  height?: number | string;
  variant?: "rect" | "circle" | "pill";
  className?: string;
}) {
  const variantClass = variant === "rect" ? "" : `bpmp-skeleton--${variant}`;
  return (
    <span
      className={`bpmp-skeleton ${variantClass} ${className}`.trim()}
      style={{ width, height }}
      aria-hidden="true"
    />
  );
}

/**
 * Table Skeleton matching column count for smooth zero-layout-shift loading.
 */
export function TableSkeleton({ rows = 5, columns = 5 }: { rows?: number; columns?: number }) {
  return (
    <div className="bpmp-skeleton-table" role="status" aria-busy="true" aria-label="Loading table data">
      {Array.from({ length: rows }).map((_, rowIdx) => (
        <div
          key={rowIdx}
          className="bpmp-skeleton-row"
          style={{ gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))` }}
        >
          {Array.from({ length: columns }).map((__, colIdx) => (
            <Skeleton
              key={colIdx}
              height={14}
              width={colIdx === 0 ? "82%" : colIdx === columns - 1 ? "55%" : "70%"}
            />
          ))}
        </div>
      ))}
    </div>
  );
}
