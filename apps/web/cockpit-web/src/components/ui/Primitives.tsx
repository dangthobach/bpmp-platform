import { Check, X } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import type { LucideIcon } from "lucide-react";

export function FormField({
  label,
  required,
  unit,
  hint,
  error,
  fullWidth,
  children,
}: {
  label: string;
  required?: boolean | undefined;
  unit?: string | undefined;
  hint?: string | undefined;
  error?: string | undefined;
  fullWidth?: boolean | undefined;
  children: ReactNode;
}) {
  return (
    <div className={`ui-field ${fullWidth ? "ui-field--full" : ""}`.trim()}>
      <div className="ui-field__label-row">
        <span className="ui-field__label">
          {label}
          {required ? <span className="ui-field__req">*</span> : null}
        </span>
        {unit ? <span className="ui-field__unit">{unit}</span> : null}
      </div>
      {children}
      {error ? <span className="ui-field__error">{error}</span> : hint ? <span className="ui-field__hint">{hint}</span> : null}
    </div>
  );
}

export function KpiCard({
  icon: Icon,
  label,
  value,
  sublabel,
  tone = "default",
}: {
  icon: LucideIcon;
  label: string;
  value: ReactNode;
  sublabel?: string;
  tone?: "default" | "info" | "warning" | "danger";
}) {
  return (
    <article className={`ui-kpi-card ui-kpi-card--${tone}`}>
      <div className="ui-kpi-card__icon" aria-hidden="true">
        <Icon size={20} />
      </div>
      <div className="ui-kpi-card__body">
        <span className="ui-kpi-card__label">{label}</span>
        <strong className="ui-kpi-card__value">{value}</strong>
        {sublabel ? <span className="ui-kpi-card__sub">{sublabel}</span> : null}
      </div>
    </article>
  );
}

export function SectionCard({
  title,
  subtitle,
  actions,
  children,
  className = "",
  noPadding = false,
}: {
  title: string;
  subtitle?: string;
  actions?: ReactNode;
  children: ReactNode;
  className?: string;
  noPadding?: boolean;
}) {
  return (
    <section className={`ui-card ${className}`.trim()}>
      <header className="ui-card__header">
        <div>
          <h2 className="ui-card__title">{title}</h2>
          {subtitle ? <p className="ui-card__subtitle">{subtitle}</p> : null}
        </div>
        {actions ? <div className="ui-card__actions">{actions}</div> : null}
      </header>
      <div className={noPadding ? "" : "ui-card__body"}>{children}</div>
    </section>
  );
}

export function Badge({
  children,
  tone = "neutral",
}: {
  children: ReactNode;
  tone?: "neutral" | "success" | "warning" | "danger" | "info";
}) {
  return <span className={`ui-badge ui-badge--${tone}`}>{children}</span>;
}

export interface TabItem {
  id: string;
  label: string;
  icon?: LucideIcon;
  count?: number;
}

export function Tabs({
  tabs,
  activeId,
  onChange,
}: {
  tabs: TabItem[];
  activeId: string;
  onChange: (id: string) => void;
}) {
  return (
    <div className="ui-tabs" role="tablist">
      {tabs.map((tab) => {
        const Icon = tab.icon;
        const active = tab.id === activeId;
        return (
          <button
            key={tab.id}
            type="button"
            role="tab"
            aria-selected={active}
            className={`ui-tab ${active ? "is-active" : ""}`.trim()}
            onClick={() => onChange(tab.id)}
          >
            {Icon ? <Icon size={15} aria-hidden="true" /> : null}
            <span>{tab.label}</span>
            {tab.count !== undefined ? <span className="ui-tab__count">{tab.count}</span> : null}
          </button>
        );
      })}
    </div>
  );
}

export function Drawer({
  open,
  title,
  subtitle,
  size = "md",
  onClose,
  footer,
  children,
}: {
  open: boolean;
  title: string;
  subtitle?: string;
  size?: "sm" | "md" | "lg";
  onClose: () => void;
  footer?: ReactNode;
  children: ReactNode;
}) {
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, open]);

  if (!open) return null;
  return (
    <div className="ui-drawer-backdrop" onClick={onClose}>
      <aside
        className={`ui-drawer ui-drawer--${size}`}
        role="dialog"
        aria-modal="true"
        aria-label={title}
        onClick={(e) => e.stopPropagation()}
      >
        <header className="ui-drawer__header">
          <div>
            <h2>{title}</h2>
            {subtitle ? <p>{subtitle}</p> : null}
          </div>
          <button
            type="button"
            className="topbar-v2__icon-btn"
            onClick={onClose}
            aria-label="Close panel"
          >
            <X size={16} />
          </button>
        </header>
        <div className="ui-drawer__body">{children}</div>
        {footer ? <footer className="ui-drawer__footer">{footer}</footer> : null}
      </aside>
    </div>
  );
}

export function MultiSelect({
  options,
  value,
  onChange,
  placeholder = "Select or type...",
  allowCustom = true,
}: {
  options: Array<{ value: string; label: string; meta?: string }>;
  value: string[];
  onChange: (next: string[]) => void;
  placeholder?: string;
  allowCustom?: boolean;
}) {
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, []);

  const filtered = options.filter((o) => {
    const q = query.trim().toLowerCase();
    if (!q) return true;
    return o.label.toLowerCase().includes(q) || o.value.toLowerCase().includes(q);
  });

  function toggleValue(val: string) {
    if (value.includes(val)) onChange(value.filter((v) => v !== val));
    else onChange([...value, val]);
  }

  function addCustom() {
    const trimmed = query.trim();
    if (!trimmed || value.includes(trimmed)) return;
    onChange([...value, trimmed]);
    setQuery("");
  }

  return (
    <div className="ui-multiselect" ref={rootRef}>
      <div className="ui-multiselect__control" onClick={() => setOpen(true)}>
        {value.map((item) => {
          const opt = options.find((o) => o.value === item);
          return (
            <span key={item} className="ui-multiselect__chip">
              <span>{opt ? opt.label : item}</span>
              <button
                type="button"
                aria-label={`Remove ${item}`}
                onClick={(e) => {
                  e.stopPropagation();
                  toggleValue(item);
                }}
              >
                <X size={11} />
              </button>
            </span>
          );
        })}
        <input
          className="ui-multiselect__input"
          value={query}
          placeholder={value.length === 0 ? placeholder : ""}
          onFocus={() => setOpen(true)}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && allowCustom && query.trim()) {
              e.preventDefault();
              addCustom();
            } else if (e.key === "Backspace" && !query && value.length > 0) {
              onChange(value.slice(0, -1));
            }
          }}
        />
      </div>
      {open ? (
        <div className="ui-multiselect__menu">
          {filtered.map((opt) => {
            const selected = value.includes(opt.value);
            return (
              <button
                key={opt.value}
                type="button"
                className={`ui-multiselect__option ${selected ? "is-selected" : ""}`}
                onClick={() => toggleValue(opt.value)}
              >
                <span>
                  {opt.label}
                  {opt.meta ? <small style={{ marginLeft: 6, color: "var(--muted)" }}>{opt.meta}</small> : null}
                </span>
                {selected ? <Check size={14} /> : null}
              </button>
            );
          })}
          {allowCustom && query.trim() && !options.some((o) => o.value === query.trim()) ? (
            <button type="button" className="ui-multiselect__option" onClick={addCustom}>
              <span>Add "{query.trim()}"</span>
            </button>
          ) : null}
          {filtered.length === 0 && !query.trim() ? (
            <div style={{ padding: "8px 10px", fontSize: 12, color: "var(--muted)" }}>
              No options available
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
