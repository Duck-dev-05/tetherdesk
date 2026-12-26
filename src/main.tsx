import React from "react";
import ReactDOM from "react-dom/client";
import "./styles/tokens.css";
import App from "./App";
import { ErrorBoundary } from "./components/ErrorBoundary";

// Harden desktop WebView behavior in production bundles so browser-tab shortcuts
// (F5 / Ctrl+R reload, Ctrl+P print, default browser context menu on chrome)
// never interrupt an active tethered DSLR session.
if (import.meta.env.PROD && typeof window !== "undefined") {
  window.addEventListener("contextmenu", (event) => {
    const target = event.target as HTMLElement | null;
    const isEditable =
      target instanceof HTMLInputElement ||
      target instanceof HTMLTextAreaElement ||
      Boolean(target?.isContentEditable);
    if (!isEditable) {
      event.preventDefault();
    }
  });

  window.addEventListener("keydown", (event) => {
    const key = event.key.toLowerCase();
    const ctrlOrMeta = event.ctrlKey || event.metaKey;
    if (
      event.key === "F5" ||
      (ctrlOrMeta && (key === "r" || key === "p" || key === "g"))
    ) {
      event.preventDefault();
    }
  });
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <ErrorBoundary>
      <App />
    </ErrorBoundary>
  </React.StrictMode>,
);
