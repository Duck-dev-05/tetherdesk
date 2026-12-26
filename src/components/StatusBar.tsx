import type {
  CameraTelemetry,
  NavDestination,
  TransferState,
  WebcamStatus,
} from "../types/camera";
import type { CameraStatusSummary } from "../services/cameraSelection";
import { BatteryIcon, KeyboardIcon, SdCardIcon } from "./Icons";

interface StatusBarProps {
  cameraStatus: CameraStatusSummary;
  telemetry?: CameraTelemetry | null;
  transferState: TransferState;
  transferProgress?: number;
  webcamStatus: WebcamStatus;
  onOpenShortcuts?: () => void;
  onNavigate: (destination: NavDestination) => void;
}

function getTransferLabel(state: TransferState, progress = 0): string {
  switch (state) {
    case "waiting":
      return "Idle";
    case "detected":
      return "Detecting…";
    case "transferring":
      return progress > 0 ? `Receiving ${progress}%` : "Receiving…";
    case "saving":
      return "Saving…";
    case "completed":
      return "Complete";
    case "failed":
      return "Failed";
    case "disconnected":
      return "Disconnected";
  }
}

function getWebcamLabel(status: WebcamStatus): string {
  switch (status) {
    case "running":
      return "ON AIR";
    case "starting":
      return "Starting…";
    case "preview_active":
      return "Preview";
    case "stopped":
      return "Stopped";
    default:
      return "Off";
  }
}

export function StatusBar({
  cameraStatus,
  telemetry,
  transferState,
  transferProgress = 0,
  webcamStatus,
  onOpenShortcuts,
  onNavigate,
}: StatusBarProps) {
  const { compactLabel, tone } = cameraStatus;

  return (
    <footer className="status-bar" aria-label="Global application status">
      <div className="status-bar-left">
        <button
          type="button"
          className="status-segment status-segment--btn"
          onClick={() => onNavigate("camera")}
          title={`Camera: ${cameraStatus.label}`}
        >
          <span className={`status-indicator status-indicator--${tone}`} />
          <span>{compactLabel}</span>
        </button>

        {cameraStatus.isPtpConnected &&
          telemetry?.batteryPercent !== null &&
          telemetry?.batteryPercent !== undefined && (
            <>
              <span className="status-sep" aria-hidden="true" />
              <span className="status-segment mono" title="Camera battery level">
                <BatteryIcon
                  size={13}
                  className={
                    telemetry.batteryPercent <= 20 ? "text-error" : "text-muted"
                  }
                />
                <strong
                  className={`status-val ${
                    telemetry.batteryPercent <= 20 ? "text-error" : ""
                  }`}
                >
                  {telemetry.batteryPercent}%
                </strong>
              </span>
            </>
          )}

        {cameraStatus.isPtpConnected &&
          (telemetry?.remainingShots !== null &&
          telemetry?.remainingShots !== undefined ? (
            <>
              <span className="status-sep" aria-hidden="true" />
              <span
                className="status-segment mono"
                title="Estimated remaining shots on camera SD card"
              >
                <SdCardIcon size={12} className="text-muted" />
                <strong className="status-val">
                  ~{telemetry.remainingShots.toLocaleString()} shots
                </strong>
              </span>
            </>
          ) : telemetry?.storageFreeBytes !== null &&
            telemetry?.storageFreeBytes !== undefined ? (
            <>
              <span className="status-sep" aria-hidden="true" />
              <span
                className="status-segment mono"
                title="Free space on camera SD card"
              >
                <SdCardIcon size={12} className="text-muted" />
                <strong className="status-val">
                  {(
                    telemetry.storageFreeBytes /
                    (1024 * 1024 * 1024)
                  ).toFixed(1)}{" "}
                  GB
                </strong>
              </span>
            </>
          ) : null)}
      </div>

      <div className="status-bar-right">
        <button
          type="button"
          className="status-segment status-segment--btn"
          onClick={() => onNavigate("studio")}
          title="Open Studio Darkroom (Alt+3)"
        >
          <span>Tether:</span>
          <strong
            className={`status-val mono ${
              transferState === "transferring" ||
              transferState === "detected" ||
              transferState === "saving"
                ? "text-accent"
                : transferState === "failed"
                  ? "text-error"
                  : transferState === "completed"
                    ? "text-success"
                    : ""
            }`}
          >
            {getTransferLabel(transferState, transferProgress)}
          </strong>
        </button>

        <span className="status-sep" aria-hidden="true" />

        <button
          type="button"
          className="status-segment status-segment--btn"
          onClick={() => onNavigate("webcam")}
          title="Open Webcam Broadcast Monitor (Alt+4)"
        >
          <span>Virtual Cam:</span>
          <strong
            className={`status-val mono ${
              webcamStatus === "running" ? "text-success" : ""
            }`}
          >
            {getWebcamLabel(webcamStatus)}
          </strong>
        </button>

        {onOpenShortcuts && (
          <>
            <span className="status-sep" aria-hidden="true" />
            <button
              type="button"
              className="status-segment status-segment--btn"
              onClick={onOpenShortcuts}
              title="View keyboard shortcuts (?)"
            >
              <KeyboardIcon size={12} />
              <span className="mono">?</span>
            </button>
          </>
        )}
      </div>
    </footer>
  );
}
