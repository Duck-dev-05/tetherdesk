import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  ActivityEvent,
  AppSettings,
  BackendInfo,
  CacheStats,
  CameraCapabilities,
  CapturePathStatus,
  CaptureSettings,
  CleanFeedWindowOptions,
  CoreEventEnvelope,
  CoreSnapshot,
  ExportPhotosResult,
  LogRecord,
  MediaLibraryChangedEvent,
  MovePhotosResult,
  NotificationItem,
  SavedPhotoPage,
  SystemCompatibilityReport,
  VideoDiscoveryReport,
  VirtualCameraConfig,
  VirtualCameraStatus,
} from "../types/camera";

const CORE_EVENT_CHANNEL = "camera://core-event";
const MEDIA_LIBRARY_CHANGED_CHANNEL = "media://library-changed";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

/**
 * Convert a local disk preview path into a zero-copy Tauri `asset://` URL,
 * falling back to `previewDataUrl` when running outside the desktop runtime.
 */
export function resolvePreviewAssetUrl(
  previewPath?: string | null,
  previewDataUrl?: string | null
): string | null {
  if (previewPath && isTauriRuntime()) {
    return convertFileSrc(previewPath);
  }
  return previewDataUrl ?? null;
}

export const UNKNOWN_CAPABILITIES: CameraCapabilities = {
  ptpSession: "unknown",
  deviceInfo: "unknown",
  storageEnumeration: "unknown",
  objectDiscovery: "unknown",
  imageRetrieval: "unknown",
  physicalShutterDetection: "unknown",
  tetheredTransfer: "unknown",
  liveView: "unknown",
  remoteShutter: "unknown",
  videoCapture: "unknown",
  batteryLevel: "unknown",
  storageInfo: "unknown",
};

const PREVIEW_BACKEND: BackendInfo = {
  id: "hardware",
  displayName: "Physical USB",
  description: "Connect to a physical DSLR camera over Windows USB.",
  isSimulated: false,
  health: "unavailable",
  statusMessage: "Desktop runtime required",
};

export const INITIAL_CORE_SNAPSHOT: CoreSnapshot = {
  sequence: 0,
  activeBackend: PREVIEW_BACKEND,
  availableBackends: [PREVIEW_BACKEND],
  connection: {
    state: "disconnected",
    activeDevice: null,
    session: null,
    deviceInfo: null,
    capabilities: UNKNOWN_CAPABILITIES,
    lastError: null,
    unexpectedDisconnect: false,
  },
  devices: [],
  activeOperation: null,
  activityStatus: "Starting…",
  operationError: null,
  backendError: null,
};

function previewUnavailableSnapshot(): CoreSnapshot {
  return {
    ...INITIAL_CORE_SNAPSHOT,
    activityStatus: "Desktop runtime required",
    backendError: {
      scope: "backend",
      code: "BROWSER_PREVIEW_ONLY",
      title: "Desktop runtime is required for USB cameras",
      whatHappened:
        "TetherDesk is currently open in a web browser preview instead of the Windows desktop window.",
      userActionNeeded: true,
      recoverable: true,
      recommendedAction:
        "Launch the desktop app using `npm run tauri dev` to connect to a physical USB camera.",
      technicalDetail: "window.__TAURI_INTERNALS__ is undefined",
    },
  };
}

/**
 * Apply a sequenced `CoreEventEnvelope` to the current `CoreSnapshot`.
 * Returns `{ snapshot, needsRecovery }`.
 * - Drops stale events (`envelope.sequence <= current.sequence`).
 * - Flags `needsRecovery = true` when a sequence gap is detected or Core
 *   explicitly requests snapshot recovery after channel lag.
 */
export function applyCoreEvent(
  current: CoreSnapshot,
  envelope: CoreEventEnvelope
): { snapshot: CoreSnapshot; needsRecovery: boolean } {
  if (envelope.event.type === "snapshotRecoveryRequired") {
    return { snapshot: current, needsRecovery: true };
  }

  // Filter stale or duplicate sequence numbers.
  if (envelope.sequence <= current.sequence) {
    return { snapshot: current, needsRecovery: false };
  }

  // Detect sequence gap -> request authoritative snapshot recovery.
  if (current.sequence > 0 && envelope.sequence > current.sequence + 1) {
    return { snapshot: current, needsRecovery: true };
  }

  const next: CoreSnapshot = {
    ...current,
    sequence: envelope.sequence,
  };

  switch (envelope.event.type) {
    case "stateChanged":
      next.connection = envelope.event.connection;
      next.activityStatus = envelope.event.activityStatus;
      break;
    case "devicesUpdated":
      next.devices = envelope.event.devices;
      next.activityStatus = envelope.event.activityStatus;
      break;
    case "operationStarted":
      next.activeOperation = envelope.event.operation;
      next.activityStatus = envelope.event.activityStatus;
      break;
    case "operationFinished":
      if (
        next.activeOperation?.operationId === envelope.event.operationId
      ) {
        next.activeOperation = null;
      }
      next.activityStatus = envelope.event.activityStatus;
      break;
    case "deviceInfoUpdated":
      next.connection = {
        ...next.connection,
        deviceInfo: envelope.event.deviceInfo,
      };
      next.operationError = null;
      next.activityStatus = envelope.event.activityStatus;
      break;
    case "capabilitiesUpdated":
      next.connection = {
        ...next.connection,
        capabilities: envelope.event.capabilities,
      };
      break;
    case "telemetryUpdated":
      next.connection = {
        ...next.connection,
        telemetry: envelope.event.telemetry,
      };
      break;
    case "transferStatusChanged":
    case "photoTransferred":
      // Handled directly by App event listener for live Studio transfer & filmstrip updates.
      break;
    case "backendChanged":
      next.activeBackend = envelope.event.activeBackend;
      next.availableBackends = envelope.event.availableBackends;
      next.activityStatus = envelope.event.activityStatus;
      break;
    case "errorOccurred":
      next.activityStatus = envelope.event.activityStatus;
      if (envelope.event.error.scope === "operation") {
        next.operationError = envelope.event.error;
      } else if (envelope.event.error.scope === "backend") {
        next.backendError = envelope.event.error;
      } else {
        next.connection = {
          ...next.connection,
          lastError: envelope.event.error,
        };
      }
      break;
  }

  return { snapshot: next, needsRecovery: false };
}

export async function subscribeCoreEvents(
  handler: (envelope: CoreEventEnvelope) => void
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<CoreEventEnvelope>(CORE_EVENT_CHANNEL, (event) => {
    handler(event.payload);
  });
}

export async function subscribeMediaLibraryChanges(
  handler: (event: MediaLibraryChangedEvent) => void
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<MediaLibraryChangedEvent>(
    MEDIA_LIBRARY_CHANGED_CHANNEL,
    (event) => {
      handler(event.payload);
    }
  );
}

export async function getCameraSnapshot(): Promise<CoreSnapshot> {
  if (!isTauriRuntime()) {
    return {
      ...INITIAL_CORE_SNAPSHOT,
      activityStatus: "Browser preview mode",
    };
  }
  return invoke<CoreSnapshot>("get_camera_snapshot");
}

export async function discoverDevices(): Promise<CoreSnapshot> {
  if (!isTauriRuntime()) {
    return previewUnavailableSnapshot();
  }
  return invoke<CoreSnapshot>("discover_devices");
}

export async function connectCamera(deviceId?: string): Promise<CoreSnapshot> {
  if (!isTauriRuntime()) {
    return previewUnavailableSnapshot();
  }
  return invoke<CoreSnapshot>("connect_camera", {
    deviceId: deviceId ?? null,
  });
}

export async function disconnectCamera(): Promise<CoreSnapshot> {
  if (!isTauriRuntime()) {
    return INITIAL_CORE_SNAPSHOT;
  }
  return invoke<CoreSnapshot>("disconnect_camera");
}

export async function cancelCameraOperation(): Promise<boolean> {
  if (!isTauriRuntime()) {
    return false;
  }
  return invoke<boolean>("cancel_camera_operation");
}

export async function readDeviceInfo(): Promise<CoreSnapshot> {
  if (!isTauriRuntime()) {
    return previewUnavailableSnapshot();
  }
  return invoke<CoreSnapshot>("read_device_info");
}

export async function triggerShutter(): Promise<void> {
  if (!isTauriRuntime()) {
    throw new Error("Desktop runtime is required for remote shutter.");
  }
  await invoke<void>("trigger_shutter");
}

export async function switchBackend(backendId: string): Promise<CoreSnapshot> {
  if (!isTauriRuntime()) {
    return previewUnavailableSnapshot();
  }
  return invoke<CoreSnapshot>("switch_backend", { backendId });
}

export async function getDiagnosticLogs(): Promise<LogRecord[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<LogRecord[]>("get_diagnostic_logs");
}

export async function clearDiagnosticLogs(): Promise<LogRecord[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<LogRecord[]>("clear_diagnostic_logs");
}

export const MEDIA_PAGE_SIZE = 120;

export async function listSavedPhotos(
  folder?: string,
  offset = 0,
  limit = MEDIA_PAGE_SIZE
): Promise<SavedPhotoPage> {
  if (!isTauriRuntime()) {
    return {
      items: [],
      totalCount: 0,
      offset,
      limit,
      hasMore: false,
    };
  }
  return invoke<SavedPhotoPage>("list_saved_photos", {
    folder: folder ?? null,
    offset,
    limit,
  });
}

export async function saveMediaMetadata(
  filePath: string,
  rating: number,
  flagged: boolean,
  folder?: string,
  rejected = false
): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke<void>("save_media_metadata", {
    filePath,
    rating,
    flagged,
    rejected,
    folder: folder ?? null,
  });
}

export async function openPhotoFolder(filePath: string): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke<void>("open_photo_folder", { filePath });
}

export async function deleteSavedPhoto(
  filePath: string,
  moveToRecycleBin = true
): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke<void>("delete_saved_photo", {
    filePath,
    moveToRecycleBin,
  });
}

export async function getCacheStats(): Promise<CacheStats> {
  if (!isTauriRuntime()) {
    return {
      photoEntries: 0,
      dirScanEntries: 0,
      previewEntries: 0,
      hits: 0,
      misses: 0,
      hitRatePercent: 0,
    };
  }
  return invoke<CacheStats>("get_cache_stats");
}

export async function clearAppCache(): Promise<CacheStats> {
  if (!isTauriRuntime()) {
    return {
      photoEntries: 0,
      dirScanEntries: 0,
      previewEntries: 0,
      hits: 0,
      misses: 0,
      hitRatePercent: 0,
    };
  }
  return invoke<CacheStats>("clear_app_cache");
}

export async function getSessionNotes(): Promise<Record<string, string>> {
  if (!isTauriRuntime()) {
    return {};
  }
  return invoke<Record<string, string>>("get_session_notes");
}

export async function saveSessionNote(
  sessionKey: string,
  notes: string
): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke<void>("save_session_note", { sessionKey, notes });
}

export async function getAppPreferences(): Promise<Partial<AppSettings> | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  const raw = await invoke<string | null>("get_app_preferences");
  if (!raw) return null;
  try {
    return JSON.parse(raw) as Partial<AppSettings>;
  } catch {
    return null;
  }
}

export async function saveAppPreferences(settings: AppSettings): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke<void>("save_app_preferences", {
    json: JSON.stringify(settings),
  });
}

export async function listActivityEvents(limit = 20): Promise<ActivityEvent[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<ActivityEvent[]>("list_activity_events", { limit });
}

export async function appendActivityEvent(event: ActivityEvent): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke<void>("append_activity_event", { event });
}

export async function listNotifications(
  limit = 20
): Promise<NotificationItem[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<NotificationItem[]>("list_notifications", { limit });
}

export async function appendNotification(
  item: NotificationItem
): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke<void>("append_notification", { item });
}

export async function markAllNotificationsReadDb(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke<void>("mark_all_notifications_read");
}

export async function clearNotificationsDb(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke<void>("clear_notifications");
}

export async function checkCapturePathStatus(): Promise<CapturePathStatus> {
  if (!isTauriRuntime()) {
    return {
      path: "Pictures\\TetherDesk\\Captures",
      exists: true,
      writable: true,
      freeBytes: null,
      warning: null,
    };
  }
  return invoke<CapturePathStatus>("check_capture_path_status");
}

export async function getCaptureSettings(): Promise<CaptureSettings> {
  if (!isTauriRuntime()) {
    return {
      captureDir: "Pictures\\TetherDesk\\Captures",
      transferMode: "all",
    };
  }
  return invoke<CaptureSettings>("get_capture_settings");
}

export async function updateCaptureSettings(
  settings: CaptureSettings
): Promise<CaptureSettings> {
  if (!isTauriRuntime()) {
    return settings;
  }
  return invoke<CaptureSettings>("update_capture_settings", { settings });
}

export async function openCaptureFolder(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke<void>("open_capture_folder");
}

export async function pickFolder(
  title?: string,
  initialDir?: string
): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  return invoke<string | null>("pick_folder", {
    title: title ?? null,
    initialDir: initialDir ?? null,
  });
}

export async function movePhotosToFolder(
  filePaths: string[],
  folderName: string
): Promise<MovePhotosResult> {
  if (!isTauriRuntime()) {
    return {
      folderName,
      destinationDir: folderName,
      movedCount: filePaths.length,
      skippedCount: 0,
    };
  }
  return invoke<MovePhotosResult>("move_photos_to_folder", {
    filePaths,
    folderName,
  });
}

export async function exportSelectedPhotos(
  filePaths: string[],
  destinationDir?: string,
  openAfterExport = true,
  criteria?: string
): Promise<ExportPhotosResult> {
  if (!isTauriRuntime()) {
    return {
      destinationDir: destinationDir || "Pictures\\TetherDesk\\Captures\\Exports",
      exportedCount: filePaths.length,
      skippedCount: 0,
      exportedPaths: filePaths,
    };
  }
  return invoke<ExportPhotosResult>("export_selected_photos", {
    filePaths,
    destinationDir: destinationDir?.trim() || null,
    openAfterExport,
    criteria: criteria ?? null,
  });
}

export async function listVideoCaptureDevices(): Promise<VideoDiscoveryReport> {
  if (!isTauriRuntime()) {
    return {
      devices: [],
      virtualCamera: {
        active: false,
        sinkAvailable: false,
        sinkName: null,
        activeSourceName: null,
        width: null,
        height: null,
        fps: null,
        startedAtMs: null,
        detail: "Desktop runtime required for Windows Media Foundation discovery.",
      },
    };
  }
  return invoke<VideoDiscoveryReport>("list_video_capture_devices");
}

export async function startVirtualCamera(
  config: VirtualCameraConfig
): Promise<VirtualCameraStatus> {
  if (!isTauriRuntime()) {
    return {
      active: true,
      sinkAvailable: false,
      sinkName: null,
      activeSourceName: config.sourceName,
      width: config.width,
      height: config.height,
      fps: config.fps,
      startedAtMs: Date.now(),
      detail: `Clean feed active (${config.width}×${config.height} @ ${config.fps} fps).`,
    };
  }
  return invoke<VirtualCameraStatus>("start_virtual_camera", { config });
}

export async function stopVirtualCamera(): Promise<VirtualCameraStatus> {
  if (!isTauriRuntime()) {
    return {
      active: false,
      sinkAvailable: false,
      sinkName: null,
      activeSourceName: null,
      width: null,
      height: null,
      fps: null,
      startedAtMs: null,
      detail: "Virtual camera output stopped.",
    };
  }
  return invoke<VirtualCameraStatus>("stop_virtual_camera");
}

export async function openCleanFeedWindow(
  options: CleanFeedWindowOptions
): Promise<boolean> {
  if (!isTauriRuntime()) {
    return false;
  }
  return invoke<boolean>("open_clean_feed_window", {
    deviceId: options.deviceId ?? null,
    deviceName: options.deviceName ?? null,
    width: options.width ?? 1920,
    height: options.height ?? 1080,
    fps: options.fps ?? 30,
    mirror: options.mirror ?? false,
  });
}

export async function closeCleanFeedWindow(): Promise<boolean> {
  if (!isTauriRuntime()) {
    return false;
  }
  return invoke<boolean>("close_clean_feed_window");
}

export async function getSystemCompatibility(): Promise<SystemCompatibilityReport | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  return invoke<SystemCompatibilityReport>("get_system_compatibility");
}
