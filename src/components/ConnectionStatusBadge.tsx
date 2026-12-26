import type { ConnectionState } from "../types/camera";
import type { CameraStatusSummary, StatusTone } from "../services/cameraSelection";
import {
  AlertCircleIcon,
  CheckCircleIcon,
  CircleOffIcon,
  RefreshIcon,
  UsbIcon,
} from "./Icons";

function getConnectionPresentation(
  state: ConnectionState,
  hasDetectedDevice = false,
  isDiscovering = false
): {
  label: string;
  tone: StatusTone;
} {
  if (isDiscovering && state === "disconnected" && !hasDetectedDevice) {
    return { label: "Identifying camera", tone: "busy" };
  }
  switch (state) {
    case "disconnected":
      return hasDetectedDevice
        ? { label: "Ready to connect", tone: "partial" }
        : { label: "No camera detected", tone: "neutral" };
    case "connecting":
      return { label: "Connecting", tone: "busy" };
    case "connected":
      return { label: "Connected", tone: "success" };
    case "disconnecting":
      return { label: "Disconnecting", tone: "busy" };
    case "reconnecting":
      return { label: "Connection interrupted", tone: "partial" };
    case "error":
      return { label: "Connection interrupted", tone: "error" };
  }
}

interface ConnectionStatusBadgeProps {
  status?: CameraStatusSummary;
  state?: ConnectionState;
  hasDetectedDevice?: boolean;
  isDiscovering?: boolean;
  compact?: boolean;
}

export function ConnectionStatusBadge({
  status,
  state = "disconnected",
  hasDetectedDevice = false,
  isDiscovering = false,
  compact = false,
}: ConnectionStatusBadgeProps) {
  const { label, tone } = status
    ? { label: status.label, tone: status.tone }
    : getConnectionPresentation(state, hasDetectedDevice, isDiscovering);

  return (
    <span
      className={`conn-badge conn-badge--${tone} ${compact ? "conn-badge--compact" : ""}`}
      role="status"
    >
      {tone === "busy" && <RefreshIcon size={12} className="spin" />}
      {tone === "success" && <CheckCircleIcon size={12} />}
      {tone === "partial" && <UsbIcon size={12} />}
      {tone === "error" && <AlertCircleIcon size={12} />}
      {tone === "neutral" && <CircleOffIcon size={12} />}
      <span>{label}</span>
    </span>
  );
}
