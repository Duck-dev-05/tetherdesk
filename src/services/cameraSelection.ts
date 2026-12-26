import type {
  ActivityEvent,
  CameraCompatibility,
  CameraDevice,
  CameraError,
  CoreSnapshot,
  MediaFormat,
  MediaItem,
  NavDestination,
  SavedPhoto,
  TransferredPhoto,
  WebcamStatus,
} from "../types/camera";

export type StatusTone = "neutral" | "busy" | "partial" | "success" | "error";

interface UserFacingError {
  title: string;
  message: string;
  action: string | null;
  isDeviceBusy: boolean;
}

export interface CameraStatusSummary {
  label: string;
  compactLabel: string;
  tone: StatusTone;
  isUsbDetected: boolean;
  isPtpConnected: boolean;
}

type HomeCaseKind =
  | "single_supported_connected"
  | "single_supported_ready"
  | "multiple_cameras"
  | "unsupported"
  | "unknown"
  | "no_camera"
  | "disconnected"
  | "interrupted"
  | "connecting"
  | "identifying";

interface HomeAction {
  label: string;
  destination: NavDestination;
}

interface HomeViewModel {
  caseKind: HomeCaseKind;
  statusLabel: string;
  statusTone: StatusTone;
  deviceName: string | null;
  compatibilityLabel: string | null;
  ptpStatusLabel: string | null;
  heading: string;
  message: string;
  primaryAction: HomeAction | null;
  secondaryAction: HomeAction | null;
  error: UserFacingError | null;
  studioCard: {
    badgeLabel: string;
    badgeTone: StatusTone;
    description: string;
  };
  webcamCard: {
    badgeLabel: string;
    badgeTone: StatusTone;
    description: string;
  };
  mediaCard: {
    badgeLabel: string;
    description: string;
  };
}

export interface CameraInventorySummary {
  totalCount: number;
  supported: CameraDevice[];
  unsupported: CameraDevice[];
  unknown: CameraDevice[];
  /**
   * True ONLY when exactly one relevant camera device is present AND it is
   * positively classified as `supported`. Any additional supported,
   * unsupported, or unknown camera makes automatic selection ambiguous.
   */
  isUnambiguousSingleSupported: boolean;
  soleSupportedCandidate: CameraDevice | null;
  /** True when more than one relevant camera device is detected. */
  isAmbiguous: boolean;
  /**
   * True when two or more devices share the same VID/PID without serial numbers,
   * making physical identity indistinguishable if re-enumerated.
   */
  hasIdentityAmbiguity: boolean;
}

interface SelectionReconciliation {
  nextSelectedId: string | null;
  invalidated: boolean;
  autoSelectedSoleCandidate: boolean;
}

interface AutoStudioNavigationParams {
  /** IDs of devices that genuinely arrived in this event (`addedIds`). */
  addedIds: string[];
  /** Current authoritative device inventory after the update. */
  devices: CameraDevice[];
  /** Current active navigation page. */
  activeNav: NavDestination;
  /** True if the Preferences modal or another blocking modal is currently open. */
  settingsOpen: boolean;
  /** True if another camera operation is in flight. */
  isBusy: boolean;
  /** True if the user is actively managing devices on the Camera page. */
  isManagingDevices?: boolean;
  /** Device ID for which automatic Studio navigation was already triggered. */
  lastAutoNavigatedDeviceId: string | null;
  /** Device ID for which the user manually navigated away from Studio. */
  dismissedAutoStudioDeviceId: string | null;
}

export function canSelectCameraDevice(device: CameraDevice): boolean {
  return device.compatibility === "supported";
}

/**
 * Strip raw USB hex identifiers (e.g. `(0x1234:0x9999)`) from device display names
 * so normal UI surfaces remain readable for non-technical users.
 */
export function getCleanDeviceDisplayName(device: CameraDevice): string {
  const cleaned = device.displayName
    .replace(/\s*\(0x[0-9a-fA-F]{4}:0x[0-9a-fA-F]{4}\)\s*/g, "")
    .trim();
  return cleaned || "Unknown Imaging Device";
}

/**
 * Provide a user-friendly disambiguator when multiple detected devices share
 * the same model name, without exposing raw USB bus/port descriptors.
 */
export function getDeviceDisambiguator(
  device: CameraDevice,
  allDevices: CameraDevice[]
): string | null {
  const cleanName = getCleanDeviceDisplayName(device);
  const sameNameDevices = allDevices.filter(
    (d) => getCleanDeviceDisplayName(d) === cleanName
  );
  if (sameNameDevices.length <= 1) {
    return null;
  }
  if (device.serialNumber) {
    return `Serial ${device.serialNumber}`;
  }
  const index = sameNameDevices.findIndex((d) => d.id === device.id);
  return `Device ${index + 1} · Identity not verified`;
}

/**
 * Map compatibility enum to consistent user-facing wording across Home, Camera, and Studio.
 */
export function getCompatibilityLabel(
  compatibility: CameraCompatibility
): string {
  switch (compatibility) {
    case "supported":
      return "Supported";
    case "unsupported":
      return "Not supported";
    case "unknown":
      return "Compatibility unknown";
  }
}

/**
 * Translate technical backend/protocol errors into clear user-facing language.
 * Raw error codes and `technicalDetail` remain in diagnostic logs only.
 */
export function formatUserFacingError(
  error: CameraError | null
): UserFacingError | null {
  if (!error) return null;

  const code = error.code.toUpperCase();

  if (
    code === "PTP_E_DEVICE_BUSY" ||
    code === "DEVICE_BUSY" ||
    code === "PTP_INTERFACE_CHECK_FAILED"
  ) {
    return {
      title: "Camera is busy",
      message: "Camera is being used by another application.",
      action:
        "Close other photo or camera applications (such as Windows Photos or Nikon Transfer), then try again.",
      isDeviceBusy: true,
    };
  }

  if (
    code === "USB_DEVICE_DISCONNECTED" ||
    code === "DEVICE_DISCONNECTED"
  ) {
    return {
      title: "Camera disconnected",
      message: "Camera disconnected. Reconnect it to continue.",
      action: "Check the USB cable and switch the camera on.",
      isDeviceBusy: false,
    };
  }

  if (
    code === "PTP_SESSION_OPEN_TIMEOUT" ||
    code === "CONNECTION_TIMEOUT"
  ) {
    return {
      title: "Connection timed out",
      message:
        "Could not connect to the camera. Check the USB connection and try again.",
      action:
        "Make sure the camera is powered on and connected directly with a USB data cable.",
      isDeviceBusy: false,
    };
  }

  if (code === "PTP_INTERFACE_MISSING") {
    return {
      title: "Incompatible USB mode",
      message:
        "The camera was detected on USB, but it is not in a supported camera connection mode.",
      action:
        "Check your camera's USB setting and choose MTP/PTP mode, then reconnect it.",
      isDeviceBusy: false,
    };
  }

  if (code === "OPERATION_CANCELLED") {
    return {
      title: "Connection cancelled",
      message: "The connection attempt was cancelled.",
      action: "You can connect again whenever you are ready.",
      isDeviceBusy: false,
    };
  }

  if (code === "NO_CAMERA_DETECTED") {
    return {
      title: "No camera detected",
      message: "No camera is currently connected via USB.",
      action: "Connect a compatible camera with a USB cable and turn it on.",
      isDeviceBusy: false,
    };
  }

  if (code === "UNSUPPORTED_CAMERA") {
    return {
      title: "Camera not supported",
      message: "This camera is not supported by TetherDesk.",
      action: "Connect a supported camera to use tethered workflows.",
      isDeviceBusy: false,
    };
  }

  if (code === "UNKNOWN_CAMERA_DEVICE") {
    return {
      title: "Compatibility unknown",
      message: "TetherDesk could not verify whether this camera is supported.",
      action: "Open Camera to review available device details.",
      isDeviceBusy: false,
    };
  }

  if (code === "AMBIGUOUS_CAMERA_SELECTION") {
    return {
      title: "Select a camera",
      message: "Multiple cameras are connected. Choose one before connecting.",
      action: "Open Camera to select the camera you want to use.",
      isDeviceBusy: false,
    };
  }

  if (code === "BROWSER_PREVIEW_ONLY") {
    return {
      title: "Desktop app required",
      message:
        "USB camera access is only available in the TetherDesk desktop application.",
      action: "Launch TetherDesk as a desktop app to connect a camera.",
      isDeviceBusy: false,
    };
  }

  // Fallback: sanitize any accidental raw protocol codes from generic messages
  const looksTechnical = /^(PTP_|USB_|ERR_|E_[A-Z0-9_]+$)/.test(
    error.whatHappened.trim()
  );
  return {
    title: error.title || "Connection interrupted",
    message: looksTechnical
      ? "Something interrupted communication with the camera. Check the USB connection and try again."
      : error.whatHappened,
    action: error.recommendedAction || null,
    isDeviceBusy: false,
  };
}

/**
 * Derive authoritative, consistent user-facing camera status wording across
 * Home, Camera, Studio, AppHeader, Sidebar, and StatusBar.
 *
 * Strictly distinguishes USB detection, identification, compatibility, and
 * verified PTP connection.
 */
export function deriveCameraStatus(
  snapshot: CoreSnapshot,
  selectedDevice: CameraDevice | null
): CameraStatusSummary {
  const { connection, devices, activeOperation, backendError } = snapshot;
  const { state, activeDevice, lastError, unexpectedDisconnect } = connection;

  const isUsbDetected = devices.length > 0;
  const isPtpConnected = state === "connected" && activeDevice !== null;
  const isDiscovering = activeOperation?.kind === "discover";
  const inventory = evaluateCameraInventory(devices);
  const formattedError = formatUserFacingError(lastError ?? backendError);

  if (isPtpConnected) {
    return {
      label: "Connected",
      compactLabel: "Connected",
      tone: "success",
      isUsbDetected: true,
      isPtpConnected: true,
    };
  }

  if (state === "connecting") {
    return {
      label: "Connecting",
      compactLabel: "Connecting",
      tone: "busy",
      isUsbDetected,
      isPtpConnected: false,
    };
  }

  if (state === "disconnecting") {
    return {
      label: "Disconnecting",
      compactLabel: "Disconnecting",
      tone: "busy",
      isUsbDetected,
      isPtpConnected: false,
    };
  }

  if (state === "reconnecting") {
    return {
      label: "Connection interrupted",
      compactLabel: "Interrupted",
      tone: "partial",
      isUsbDetected,
      isPtpConnected: false,
    };
  }

  if (state === "error" || backendError) {
    if (formattedError?.isDeviceBusy) {
      return {
        label: "Camera is being used by another application",
        compactLabel: "Camera busy",
        tone: "error",
        isUsbDetected,
        isPtpConnected: false,
      };
    }
    return {
      label: "Connection interrupted",
      compactLabel: "Interrupted",
      tone: "error",
      isUsbDetected,
      isPtpConnected: false,
    };
  }

  if (isDiscovering && !isUsbDetected) {
    return {
      label: "Identifying camera",
      compactLabel: "Identifying",
      tone: "busy",
      isUsbDetected: false,
      isPtpConnected: false,
    };
  }

  if (!isUsbDetected) {
    if (unexpectedDisconnect) {
      return {
        label: "Camera disconnected",
        compactLabel: "Disconnected",
        tone: "partial",
        isUsbDetected: false,
        isPtpConnected: false,
      };
    }
    return {
      label: "No camera detected",
      compactLabel: "No camera",
      tone: "neutral",
      isUsbDetected: false,
      isPtpConnected: false,
    };
  }

  // USB device(s) detected, PTP is NOT connected.
  const targetDevice =
    selectedDevice ?? (devices.length === 1 ? devices[0] : null);

  if (inventory.isAmbiguous && !selectedDevice) {
    return {
      label: "Select a camera",
      compactLabel: `${devices.length} cameras`,
      tone: "partial",
      isUsbDetected: true,
      isPtpConnected: false,
    };
  }

  if (targetDevice) {
    if (targetDevice.compatibility === "supported") {
      return {
        label: "Ready to connect",
        compactLabel: "Ready to connect",
        tone: "partial",
        isUsbDetected: true,
        isPtpConnected: false,
      };
    }
    if (targetDevice.compatibility === "unsupported") {
      return {
        label: "Not supported",
        compactLabel: "Not supported",
        tone: "error",
        isUsbDetected: true,
        isPtpConnected: false,
      };
    }
    return {
      label: "Compatibility unknown",
      compactLabel: "Unknown",
      tone: "partial",
      isUsbDetected: true,
      isPtpConnected: false,
    };
  }

  return {
    label: "Identifying camera",
    compactLabel: "Identifying",
    tone: "busy",
    isUsbDetected: true,
    isPtpConnected: false,
  };
}

/**
 * Derive the complete, deterministic Home page view model from authoritative
 * Camera Core state and explicit user selection.
 */
export function deriveHomeViewModel(
  snapshot: CoreSnapshot,
  selectedDevice: CameraDevice | null,
  webcamStatus: WebcamStatus,
  mediaCount: number
): HomeViewModel {
  const { connection, devices, activeOperation, backendError } = snapshot;
  const { state, activeDevice, deviceInfo, capabilities, lastError, unexpectedDisconnect } =
    connection;

  const inventory = evaluateCameraInventory(devices);
  const status = deriveCameraStatus(snapshot, selectedDevice);
  const displayError = formatUserFacingError(lastError ?? backendError);
  const isDiscovering = activeOperation?.kind === "discover";

  const effectiveDevice =
    activeDevice ??
    selectedDevice ??
    (devices.length === 1 ? devices[0] : null);
  const cleanDeviceName =
    deviceInfo?.model ??
    (effectiveDevice ? getCleanDeviceDisplayName(effectiveDevice) : null);

  // Workspace card summaries (honest capability-driven wording)
  const canTether =
    status.isPtpConnected && capabilities.tetheredTransfer === "supported";
  const hasUsableSupportedCamera =
    status.isPtpConnected ||
    (effectiveDevice !== null && effectiveDevice.compatibility === "supported");

  const studioCard: HomeViewModel["studioCard"] = {
    badgeLabel: canTether
      ? "Connected"
      : status.isPtpConnected
        ? "Connected"
        : hasUsableSupportedCamera
          ? "Ready to connect"
          : "Standby",
    badgeTone: status.isPtpConnected
      ? "success"
      : hasUsableSupportedCamera
        ? "partial"
        : "neutral",
    description: "Capture and review photos from your camera.",
  };

  const usbLiveViewAvailable =
    status.isPtpConnected && capabilities.liveView === "supported";
  const webcamCard: HomeViewModel["webcamCard"] = {
    badgeLabel:
      webcamStatus === "running"
        ? "Live"
        : webcamStatus === "preview_active"
          ? "Preview"
          : usbLiveViewAvailable
            ? "Source available"
            : "No video source",
    badgeTone:
      webcamStatus === "running"
        ? "success"
        : webcamStatus === "preview_active" || usbLiveViewAvailable
          ? "partial"
          : "neutral",
    description: "Use an available video source with supported applications.",
  };

  const mediaCard: HomeViewModel["mediaCard"] = {
    badgeLabel:
      mediaCount === 0
        ? "Available offline"
        : `${mediaCount} ${mediaCount === 1 ? "photo" : "photos"}`,
    description:
      "Browse saved local photos anytime, even without a camera connected.",
  };

  // Case: Active verified PTP connection
  if (status.isPtpConnected && effectiveDevice) {
    return {
      caseKind: "single_supported_connected",
      statusLabel: "Connected",
      statusTone: "success",
      deviceName: cleanDeviceName,
      compatibilityLabel: getCompatibilityLabel(effectiveDevice.compatibility),
      ptpStatusLabel: "Connected",
      heading: cleanDeviceName ?? "Camera connected",
      message:
        "Camera session is active. Open Studio to capture and review photos.",
      primaryAction: { label: "Open Studio", destination: "studio" },
      secondaryAction: { label: "Manage Camera", destination: "camera" },
      error: null,
      studioCard,
      webcamCard,
      mediaCard,
    };
  }

  // Case: Connection attempt in progress
  if (state === "connecting") {
    return {
      caseKind: "connecting",
      statusLabel: "Connecting",
      statusTone: "busy",
      deviceName: cleanDeviceName,
      compatibilityLabel: effectiveDevice
        ? getCompatibilityLabel(effectiveDevice.compatibility)
        : null,
      ptpStatusLabel: "Connecting",
      heading: cleanDeviceName
        ? `Connecting to ${cleanDeviceName}`
        : "Connecting to camera",
      message: "Establishing a camera session over USB.",
      primaryAction: { label: "Open Studio", destination: "studio" },
      secondaryAction: null,
      error: null,
      studioCard,
      webcamCard,
      mediaCard,
    };
  }

  // Case G: Connection interrupted / error
  if (state === "error" || state === "reconnecting" || backendError) {
    const canRecoverInStudio =
      effectiveDevice !== null && effectiveDevice.compatibility === "supported";
    return {
      caseKind: "interrupted",
      statusLabel: status.label,
      statusTone: status.tone,
      deviceName: cleanDeviceName,
      compatibilityLabel: effectiveDevice
        ? getCompatibilityLabel(effectiveDevice.compatibility)
        : null,
      ptpStatusLabel: "Not connected",
      heading: displayError?.title ?? "Connection interrupted",
      message:
        displayError?.message ??
        "Communication with the camera was interrupted. Check the USB connection and try again.",
      primaryAction: canRecoverInStudio
        ? { label: "Open Studio", destination: "studio" }
        : { label: "Open Camera", destination: "camera" },
      secondaryAction: canRecoverInStudio
        ? { label: "Open Camera", destination: "camera" }
        : null,
      error: displayError,
      studioCard,
      webcamCard,
      mediaCard,
    };
  }

  // Case: Identifying during active discovery with no devices yet
  if (isDiscovering && devices.length === 0) {
    return {
      caseKind: "identifying",
      statusLabel: "Identifying camera",
      statusTone: "busy",
      deviceName: null,
      compatibilityLabel: null,
      ptpStatusLabel: null,
      heading: "Identifying camera",
      message: "Checking connected USB imaging devices automatically.",
      primaryAction: null,
      secondaryAction: null,
      error: null,
      studioCard,
      webcamCard,
      mediaCard,
    };
  }

  // Case B: Multiple relevant imaging devices detected (without an explicit selection)
  if (inventory.isAmbiguous && !selectedDevice) {
    return {
      caseKind: "multiple_cameras",
      statusLabel: "Select a camera",
      statusTone: "partial",
      deviceName: `${devices.length} imaging devices detected`,
      compatibilityLabel: null,
      ptpStatusLabel: "Not connected",
      heading: "Multiple cameras detected",
      message:
        "More than one imaging device is connected. Choose which camera you want to use.",
      primaryAction: { label: "Select Camera", destination: "camera" },
      secondaryAction: null,
      error: null,
      studioCard,
      webcamCard,
      mediaCard,
    };
  }

  // Case A: Supported camera ready to connect (sole supported OR explicitly selected)
  if (effectiveDevice && effectiveDevice.compatibility === "supported") {
    return {
      caseKind: "single_supported_ready",
      statusLabel: "Ready to connect",
      statusTone: "partial",
      deviceName: cleanDeviceName,
      compatibilityLabel: "Supported",
      ptpStatusLabel: "Not connected",
      heading: cleanDeviceName ?? "Supported camera detected",
      message:
        "Detected over USB and supported. Open Studio and connect when you are ready to shoot.",
      primaryAction: { label: "Open Studio", destination: "studio" },
      secondaryAction: inventory.isAmbiguous
        ? { label: "Switch Camera", destination: "camera" }
        : { label: "View Camera", destination: "camera" },
      error: null,
      studioCard,
      webcamCard,
      mediaCard,
    };
  }

  // Case C: Unsupported camera
  if (effectiveDevice && effectiveDevice.compatibility === "unsupported") {
    return {
      caseKind: "unsupported",
      statusLabel: "Not supported",
      statusTone: "error",
      deviceName: cleanDeviceName,
      compatibilityLabel: "Not supported",
      ptpStatusLabel: null,
      heading: cleanDeviceName ?? "Unsupported camera detected",
      message:
        "This camera was detected over USB, but it is not supported by TetherDesk.",
      primaryAction: { label: "View Camera Details", destination: "camera" },
      secondaryAction: null,
      error: null,
      studioCard,
      webcamCard,
      mediaCard,
    };
  }

  // Case D: Unknown camera
  if (effectiveDevice && effectiveDevice.compatibility === "unknown") {
    return {
      caseKind: "unknown",
      statusLabel: "Compatibility unknown",
      statusTone: "partial",
      deviceName: cleanDeviceName,
      compatibilityLabel: "Compatibility unknown",
      ptpStatusLabel: null,
      heading: cleanDeviceName ?? "Imaging device detected",
      message:
        "An imaging device was detected on USB, but TetherDesk has not verified its compatibility.",
      primaryAction: { label: "View Camera Details", destination: "camera" },
      secondaryAction: null,
      error: null,
      studioCard,
      webcamCard,
      mediaCard,
    };
  }

  // Case F: Camera disconnected unexpectedly
  if (unexpectedDisconnect) {
    return {
      caseKind: "disconnected",
      statusLabel: "Camera disconnected",
      statusTone: "partial",
      deviceName: null,
      compatibilityLabel: null,
      ptpStatusLabel: null,
      heading: "Camera disconnected",
      message:
        "Your camera was unplugged. Reconnect a compatible camera via USB and TetherDesk will detect it automatically.",
      primaryAction: null,
      secondaryAction: null,
      error: null,
      studioCard,
      webcamCard,
      mediaCard,
    };
  }

  // Case E: No camera detected
  return {
    caseKind: "no_camera",
    statusLabel: "No camera detected",
    statusTone: "neutral",
    deviceName: null,
    compatibilityLabel: null,
    ptpStatusLabel: null,
    heading: "No camera detected",
    message:
      "Connect a compatible camera via USB and switch it on. Detection happens automatically.",
    primaryAction: null,
    secondaryAction: null,
    error: null,
    studioCard,
    webcamCard,
    mediaCard,
  };
}

/**
 * Keep Home recent activity concise and meaningful: remove consecutive
 * duplicate entries and cap visible history.
 */
export function filterMeaningfulActivities(
  activities: ActivityEvent[],
  maxItems = 3
): ActivityEvent[] {
  const result: ActivityEvent[] = [];
  for (const item of activities) {
    const prev = result[result.length - 1];
    if (prev && prev.title === item.title && prev.detail === item.detail) {
      continue;
    }
    result.push(item);
    if (result.length >= maxItems) {
      break;
    }
  }
  return result;
}

function getVidPidKey(device: CameraDevice): string | null {
  const meta = device.transportDiagnostics?.metadata;
  if (!meta) return null;
  const vid = meta.vendorId;
  const pid = meta.productId;
  if (!vid || !pid) return null;
  return `${vid}:${pid}`;
}

/**
 * Evaluate the current relevant camera inventory.
 * Discovery ordering is never used to infer preference.
 */
export function evaluateCameraInventory(
  devices: CameraDevice[]
): CameraInventorySummary {
  const supported: CameraDevice[] = [];
  const unsupported: CameraDevice[] = [];
  const unknown: CameraDevice[] = [];

  const noSerialVidPidCounts = new Map<string, number>();

  for (const device of devices) {
    if (device.compatibility === "supported") {
      supported.push(device);
    } else if (device.compatibility === "unsupported") {
      unsupported.push(device);
    } else {
      unknown.push(device);
    }

    if (!device.serialNumber) {
      const key = getVidPidKey(device);
      if (key) {
        noSerialVidPidCounts.set(key, (noSerialVidPidCounts.get(key) ?? 0) + 1);
      }
    }
  }

  let hasIdentityAmbiguity = false;
  for (const count of noSerialVidPidCounts.values()) {
    if (count > 1) {
      hasIdentityAmbiguity = true;
      break;
    }
  }

  const isUnambiguousSingleSupported =
    devices.length === 1 && supported.length === 1;

  return {
    totalCount: devices.length,
    supported,
    unsupported,
    unknown,
    isUnambiguousSingleSupported,
    soleSupportedCandidate: isUnambiguousSingleSupported ? supported[0] : null,
    isAmbiguous: devices.length > 1,
    hasIdentityAmbiguity,
  };
}

/**
 * Reconcile explicit camera selection against an updated device inventory.
 *
 * Rules:
 * 1. If the user had a valid selection and that exact device ID is still present
 *    and supported, preserve it (even if additional cameras are plugged in).
 * 2. If the selected device disappears or becomes non-supported, invalidate it
 *    and NEVER silently switch to another camera.
 * 3. If nothing was selected and there is an unambiguous single supported camera,
 *    set it as the sole candidate. Otherwise keep selection `null`.
 */
export function reconcileCameraSelection(
  prevSelectedId: string | null,
  nextDevices: CameraDevice[]
): SelectionReconciliation {
  const inventory = evaluateCameraInventory(nextDevices);

  if (prevSelectedId !== null) {
    const stillPresent = nextDevices.find(
      (d) => d.id === prevSelectedId && canSelectCameraDevice(d)
    );
    if (stillPresent) {
      return {
        nextSelectedId: prevSelectedId,
        invalidated: false,
        autoSelectedSoleCandidate: false,
      };
    }
    // Selected camera disappeared: invalidate and NEVER silently switch to another camera.
    return {
      nextSelectedId: null,
      invalidated: true,
      autoSelectedSoleCandidate: false,
    };
  }

  if (inventory.isUnambiguousSingleSupported && inventory.soleSupportedCandidate) {
    return {
      nextSelectedId: inventory.soleSupportedCandidate.id,
      invalidated: false,
      autoSelectedSoleCandidate: true,
    };
  }

  return {
    nextSelectedId: null,
    invalidated: false,
    autoSelectedSoleCandidate: false,
  };
}

/**
 * Decide whether a genuine USB device arrival should automatically navigate
 * the user to Studio.
 *
 * Returns the candidate device ID when automatic navigation is permitted,
 * or `null` when navigation must NOT occur.
 */
export function shouldAutoNavigateToStudio(
  params: AutoStudioNavigationParams
): string | null {
  const {
    addedIds,
    devices,
    activeNav,
    settingsOpen,
    isBusy,
    isManagingDevices = false,
    lastAutoNavigatedDeviceId,
    dismissedAutoStudioDeviceId,
  } = params;

  // Must be triggered by a genuine arrival transition, never by duplicate events or snapshot refresh.
  if (addedIds.length === 0) {
    return null;
  }

  // Respect active user workflows and open modals.
  if (settingsOpen || isBusy) {
    return null;
  }

  // Only auto-navigate from Home or Camera. Never interrupt Webcam or Media,
  // and no redundant navigation if Studio is already active.
  if (activeNav !== "home" && activeNav !== "camera") {
    return null;
  }

  // Do not yank the user away if they are actively managing devices on Camera.
  if (activeNav === "camera" && isManagingDevices) {
    return null;
  }

  const inventory = evaluateCameraInventory(devices);
  if (!inventory.isUnambiguousSingleSupported || !inventory.soleSupportedCandidate) {
    return null;
  }

  const candidateId = inventory.soleSupportedCandidate.id;

  // The sole supported candidate must actually be the newly arrived device.
  if (!addedIds.includes(candidateId)) {
    return null;
  }

  // Deduplication: do not trigger again for the same already-handled arrival.
  if (lastAutoNavigatedDeviceId === candidateId) {
    return null;
  }

  // Respect explicit user dismissal (e.g., user manually navigated away from Studio).
  if (dismissedAutoStudioDeviceId === candidateId) {
    return null;
  }

  return candidateId;
}

/**
 * Resolve the currently selected camera device object for display in Studio/Home.
 * Prefers the active connected device if present; otherwise uses `selectedDeviceId`.
 */
export function resolveSelectedDevice(
  selectedDeviceId: string | null,
  devices: CameraDevice[],
  activeDevice: CameraDevice | null
): CameraDevice | null {
  if (activeDevice) {
    return activeDevice;
  }
  if (!selectedDeviceId) {
    return null;
  }
  return devices.find((d) => d.id === selectedDeviceId) ?? null;
}

function formatBytesLabel(bytes: number): string {
  if (bytes >= 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }
  if (bytes >= 1024) {
    return `${Math.round(bytes / 1024)} KB`;
  }
  return `${bytes} B`;
}

export function isRawMediaFormat(format: MediaFormat): boolean {
  return format !== "JPEG";
}

function resolveMediaFormat(rawFormat: string, filename: string): MediaFormat {
  const fmt = rawFormat.toUpperCase();
  const up = filename.toUpperCase();
  if (fmt === "NEF" || up.endsWith(".NEF")) return "NEF";
  if (fmt === "CR2" || up.endsWith(".CR2")) return "CR2";
  if (fmt === "CR3" || up.endsWith(".CR3")) return "CR3";
  if (fmt === "ARW" || up.endsWith(".ARW")) return "ARW";
  if (fmt === "DNG" || up.endsWith(".DNG")) return "DNG";
  if (fmt === "RAF" || up.endsWith(".RAF")) return "RAF";
  if (fmt === "TIFF" || up.endsWith(".TIF") || up.endsWith(".TIFF")) return "TIFF";
  return "JPEG";
}

/**
 * Convert a verified backend `TransferredPhoto` into a `MediaItem` without
 * inventing unverified exposure or lens metadata.
 */
export function transferredPhotoToMediaItem(
  photo: TransferredPhoto,
  resolvePreviewUrl?: (
    previewPath?: string | null,
    previewDataUrl?: string | null
  ) => string | null
): MediaItem {
  const capturedParts = photo.capturedAt ? photo.capturedAt.split(" ") : [];
  const capturedDate =
    capturedParts.length >= 2
      ? capturedParts[0]
      : new Date().toISOString().slice(0, 10);
  const capturedAt =
    capturedParts.length >= 2
      ? capturedParts[1]
      : photo.capturedAt ||
        new Date().toLocaleTimeString([], {
          hour12: false,
          hour: "2-digit",
          minute: "2-digit",
          second: "2-digit",
        });

  const format = resolveMediaFormat(photo.format, photo.filename);

  const dimensions =
    photo.width && photo.height
      ? `${photo.width} × ${photo.height}`
      : "Not reported";

  return {
    id: photo.id,
    filename: photo.filename,
    format,
    capturedAt,
    capturedDate,
    folder: photo.folder?.trim() || "Session Captures",
    cameraModel: photo.cameraModel ?? "Connected Camera",
    lens: photo.lensModel ?? "Not reported",
    shutterSpeed: photo.shutterSpeed ?? "—",
    aperture: photo.aperture ?? "—",
    iso: photo.iso ?? "—",
    focalLength: photo.focalLength ?? "Not reported",
    dimensions,
    fileSize: formatBytesLabel(photo.fileSizeBytes),
    orientation: photo.orientation ?? null,
    rating: 0,
    flagged: false,
    rejected: false,
    tone: "neutral",
    isSimulated: photo.isSimulated,
    filePath: photo.filePath,
    previewUrl: resolvePreviewUrl
      ? resolvePreviewUrl(photo.previewPath, photo.previewDataUrl)
      : photo.previewDataUrl,
    storageId: photo.storageId,
    objectHandle: photo.objectHandle,
  };
}

/**
 * Convert a locally persisted `SavedPhoto` scanned from disk into a `MediaItem`.
 */
export function savedPhotoToMediaItem(
  photo: SavedPhoto,
  resolvePreviewUrl?: (
    previewPath?: string | null,
    previewDataUrl?: string | null
  ) => string | null
): MediaItem {
  const capturedParts = photo.capturedAt ? photo.capturedAt.split(" ") : [];
  const capturedDate =
    capturedParts.length >= 2
      ? capturedParts[0]
      : new Date(photo.modifiedMs || Date.now()).toISOString().slice(0, 10);
  const capturedAt =
    capturedParts.length >= 2
      ? capturedParts[1]
      : photo.capturedAt ||
        new Date(photo.modifiedMs || Date.now()).toLocaleTimeString([], {
          hour12: false,
          hour: "2-digit",
          minute: "2-digit",
          second: "2-digit",
        });

  const format = resolveMediaFormat(photo.format, photo.filename);

  const dimensions =
    photo.width && photo.height
      ? `${photo.width} × ${photo.height}`
      : "Not reported";

  return {
    id: photo.id,
    filename: photo.filename,
    format,
    capturedAt,
    capturedDate,
    folder: photo.folder || "Session Captures",
    cameraModel: photo.cameraModel ?? "Camera",
    lens: photo.lensModel ?? "Not reported",
    shutterSpeed: photo.shutterSpeed ?? "—",
    aperture: photo.aperture ?? "—",
    iso: photo.iso ?? "—",
    focalLength: photo.focalLength ?? "Not reported",
    dimensions,
    fileSize: formatBytesLabel(photo.fileSizeBytes),
    orientation: photo.orientation ?? null,
    rating: photo.rating,
    flagged: photo.flagged,
    rejected: Boolean(photo.rejected),
    tone: "neutral",
    isSimulated: false,
    filePath: photo.filePath,
    previewUrl: resolvePreviewUrl
      ? resolvePreviewUrl(photo.previewPath, photo.previewDataUrl)
      : photo.previewDataUrl,
  };
}

/**
 * Prepend a transferred photo to the session media list while strictly
 * preventing duplicate entries by ID, file path, or `(storageId, objectHandle)`.
 */
export function appendTransferredMediaItem(
  existing: MediaItem[],
  incoming: MediaItem
): { items: MediaItem[]; added: boolean } {
  const isDup = existing.some(
    (item) =>
      item.id === incoming.id ||
      (incoming.filePath !== undefined &&
        item.filePath !== undefined &&
        item.filePath.toLowerCase() === incoming.filePath.toLowerCase()) ||
      (incoming.storageId !== undefined &&
        incoming.objectHandle !== undefined &&
        item.storageId === incoming.storageId &&
        item.objectHandle === incoming.objectHandle)
  );
  if (isDup) {
    return { items: existing, added: false };
  }
  return { items: [incoming, ...existing], added: true };
}

export interface StudioFilmstripEntry {
  /** Representative item displayed on the stage and in the inspector. */
  primary: MediaItem;
  /** All item IDs represented by this entry (length 2 when RAW+JPEG stacked). */
  memberIds: string[];
  /** True when a RAW (.NEF/.CR2/.CR3/.ARW) and JPEG (.JPG/.JPEG) pair with the same stem are grouped. */
  isStacked: boolean;
  /** Display badge for the filmstrip thumbnail (`RAW+JPG` or the item's format). */
  badgeLabel: "RAW+JPG" | MediaFormat;
  /** Companion item when stacked (e.g. the RAW when JPEG is primary, or vice versa). */
  companion: MediaItem | null;
}

function filenameStem(filename: string): string {
  const dot = filename.lastIndexOf(".");
  return (dot > 0 ? filename.slice(0, dot) : filename).toUpperCase();
}

/**
 * Group matching RAW (.NEF) + JPEG (.JPG/.JPEG) frames that share the same filename
 * stem and folder into a single stacked Studio filmstrip entry.
 * Preserves input ordering based on the first-seen member of each pair.
 */
export function stackRawJpegMediaItems(
  items: MediaItem[],
  stackEnabled: boolean
): StudioFilmstripEntry[] {
  if (!stackEnabled) {
    return items.map((item) => ({
      primary: item,
      memberIds: [item.id],
      isStacked: false,
      badgeLabel: item.format,
      companion: null,
    }));
  }

  const entries: StudioFilmstripEntry[] = [];
  const keyToIndex = new Map<string, number>();

  for (const item of items) {
    const stackKey = `${item.folder.toLowerCase()}::${filenameStem(item.filename)}`;
    const existingIdx = keyToIndex.get(stackKey);

    if (existingIdx !== undefined) {
      const existing = entries[existingIdx];
      if (
        !existing.isStacked &&
        isRawMediaFormat(existing.primary.format) !==
          isRawMediaFormat(item.format)
      ) {
        // Prefer the item with a real previewUrl (and prefer JPEG when both have previews for sharper display),
        // while merging pick/rating state so the stack reflects the highest rating and any pick flag.
        const preferIncoming =
          (!existing.primary.previewUrl && Boolean(item.previewUrl)) ||
          (Boolean(existing.primary.previewUrl) &&
            Boolean(item.previewUrl) &&
            item.format === "JPEG" &&
            isRawMediaFormat(existing.primary.format));

        const rawPrimary = preferIncoming ? item : existing.primary;
        const rawCompanion = preferIncoming ? existing.primary : item;

        const mergedPrimary: MediaItem = {
          ...rawPrimary,
          flagged: existing.primary.flagged || item.flagged,
          rejected:
            !(existing.primary.flagged || item.flagged) &&
            Boolean(existing.primary.rejected || item.rejected),
          rating: Math.max(existing.primary.rating, item.rating),
          shutterSpeed:
            rawPrimary.shutterSpeed !== "—"
              ? rawPrimary.shutterSpeed
              : rawCompanion.shutterSpeed,
          aperture:
            rawPrimary.aperture !== "—"
              ? rawPrimary.aperture
              : rawCompanion.aperture,
          iso: rawPrimary.iso !== "—" ? rawPrimary.iso : rawCompanion.iso,
          focalLength:
            rawPrimary.focalLength !== "Not reported"
              ? rawPrimary.focalLength
              : rawCompanion.focalLength,
          lens:
            rawPrimary.lens !== "Not reported"
              ? rawPrimary.lens
              : rawCompanion.lens,
        };

        entries[existingIdx] = {
          primary: mergedPrimary,
          memberIds: [existing.primary.id, item.id],
          isStacked: true,
          badgeLabel: "RAW+JPG",
          companion: rawCompanion,
        };
        continue;
      }
    }

    keyToIndex.set(stackKey, entries.length);
    entries.push({
      primary: item,
      memberIds: [item.id],
      isStacked: false,
      badgeLabel: item.format,
      companion: null,
    });
  }

  return entries;
}

// ---------------------------------------------------------------------------
// Studio Side-by-Side Compare Mode (2-Up Loupe) — Pure State & Sync Zoom/Pan
// ---------------------------------------------------------------------------

export type CompareActiveSide = "reference" | "candidate";

export interface CompareModeState {
  active: boolean;
  referenceId: string | null;
  candidateId: string | null;
  activeSide: CompareActiveSide;
  /** Original selection before entering Compare Mode, restored cleanly on exit. */
  originalSelectedId: string | null;
}

export const INACTIVE_COMPARE_STATE: CompareModeState = {
  active: false,
  referenceId: null,
  candidateId: null,
  activeSide: "candidate",
  originalSelectedId: null,
};

function findEntryIndex(
  entries: StudioFilmstripEntry[],
  id: string | null
): number {
  if (!id) return -1;
  return entries.findIndex(
    (entry) => entry.primary.id === id || entry.memberIds.includes(id)
  );
}

/**
 * Enter Compare Mode using the currently selected photograph as the pinned Reference
 * and automatically selecting an adjacent photograph as the Candidate when available.
 */
export function enterCompareMode(
  entries: StudioFilmstripEntry[],
  currentSelectedId: string | null
): CompareModeState {
  if (entries.length === 0) {
    return {
      active: true,
      referenceId: null,
      candidateId: null,
      activeSide: "reference",
      originalSelectedId: currentSelectedId,
    };
  }

  const refIdx = findEntryIndex(entries, currentSelectedId);
  const resolvedRefIdx = refIdx >= 0 ? refIdx : 0;
  const refId = entries[resolvedRefIdx].primary.id;

  let candId: string | null = null;
  if (entries.length >= 2) {
    const nextIdx =
      resolvedRefIdx + 1 < entries.length
        ? resolvedRefIdx + 1
        : resolvedRefIdx - 1;
    candId = entries[nextIdx].primary.id;
  }

  return {
    active: true,
    referenceId: refId,
    candidateId: candId,
    activeSide: candId ? "candidate" : "reference",
    originalSelectedId: refId,
  };
}

/**
 * Exit Compare Mode and return the original selected photo ID so single-image mode
 * preserves the user's pre-comparison selection.
 */
export function exitCompareMode(state: CompareModeState): {
  nextState: CompareModeState;
  restoreSelectedId: string | null;
} {
  return {
    nextState: INACTIVE_COMPARE_STATE,
    restoreSelectedId: state.originalSelectedId ?? state.referenceId,
  };
}

/**
 * Reconcile Compare Mode state against an updated filmstrip list (deletions,
 * library refresh, filter changes, or RAW+JPEG stacking toggles).
 * - If the pinned Reference disappears, exits Compare Mode safely and sets `referenceMissing = true`.
 * - Never allows Reference and Candidate to point to the same entry.
 * - If the Candidate disappears, selects another valid Candidate when possible.
 */
export function reconcileCompareMode(
  state: CompareModeState,
  entries: StudioFilmstripEntry[]
): { nextState: CompareModeState; referenceMissing: boolean } {
  if (!state.active) {
    return { nextState: state, referenceMissing: false };
  }

  // If Compare Mode was entered with 0 photos and items arrive later, stay inactive-safe
  if (state.referenceId === null) {
    if (entries.length === 0) {
      return { nextState: state, referenceMissing: false };
    }
    return {
      nextState: enterCompareMode(entries, entries[0].primary.id),
      referenceMissing: false,
    };
  }

  const refIdx = findEntryIndex(entries, state.referenceId);
  if (refIdx === -1) {
    return {
      nextState: INACTIVE_COMPARE_STATE,
      referenceMissing: true,
    };
  }

  const canonicalRefId = entries[refIdx].primary.id;
  const candidateEntries = entries.filter(
    (entry) => entry.primary.id !== canonicalRefId
  );

  if (candidateEntries.length === 0) {
    const nextState: CompareModeState = {
      ...state,
      referenceId: canonicalRefId,
      candidateId: null,
      activeSide: "reference",
    };
    return { nextState, referenceMissing: false };
  }

  const candIdx = findEntryIndex(candidateEntries, state.candidateId);
  const canonicalCandId =
    candIdx >= 0
      ? candidateEntries[candIdx].primary.id
      : candidateEntries[Math.min(refIdx, candidateEntries.length - 1)].primary
          .id;

  const nextState: CompareModeState = {
    ...state,
    referenceId: canonicalRefId,
    candidateId: canonicalCandId,
  };
  return { nextState, referenceMissing: false };
}

/**
 * Step Candidate backward (-1) or forward (+1) across valid non-Reference entries
 * without ever modifying the pinned Reference Image.
 */
export function stepCompareCandidate(
  state: CompareModeState,
  entries: StudioFilmstripEntry[],
  delta: -1 | 1
): CompareModeState {
  if (!state.active || !state.referenceId) {
    return state;
  }
  const refIdx = findEntryIndex(entries, state.referenceId);
  if (refIdx === -1) return state;
  const canonicalRefId = entries[refIdx].primary.id;

  const candidateEntries = entries.filter(
    (entry) => entry.primary.id !== canonicalRefId
  );
  if (candidateEntries.length === 0) {
    return { ...state, candidateId: null, activeSide: "reference" };
  }

  const currentCandIdx = findEntryIndex(candidateEntries, state.candidateId);
  const baseIdx = currentCandIdx >= 0 ? currentCandIdx : 0;
  const nextIdx = Math.max(
    0,
    Math.min(candidateEntries.length - 1, baseIdx + delta)
  );

  return {
    ...state,
    referenceId: canonicalRefId,
    candidateId: candidateEntries[nextIdx].primary.id,
    activeSide: "candidate",
  };
}

/**
 * Select a filmstrip entry as the Candidate in Compare Mode.
 * Clicking the Reference entry focuses the Reference panel without replacing it.
 */
export function selectCompareCandidate(
  state: CompareModeState,
  entries: StudioFilmstripEntry[],
  entryId: string
): CompareModeState {
  if (!state.active) return state;
  const targetIdx = findEntryIndex(entries, entryId);
  if (targetIdx === -1) return state;
  const targetId = entries[targetIdx].primary.id;

  if (state.referenceId && findEntryIndex(entries, state.referenceId) === targetIdx) {
    return { ...state, activeSide: "reference" };
  }

  return {
    ...state,
    candidateId: targetId,
    activeSide: "candidate",
  };
}

/**
 * Intentionally change the pinned Reference Image. If the new Reference was the
 * current Candidate, swaps the old Reference into Candidate so both panels stay valid.
 */
export function setCompareReference(
  state: CompareModeState,
  entries: StudioFilmstripEntry[],
  newRefId: string
): CompareModeState {
  if (!state.active) return state;
  const newRefIdx = findEntryIndex(entries, newRefId);
  if (newRefIdx === -1) return state;
  const canonicalNewRef = entries[newRefIdx].primary.id;

  if (canonicalNewRef === state.referenceId) {
    return { ...state, activeSide: "reference" };
  }

  let nextCandidate = state.candidateId;
  if (nextCandidate === canonicalNewRef) {
    nextCandidate = state.referenceId;
  }

  // Ensure candidate is valid and distinct from new reference
  if (
    !nextCandidate ||
    nextCandidate === canonicalNewRef ||
    findEntryIndex(entries, nextCandidate) === -1
  ) {
    const alt = entries.find((e) => e.primary.id !== canonicalNewRef);
    nextCandidate = alt ? alt.primary.id : null;
  }

  return {
    ...state,
    referenceId: canonicalNewRef,
    candidateId: nextCandidate,
    activeSide: "reference",
  };
}

export interface NormalizedPan {
  /** Normalized horizontal pan in [-1, 1] (0 = centered). */
  x: number;
  /** Normalized vertical pan in [-1, 1] (0 = centered). */
  y: number;
}

export interface PanelImageGeometry {
  containerWidth: number;
  containerHeight: number;
  imageWidth: number;
  imageHeight: number;
  scale: number;
  fitMode: "fit" | "fill" | "zoom";
}

function clampNormalizedPan(pan: NormalizedPan): NormalizedPan {
  return {
    x: Math.max(-1, Math.min(1, Number.isFinite(pan.x) ? pan.x : 0)),
    y: Math.max(-1, Math.min(1, Number.isFinite(pan.y) ? pan.y : 0)),
  };
}

/**
 * Compute the rendered base dimensions of an image inside a panel container
 * accounting for `object-fit: contain` (fit/zoom) vs `object-fit: cover` (fill).
 */
function computeFittedImageSize(
  containerWidth: number,
  containerHeight: number,
  imageWidth: number,
  imageHeight: number,
  fitMode: "fit" | "fill" | "zoom"
): { width: number; height: number } {
  const cw = Math.max(1, containerWidth);
  const ch = Math.max(1, containerHeight);
  const iw = Math.max(1, imageWidth);
  const ih = Math.max(1, imageHeight);

  const imgAspect = iw / ih;
  const boxAspect = cw / ch;

  if (fitMode === "fill") {
    if (imgAspect > boxAspect) {
      return { width: ch * imgAspect, height: ch };
    }
    return { width: cw, height: cw / imgAspect };
  }

  // `fit` and `zoom` both start from `object-fit: contain`
  if (imgAspect > boxAspect) {
    return { width: cw, height: cw / imgAspect };
  }
  return { width: ch * imgAspect, height: ch };
}

/**
 * Compute maximum valid pixel pan travel along X and Y so the scaled image
 * never drifts beyond its boundaries in either panel.
 */
export function computeMaxPanPixels(geometry: PanelImageGeometry): {
  maxX: number;
  maxY: number;
} {
  if (geometry.scale <= 1) {
    return { maxX: 0, maxY: 0 };
  }
  const base = computeFittedImageSize(
    geometry.containerWidth,
    geometry.containerHeight,
    geometry.imageWidth,
    geometry.imageHeight,
    geometry.fitMode
  );
  const scaledW = base.width * geometry.scale;
  const scaledH = base.height * geometry.scale;
  return {
    maxX: Math.max(0, (scaledW - geometry.containerWidth) / 2),
    maxY: Math.max(0, (scaledH - geometry.containerHeight) / 2),
  };
}

/**
 * Convert shared normalized pan coordinates `[-1, 1]` into exact clamped pixel
 * translation `(tx, ty)` for a specific panel and image aspect ratio.
 */
export function normalizedPanToPixels(
  pan: NormalizedPan,
  geometry: PanelImageGeometry
): { tx: number; ty: number } {
  const clamped = clampNormalizedPan(pan);
  const { maxX, maxY } = computeMaxPanPixels(geometry);
  return {
    tx: clamped.x * maxX,
    ty: clamped.y * maxY,
  };
}

/**
 * Convert a pointer drag delta `(dx, dy)` in pixels on one panel into an updated
 * shared normalized pan coordinate `[-1, 1]`, keeping both panels synchronized
 * regardless of container size or image aspect ratio differences.
 */
export function applyPointerDeltaToNormalizedPan(
  originPan: NormalizedPan,
  dx: number,
  dy: number,
  sourceGeometry: PanelImageGeometry
): NormalizedPan {
  if (sourceGeometry.scale <= 1) {
    return { x: 0, y: 0 };
  }
  const { maxX, maxY } = computeMaxPanPixels(sourceGeometry);
  // When one axis has 0 overflow on the dragged portrait/landscape panel, still allow
  // panning the companion panel smoothly using the container's zoom span as a fallback divisor.
  const fallbackSpanX = Math.max(
    1,
    (sourceGeometry.containerWidth * (sourceGeometry.scale - 1)) / 2
  );
  const fallbackSpanY = Math.max(
    1,
    (sourceGeometry.containerHeight * (sourceGeometry.scale - 1)) / 2
  );
  const denomX = maxX > 1 ? maxX : fallbackSpanX;
  const denomY = maxY > 1 ? maxY : fallbackSpanY;

  return clampNormalizedPan({
    x: originPan.x + dx / denomX,
    y: originPan.y + dy / denomY,
  });
}

/**
 * Compute the updated shared normalized pan coordinate `[-1, 1]` when zooming
 * from `oldGeometry.scale` to `newScale` centered on cursor offset `(cursorOffsetX, cursorOffsetY)`
 * relative to the panel center.
 */
export function computeZoomTowardCursorPan(
  currentPan: NormalizedPan,
  oldGeometry: PanelImageGeometry,
  newScale: number,
  cursorOffsetX: number,
  cursorOffsetY: number
): NormalizedPan {
  if (newScale <= 1) {
    return { x: 0, y: 0 };
  }
  const oldScale = Math.max(0.01, oldGeometry.scale);
  const { tx: oldTx, ty: oldTy } = normalizedPanToPixels(
    currentPan,
    oldGeometry
  );

  // Image-space coordinate currently under the cursor
  const imageX = (cursorOffsetX - oldTx) / oldScale;
  const imageY = (cursorOffsetY - oldTy) / oldScale;

  // Desired pixel translation so the same image point stays under the cursor
  const newTx = cursorOffsetX - imageX * newScale;
  const newTy = cursorOffsetY - imageY * newScale;

  const newGeometry: PanelImageGeometry = {
    ...oldGeometry,
    scale: newScale,
    fitMode: "zoom",
  };
  const { maxX, maxY } = computeMaxPanPixels(newGeometry);

  return clampNormalizedPan({
    x: maxX > 1 ? newTx / maxX : 0,
    y: maxY > 1 ? newTy / maxY : 0,
  });
}

interface AutoConnectCameraParams {
  snapshot: CoreSnapshot;
  isBusy: boolean;
  /** Device IDs already attempted, errored, or manually disconnected (cleared on physical unplug). */
  blockedDeviceIds: ReadonlySet<string>;
}

/**
 * Return the sole supported camera to auto-connect ONLY when:
 * - Exactly one camera is detected and it is positively `supported`
 * - No multiple/ambiguous devices, unsupported/unknown devices, or errors are present
 * - No operation is in flight and the session is cleanly `disconnected`
 * - Auto-connect has not already been attempted/errored or manually disconnected for this device
 */
export function shouldAutoConnectSingleCamera(
  params: AutoConnectCameraParams
): CameraDevice | null {
  const { snapshot, isBusy, blockedDeviceIds } = params;
  if (isBusy || snapshot.activeOperation !== null) return null;
  if (snapshot.backendError !== null) return null;
  if (snapshot.connection.state !== "disconnected") return null;
  if (snapshot.connection.lastError !== null) return null;
  if (snapshot.connection.unexpectedDisconnect || snapshot.connection.standbyDetected) {
    return null;
  }

  const inventory = evaluateCameraInventory(snapshot.devices);
  if (
    !inventory.isUnambiguousSingleSupported ||
    !inventory.soleSupportedCandidate
  ) {
    return null;
  }

  const candidate = inventory.soleSupportedCandidate;
  if (blockedDeviceIds.has(candidate.id)) {
    return null;
  }

  return candidate;
}
