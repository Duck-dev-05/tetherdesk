import { useEffect, useRef, useState } from "react";
import type {
  NavDestination,
  NotificationItem,
  ThemeMode,
} from "../types/camera";
import type { CameraStatusSummary } from "../services/cameraSelection";
import {
  BellIcon,
  CameraIcon,
  FolderIcon,
  KeyboardIcon,
  MoonIcon,
  PanelLeftIcon,
  SunIcon,
  TetherDeskLogo,
  TrashIcon,
} from "./Icons";

interface AppHeaderProps {
  activeNav: NavDestination;
  cameraStatus: CameraStatusSummary;
  deviceName: string | null;
  captureDir: string;
  sessionName: string | null;
  theme: ThemeMode;
  sidebarCollapsed: boolean;
  notifications: NotificationItem[];
  onToggleSidebar: () => void;
  onToggleTheme: () => void;
  onOpenShortcuts: () => void;
  onNavigate: (destination: NavDestination) => void;
  onMarkAllRead: () => void;
  onClearNotifications: () => void;
}

const PAGE_LABELS: Record<NavDestination, string> = {
  home: "Overview",
  camera: "Camera Hardware",
  studio: "Studio Darkroom",
  webcam: "Webcam Monitor",
  media: "Media Library",
  settings: "Preferences",
};

function getFolderLeaf(path: string, sessionName: string | null): string {
  if (sessionName && sessionName.trim()) {
    return `/${sessionName.trim()}`;
  }
  const normalized = path.replace(/[\\/]+$/, "");
  const segments = normalized.split(/[\\/]/).filter(Boolean);
  return segments[segments.length - 1] || normalized || "Captures";
}

export function AppHeader({
  activeNav,
  cameraStatus,
  deviceName,
  captureDir,
  sessionName,
  theme,
  sidebarCollapsed,
  notifications,
  onToggleSidebar,
  onToggleTheme,
  onOpenShortcuts,
  onNavigate,
  onMarkAllRead,
  onClearNotifications,
}: AppHeaderProps) {
  const [notifOpen, setNotifOpen] = useState(false);
  const popoverRef = useRef<HTMLDivElement>(null);
  const unreadCount = notifications.filter((n) => !n.read).length;

  const { compactLabel, tone } = cameraStatus;
  const folderLeaf = getFolderLeaf(captureDir, sessionName);

  useEffect(() => {
    function handleOutsideClick(event: MouseEvent) {
      if (
        popoverRef.current &&
        !popoverRef.current.contains(event.target as Node)
      ) {
        setNotifOpen(false);
      }
    }
    if (notifOpen) {
      document.addEventListener("mousedown", handleOutsideClick);
    }
    return () => document.removeEventListener("mousedown", handleOutsideClick);
  }, [notifOpen]);

  function handleToggleNotifications() {
    const next = !notifOpen;
    setNotifOpen(next);
    if (next && unreadCount > 0) {
      onMarkAllRead();
    }
  }

  return (
    <header className="app-header">
      <div className="header-brand">
        <button
          type="button"
          className="header-icon-btn"
          onClick={onToggleSidebar}
          aria-label={sidebarCollapsed ? "Expand sidebar" : "Collapse sidebar to icon rail"}
          aria-expanded={!sidebarCollapsed}
          title={
            sidebarCollapsed
              ? "Expand sidebar (Ctrl+B)"
              : "Collapse sidebar to icon rail (Ctrl+B)"
          }
        >
          <PanelLeftIcon size={15} />
        </button>

        <button
          type="button"
          className="app-logo"
          onClick={() => onNavigate("home")}
          title="Go to Home Overview (Alt+1)"
          aria-label="Go to Home Overview"
        >
          <TetherDeskLogo size={28} />
        </button>

        <div className="brand-copy">
          <span className="app-name">TetherDesk</span>
          <span className="header-crumb-sep" aria-hidden="true">
            /
          </span>
          <span className="header-active-page">{PAGE_LABELS[activeNav]}</span>
        </div>
      </div>

      <div className="header-center">
        <button
          type="button"
          className="header-session-pill"
          onClick={() =>
            onNavigate(activeNav === "studio" ? "settings" : "studio")
          }
          title={`Capture folder: ${captureDir}${
            sessionName ? `\\${sessionName}` : ""
          }`}
        >
          <FolderIcon size={12} className="text-accent" />
          <span className="header-session-pill-label">
            {sessionName ? "Session" : "Save"}
          </span>
          <span className="header-session-pill-val mono">{folderLeaf}</span>
        </button>
      </div>

      <div className="header-right">
        <button
          type="button"
          className={`header-camera-pill header-camera-pill--${tone}`}
          onClick={() =>
            onNavigate(cameraStatus.isPtpConnected ? "studio" : "camera")
          }
          title={
            cameraStatus.isPtpConnected
              ? `${deviceName ?? "Camera"} connected — Open Studio`
              : `Camera: ${deviceName ?? "No camera"} (${cameraStatus.label}) — Manage Camera`
          }
        >
          <span className="status-indicator" aria-hidden="true" />
          <CameraIcon size={13} />
          <span className="header-camera-name">
            {deviceName ?? compactLabel}
          </span>
          {deviceName && (
            <span className="header-camera-state">· {compactLabel}</span>
          )}
        </button>

        <span className="header-divider" aria-hidden="true" />

        <button
          type="button"
          className="header-icon-btn"
          onClick={onOpenShortcuts}
          aria-label="Keyboard shortcuts"
          title="Keyboard shortcuts (?)"
        >
          <KeyboardIcon size={15} />
        </button>

        <button
          type="button"
          className="header-icon-btn"
          onClick={onToggleTheme}
          aria-label={
            theme === "dark"
              ? "Switch to Daylight Studio theme"
              : "Switch to Precision Darkroom theme"
          }
          title={
            theme === "dark"
              ? "Switch to Daylight Studio (Light)"
              : "Switch to Precision Darkroom (Dark)"
          }
        >
          {theme === "dark" ? <SunIcon size={15} /> : <MoonIcon size={15} />}
        </button>

        <div className="notif-wrapper" ref={popoverRef}>
          <button
            type="button"
            className="header-icon-btn"
            onClick={handleToggleNotifications}
            aria-label="Notifications"
            aria-expanded={notifOpen}
            title="Notifications"
          >
            <BellIcon size={15} />
            {unreadCount > 0 && (
              <span className="notif-dot" aria-label={`${unreadCount} unread`}>
                {unreadCount > 9 ? "9+" : unreadCount}
              </span>
            )}
          </button>

          {notifOpen && (
            <div
              className="notif-popover"
              role="dialog"
              aria-label="Notifications"
            >
              <div className="notif-popover-header">
                <span className="notif-popover-title">Notifications</span>
                {notifications.length > 0 && (
                  <button
                    type="button"
                    className="btn-link"
                    onClick={onClearNotifications}
                  >
                    <TrashIcon size={12} />
                    <span>Clear all</span>
                  </button>
                )}
              </div>

              {notifications.length === 0 ? (
                <div className="notif-empty">No recent notifications.</div>
              ) : (
                <ul className="notif-list">
                  {notifications.map((item) => (
                    <li
                      key={item.id}
                      className={`notif-item notif-item--${item.level}`}
                    >
                      <div className="notif-item-top">
                        <span className="notif-item-title">{item.title}</span>
                        <span className="notif-item-time mono">
                          {item.timestamp}
                        </span>
                      </div>
                      <p className="notif-item-body">{item.message}</p>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          )}
        </div>
      </div>
    </header>
  );
}
