import { useState } from "react";
import type {
  CameraCompatibility,
  CameraDevice,
  CapabilitySupport,
  CoreSnapshot,
  LogRecord,
  NavDestination,
} from "../types/camera";
import {
  deriveCameraStatus,
  formatUserFacingError,
  getCleanDeviceDisplayName,
  getCompatibilityLabel,
  getDeviceDisambiguator,
} from "../services/cameraSelection";
import { ConnectionStatusBadge } from "../components/ConnectionStatusBadge";
import { CollapsibleSection, EmptyState } from "../components/WorkstationUI";
import {
  AlertCircleIcon,
  ArrowRightIcon,
  BatteryIcon,
  CameraIcon,
  CheckCircleIcon,
  CircleOffIcon,
  CopyIcon,
  RefreshIcon,
  SdCardIcon,
  TrashIcon,
  UsbIcon,
} from "../components/Icons";

interface CameraScreenProps {
  snapshot: CoreSnapshot;
  selectedDeviceId: string | null;
  isAmbiguous: boolean;
  hasIdentityAmbiguity: boolean;
  logs: LogRecord[];
  showTechnicalDetails: boolean;
  isBusy: boolean;
  onRefreshDevices: () => void;
  onSelectDevice: (deviceId: string, openStudio?: boolean) => void;
  onConnectDevice?: (deviceId?: string) => void;
  onDisconnectDevice?: () => void;
  onCancelOperation: () => void;
  onReadDeviceInfo: () => void;
  onRequestClearLogs: () => void;
  onNavigate: (destination: NavDestination) => void;
}

function formatLogTime(timestampMs: number): string {
  return new Date(timestampMs).toLocaleTimeString([], {
    hour12: false,
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

function getCompatibilityBadgeClass(compatibility: CameraCompatibility): string {
  switch (compatibility) {
    case "supported":
      return "conn-badge--success";
    case "unsupported":
      return "conn-badge--error";
    case "unknown":
      return "conn-badge--partial";
  }
}

function formatCapabilityLabel(name: string, support: CapabilitySupport): string {
  switch (support) {
    case "supported":
      return `${name}: Supported`;
    case "unsupported":
      return `${name}: Unsupported`;
    case "error":
      return `${name}: Error`;
    case "unknown":
      return `${name}: Not verified`;
  }
}

function getDeviceSubtitle(
  device: CameraDevice,
  isActiveConnected: boolean,
  isActiveConnecting: boolean,
  isSelected: boolean
): string {
  const parts: string[] = [];
  if (device.manufacturer) {
    parts.push(device.manufacturer);
  }
  parts.push("USB Transport");

  if (isActiveConnected) {
    parts.push("PTP Session Active");
  } else if (isActiveConnecting) {
    parts.push("Opening PTP Session…");
  } else if (device.compatibility === "supported") {
    parts.push(
      isSelected ? "Selected · Ready to connect" : "Available to select"
    );
  } else if (device.compatibility === "unsupported") {
    parts.push("Not supported by TetherDesk");
  } else {
    parts.push("Compatibility not verified");
  }

  return parts.join(" · ");
}

function getOverviewStatusLine(
  snapshot: CoreSnapshot,
  selectedDevice: CameraDevice | null,
  isAmbiguous: boolean
): string {
  const { connection, devices, activeOperation } = snapshot;
  if (activeOperation?.kind === "discover") {
    return "Scanning USB ports for imaging devices…";
  }
  if (connection.state === "connected" && connection.activeDevice) {
    return `${getCleanDeviceDisplayName(connection.activeDevice)} has an active PTP session and is ready for shooting in Studio.`;
  }
  if (connection.state === "connecting") {
    return "Establishing a verified PTP session over USB…";
  }
  if (connection.unexpectedDisconnect && devices.length === 0) {
    return "Your camera was unplugged. Reconnect it via USB and it will appear automatically.";
  }
  if (devices.length === 0) {
    return "Plug in a compatible camera via USB and power it on. Detection runs automatically.";
  }
  if (isAmbiguous && !selectedDevice) {
    return `${devices.length} imaging devices detected. Explicitly select which camera you want to tether.`;
  }
  if (devices.every((d) => d.compatibility === "unsupported")) {
    return "Detected imaging device is not supported by TetherDesk.";
  }
  if (devices.every((d) => d.compatibility === "unknown")) {
    return "Detected imaging device could not be positively identified.";
  }
  if (selectedDevice) {
    return `${getCleanDeviceDisplayName(selectedDevice)} is selected. Connect here or open Studio when ready to shoot.`;
  }
  return "Select a supported camera below to tether in Studio.";
}

type StepTone = "neutral" | "active" | "done" | "error";

export function CameraScreen({
  snapshot,
  selectedDeviceId,
  isAmbiguous,
  hasIdentityAmbiguity,
  logs,
  showTechnicalDetails,
  isBusy,
  onRefreshDevices,
  onSelectDevice,
  onConnectDevice,
  onDisconnectDevice,
  onCancelOperation,
  onReadDeviceInfo,
  onRequestClearLogs,
  onNavigate,
}: CameraScreenProps) {
  const [copied, setCopied] = useState(false);
  const [expandedDeviceIds, setExpandedDeviceIds] = useState<
    Record<string, boolean>
  >({});
  const [copiedProfileId, setCopiedProfileId] = useState<string | null>(null);

  function toggleDeviceDrawer(deviceId: string) {
    setExpandedDeviceIds((prev) => ({ ...prev, [deviceId]: !prev[deviceId] }));
  }

  async function handleCopyProfileRequest(device: CameraDevice) {
    const meta = device.transportDiagnostics?.metadata ?? {};
    const snippet = [
      "TetherDesk Camera Profile Request",
      `Model / Display Name: ${getCleanDeviceDisplayName(device)}`,
      `Manufacturer: ${device.manufacturer ?? "Unknown"}`,
      `Vendor ID (VID): ${meta.vendorId ?? "Unknown"}`,
      `Product ID (PID): ${meta.productId ?? "Unknown"}`,
      `Still Image (PTP 0x06) Interface: ${meta.hasStillImageInterface ?? "Unknown"}`,
      `Identification Status: ${device.identificationStatus}`,
      `Current Compatibility: ${device.compatibility}`,
    ].join("\n");
    try {
      await navigator.clipboard.writeText(snippet);
      setCopiedProfileId(device.id);
      window.setTimeout(() => {
        setCopiedProfileId((curr) => (curr === device.id ? null : curr));
      }, 1800);
    } catch {
      // Clipboard unavailable
    }
  }

  const {
    connection,
    devices,
    activeBackend,
    activeOperation,
    operationError,
    backendError,
  } = snapshot;
  const {
    state,
    activeDevice,
    session,
    deviceInfo,
    capabilities,
    telemetry,
    lastError,
  } = connection;

  const isConnected = state === "connected" && activeDevice !== null;
  const isDiscovering = activeOperation?.kind === "discover";
  const selectedDevice =
    activeDevice ??
    (selectedDeviceId
      ? devices.find((d) => d.id === selectedDeviceId) ?? null
      : null);

  const cameraStatus = deriveCameraStatus(snapshot, selectedDevice);
  const displayError = formatUserFacingError(
    lastError ?? backendError ?? operationError
  );

  const transportMeta =
    deviceInfo?.transportDiagnostics?.metadata ??
    activeDevice?.transportDiagnostics?.metadata ??
    null;

  // Compute 4-Stage Hardware Readiness Pipeline
  const candidateDevice =
    selectedDevice ?? (devices.length === 1 ? devices[0] : null);
  const usbStepTone: StepTone =
    devices.length > 0 ? "done" : isDiscovering ? "active" : "neutral";
  const profileStepTone: StepTone =
    devices.length === 0
      ? "neutral"
      : candidateDevice?.compatibility === "supported"
        ? "done"
        : candidateDevice?.compatibility === "unsupported"
          ? "error"
          : "active";
  const sessionStepTone: StepTone = isConnected
    ? "done"
    : state === "connecting"
      ? "active"
      : state === "error"
        ? "error"
        : "neutral";
  const tetherStepTone: StepTone =
    isConnected && capabilities.tetheredTransfer === "supported"
      ? "done"
      : isConnected && capabilities.tetheredTransfer === "unsupported"
        ? "error"
        : isConnected
          ? "active"
          : "neutral";

  const pipelineSteps: {
    index: string;
    title: string;
    sub: string;
    tone: StepTone;
  }[] = [
    {
      index: "01 · USB",
      title: "USB Detection",
      sub:
        devices.length > 0
          ? `${devices.length} imaging device${devices.length === 1 ? "" : "s"} found`
          : isDiscovering
            ? "Scanning USB bus…"
            : "Waiting for USB camera",
      tone: usbStepTone,
    },
    {
      index: "02 · Profile",
      title: "Model Verification",
      sub: candidateDevice
        ? `${getCompatibilityLabel(candidateDevice.compatibility)}`
        : isAmbiguous
          ? "Select target camera"
          : "Awaiting device",
      tone: profileStepTone,
    },
    {
      index: "03 · PTP",
      title: "Camera Session",
      sub: isConnected
        ? `Active (${session?.sessionId ?? "PTP"})`
        : state === "connecting"
          ? "Opening handshake…"
          : state === "error"
            ? "Handshake interrupted"
            : "Not connected",
      tone: sessionStepTone,
    },
    {
      index: "04 · Ready",
      title: "Tether Pipeline",
      sub:
        isConnected && capabilities.tetheredTransfer === "supported"
          ? "Ready to capture in Studio"
          : isConnected
            ? "Capabilities verified"
            : "Connect to verify",
      tone: tetherStepTone,
    },
  ];

  async function handleCopyDiagnostics() {
    const summary = {
      sequence: snapshot.sequence,
      activeBackend,
      connection,
      operationError,
      backendError,
      recentLogs: logs.slice(0, 20),
    };
    try {
      await navigator.clipboard.writeText(JSON.stringify(summary, null, 2));
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      // Clipboard unavailable
    }
  }

  return (
    <div className="screen">
      <header className="page-header page-header--compact">
        <div>
          <span className="page-eyebrow">Hardware &amp; USB Transport</span>
          <h1 className="page-title">Camera</h1>
          <p className="page-description">
            Inspect USB imaging devices, manage PTP sessions, and verify hardware capabilities.
          </p>
        </div>

        <div className="page-header-actions">
          {activeOperation?.cancellable && (
            <button
              type="button"
              className="btn btn--ghost-danger btn--sm"
              onClick={onCancelOperation}
            >
              <span>Cancel Operation</span>
            </button>
          )}
          <button
            type="button"
            className="btn btn--secondary btn--sm"
            onClick={onRefreshDevices}
            disabled={isBusy}
            title="Manually rescan USB ports"
          >
            <RefreshIcon
              size={14}
              className={isDiscovering ? "spin" : undefined}
            />
            <span>{isDiscovering ? "Scanning…" : "Rescan USB"}</span>
          </button>
          {isConnected && (
            <button
              type="button"
              className="btn btn--primary btn--sm"
              onClick={() => onNavigate("studio")}
            >
              <span>Open Studio</span>
              <ArrowRightIcon size={14} />
            </button>
          )}
        </div>
      </header>

      {/* 4-Stage Hardware Readiness Pipeline */}
      <section className="pipeline-stepper" aria-label="Connection readiness pipeline">
        {pipelineSteps.map((step) => (
          <div
            key={step.index}
            className={`pipeline-step ${
              step.tone !== "neutral" ? `pipeline-step--${step.tone}` : ""
            }`}
          >
            <div className="pipeline-step-head">
              <span className="pipeline-step-index">{step.index}</span>
              {step.tone === "done" && (
                <CheckCircleIcon size={13} className="text-success" />
              )}
              {step.tone === "active" && (
                <UsbIcon size={13} className="text-warning" />
              )}
              {step.tone === "error" && (
                <AlertCircleIcon size={13} className="text-error" />
              )}
            </div>
            <div className="pipeline-step-title">{step.title}</div>
            <div className="pipeline-step-sub">{step.sub}</div>
          </div>
        ))}
      </section>

      {/* Detected Imaging Devices */}
      <section className="surface-section" aria-label="Detected cameras">
        <div className="section-header">
          <div>
            <h2 className="section-title">Detected Imaging Devices</h2>
            <p className="section-subcopy">
              {getOverviewStatusLine(snapshot, selectedDevice, isAmbiguous)}
            </p>
          </div>
          <ConnectionStatusBadge status={cameraStatus} />
        </div>

        {/* User-Friendly Error Guidance */}
        {displayError && (
          <div className="error-guidance" role="alert">
            <div className="error-guidance-header">
              <AlertCircleIcon size={16} className="inline-alert-icon" />
              <strong>{displayError.title}</strong>
            </div>
            <dl className="error-guidance-list">
              <div>
                <dt>What happened</dt>
                <dd>{displayError.message}</dd>
              </div>
              {displayError.action && (
                <div>
                  <dt>What to do next</dt>
                  <dd>{displayError.action}</dd>
                </div>
              )}
            </dl>
          </div>
        )}

        {/* Multi-Camera & Identity Ambiguity Notice */}
        {(isAmbiguous || hasIdentityAmbiguity) && (
          <div className="friendly-notice" role="status">
            <AlertCircleIcon
              size={16}
              className="text-warning"
              style={{ flexShrink: 0, marginTop: 2 }}
            />
            <div>
              <p className="friendly-notice-title">
                {isAmbiguous
                  ? "Multiple imaging devices detected"
                  : "Camera identity is ambiguous"}
              </p>
              <p className="friendly-notice-desc">
                {isAmbiguous
                  ? "TetherDesk never guesses when more than one camera is attached. Select the supported camera you want to tether."
                  : ""}
                {hasIdentityAmbiguity
                  ? " Multiple devices share the same model without unique serial numbers, so TetherDesk treats them as distinct entries."
                  : ""}
              </p>
            </div>
          </div>
        )}

        {devices.length === 0 ? (
          <EmptyState
            icon={<CameraIcon size={22} className="text-muted" />}
            title={
              isDiscovering ? "Identifying USB camera…" : "No camera detected"
            }
            description="Connect a compatible DSLR or mirrorless camera with a USB data cable and switch it on. Detection runs automatically."
            actions={
              <button
                type="button"
                className="btn btn--secondary btn--sm"
                onClick={onRefreshDevices}
                disabled={isBusy}
              >
                <RefreshIcon size={14} />
                <span>Scan USB Ports</span>
              </button>
            }
          />
        ) : (
          <div className="device-list">
            {devices.map((device) => {
              const isActiveConnected =
                isConnected && activeDevice?.id === device.id;
              const isActiveConnecting =
                state === "connecting" && activeDevice?.id === device.id;
              const isSelected = selectedDeviceId === device.id;
              const isSupported = device.compatibility === "supported";
              const cleanName = getCleanDeviceDisplayName(device);
              const disambiguator = getDeviceDisambiguator(device, devices);
              const anotherDeviceConnected =
                isConnected && activeDevice?.id !== device.id;

              const isExpanded = Boolean(expandedDeviceIds[device.id]);
              const meta = device.transportDiagnostics?.metadata ?? {};

              return (
                <div
                  key={device.id}
                  className={`device-row-wrap ${
                    isActiveConnected || isSelected
                      ? "device-row-wrap--active"
                      : ""
                  }`}
                >
                  <div
                    className={`device-row ${
                      isActiveConnected
                        ? "device-row--active"
                        : isSelected && isSupported
                          ? "device-row--selected"
                          : ""
                    }`}
                  >
                    <div className="device-row-main">
                      <div className="device-row-icon">
                        <CameraIcon size={20} />
                      </div>
                      <div>
                        <div
                          className="device-row-title"
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 8,
                            flexWrap: "wrap",
                          }}
                        >
                          <span>{cleanName}</span>
                          <span
                            className={`conn-badge conn-badge--compact ${getCompatibilityBadgeClass(
                              device.compatibility
                            )}`}
                          >
                            {getCompatibilityLabel(device.compatibility)}
                          </span>
                          {isActiveConnected ? (
                            <span className="conn-badge conn-badge--compact conn-badge--success">
                              PTP Connected
                            </span>
                          ) : isActiveConnecting ? (
                            <span className="conn-badge conn-badge--compact conn-badge--busy">
                              Connecting…
                            </span>
                          ) : (
                            isSelected &&
                            isSupported && (
                              <span className="conn-badge conn-badge--compact conn-badge--partial">
                                Selected
                              </span>
                            )
                          )}
                        </div>
                        <div className="device-row-subtitle">
                          {getDeviceSubtitle(
                            device,
                            isActiveConnected,
                            isActiveConnecting,
                            isSelected
                          )}
                          {disambiguator ? ` · ${disambiguator}` : ""}
                        </div>
                        {isActiveConnected && (
                          <div
                            className="section-meta"
                            style={{ marginTop: 4 }}
                          >
                            Tethered Transfer:{" "}
                            <strong>
                              {capabilities.tetheredTransfer === "supported"
                                ? "Supported"
                                : capabilities.tetheredTransfer ===
                                    "unsupported"
                                  ? "Not supported"
                                  : "Not verified"}
                            </strong>{" "}
                            · Remote Shutter:{" "}
                            <strong>
                              {capabilities.remoteShutter === "supported"
                                ? "Supported"
                                : capabilities.remoteShutter ===
                                    "unsupported"
                                  ? "Physical shutter only"
                                  : "Not verified"}
                            </strong>{" "}
                            · USB Live View:{" "}
                            <strong>
                              {capabilities.liveView === "supported"
                                ? "Supported"
                                : capabilities.liveView === "unsupported"
                                  ? "Use HDMI capture"
                                  : "Not verified"}
                            </strong>
                          </div>
                        )}
                      </div>
                    </div>

                    <div className="device-row-actions">
                      {isActiveConnected ? (
                        <>
                          {onDisconnectDevice && (
                            <button
                              type="button"
                              className="btn btn--secondary btn--sm"
                              onClick={onDisconnectDevice}
                              disabled={isBusy}
                            >
                              <span>End Session</span>
                            </button>
                          )}
                          <button
                            type="button"
                            className="btn btn--primary btn--sm"
                            onClick={() => onNavigate("studio")}
                          >
                            <span>Open Studio</span>
                            <ArrowRightIcon size={14} />
                          </button>
                        </>
                      ) : isSupported ? (
                        anotherDeviceConnected ? (
                          <span className="section-meta">
                            End active session first to switch cameras
                          </span>
                        ) : isSelected ? (
                          <>
                            {onConnectDevice && (
                              <button
                                type="button"
                                className="btn btn--primary btn--sm"
                                onClick={() => onConnectDevice(device.id)}
                                disabled={isBusy}
                              >
                                <RefreshIcon
                                  size={13}
                                  className={isBusy ? "spin" : undefined}
                                />
                                <span>
                                  {isBusy ? "Connecting…" : "Connect Camera"}
                                </span>
                              </button>
                            )}
                            <button
                              type="button"
                              className="btn btn--secondary btn--sm"
                              onClick={() => onNavigate("studio")}
                              disabled={isBusy}
                            >
                              <span>Open Studio</span>
                              <ArrowRightIcon size={14} />
                            </button>
                          </>
                        ) : (
                          <>
                            <button
                              type="button"
                              className="btn btn--secondary btn--sm"
                              onClick={() => onSelectDevice(device.id, false)}
                              disabled={isBusy}
                            >
                              <span>Select</span>
                            </button>
                            <button
                              type="button"
                              className="btn btn--primary btn--sm"
                              onClick={() => onSelectDevice(device.id, true)}
                              disabled={isBusy}
                            >
                              <span>Use in Studio</span>
                              <ArrowRightIcon size={14} />
                            </button>
                          </>
                        )
                      ) : (
                        <button
                          type="button"
                          className="btn btn--secondary btn--xs"
                          aria-expanded={isExpanded}
                          onClick={() => toggleDeviceDrawer(device.id)}
                        >
                          <span>
                            {isExpanded ? "Hide Details" : "Device Details"}
                          </span>
                        </button>
                      )}
                    </div>
                  </div>

                  {!isSupported && isExpanded && (
                    <div className="device-drawer">
                      <dl className="device-drawer-grid">
                        <div>
                          <dt>Vendor ID / Product ID</dt>
                          <dd className="mono">
                            {meta.vendorId ?? "—"} : {meta.productId ?? "—"}
                          </dd>
                        </div>
                        <div>
                          <dt>Still Image (PTP) Interface</dt>
                          <dd className="mono">
                            {meta.hasStillImageInterface === "true"
                              ? "Detected (Class 0x06)"
                              : meta.hasStillImageInterface === "false"
                                ? "Not detected"
                                : "Unknown"}
                          </dd>
                        </div>
                        <div>
                          <dt>Identification</dt>
                          <dd>{device.identificationStatus}</dd>
                        </div>
                        <div>
                          <dt>Reason</dt>
                          <dd>
                            {device.compatibilityReason ??
                              "No verified compatibility profile yet."}
                          </dd>
                        </div>
                      </dl>
                      <div className="device-drawer-actions">
                        <button
                          type="button"
                          className="btn btn--secondary btn--xs"
                          onClick={() => void handleCopyProfileRequest(device)}
                        >
                          <CopyIcon size={12} />
                          <span>
                            {copiedProfileId === device.id
                              ? "Copied Profile Request!"
                              : "Copy Profile Request"}
                          </span>
                        </button>
                      </div>
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}

        {/* Live Hardware Telemetry Strip when PTP Session is Active */}
        {isConnected && (
          <div
            className="camera-telemetry-grid"
            aria-label="Active camera telemetry"
          >
            <div className="telemetry-cell">
              <span className="telemetry-label">Battery Power</span>
              <span
                className={`telemetry-value mono ${
                  telemetry?.batteryPercent !== null &&
                  telemetry?.batteryPercent !== undefined &&
                  telemetry.batteryPercent <= 20
                    ? "text-error"
                    : ""
                }`}
              >
                <BatteryIcon
                  size={13}
                  style={{ verticalAlign: "-2px", marginRight: 5 }}
                />
                {telemetry?.batteryPercent !== null &&
                telemetry?.batteryPercent !== undefined
                  ? `${telemetry.batteryPercent}%`
                  : "Not reported"}
              </span>
            </div>
            <div className="telemetry-cell">
              <span className="telemetry-label">Camera SD Card</span>
              <span className="telemetry-value mono">
                <SdCardIcon
                  size={13}
                  style={{ verticalAlign: "-2px", marginRight: 5 }}
                />
                {telemetry?.remainingShots !== null &&
                telemetry?.remainingShots !== undefined
                  ? `~${telemetry.remainingShots.toLocaleString()} shots`
                  : telemetry?.storageFreeBytes !== null &&
                      telemetry?.storageFreeBytes !== undefined
                    ? `${(
                        telemetry.storageFreeBytes /
                        (1024 * 1024 * 1024)
                      ).toFixed(1)} GB free`
                    : "Ready"}
              </span>
            </div>
            <div className="telemetry-cell">
              <span className="telemetry-label">Firmware</span>
              <span className="telemetry-value mono">
                {deviceInfo?.firmwareVersion ?? "Verified PTP"}
              </span>
            </div>
            <div className="telemetry-cell">
              <span className="telemetry-label">Serial Number</span>
              <span className="telemetry-value mono">
                {deviceInfo?.serialNumber ??
                  activeDevice?.serialNumber ??
                  "Not reported"}
              </span>
            </div>
          </div>
        )}
      </section>

      {/* Diagnostics & Technical Details (collapsed by default) */}
      <CollapsibleSection
        title="Advanced Protocol Diagnostics & Session Logs"
        hint="USB endpoint metadata, verified PTP capability flags, and session event trace"
      >
        <div className="diagnostics-toolbar">
          <span className="section-meta">
            Backend: <strong className="mono">{activeBackend.id}</strong> (
            {activeBackend.health}) · State:{" "}
            <strong className="mono">{state}</strong> · Seq:{" "}
            <strong className="mono">#{snapshot.sequence}</strong>
          </span>
          <div className="diagnostics-actions">
            {isConnected && (
              <button
                type="button"
                className="btn btn--secondary btn--xs"
                onClick={onReadDeviceInfo}
                disabled={isBusy}
              >
                <RefreshIcon size={12} className={isBusy ? "spin" : undefined} />
                <span>Refresh Info</span>
              </button>
            )}
            <button
              type="button"
              className="btn btn--secondary btn--xs"
              onClick={handleCopyDiagnostics}
            >
              <CopyIcon size={13} />
              <span>{copied ? "Copied" : "Copy Report"}</span>
            </button>
            <button
              type="button"
              className="btn btn--secondary btn--xs"
              onClick={onRequestClearLogs}
              disabled={logs.length === 0}
            >
              <TrashIcon size={13} />
              <span>Clear Logs</span>
            </button>
          </div>
        </div>

        <div className="diag-kv-grid mono">
          <div>
            <span className="diag-key">Session</span>
            <span className="diag-val">
              {session ? `${session.sessionId}` : "No active session"}
            </span>
          </div>
          <div>
            <span className="diag-key">Transport</span>
            <span className="diag-val">
              {activeDevice?.transportDiagnostics?.endpointSummary ?? "None"}
            </span>
          </div>
          <div>
            <span className="diag-key">Vendor / Product</span>
            <span className="diag-val">
              {transportMeta?.vendorId && transportMeta?.productId
                ? `${transportMeta.vendorId} / ${transportMeta.productId}`
                : "Not reported"}
            </span>
          </div>
          <div>
            <span className="diag-key">Firmware</span>
            <span className="diag-val">
              {deviceInfo?.firmwareVersion ?? "Not reported"}
            </span>
          </div>
          <div>
            <span className="diag-key">Serial Number</span>
            <span className="diag-val">
              {deviceInfo?.serialNumber ??
                activeDevice?.serialNumber ??
                "Not reported"}
            </span>
          </div>
          <div>
            <span className="diag-key">Verified By Device</span>
            <span className="diag-val">
              {deviceInfo
                ? deviceInfo.verifiedByDevice
                  ? "Yes"
                  : "No"
                : "Not queried"}
            </span>
          </div>
        </div>

        <div className="capability-pills">
          {(
            [
              ["PTP Session", capabilities.ptpSession],
              ["Device Info", capabilities.deviceInfo],
              ["Storage Enumeration", capabilities.storageEnumeration],
              ["Object Discovery", capabilities.objectDiscovery],
              ["Image Retrieval", capabilities.imageRetrieval],
              ["Physical Shutter Detection", capabilities.physicalShutterDetection],
              ["Tethered Transfer", capabilities.tetheredTransfer],
              ["USB Live View", capabilities.liveView],
              ["Remote Shutter", capabilities.remoteShutter],
            ] as [string, CapabilitySupport][]
          ).map(([label, support]) => (
            <span
              key={label}
              className={`cap-pill ${
                support === "supported"
                  ? "cap-pill--ok"
                  : support === "unsupported" || support === "error"
                    ? "cap-pill--unsupported"
                    : "cap-pill--muted"
              }`}
            >
              {support === "supported" && <CheckCircleIcon size={12} />}
              {(support === "unsupported" || support === "error") && (
                <CircleOffIcon size={12} />
              )}
              <span>{formatCapabilityLabel(label, support)}</span>
            </span>
          ))}
        </div>

        <div className="diag-log-box" role="log" aria-label="Diagnostic log">
          {logs.length === 0 ? (
            <div className="diag-log-empty">No diagnostic entries recorded.</div>
          ) : (
            logs.map((entry) => (
              <div key={entry.id} className="diag-log-row">
                <span className="diag-log-time mono">
                  {formatLogTime(entry.timestampMs)}
                </span>
                <span
                  className={`diag-log-level diag-log-level--${entry.level}`}
                >
                  {entry.category}
                </span>
                <div className="diag-log-msg">
                  <span>{entry.message}</span>
                  {showTechnicalDetails && entry.technicalDetail && (
                    <span className="diag-log-tech mono">
                      {entry.technicalDetail}
                    </span>
                  )}
                </div>
              </div>
            ))
          )}
        </div>
      </CollapsibleSection>
    </div>
  );
}
