export type NavDestination =
  | "home"
  | "camera"
  | "studio"
  | "webcam"
  | "media"
  | "settings";

export type ThemeMode = "dark" | "light";

export type ConnectionState =
  | "disconnected"
  | "connecting"
  | "connected"
  | "disconnecting"
  | "reconnecting"
  | "error";

export type CapabilitySupport = "supported" | "unsupported" | "unknown" | "error";

export type CameraCompatibility = "supported" | "unsupported" | "unknown";

export interface CameraCapabilities {
  ptpSession: CapabilitySupport;
  deviceInfo: CapabilitySupport;
  storageEnumeration: CapabilitySupport;
  objectDiscovery: CapabilitySupport;
  imageRetrieval: CapabilitySupport;
  physicalShutterDetection: CapabilitySupport;
  tetheredTransfer: CapabilitySupport;
  liveView: CapabilitySupport;
  remoteShutter: CapabilitySupport;
  videoCapture: CapabilitySupport;
  batteryLevel: CapabilitySupport;
  storageInfo: CapabilitySupport;
}

interface TransportDiagnostics {
  transportKind: string;
  endpointSummary: string | null;
  metadata: Record<string, string>;
}

export interface CameraDevice {
  id: string;
  displayName: string;
  manufacturer: string | null;
  model: string | null;
  serialNumber: string | null;
  connectionInterface: string;
  identificationStatus: string;
  compatibility: CameraCompatibility;
  compatibilityReason: string | null;
  transportDiagnostics: TransportDiagnostics | null;
}

interface CameraDeviceInfo {
  manufacturer: string | null;
  model: string | null;
  serialNumber: string | null;
  firmwareVersion: string | null;
  verifiedByDevice: boolean;
  retrievedAtMs: number;
  transportDiagnostics: TransportDiagnostics | null;
}

interface CameraSession {
  sessionId: string;
  backendId: string;
  deviceId: string;
  openedAtMs: number;
  statusSummary: string;
}

type ErrorScope = "connection" | "operation" | "backend";

export interface CameraError {
  scope: ErrorScope;
  code: string;
  title: string;
  whatHappened: string;
  userActionNeeded: boolean;
  recoverable: boolean;
  recommendedAction: string;
  technicalDetail: string | null;
}

export interface CameraTelemetry {
  batteryPercent: number | null;
  storageFreeBytes: number | null;
  storageMaxBytes: number | null;
  remainingShots: number | null;
  updatedAtMs: number;
}

interface CameraConnection {
  state: ConnectionState;
  activeDevice: CameraDevice | null;
  session: CameraSession | null;
  deviceInfo: CameraDeviceInfo | null;
  capabilities: CameraCapabilities;
  telemetry?: CameraTelemetry | null;
  lastError: CameraError | null;
  unexpectedDisconnect: boolean;
  standbyDetected?: boolean;
}

type BackendHealth =
  | "uninitialized"
  | "ready"
  | "degraded"
  | "unavailable";

export interface BackendInfo {
  id: string;
  displayName: string;
  description: string;
  isSimulated: boolean;
  health: BackendHealth;
  statusMessage: string | null;
}

type OperationKind =
  | "initialize"
  | "discover"
  | "connect"
  | "disconnect"
  | "readDeviceInfo"
  | "switchBackend"
  | "shutdown";

interface CameraOperation {
  operationId: number;
  kind: OperationKind;
  startedAtMs: number;
  cancellable: boolean;
  statusMessage: string;
}

export interface CoreSnapshot {
  sequence: number;
  activeBackend: BackendInfo;
  availableBackends: BackendInfo[];
  connection: CameraConnection;
  devices: CameraDevice[];
  activeOperation: CameraOperation | null;
  activityStatus: string;
  operationError: CameraError | null;
  backendError: CameraError | null;
}

type CoreEvent =
  | {
      type: "stateChanged";
      connection: CameraConnection;
      activityStatus: string;
    }
  | {
      type: "devicesUpdated";
      devices: CameraDevice[];
      addedIds: string[];
      removedIds: string[];
      activityStatus: string;
    }
  | {
      type: "operationStarted";
      operation: CameraOperation;
      activityStatus: string;
    }
  | {
      type: "operationFinished";
      operationId: number;
      kind: OperationKind;
      succeeded: boolean;
      cancelled: boolean;
      activityStatus: string;
    }
  | {
      type: "deviceInfoUpdated";
      deviceInfo: CameraDeviceInfo;
      activityStatus: string;
    }
    | {
        type: "capabilitiesUpdated";
        capabilities: CameraCapabilities;
      }
    | {
        type: "telemetryUpdated";
        telemetry: CameraTelemetry;
      }
    | {
        type: "transferStatusChanged";
        state: TransferState;
        progress: number;
        filename: string | null;
        detail: string | null;
      }
    | {
        type: "photoTransferred";
        photo: TransferredPhoto;
      }
    | {
        type: "backendChanged";
      activeBackend: BackendInfo;
      availableBackends: BackendInfo[];
      activityStatus: string;
    }
  | {
      type: "errorOccurred";
      error: CameraError;
      activityStatus: string;
    }
  | {
      type: "snapshotRecoveryRequired";
      reason: string;
    };

export interface CoreEventEnvelope {
  sequence: number;
  timestampMs: number;
  event: CoreEvent;
}

export type LogLevel = "info" | "success" | "warning" | "error";

export interface LogRecord {
  id: number;
  timestampMs: number;
  level: LogLevel;
  category: string;
  message: string;
  technicalDetail: string | null;
}

export interface AppSettings {
  theme: ThemeMode;
  autoDiscoverOnStart: boolean;
  showTechnicalDetails: boolean;
}

export interface NotificationItem {
  id: string;
  timestamp: string;
  level: LogLevel;
  title: string;
  message: string;
  read: boolean;
}

export interface ActivityEvent {
  id: string;
  timestamp: string;
  kind: "connection" | "transfer" | "webcam" | "media";
  level: LogLevel;
  title: string;
  detail: string;
}

export type TransferState =
  | "waiting"
  | "detected"
  | "transferring"
  | "saving"
  | "completed"
  | "failed"
  | "disconnected";

export interface TransferredPhoto {
  id: string;
  storageId: number;
  objectHandle: number;
  filename: string;
  filePath: string;
  folder?: string | null;
  previewPath?: string | null;
  previewDataUrl: string | null;
  format: string;
  fileSizeBytes: number;
  width: number | null;
  height: number | null;
  capturedAt: string | null;
  cameraModel: string | null;
  shutterSpeed?: string | null;
  aperture?: string | null;
  iso?: string | null;
  focalLength?: string | null;
  lensModel?: string | null;
  orientation?: number | null;
  isSimulated: boolean;
  storageWarning?: string | null;
}

export type TransferMode = "all" | "jpegFirst" | "jpegOnly";

export interface CaptureSettings {
  captureDir: string;
  transferMode: TransferMode;
  sessionName?: string | null;
}

export interface CapturePathStatus {
  path: string;
  exists: boolean;
  writable: boolean;
  freeBytes: number | null;
  warning: string | null;
}

export interface SavedPhoto {
  id: string;
  filename: string;
  filePath: string;
  folder: string;
  format: string;
  fileSizeBytes: number;
  previewPath?: string | null;
  previewDataUrl: string | null;
  width: number | null;
  height: number | null;
  capturedAt: string | null;
  cameraModel: string | null;
  shutterSpeed: string | null;
  aperture: string | null;
  iso: string | null;
  focalLength: string | null;
  lensModel: string | null;
  orientation?: number | null;
  rating: number;
  flagged: boolean;
  rejected?: boolean;
  modifiedMs: number;
}

export interface MediaCatalogSummary {
  totalCount: number;
  pickedCount: number;
  rejectedCount: number;
  fourPlusCount: number;
  pickedOrFourPlusCount: number;
  folderCounts: Record<string, number>;
}

export interface SavedPhotoPage {
  items: SavedPhoto[];
  totalCount: number;
  offset: number;
  limit: number;
  hasMore: boolean;
  summary?: MediaCatalogSummary | null;
}

export interface ExportPhotosResult {
  destinationDir: string;
  exportedCount: number;
  skippedCount: number;
  exportedPaths: string[];
  storageWarning?: string | null;
}

export interface MovePhotosResult {
  folderName: string;
  destinationDir: string;
  movedCount: number;
  skippedCount: number;
}

export interface CacheStats {
  photoEntries: number;
  dirScanEntries: number;
  previewEntries: number;
  hits: number;
  misses: number;
  hitRatePercent: number;
}

type WindowsSupportTier =
  | "recommended"
  | "supported"
  | "legacySupported"
  | "unsupported";

export interface SystemCompatibilityReport {
  osName: string;
  releaseLabel: string;
  majorVersion: number;
  minorVersion: number;
  buildNumber: number;
  architecture: string;
  is64BitOs: boolean;
  isArm64Emulated: boolean;
  supportTier: WindowsSupportTier;
  isSupported: boolean;
  wpdAvailable: boolean;
  mediaFoundationAvailable: boolean;
  nativeVirtualCameraApiAvailable: boolean;
  missingMediaFeaturePack: boolean;
  minimumRequirement: string;
  summary: string;
  warnings: string[];
}

export interface MediaLibraryChangedEvent {
  captureDir: string;
  timestampMs: number;
}

export type WebcamSourceType = "usb_live_view" | "hdmi_capture";

export type WebcamStatus =
  | "no_source"
  | "waiting"
  | "source_connected"
  | "preview_active"
  | "starting"
  | "running"
  | "stopped"
  | "disconnected"
  | "unsupported";

export interface VideoCaptureDevice {
  id: string;
  name: string;
  symbolicLink: string | null;
  isCaptureCard: boolean;
  isVirtualCamera: boolean;
  backend: string;
}

export interface VirtualCameraConfig {
  sourceDeviceId: string | null;
  sourceName: string;
  width: number;
  height: number;
  fps: number;
  mirror: boolean;
  cleanFeed: boolean;
}

export interface VirtualCameraStatus {
  active: boolean;
  sinkAvailable: boolean;
  sinkName: string | null;
  nativeVcamApiAvailable?: boolean;
  activeSourceName: string | null;
  width: number | null;
  height: number | null;
  fps: number | null;
  startedAtMs: number | null;
  detail: string;
}

export interface CleanFeedWindowOptions {
  deviceId?: string | null;
  deviceName?: string | null;
  width?: number;
  height?: number;
  fps?: number;
  mirror?: boolean;
}

export interface VideoDiscoveryReport {
  devices: VideoCaptureDevice[];
  virtualCamera: VirtualCameraStatus;
}

export type MediaFormat =
  | "NEF"
  | "CR2"
  | "CR3"
  | "ARW"
  | "DNG"
  | "RAF"
  | "JPEG"
  | "TIFF";

export interface MediaItem {
  id: string;
  filename: string;
  format: MediaFormat;
  capturedAt: string;
  capturedDate: string;
  folder: string;
  cameraModel: string;
  lens: string;
  shutterSpeed: string;
  aperture: string;
  iso: string;
  focalLength: string;
  dimensions: string;
  fileSize: string;
  orientation?: number | null;
  rating: number;
  flagged: boolean;
  rejected?: boolean;
  tone: "warm" | "cool" | "neutral" | "mono";
  isSimulated?: boolean;
  filePath?: string;
  previewUrl?: string | null;
  storageId?: number;
  objectHandle?: number;
}
