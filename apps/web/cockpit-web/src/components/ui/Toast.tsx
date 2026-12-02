import { AlertCircle, CheckCircle2, Info, X } from "lucide-react";
import { createContext, useCallback, useContext, useState, type PropsWithChildren } from "react";

interface ToastItem {
  id: number;
  tone: "success" | "error" | "info";
  title: string;
  detail?: string | undefined;
}

interface ToastContextValue {
  notify: (tone: ToastItem["tone"], title: string, detail?: string) => void;
  success: (title: string, detail?: string) => void;
  error: (title: string, detail?: string) => void;
  info: (title: string, detail?: string) => void;
}

const ToastContext = createContext<ToastContextValue | null>(null);

export function ToastProvider({ children }: PropsWithChildren) {
  const [toasts, setToasts] = useState<ToastItem[]>([]);

  const dismiss = useCallback((id: number) => {
    setToasts((prev) => prev.filter((item) => item.id !== id));
  }, []);

  const notify = useCallback(
    (tone: ToastItem["tone"], title: string, detail?: string) => {
      const id = Date.now() + Math.floor(Math.random() * 1000);
      setToasts((prev) => [...prev.slice(-3), { id, tone, title, detail }]);
      window.setTimeout(() => dismiss(id), 4500);
    },
    [dismiss],
  );

  const value: ToastContextValue = {
    notify,
    success: (title, detail) => notify("success", title, detail),
    error: (title, detail) => notify("error", title, detail),
    info: (title, detail) => notify("info", title, detail),
  };

  return (
    <ToastContext.Provider value={value}>
      {children}
      <div className="ui-toast-stack" role="region" aria-label="Notifications">
        {toasts.map((toast) => (
          <div key={toast.id} className={`ui-toast ui-toast--${toast.tone}`} role="status">
            {toast.tone === "success" ? (
              <CheckCircle2 size={18} style={{ color: "var(--green-600)", flexShrink: 0 }} />
            ) : toast.tone === "error" ? (
              <AlertCircle size={18} style={{ color: "var(--danger)", flexShrink: 0 }} />
            ) : (
              <Info size={18} style={{ color: "var(--info)", flexShrink: 0 }} />
            )}
            <div className="ui-toast__body">
              <strong>{toast.title}</strong>
              {toast.detail ? <p>{toast.detail}</p> : null}
            </div>
            <button
              type="button"
              className="dt-search__clear"
              style={{ position: "static" }}
              onClick={() => dismiss(toast.id)}
              aria-label="Dismiss notification"
            >
              <X size={14} />
            </button>
          </div>
        ))}
      </div>
    </ToastContext.Provider>
  );
}

export function useToast(): ToastContextValue {
  const ctx = useContext(ToastContext);
  if (!ctx) {
    return {
      notify: () => {},
      success: () => {},
      error: () => {},
      info: () => {},
    };
  }
  return ctx;
}
