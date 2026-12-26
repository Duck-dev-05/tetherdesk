import { useEffect, useState, type ReactNode } from "react";
import { ChevronDownIcon, CloseIcon } from "./Icons";

interface DialogProps {
  open: boolean;
  title: string;
  description?: string;
  onClose: () => void;
  children: ReactNode;
  footer?: ReactNode;
  size?: "sm" | "md" | "lg";
}

export function Dialog({
  open,
  title,
  description,
  onClose,
  children,
  footer,
  size = "md",
}: DialogProps) {
  useEffect(() => {
    if (!open) return;
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === "Escape") onClose();
    }
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onClose]);

  if (!open) return null;

  return (
    <div
      className="dialog-backdrop"
      role="presentation"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        className={`dialog-panel dialog-panel--${size}`}
        role="dialog"
        aria-modal="true"
        aria-labelledby="dialog-title"
      >
        <div className="dialog-header">
          <div>
            <h2 id="dialog-title" className="dialog-title">
              {title}
            </h2>
            {description && <p className="dialog-description">{description}</p>}
          </div>
          <button
            type="button"
            className="icon-btn-subtle"
            onClick={onClose}
            aria-label="Close dialog"
          >
            <CloseIcon size={16} />
          </button>
        </div>

        <div className="dialog-body">{children}</div>

        {footer && <div className="dialog-footer">{footer}</div>}
      </div>
    </div>
  );
}

interface ConfirmDialogProps {
  open: boolean;
  title: string;
  message: string;
  confirmLabel: string;
  cancelLabel?: string;
  destructive?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}

export function ConfirmDialog({
  open,
  title,
  message,
  confirmLabel,
  cancelLabel = "Cancel",
  destructive = false,
  onConfirm,
  onCancel,
}: ConfirmDialogProps) {
  return (
    <Dialog
      open={open}
      title={title}
      onClose={onCancel}
      size="sm"
      footer={
        <>
          <button
            type="button"
            className="btn btn--secondary btn--sm"
            onClick={onCancel}
          >
            {cancelLabel}
          </button>
          <button
            type="button"
            className={`btn btn--sm ${
              destructive ? "btn--danger" : "btn--primary"
            }`}
            onClick={onConfirm}
          >
            {confirmLabel}
          </button>
        </>
      }
    >
      <p className="confirm-message">{message}</p>
    </Dialog>
  );
}

interface CollapsibleSectionProps {
  title: string;
  hint?: string;
  defaultOpen?: boolean;
  compact?: boolean;
  children: ReactNode;
}

export function CollapsibleSection({
  title,
  hint,
  defaultOpen = false,
  compact = false,
  children,
}: CollapsibleSectionProps) {
  const [open, setOpen] = useState(defaultOpen);

  return (
    <div
      className={`collapsible ${compact ? "collapsible--compact" : "surface-section diagnostics-section"}`}
    >
      <button
        type="button"
        className={`disclosure-trigger ${compact ? "disclosure-trigger--compact" : ""}`}
        aria-expanded={open}
        onClick={() => setOpen((prev) => !prev)}
      >
        <div>
          <span className={compact ? "collapsible-title-sm" : "section-title"}>
            {title}
          </span>
          {hint && <span className="disclosure-hint">{hint}</span>}
        </div>
        <ChevronDownIcon
          size={15}
          className={`disclosure-chevron ${open ? "disclosure-chevron--open" : ""}`}
        />
      </button>

      {open && (
        <div
          className={
            compact ? "collapsible-body-compact" : "diagnostics-body"
          }
        >
          {children}
        </div>
      )}
    </div>
  );
}

interface EmptyStateProps {
  icon: ReactNode;
  title: string;
  description: string;
  actions?: ReactNode;
  compact?: boolean;
}

export function EmptyState({
  icon,
  title,
  description,
  actions,
  compact = false,
}: EmptyStateProps) {
  return (
    <div className={`empty-box ${compact ? "empty-box--compact" : ""}`}>
      <div className="empty-box-icon">{icon}</div>
      <p className="empty-box-title">{title}</p>
      <p className="empty-box-desc">{description}</p>
      {actions && <div className="empty-box-actions">{actions}</div>}
    </div>
  );
}
