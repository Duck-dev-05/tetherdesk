import type { ComponentType } from "react";
import type {
  CameraTelemetry,
  NavDestination,
  TransferState,
  WebcamStatus,
} from "../types/camera";
import type { CameraStatusSummary } from "../services/cameraSelection";
import {
  ApertureIcon,
  CameraIcon,
  HomeIcon,
  ImageIcon,
  SettingsIcon,
  VideoIcon,
} from "./Icons";

interface NavItemConfig {
  id: NavDestination;
  label: string;
  shortcut: string;
  icon: ComponentType<{ size?: number }>;
}

const OVERVIEW_NAV: NavItemConfig[] = [
  { id: "home", label: "Home", shortcut: "Alt+1", icon: HomeIcon },
  { id: "camera", label: "Camera", shortcut: "Alt+2", icon: CameraIcon },
];

const WORKSPACE_NAV: NavItemConfig[] = [
  { id: "studio", label: "Studio", shortcut: "Alt+3", icon: ApertureIcon },
  { id: "webcam", label: "Webcam", shortcut: "Alt+4", icon: VideoIcon },
  { id: "media", label: "Media", shortcut: "Alt+5", icon: ImageIcon },
];

interface SidebarProps {
  active: NavDestination;
  collapsed?: boolean;
  cameraStatus: CameraStatusSummary;
  deviceName?: string | null;
  telemetry?: CameraTelemetry | null;
  mediaCount: number;
  transferState: TransferState;
  webcamStatus: WebcamStatus;
  onNavigate: (destination: NavDestination) => void;
}

export function Sidebar({
  active,
  collapsed = false,
  cameraStatus,
  deviceName = null,
  telemetry = null,
  mediaCount,
  transferState,
  webcamStatus,
  onNavigate,
}: SidebarProps) {
  const connTone = cameraStatus.tone;
  const isTransferBusy =
    transferState === "transferring" ||
    transferState === "detected" ||
    transferState === "saving";

  function renderNavBadge(id: NavDestination) {
    if (id === "camera") {
      return (
        <span
          className={`status-indicator status-indicator--${connTone} ${
            collapsed ? "nav-rail-dot" : ""
          }`}
          aria-hidden="true"
        />
      );
    }
    if (id === "studio" && isTransferBusy) {
      return collapsed ? (
        <span
          className="status-indicator status-indicator--busy nav-rail-dot"
          aria-hidden="true"
        />
      ) : (
        <span className="nav-badge nav-badge--accent">Sync</span>
      );
    }
    if (id === "webcam" && webcamStatus === "running") {
      return collapsed ? (
        <span
          className="status-indicator status-indicator--success nav-rail-dot"
          aria-hidden="true"
        />
      ) : (
        <span className="nav-badge nav-badge--live">Live</span>
      );
    }
    if (id === "media" && mediaCount > 0 && !collapsed) {
      return (
        <span className="nav-badge">
          {mediaCount > 999 ? "999+" : mediaCount}
        </span>
      );
    }
    return null;
  }

  function renderGroup(title: string, items: NavItemConfig[]) {
    return (
      <div>
        <div className="sidebar-group-label">{title}</div>
        <ul className="nav-list">
          {items.map((item) => {
            const Icon = item.icon;
            const isCurrent = active === item.id;
            return (
              <li key={item.id}>
                <button
                  type="button"
                  className={`nav-item ${isCurrent ? "nav-item--active" : ""}`}
                  aria-current={isCurrent ? "page" : undefined}
                  onClick={() => onNavigate(item.id)}
                  title={`${item.label} (${item.shortcut})`}
                >
                  <Icon size={17} />
                  <span className="nav-label">{item.label}</span>
                  {renderNavBadge(item.id)}
                </button>
              </li>
            );
          })}
        </ul>
      </div>
    );
  }

  const deviceSubline =
    cameraStatus.isPtpConnected && telemetry?.batteryPercent !== null && telemetry?.batteryPercent !== undefined
      ? `Connected · BAT ${telemetry.batteryPercent}%`
      : cameraStatus.label;

  return (
    <aside className="sidebar" aria-label="Main navigation">
      <nav className="sidebar-nav">
        {renderGroup("Overview", OVERVIEW_NAV)}
        {renderGroup("Workspaces", WORKSPACE_NAV)}
      </nav>

      <div className="sidebar-footer">
        <button
          type="button"
          className={`sidebar-device-card ${
            cameraStatus.isPtpConnected ? "sidebar-device-card--connected" : ""
          }`}
          onClick={() =>
            onNavigate(cameraStatus.isPtpConnected ? "studio" : "camera")
          }
          title={
            cameraStatus.isPtpConnected
              ? "Active camera session — Open Studio"
              : "Manage USB cameras"
          }
        >
          <div className="sidebar-device-icon">
            <CameraIcon size={15} />
          </div>
          <div className="sidebar-device-copy">
            <span className="sidebar-device-name">
              {deviceName ?? "No Camera"}
            </span>
            <span className="sidebar-device-sub">{deviceSubline}</span>
          </div>
          <span
            className={`status-indicator status-indicator--${connTone}`}
            aria-hidden="true"
          />
        </button>

        <button
          type="button"
          className={`nav-item nav-item--subtle ${
            active === "settings" ? "nav-item--active" : ""
          }`}
          aria-current={active === "settings" ? "page" : undefined}
          onClick={() => onNavigate("settings")}
          title="Preferences (Alt+6)"
        >
          <SettingsIcon size={16} />
          <span className="nav-label">Preferences</span>
        </button>
      </div>
    </aside>
  );
}
