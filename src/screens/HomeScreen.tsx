import type {
  ActivityEvent,
  CameraDevice,
  CapabilitySupport,
  CoreSnapshot,
  MediaItem,
  NavDestination,
  TransferState,
  WebcamStatus,
} from "../types/camera";
import {
  deriveCameraStatus,
  deriveHomeViewModel,
  filterMeaningfulActivities,
  isRawMediaFormat,
} from "../services/cameraSelection";
import { ConnectionStatusBadge } from "../components/ConnectionStatusBadge";
import {
  AlertCircleIcon,
  ApertureIcon,
  ArrowRightIcon,
  BatteryIcon,
  CameraIcon,
  CheckCircleIcon,
  CircleOffIcon,
  ExternalLinkIcon,
  FlagIcon,
  FolderIcon,
  ImageIcon,
  RefreshIcon,
  SdCardIcon,
  VideoIcon,
} from "../components/Icons";

interface HomeScreenProps {
  snapshot: CoreSnapshot;
  selectedDevice: CameraDevice | null;
  activities: ActivityEvent[];
  mediaItems: MediaItem[];
  mediaTotalCount?: number;
  captureDir?: string;
  sessionName?: string | null;
  isBusy?: boolean;
  transferState: TransferState;
  webcamStatus: WebcamStatus;
  onConnectCamera?: (deviceId?: string) => void;
  onOpenCaptureFolder?: () => void;
  onNavigate: (destination: NavDestination) => void;
}

function getCapabilityBadge(
  support: CapabilitySupport,
  isConnected: boolean
): { label: string; tone: "success" | "error" | "neutral" } {
  if (!isConnected) {
    return { label: "Not verified", tone: "neutral" };
  }
  switch (support) {
    case "supported":
      return { label: "Supported", tone: "success" };
    case "unsupported":
      return { label: "Not supported", tone: "error" };
    case "error":
      return { label: "Error", tone: "error" };
    case "unknown":
      return { label: "Not verified", tone: "neutral" };
  }
}

function getTransferSummary(state: TransferState): string {
  switch (state) {
    case "waiting":
      return "Ready / Idle";
    case "detected":
      return "Detecting…";
    case "transferring":
      return "Receiving…";
    case "saving":
      return "Saving…";
    case "completed":
      return "Completed";
    case "failed":
      return "Failed";
    case "disconnected":
      return "Disconnected";
  }
}

export function HomeScreen({
  snapshot,
  selectedDevice,
  activities,
  mediaItems,
  mediaTotalCount,
  captureDir,
  sessionName,
  isBusy = false,
  transferState,
  webcamStatus,
  onConnectCamera,
  onOpenCaptureFolder,
  onNavigate,
}: HomeScreenProps) {
  const effectivePhotoCount = Math.max(
    mediaTotalCount ?? mediaItems.length,
    mediaItems.length
  );
  const cameraStatus = deriveCameraStatus(snapshot, selectedDevice);
  const view = deriveHomeViewModel(
    snapshot,
    selectedDevice,
    webcamStatus,
    effectivePhotoCount
  );
  const meaningfulActivities = filterMeaningfulActivities(activities, 4);
  const recentPhotos = mediaItems.slice(0, 6);
  const pickedCount = mediaItems.filter((item) => item.flagged).length;
  const rawCount = mediaItems.filter((item) =>
    isRawMediaFormat(item.format)
  ).length;
  const telemetry = cameraStatus.isPtpConnected
    ? snapshot.connection.telemetry ?? null
    : null;

  const showInlineBadge =
    view.heading.toLowerCase() !== cameraStatus.label.toLowerCase();

  const heroClass =
    view.statusTone === "success"
      ? "connection-hero--connected"
      : view.statusTone === "error"
        ? "connection-hero--error"
        : "";

  const heroIconClass =
    view.statusTone === "success"
      ? "hero-icon--success"
      : view.statusTone === "error"
        ? "hero-icon--error"
        : view.statusTone === "partial" || view.statusTone === "busy"
          ? "hero-icon--partial"
          : "";

  const canQuickConnect =
    view.caseKind === "single_supported_ready" &&
    selectedDevice !== null &&
    selectedDevice.compatibility === "supported" &&
    Boolean(onConnectCamera);

  const showSetupGuide =
    view.caseKind === "no_camera" || view.caseKind === "disconnected";

  const { capabilities } = snapshot.connection;
  const activeCameraLabel = view.deviceName;
  const capabilityRows: {
    label: string;
    description: string;
    badge: { label: string; tone: "success" | "error" | "neutral" };
  }[] = [
    {
      label: "Tethered Photo Transfer",
      description:
        cameraStatus.isPtpConnected &&
        capabilities.tetheredTransfer === "supported"
          ? "Automatically transfers photos after you press your camera shutter."
          : cameraStatus.isPtpConnected &&
              capabilities.tetheredTransfer === "unsupported"
            ? "Not supported on this camera model."
            : "Transfers original NEF/RAW & JPEG files immediately on physical shutter release.",
      badge: getCapabilityBadge(
        capabilities.tetheredTransfer,
        cameraStatus.isPtpConnected
      ),
    },
    {
      label: "Remote Shutter Release",
      description:
        cameraStatus.isPtpConnected &&
        capabilities.remoteShutter === "supported"
          ? "Trigger the shutter directly from Studio (or Spacebar)."
          : cameraStatus.isPtpConnected &&
              capabilities.remoteShutter === "unsupported"
            ? "Not supported on this camera model. Use your camera's physical shutter."
            : "Verified once connected. Physical shutter capture is always prioritized.",
      badge: getCapabilityBadge(
        capabilities.remoteShutter,
        cameraStatus.isPtpConnected
      ),
    },
    {
      label: "HDMI / UVC & USB Live Video",
      description:
        cameraStatus.isPtpConnected && capabilities.liveView === "supported"
          ? "USB Live View and external HDMI capture cards are both supported."
          : "Pair with an external HDMI capture card for full-HD 1080p clean-feed video.",
      badge: getCapabilityBadge(
        capabilities.liveView,
        cameraStatus.isPtpConnected
      ),
    },
    {
      label: "Offline Media Archive",
      description:
        "Cull, star-rate, inspect RGB histograms, and export picks anytime offline.",
      badge: { label: "Always Ready", tone: "success" },
    },
  ];

  return (
    <div className="screen home-screen">
      <header className="page-header page-header--compact">
        <div>
          <span className="page-eyebrow">Studio Command Center</span>
          <h1 className="page-title">Overview</h1>
          <p className="page-description">
            Verify hardware readiness, review recent captures, and launch into your shooting or culling workspace.
          </p>
        </div>

        {onOpenCaptureFolder && captureDir && (
          <div className="page-header-actions">
            <button
              type="button"
              className="btn btn--secondary btn--sm"
              onClick={onOpenCaptureFolder}
              title={`Open ${captureDir} in Windows Explorer`}
            >
              <FolderIcon size={14} className="text-accent" />
              <span>
                {sessionName ? `Session /${sessionName}` : "Open Capture Folder"}
              </span>
              <ExternalLinkIcon size={12} className="text-muted" />
            </button>
          </div>
        )}
      </header>

      {/* Primary Camera Status & Session Overview */}
      <section
        className={`surface-section connection-hero ${heroClass}`}
        aria-label="Camera status"
      >
        <div className="hero-top">
          <div className="hero-identity">
            <div className={`hero-icon ${heroIconClass}`}>
              <CameraIcon size={24} />
            </div>
            <div>
              <div className="hero-heading-row">
                <h2 className="hero-heading">{view.heading}</h2>
                {showInlineBadge && (
                  <ConnectionStatusBadge status={cameraStatus} compact />
                )}
              </div>
              <p className="hero-subcopy">{view.message}</p>

              {(view.compatibilityLabel ||
                view.ptpStatusLabel ||
                telemetry?.batteryPercent !== null) && (
                <div className="hero-meta-pills">
                  {view.compatibilityLabel && (
                    <span className="hero-meta-pill">
                      Profile: <strong>{view.compatibilityLabel}</strong>
                    </span>
                  )}
                  {view.ptpStatusLabel && (
                    <span className="hero-meta-pill">
                      PTP Session: <strong>{view.ptpStatusLabel}</strong>
                    </span>
                  )}
                  {telemetry?.batteryPercent !== null &&
                    telemetry?.batteryPercent !== undefined && (
                      <span className="hero-meta-pill mono">
                        <BatteryIcon size={12} />
                        <strong>{telemetry.batteryPercent}%</strong>
                      </span>
                    )}
                  {telemetry?.remainingShots !== null &&
                    telemetry?.remainingShots !== undefined && (
                      <span className="hero-meta-pill mono">
                        <SdCardIcon size={12} />
                        <strong>
                          ~{telemetry.remainingShots.toLocaleString()} shots
                        </strong>
                      </span>
                    )}
                </div>
              )}
            </div>
          </div>

          <div className="hero-actions">
            {showSetupGuide && (
              <button
                type="button"
                className="btn btn--secondary"
                onClick={() => onNavigate("camera")}
              >
                <CameraIcon size={15} />
                <span>Check USB Devices</span>
              </button>
            )}

            {view.secondaryAction && (
              <button
                type="button"
                className="btn btn--secondary"
                onClick={() => onNavigate(view.secondaryAction!.destination)}
              >
                <span>{view.secondaryAction.label}</span>
              </button>
            )}

            {canQuickConnect && selectedDevice && onConnectCamera && (
              <button
                type="button"
                className="btn btn--secondary"
                disabled={isBusy}
                onClick={() => onConnectCamera(selectedDevice.id)}
              >
                <RefreshIcon size={14} className={isBusy ? "spin" : undefined} />
                <span>{isBusy ? "Connecting…" : "Connect Now"}</span>
              </button>
            )}

            {view.primaryAction && (
              <button
                type="button"
                className="btn btn--primary"
                onClick={() => onNavigate(view.primaryAction!.destination)}
              >
                <span>{view.primaryAction.label}</span>
                <ArrowRightIcon size={15} />
              </button>
            )}
          </div>
        </div>

        {/* Guided 3-Step Readiness Strip when no camera is connected */}
        {showSetupGuide && (
          <div className="setup-checklist" aria-label="Quick tethering setup">
            <div className="setup-step">
              <span className="setup-step-num">1</span>
              <span className="setup-step-text">
                <strong>Connect via USB</strong>
                Plug your DSLR directly into a USB port with a data cable.
              </span>
            </div>
            <div className="setup-step">
              <span className="setup-step-num">2</span>
              <span className="setup-step-text">
                <strong>Power On Camera</strong>
                Switch the camera on; TetherDesk identifies supported models automatically.
              </span>
            </div>
            <div className="setup-step">
              <span className="setup-step-num">3</span>
              <span className="setup-step-text">
                <strong>Connect &amp; Shoot</strong>
                Open Studio to start a PTP session or browse saved Media offline anytime.
              </span>
            </div>
          </div>
        )}

        {/* Compact Session Overview Strip */}
        <div className="telemetry-strip" aria-label="Session overview">
          <div className="telemetry-cell">
            <span className="telemetry-label">Total Disk Library</span>
            <span className="telemetry-value tabular">
              {effectivePhotoCount === 0
                ? "0 photos"
                : `${effectivePhotoCount.toLocaleString()} ${
                    effectivePhotoCount === 1 ? "photo" : "photos"
                  }${rawCount > 0 ? ` · ${rawCount} RAW` : ""}`}
            </span>
          </div>
          <div className="telemetry-cell">
            <span className="telemetry-label">Picked Selects</span>
            <span className="telemetry-value tabular">
              {pickedCount.toLocaleString()} flagged
            </span>
          </div>
          <div className="telemetry-cell">
            <span className="telemetry-label">Tether Pipeline</span>
            <span className="telemetry-value">
              {getTransferSummary(transferState)}
            </span>
          </div>
          <div className="telemetry-cell">
            <span className="telemetry-label">Video Broadcast</span>
            <span className="telemetry-value">{view.webcamCard.badgeLabel}</span>
          </div>
        </div>

        {view.error && view.error.action && (
          <div className="inline-alert inline-alert--error" role="alert">
            <AlertCircleIcon size={16} className="inline-alert-icon" />
            <div className="inline-alert-content">
              <p className="inline-alert-text">
                <strong>Next step:</strong> {view.error.action}
              </p>
            </div>
          </div>
        )}
      </section>

      {/* Workspace Shortcuts */}
      <section className="workflow-shortcuts" aria-label="Workspaces">
        <button
          type="button"
          className="shortcut-card"
          onClick={() => onNavigate("studio")}
        >
          <div className="shortcut-card-top">
            <div className="shortcut-icon">
              <ApertureIcon size={19} />
            </div>
            <span
              className={`conn-badge conn-badge--compact conn-badge--${view.studioCard.badgeTone}`}
            >
              {view.studioCard.badgeLabel}
            </span>
          </div>
          <div className="shortcut-copy">
            <div className="shortcut-title">Studio Darkroom</div>
            <p className="shortcut-desc">
              Live tethered capture, 2-up synchronized compare loupe, RGB histogram, and instant culling.
            </p>
          </div>
          <div className="shortcut-footer">
            <span>Enter Studio</span>
            <ArrowRightIcon size={15} className="shortcut-arrow" />
          </div>
        </button>

        <button
          type="button"
          className="shortcut-card"
          onClick={() => onNavigate("webcam")}
        >
          <div className="shortcut-card-top">
            <div className="shortcut-icon">
              <VideoIcon size={19} />
            </div>
            <span
              className={`conn-badge conn-badge--compact conn-badge--${view.webcamCard.badgeTone}`}
            >
              {view.webcamCard.badgeLabel}
            </span>
          </div>
          <div className="shortcut-copy">
            <div className="shortcut-title">Webcam Monitor</div>
            <p className="shortcut-desc">
              16:9 HDMI/UVC broadcast monitor, virtual camera output, and borderless clean-feed pop-out.
            </p>
          </div>
          <div className="shortcut-footer">
            <span>Open Monitor</span>
            <ArrowRightIcon size={15} className="shortcut-arrow" />
          </div>
        </button>

        <button
          type="button"
          className="shortcut-card"
          onClick={() => onNavigate("media")}
        >
          <div className="shortcut-card-top">
            <div className="shortcut-icon">
              <ImageIcon size={19} />
            </div>
            <span className="conn-badge conn-badge--compact conn-badge--neutral mono">
              {view.mediaCard.badgeLabel}
            </span>
          </div>
          <div className="shortcut-copy">
            <div className="shortcut-title">Media Library</div>
            <p className="shortcut-desc">
              Fast virtualized contact sheet, multi-select batch rating, EXIF inspector, and client delivery export.
            </p>
          </div>
          <div className="shortcut-footer">
            <span>Browse Archive</span>
            <ArrowRightIcon size={15} className="shortcut-arrow" />
          </div>
        </button>
      </section>

      {/* Two-Column Lower Content: Recent Contact Sheet + Capabilities & Quick Tips */}
      <div className="home-lower-grid">
        <section className="surface-section" aria-label="Recent photos">
          <div className="section-header">
            <div>
              <h2 className="section-title">Recent Captures</h2>
              <p className="section-subcopy">
                {recentPhotos.length > 0
                  ? "Latest frames in your active capture folder. Click any frame to inspect in Media."
                  : "Captured and saved photographs appear here automatically."}
              </p>
            </div>
            {recentPhotos.length > 0 && (
              <button
                type="button"
                className="btn btn--secondary btn--sm"
                onClick={() => onNavigate("media")}
              >
                <span>View all ({effectivePhotoCount.toLocaleString()})</span>
                <ArrowRightIcon size={14} />
              </button>
            )}
          </div>

          {recentPhotos.length === 0 ? (
            <div className="home-photos-empty">
              <div className="empty-box-icon" aria-hidden="true">
                <ImageIcon size={20} className="text-muted" />
              </div>
              <div>
                <div className="home-photo-name">No captures in this folder yet</div>
                <p className="empty-box-desc" style={{ marginTop: 4 }}>
                  Start shooting tethered in Studio or point Capture Save Folder in Preferences to an existing photo directory.
                </p>
              </div>
              <div className="home-photos-empty-actions">
                <button
                  type="button"
                  className="btn btn--primary btn--sm"
                  onClick={() => onNavigate("studio")}
                >
                  <span>Open Studio</span>
                  <ArrowRightIcon size={14} />
                </button>
                <button
                  type="button"
                  className="btn btn--secondary btn--sm"
                  onClick={() => onNavigate("settings")}
                >
                  <span>Choose Folder</span>
                </button>
              </div>
            </div>
          ) : (
            <div className="home-photos-grid">
              {recentPhotos.map((item) => (
                <button
                  key={item.id}
                  type="button"
                  className="home-photo-card"
                  onClick={() => onNavigate("media")}
                  title={`Inspect ${item.filename} in Media Library`}
                >
                  <div
                    className={`home-photo-thumb media-thumb--${item.tone}`}
                    aria-hidden="true"
                  >
                    {item.previewUrl && (
                      <img
                        src={item.previewUrl}
                        alt=""
                        className="filmstrip-thumb-img"
                        loading="lazy"
                        decoding="async"
                      />
                    )}
                    <span className="media-format-badge mono">
                      {item.format}
                    </span>
                    {item.flagged && (
                      <span className="media-flag-badge">
                        <FlagIcon size={9} />
                      </span>
                    )}
                  </div>
                  <div className="home-photo-meta">
                    <div className="home-photo-name-row">
                      <span className="home-photo-name mono">
                        {item.filename}
                      </span>
                      {item.rating > 0 && (
                        <span className="section-meta mono text-accent">
                          {"★".repeat(item.rating)}
                        </span>
                      )}
                    </div>
                    <span className="home-photo-sub mono">
                      {item.shutterSpeed} · {item.aperture} · {item.iso}
                    </span>
                  </div>
                </button>
              ))}
            </div>
          )}
        </section>

        <div className="home-side-stack">
          <section className="surface-section" aria-label="Workflow capabilities">
            <div className="section-header">
              <div>
                <h2 className="section-title">Hardware Capability Matrix</h2>
                <p className="section-subcopy">
                  {cameraStatus.isPtpConnected && activeCameraLabel
                    ? `Verified live against ${activeCameraLabel}.`
                    : "Capabilities are verified dynamically once a PTP session opens."}
                </p>
              </div>
            </div>

            <ul className="home-cap-list">
              {capabilityRows.map((row) => (
                <li key={row.label} className="home-cap-row">
                  <div className="home-cap-copy">
                    <span className="home-cap-name">{row.label}</span>
                    <span className="home-cap-desc">{row.description}</span>
                  </div>
                  <span
                    className={`conn-badge conn-badge--compact conn-badge--${row.badge.tone}`}
                  >
                    {row.badge.tone === "success" && (
                      <CheckCircleIcon size={11} />
                    )}
                    {row.badge.tone === "error" && <CircleOffIcon size={11} />}
                    <span>{row.badge.label}</span>
                  </span>
                </li>
              ))}
            </ul>

            <p className="home-cap-footnote">
              TetherDesk never fakes unsupported features — capabilities only unlock after hardware verification.
            </p>
          </section>

          <section className="surface-section" aria-label="Pro keyboard tips">
            <div className="section-header" style={{ marginBottom: 8 }}>
              <h2 className="section-title">Pro Studio Shortcuts</h2>
            </div>

            <ul className="home-tips-list">
              <li className="home-tip-item">
                <span className="home-tip-kbd">C / Z</span>
                <span>
                  Press <strong>C</strong> for 2-Up Compare Loupe or <strong>Z</strong> for 1:1 focus zoom in Studio.
                </span>
              </li>
              <li className="home-tip-item">
                <span className="home-tip-kbd">P / X</span>
                <span>
                  Use <strong>P</strong> (Pick), <strong>X</strong> (Reject), and <strong>1–5</strong> stars in both Studio and Media.
                </span>
              </li>
              <li className="home-tip-item">
                <span className="home-tip-kbd">?</span>
                <span>
                  Press <strong>?</strong> anywhere to view the full keyboard shortcut cheatsheet.
                </span>
              </li>
            </ul>
          </section>
        </div>
      </div>

      {meaningfulActivities.length > 0 && (
        <section className="surface-section" aria-label="Recent activity">
          <div className="section-header" style={{ marginBottom: 10 }}>
            <h2 className="section-title">Session Activity Log</h2>
            <span className="section-meta">Latest hardware &amp; transfer events</span>
          </div>

          <ul className="activity-list">
            {meaningfulActivities.map((item) => (
              <li key={item.id} className="activity-row">
                <span
                  className={`status-indicator status-indicator--${
                    item.level === "success"
                      ? "success"
                      : item.level === "error"
                        ? "error"
                        : item.level === "warning"
                          ? "partial"
                          : "neutral"
                  }`}
                />
                <div className="activity-body">
                  <span className="activity-title">{item.title}</span>
                  <span className="activity-detail">{item.detail}</span>
                </div>
                <span className="activity-time mono">{item.timestamp}</span>
              </li>
            ))}
          </ul>
        </section>
      )}
    </div>
  );
}
