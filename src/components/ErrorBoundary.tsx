import { Component, type ErrorInfo, type ReactNode } from "react";
import { TetherDeskLogo } from "./Icons";

interface ErrorBoundaryProps {
  children: ReactNode;
}

interface ErrorBoundaryState {
  error: Error | null;
  copied: boolean;
}

/**
 * Production crash recovery boundary so an unexpected frontend exception never
 * leaves a photographer with an unusable blank WebView mid-session.
 */
export class ErrorBoundary extends Component<
  ErrorBoundaryProps,
  ErrorBoundaryState
> {
  state: ErrorBoundaryState = {
    error: null,
    copied: false,
  };

  static getDerivedStateFromError(error: Error): Partial<ErrorBoundaryState> {
    return { error, copied: false };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("[TetherDesk] Unhandled UI exception:", error, info);
  }

  private handleReload = () => {
    window.location.reload();
  };

  private handleCopyDiagnostics = async () => {
    const { error } = this.state;
    if (!error) return;
    const payload = [
      `TetherDesk UI Crash Report (${new Date().toISOString()})`,
      `Message: ${error.message}`,
      error.stack ?? "",
    ]
      .filter(Boolean)
      .join("\n");

    try {
      await navigator.clipboard.writeText(payload);
      this.setState({ copied: true });
    } catch {
      // Ignore clipboard failures in restricted environments.
    }
  };

  render() {
    const { error, copied } = this.state;
    if (!error) {
      return this.props.children;
    }

    return (
      <div
        role="alert"
        style={{
          minHeight: "100vh",
          display: "grid",
          placeItems: "center",
          padding: "24px",
          background: "var(--bg-app, #0e1016)",
          color: "var(--text-primary, #eef0f4)",
          fontFamily: "var(--font-sans, system-ui, sans-serif)",
        }}
      >
        <div
          style={{
            maxWidth: "500px",
            width: "100%",
            padding: "24px",
            borderRadius: "12px",
            background: "var(--bg-surface, #161920)",
            border: "1px solid var(--border-default, rgba(255,255,255,0.12))",
            boxShadow: "var(--shadow-dialog, 0 24px 56px rgba(0,0,0,0.45))",
          }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: "12px",
              marginBottom: "14px",
            }}
          >
            <TetherDeskLogo size={36} />
            <div>
              <h1 style={{ margin: 0, fontSize: "16px", fontWeight: 700 }}>
                Workstation UI Recovered from an Error
              </h1>
              <p
                style={{
                  margin: "2px 0 0",
                  fontSize: "12.5px",
                  color: "var(--text-secondary, #a6adb9)",
                }}
              >
                Saved captures and SQLite culling metadata on disk are unaffected.
              </p>
            </div>
          </div>

          <pre
            style={{
              margin: "0 0 16px",
              padding: "10px 12px",
              borderRadius: "8px",
              background: "var(--bg-inset, #0d1015)",
              border: "1px solid var(--border-subtle, rgba(255,255,255,0.08))",
              color: "var(--error, #f0626f)",
              fontFamily: "var(--font-mono, monospace)",
              fontSize: "11.5px",
              whiteSpace: "pre-wrap",
              wordBreak: "break-word",
              maxHeight: "150px",
              overflowY: "auto",
            }}
          >
            {error.message || "Unexpected rendering failure"}
          </pre>

          <div style={{ display: "flex", gap: "10px", justifyContent: "flex-end" }}>
            <button
              type="button"
              onClick={() => void this.handleCopyDiagnostics()}
              style={{
                padding: "7px 13px",
                borderRadius: "7px",
                border: "1px solid var(--border-default, rgba(255,255,255,0.14))",
                background: "transparent",
                color: "var(--text-primary, #eef0f4)",
                fontSize: "12.5px",
                fontWeight: 600,
                cursor: "pointer",
              }}
            >
              {copied ? "Copied Details" : "Copy Error Details"}
            </button>
            <button
              type="button"
              onClick={this.handleReload}
              style={{
                padding: "7px 14px",
                borderRadius: "7px",
                border: "none",
                background: "var(--accent, #d9a441)",
                color: "var(--accent-text, #ffffff)",
                fontSize: "12.5px",
                fontWeight: 600,
                cursor: "pointer",
              }}
            >
              Reload Workstation
            </button>
          </div>
        </div>
      </div>
    );
  }
}
