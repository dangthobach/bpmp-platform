import type { ReactNode } from "react";
import { AlertCircle, Inbox } from "lucide-react";
import { Button } from "./Button";
import { TableSkeleton } from "./ui/Loading";

export function LoadingRows({ rows = 6, columns = 5 }: { rows?: number; columns?: number } = {}) {
  return <TableSkeleton rows={rows} columns={columns} />;
}

export function EmptyState({
  title,
  detail,
  action,
}: {
  title: string;
  detail: string;
  action?: ReactNode;
}) {
  return (
    <div className="empty-state">
      <Inbox size={28} aria-hidden="true" />
      <strong>{title}</strong>
      <span>{detail}</span>
      {action ? <div style={{ marginTop: 8 }}>{action}</div> : null}
    </div>
  );
}

export function ErrorState({
  message,
  retry,
}: {
  message: string;
  retry?: (() => void) | undefined;
}) {
  return (
    <div className="error-state" role="alert">
      <AlertCircle size={20} aria-hidden="true" />
      <span>{message}</span>
      {retry ? <Button onClick={retry}>Retry</Button> : null}
    </div>
  );
}
