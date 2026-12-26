import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import {
  INITIAL_CORE_SNAPSHOT,
  MEDIA_PAGE_SIZE,
  appendActivityEvent,
  appendNotification,
  applyCoreEvent,
  cancelCameraOperation,
  checkCapturePathStatus,
  clearDiagnosticLogs,
  clearNotificationsDb,
  connectCamera,
  deleteSavedPhoto,
  disconnectCamera,
  discoverDevices,
  exportSelectedPhotos,
  getAppPreferences,
  getCameraSnapshot,
  getCaptureSettings,
  getDiagnosticLogs,
  getSystemCompatibility,
  isTauriRuntime,
  listActivityEvents,
  listNotifications,
  listSavedPhotos,
  markAllNotificationsReadDb,
  movePhotosToFolder,
  openCaptureFolder,
  openPhotoFolder,
  readDeviceInfo,
  resolvePreviewAssetUrl,
  saveAppPreferences,
  saveMediaMetadata,
  subscribeCoreEvents,
  subscribeMediaLibraryChanges,
  switchBackend,
  triggerShutter,
  updateCaptureSettings,
} from "../services/cameraService";
import {
  appendTransferredMediaItem,
  canSelectCameraDevice,
  deriveCameraStatus,
  evaluateCameraInventory,
  formatUserFacingError,
  getCleanDeviceDisplayName,
  reconcileCameraSelection,
  resolveSelectedDevice,
  savedPhotoToMediaItem,
  shouldAutoConnectSingleCamera,
  shouldAutoNavigateToStudio,
  transferredPhotoToMediaItem,
  type CameraInventorySummary,
  type CameraStatusSummary,
} from "../services/cameraSelection";
import type {
  ActivityEvent,
  AppSettings,
  CameraDevice,
  CapturePathStatus,
  CaptureSettings,
  CoreEventEnvelope,
  CoreSnapshot,
  LogLevel,
  LogRecord,
  MediaCatalogSummary,
  MediaItem,
  NavDestination,
  NotificationItem,
  SystemCompatibilityReport,
  TransferState,
  WebcamStatus,
} from "../types/camera";

const SETTINGS_STORAGE_KEY = "tetherdesk.settings.v2";
const LEGACY_SETTINGS_STORAGE_KEY = "tetherdesk.settings.v1";
const CAPTURE_SETTINGS_CACHE_KEY = "tetherdesk.captureSettings.v1";

const DEFAULT_CAPTURE_SETTINGS: CaptureSettings = {
  captureDir: "Pictures\\TetherDesk\\Captures",
  transferMode: "all",
  sessionName: null,
};

function loadCachedCaptureSettings(): CaptureSettings {
  try {
    const raw = window.localStorage.getItem(CAPTURE_SETTINGS_CACHE_KEY);
    if (!raw) return DEFAULT_CAPTURE_SETTINGS;
    const parsed = JSON.parse(raw) as Partial<CaptureSettings>;
    return {
      captureDir: parsed.captureDir?.trim() || DEFAULT_CAPTURE_SETTINGS.captureDir,
      transferMode: parsed.transferMode ?? DEFAULT_CAPTURE_SETTINGS.transferMode,
      sessionName: parsed.sessionName ?? null,
    };
  } catch {
    return DEFAULT_CAPTURE_SETTINGS;
  }
}

function saveCachedCaptureSettings(cfg: CaptureSettings) {
  try {
    window.localStorage.setItem(CAPTURE_SETTINGS_CACHE_KEY, JSON.stringify(cfg));
  } catch {
    // Ignore storage quota errors
  }
}

const VALID_ROUTES: readonly NavDestination[] = [
  "home",
  "camera",
  "studio",
  "webcam",
  "media",
  "settings",
];

function parseHashRoute(): NavDestination {
  if (typeof window === "undefined") return "home";
  const cleaned = window.location.hash.replace(/^#\/?/, "").toLowerCase();
  if ((VALID_ROUTES as readonly string[]).includes(cleaned)) {
    return cleaned as NavDestination;
  }
  return "home";
}

const DEFAULT_SETTINGS: AppSettings = {
  theme: "light",
  autoDiscoverOnStart: true,
  showTechnicalDetails: true,
};

function loadSettings(): AppSettings {
  try {
    const raw = window.localStorage.getItem(SETTINGS_STORAGE_KEY);
    if (raw) {
      return { ...DEFAULT_SETTINGS, ...JSON.parse(raw) };
    }
    const legacy = window.localStorage.getItem(LEGACY_SETTINGS_STORAGE_KEY);
    if (legacy) {
      const parsed = JSON.parse(legacy) as Partial<AppSettings>;
      return {
        ...DEFAULT_SETTINGS,
        autoDiscoverOnStart:
          parsed.autoDiscoverOnStart ?? DEFAULT_SETTINGS.autoDiscoverOnStart,
        showTechnicalDetails:
          parsed.showTechnicalDetails ?? DEFAULT_SETTINGS.showTechnicalDetails,
        theme: "light",
      };
    }
    return DEFAULT_SETTINGS;
  } catch {
    return DEFAULT_SETTINGS;
  }
}

function nowTimeLabel(): string {
  return new Date().toLocaleTimeString([], {
    hour12: false,
    hour: "2-digit",
    minute: "2-digit",
  });
}

interface WorkstationContextValue {
  // Navigation & Layout
  activeNav: NavDestination;
  sidebarCollapsed: boolean;
  onNavigate: (destination: NavDestination) => void;
  onToggleSidebar: () => void;

  // Settings & Notifications
  settings: AppSettings;
  systemCompatibility: SystemCompatibilityReport | null;
  notifications: NotificationItem[];
  activities: ActivityEvent[];
  confirmClearLogsOpen: boolean;
  setConfirmClearLogsOpen: (open: boolean) => void;
  onUpdateSettings: (patch: Partial<AppSettings>) => void;
  onMarkAllRead: () => void;
  onClearNotifications: () => void;
  onNotify: (level: LogLevel, title: string, message: string) => void;

  // Camera Core State & Actions
  snapshot: CoreSnapshot;
  inventory: CameraInventorySummary;
  selectedDevice: CameraDevice | null;
  cameraStatus: CameraStatusSummary;
  activeDeviceName: string | null;
  logs: LogRecord[];
  isBusy: boolean;
  onRefreshDevices: () => void;
  onSelectCamera: (deviceId: string, openStudio?: boolean) => void;
  onConnectCamera: (deviceId?: string) => void;
  onDisconnectCamera: () => void;
  onCancelOperation: () => Promise<void>;
  onReadDeviceInfo: () => void;
  onTriggerShutter: () => Promise<void>;
  onSwitchBackend: (backendId: string) => void;
  onConfirmClearLogs: () => Promise<void>;

  // Transfer & Webcam State
  transferState: TransferState;
  transferProgress: number;
  webcamStatus: WebcamStatus;
  setWebcamStatus: (status: WebcamStatus) => void;

  // Media Library & Capture Settings
  mediaItems: MediaItem[];
  mediaTotalCount: number;
  mediaSummary: MediaCatalogSummary | null;
  mediaHasMore: boolean;
  isRefreshingMedia: boolean;
  isLoadingMoreMedia: boolean;
  captureSettings: CaptureSettings;
  capturePathStatus: CapturePathStatus | null;
  onRefreshMedia: () => Promise<void>;
  onLoadMoreMedia: () => Promise<void>;
  onToggleFlag: (id: string) => void;
  onToggleReject: (id: string) => void;
  onSetRating: (id: string, rating: number) => void;
  onSetFlagBatch: (ids: string[], flagged: boolean) => void;
  onSetRejectBatch: (ids: string[], rejected: boolean) => void;
  onSetRatingBatch: (ids: string[], rating: number) => void;
  onDeleteMedia: (id: string, deleteFromDisk?: boolean) => Promise<void>;
  onDeleteMediaBatch: (ids: string[], deleteFromDisk?: boolean) => Promise<void>;
  onMovePhotosToFolder: (filePaths: string[], folderName: string) => Promise<void>;
  onOpenPhotoFolder: (filePath: string) => Promise<void>;
  onExportPhotos: (
    filePaths: string[],
    destinationDir?: string,
    criteria?: string
  ) => Promise<void>;
  onUpdateCaptureSettings: (next: CaptureSettings) => Promise<void>;
  onOpenCaptureFolder: () => Promise<void>;
}

const WorkstationContext = createContext<WorkstationContextValue | null>(null);

export function useWorkstation(): WorkstationContextValue {
  const ctx = useContext(WorkstationContext);
  if (!ctx) {
    throw new Error("useWorkstation must be used within WorkstationProvider");
  }
  return ctx;
}

export function WorkstationProvider({ children }: { children: ReactNode }) {
  const [activeNav, setActiveNav] = useState<NavDestination>(parseHashRoute);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [settings, setSettings] = useState<AppSettings>(loadSettings);
  const [systemCompatibility, setSystemCompatibility] =
    useState<SystemCompatibilityReport | null>(null);
  const [confirmClearLogsOpen, setConfirmClearLogsOpen] = useState(false);

  const [snapshot, setSnapshot] = useState<CoreSnapshot>(INITIAL_CORE_SNAPSHOT);
  const [selectedDeviceId, setSelectedDeviceId] = useState<string | null>(null);
  const [logs, setLogs] = useState<LogRecord[]>([]);
  const [notifications, setNotifications] = useState<NotificationItem[]>([]);
  const [activities, setActivities] = useState<ActivityEvent[]>([]);
  const [mediaItems, setMediaItems] = useState<MediaItem[]>([]);
  const [mediaTotalCount, setMediaTotalCount] = useState(0);
  const [mediaSummary, setMediaSummary] =
    useState<MediaCatalogSummary | null>(null);
  const [mediaHasMore, setMediaHasMore] = useState(false);
  const [isRefreshingMedia, setIsRefreshingMedia] = useState(false);
  const [isLoadingMoreMedia, setIsLoadingMoreMedia] = useState(false);
  const [captureSettings, setCaptureSettings] = useState<CaptureSettings>(
    loadCachedCaptureSettings
  );
  const [capturePathStatus, setCapturePathStatus] =
    useState<CapturePathStatus | null>(null);
  const lastWarnedPathKeyRef = useRef<string | null>(null);
  const [isCommandBusy, setIsCommandBusy] = useState(false);

  const [transferState, setTransferState] = useState<TransferState>("waiting");
  const [transferProgress, setTransferProgress] = useState(0);
  const [webcamStatus, setWebcamStatus] = useState<WebcamStatus>("no_source");

  const transferTimersRef = useRef<number[]>([]);
  const recoveryInFlightRef = useRef(false);
  const snapshotRef = useRef<CoreSnapshot>(INITIAL_CORE_SNAPSHOT);
  const activeNavRef = useRef<NavDestination>(activeNav);
  const confirmClearLogsOpenRef = useRef<boolean>(confirmClearLogsOpen);
  const isBusyRef = useRef<boolean>(false);
  const isManagingDevicesRef = useRef<boolean>(false);
  const sidebarAutoHiddenRef = useRef<boolean>(false);
  const selectedDeviceIdRef = useRef<string | null>(selectedDeviceId);
  const lastAutoNavigatedDeviceIdRef = useRef<string | null>(null);
  const dismissedAutoStudioDeviceIdRef = useRef<string | null>(null);
  const autoConnectBlockedIdsRef = useRef<Set<string>>(new Set());
  const mediaDiskOffsetRef = useRef<number>(0);
  const mediaScanGenerationRef = useRef<number>(0);
  const mediaFolderRef = useRef<string | undefined>(undefined);
  const mediaHasMoreRef = useRef<boolean>(false);
  const isLoadingMoreMediaRef = useRef<boolean>(false);
  const seenTransferredIdsRef = useRef<Set<string>>(new Set());
  const suppressWatcherUntilRef = useRef<number>(0);
  const lastLowDiskWarnAtRef = useRef<number>(0);

  useEffect(() => {
    activeNavRef.current = activeNav;
    const expectedHash = `#/${activeNav}`;
    if (window.location.hash !== expectedHash) {
      window.history.replaceState(null, "", expectedHash);
    }
  }, [activeNav]);

  useEffect(() => {
    const onHashChange = () => {
      const next = parseHashRoute();
      if (next !== activeNavRef.current) {
        setActiveNav(next);
      }
    };
    window.addEventListener("hashchange", onHashChange);
    return () => window.removeEventListener("hashchange", onHashChange);
  }, []);

  useEffect(() => {
    confirmClearLogsOpenRef.current = confirmClearLogsOpen;
  }, [confirmClearLogsOpen]);

  useEffect(() => {
    selectedDeviceIdRef.current = selectedDeviceId;
  }, [selectedDeviceId]);

  useEffect(() => {
    isBusyRef.current = isCommandBusy || snapshot.activeOperation !== null;
  }, [isCommandBusy, snapshot.activeOperation]);

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", settings.theme);
    try {
      window.localStorage.setItem(
        SETTINGS_STORAGE_KEY,
        JSON.stringify(settings)
      );
    } catch {
      // Ignore storage errors
    }
  }, [settings]);

  useEffect(() => {
    return () => {
      transferTimersRef.current.forEach((id) => window.clearTimeout(id));
    };
  }, []);

  const pushActivity = useCallback(
    (
      kind: ActivityEvent["kind"],
      level: LogLevel,
      title: string,
      detail: string
    ) => {
      const entry: ActivityEvent = {
        id: `${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
        timestamp: nowTimeLabel(),
        kind,
        level,
        title,
        detail,
      };
      setActivities((prev) => [entry, ...prev.slice(0, 19)]);
      void appendActivityEvent(entry).catch(() => {});
    },
    []
  );

  const pushNotification = useCallback(
    (level: LogLevel, title: string, message: string) => {
      const entry: NotificationItem = {
        id: `${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
        timestamp: nowTimeLabel(),
        level,
        title,
        message,
        read: false,
      };
      setNotifications((prev) => [entry, ...prev.slice(0, 19)]);
      void appendNotification(entry).catch(() => {});
    },
    []
  );

  const syncLogs = useCallback(async () => {
    const nextLogs = await getDiagnosticLogs();
    setLogs(nextLogs);
  }, []);

  const refreshSavedMedia = useCallback(
    async (folder?: string) => {
      if (!isTauriRuntime()) return;
      const generation = ++mediaScanGenerationRef.current;
      const targetFolder = folder ?? mediaFolderRef.current;
      mediaFolderRef.current = targetFolder;
      seenTransferredIdsRef.current.clear();
      isLoadingMoreMediaRef.current = false;
      setIsLoadingMoreMedia(false);
      setIsRefreshingMedia(true);
      try {
        const page = await listSavedPhotos(targetFolder, 0, MEDIA_PAGE_SIZE);
        if (generation !== mediaScanGenerationRef.current) return;
        const diskItems = page.items.map((p) =>
          savedPhotoToMediaItem(p, resolvePreviewAssetUrl)
        );
        mediaDiskOffsetRef.current = page.offset + page.items.length;
        mediaHasMoreRef.current = page.hasMore;
        setMediaItems(diskItems);
        setMediaTotalCount(page.totalCount);
        setMediaSummary(page.summary ?? null);
        setMediaHasMore(page.hasMore);
      } catch (err) {
        if (generation !== mediaScanGenerationRef.current) return;
        const message = err instanceof Error ? err.message : String(err);
        pushNotification("warning", "Could not load saved photos", message);
      } finally {
        if (generation === mediaScanGenerationRef.current) {
          setIsRefreshingMedia(false);
        }
      }
    },
    [pushNotification]
  );

  const loadMoreSavedMedia = useCallback(async () => {
    if (
      !isTauriRuntime() ||
      !mediaHasMoreRef.current ||
      isLoadingMoreMediaRef.current
    ) {
      return;
    }
    const generation = mediaScanGenerationRef.current;
    const offset = mediaDiskOffsetRef.current;
    const targetFolder = mediaFolderRef.current;
    isLoadingMoreMediaRef.current = true;
    setIsLoadingMoreMedia(true);
    try {
      const page = await listSavedPhotos(targetFolder, offset, MEDIA_PAGE_SIZE);
      if (generation !== mediaScanGenerationRef.current) return;
      const nextItems = page.items.map((p) =>
        savedPhotoToMediaItem(p, resolvePreviewAssetUrl)
      );
      mediaDiskOffsetRef.current = page.offset + page.items.length;
      mediaHasMoreRef.current = page.hasMore;
      setMediaHasMore(page.hasMore);
      setMediaTotalCount(page.totalCount);
      if (page.summary) {
        setMediaSummary(page.summary);
      }
      setMediaItems((prev) => {
        if (nextItems.length === 0) return prev;
        const seenIds = new Set(prev.map((item) => item.id));
        const seenPaths = new Set(
          prev.map((item) => item.filePath).filter((p): p is string => Boolean(p))
        );
        const deduped = nextItems.filter((item) => {
          if (seenIds.has(item.id)) return false;
          if (item.filePath && seenPaths.has(item.filePath)) return false;
          return true;
        });
        return deduped.length > 0 ? [...prev, ...deduped] : prev;
      });
    } catch (err) {
      if (generation !== mediaScanGenerationRef.current) return;
      const message = err instanceof Error ? err.message : String(err);
      pushNotification("warning", "Could not load more photos", message);
    } finally {
      if (generation === mediaScanGenerationRef.current) {
        isLoadingMoreMediaRef.current = false;
        setIsLoadingMoreMedia(false);
      }
    }
  }, [pushNotification]);

  useEffect(() => {
    let cancelled = false;
    async function loadPersistedLibrary() {
      try {
        const [cfg, dbPrefs, dbActivities, dbNotifs] = await Promise.all([
          getCaptureSettings(),
          getAppPreferences().catch(() => null),
          listActivityEvents(20).catch(() => []),
          listNotifications(20).catch(() => []),
        ]);
        if (cancelled) return;

        setCaptureSettings(cfg);
        saveCachedCaptureSettings(cfg);

        if (dbPrefs) {
          setSettings((prev) => ({ ...prev, ...dbPrefs }));
        } else {
          void saveAppPreferences(settings).catch(() => {});
        }

        if (dbActivities.length > 0) {
          setActivities((prev) => (prev.length === 0 ? dbActivities : prev));
        }
        if (dbNotifs.length > 0) {
          setNotifications((prev) => (prev.length === 0 ? dbNotifs : prev));
        }

        if (isTauriRuntime() && !cancelled) {
          getSystemCompatibility()
            .then((compat) => {
              if (!compat || cancelled) return;
              setSystemCompatibility(compat);
              if (!compat.isSupported) {
                pushNotification(
                  "error",
                  "Unsupported Windows Version",
                  compat.warnings[0] ?? compat.summary
                );
              } else if (compat.missingMediaFeaturePack) {
                pushNotification(
                  "warning",
                  "Windows Media Feature Pack Required",
                  compat.warnings[0] ?? compat.summary
                );
              }
            })
            .catch(() => {});

          await refreshSavedMedia(cfg.captureDir);
        }
      } catch {
        // Non-fatal on startup
      }
    }
    void loadPersistedLibrary();
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [refreshSavedMedia]);

  const refreshCapturePathStatus = useCallback(async () => {
    if (!isTauriRuntime()) return;
    try {
      const status = await checkCapturePathStatus();
      setCapturePathStatus(status);
      if (!status.exists || !status.writable) {
        const warnKey = `${status.path}|${status.warning ?? ""}`;
        if (lastWarnedPathKeyRef.current !== warnKey) {
          lastWarnedPathKeyRef.current = warnKey;
          pushNotification(
            "warning",
            "Save destination unavailable",
            status.warning ??
              `Save folder ${status.path} was deleted, moved, or is not writable.`
          );
        }
      } else {
        lastWarnedPathKeyRef.current = null;
      }
    } catch {
      // Non-fatal
    }
  }, [pushNotification]);

  // Monitor capture destination health on startup, settings change, window focus, and periodically in Studio.
  useEffect(() => {
    if (!isTauriRuntime()) return;
    void refreshCapturePathStatus();

    const onFocus = () => {
      void refreshCapturePathStatus();
    };
    window.addEventListener("focus", onFocus);

    const intervalId =
      activeNav === "studio"
        ? window.setInterval(() => {
            void refreshCapturePathStatus();
          }, 5000)
        : null;

    return () => {
      window.removeEventListener("focus", onFocus);
      if (intervalId !== null) {
        window.clearInterval(intervalId);
      }
    };
  }, [activeNav, captureSettings.captureDir, captureSettings.sessionName, refreshCapturePathStatus]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let cancelled = false;
    let unlisten: (() => void) | null = null;

    void subscribeMediaLibraryChanges((evt) => {
      if (cancelled) return;
      if (Date.now() < suppressWatcherUntilRef.current) {
        return;
      }
      void refreshSavedMedia(evt.captureDir);
    }).then((fn) => {
      if (cancelled) {
        fn();
      } else {
        unlisten = fn;
      }
    });

    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [refreshSavedMedia]);

  const handleToggleSidebar = useCallback(() => {
    sidebarAutoHiddenRef.current = false;
    setSidebarCollapsed((prev) => !prev);
  }, []);

  const handleNavigate = useCallback((destination: NavDestination) => {
    if (activeNavRef.current === "studio" && destination !== "studio") {
      dismissedAutoStudioDeviceIdRef.current = selectedDeviceIdRef.current;
      if (sidebarAutoHiddenRef.current) {
        sidebarAutoHiddenRef.current = false;
        setSidebarCollapsed(false);
      }
    }
    isManagingDevicesRef.current = destination === "camera";
    setActiveNav(destination);
  }, []);

  const commitAuthoritativeSnapshot = useCallback((next: CoreSnapshot) => {
    if (next.sequence >= snapshotRef.current.sequence) {
      snapshotRef.current = next;
      setSnapshot(next);
    }
    const reconciled = reconcileCameraSelection(
      selectedDeviceIdRef.current,
      next.devices
    );
    if (reconciled.nextSelectedId !== selectedDeviceIdRef.current) {
      selectedDeviceIdRef.current = reconciled.nextSelectedId;
      setSelectedDeviceId(reconciled.nextSelectedId);
    }
  }, []);

  const recoverSnapshot = useCallback(async () => {
    if (recoveryInFlightRef.current) return;
    recoveryInFlightRef.current = true;
    try {
      const fresh = await getCameraSnapshot();
      commitAuthoritativeSnapshot(fresh);
      await syncLogs();
    } finally {
      recoveryInFlightRef.current = false;
    }
  }, [commitAuthoritativeSnapshot, syncLogs]);

  useEffect(() => {
    let cancelled = false;
    let snapshotLoaded = false;
    let bufferedEvents: CoreEventEnvelope[] = [];
    let unlisten: (() => void) | null = null;

    function handleIncomingEnvelope(envelope: CoreEventEnvelope) {
      if (cancelled) return;
      if (!snapshotLoaded) {
        bufferedEvents.push(envelope);
        return;
      }

      const prev = snapshotRef.current;
      const result = applyCoreEvent(prev, envelope);

      if (result.needsRecovery) {
        void recoverSnapshot();
        return;
      }

      if (result.snapshot === prev) {
        return;
      }

      snapshotRef.current = result.snapshot;
      setSnapshot(result.snapshot);

      const appliedDevicesUpdate =
        result.snapshot.sequence > prev.sequence &&
        envelope.event.type === "devicesUpdated"
          ? {
              devices: envelope.event.devices,
              addedIds: envelope.event.addedIds,
              removedIds: envelope.event.removedIds,
            }
          : null;

      const notifyUnexpectedDisconnect =
        result.snapshot.connection.unexpectedDisconnect &&
        !prev.connection.unexpectedDisconnect;

      if (appliedDevicesUpdate) {
        const { devices: nextDevices, addedIds, removedIds } =
          appliedDevicesUpdate;

        for (const removedId of removedIds) {
          autoConnectBlockedIdsRef.current.delete(removedId);
        }
        if (
          lastAutoNavigatedDeviceIdRef.current &&
          removedIds.includes(lastAutoNavigatedDeviceIdRef.current)
        ) {
          lastAutoNavigatedDeviceIdRef.current = null;
        }
        if (
          dismissedAutoStudioDeviceIdRef.current &&
          removedIds.includes(dismissedAutoStudioDeviceIdRef.current)
        ) {
          dismissedAutoStudioDeviceIdRef.current = null;
        }

        const reconciled = reconcileCameraSelection(
          selectedDeviceIdRef.current,
          nextDevices
        );
        if (reconciled.nextSelectedId !== selectedDeviceIdRef.current) {
          selectedDeviceIdRef.current = reconciled.nextSelectedId;
          setSelectedDeviceId(reconciled.nextSelectedId);
        }

        if (addedIds.length > 0) {
          const newlyAdded = nextDevices.find((d) => d.id === addedIds[0]);
          if (newlyAdded) {
            pushActivity(
              "connection",
              "info",
              "Camera detected",
              getCleanDeviceDisplayName(newlyAdded)
            );
          }
        }

        if (reconciled.invalidated) {
          pushActivity(
            "connection",
            "warning",
            "Camera disconnected",
            "The selected camera was unplugged."
          );
        }

        const autoStudioCandidateId = shouldAutoNavigateToStudio({
          addedIds,
          devices: nextDevices,
          activeNav: activeNavRef.current,
          settingsOpen:
            activeNavRef.current === "settings" || confirmClearLogsOpenRef.current,
          isBusy: isBusyRef.current,
          isManagingDevices: isManagingDevicesRef.current,
          lastAutoNavigatedDeviceId: lastAutoNavigatedDeviceIdRef.current,
          dismissedAutoStudioDeviceId: dismissedAutoStudioDeviceIdRef.current,
        });

        if (autoStudioCandidateId) {
          lastAutoNavigatedDeviceIdRef.current = autoStudioCandidateId;
          selectedDeviceIdRef.current = autoStudioCandidateId;
          setSelectedDeviceId(autoStudioCandidateId);
          setActiveNav("studio");
          sidebarAutoHiddenRef.current = true;
          setSidebarCollapsed(true);
        }
      }

      if (notifyUnexpectedDisconnect) {
        setTransferState("disconnected");
        setTransferProgress(0);
        pushNotification(
          "warning",
          "Camera disconnected",
          "Camera disconnected. Reconnect it to continue."
        );
        pushActivity(
          "connection",
          "warning",
          "Camera disconnected",
          "USB camera was unplugged."
        );
      }

      if (envelope.event.type === "transferStatusChanged") {
        const { state, progress } = envelope.event;
        transferTimersRef.current.forEach((id) => window.clearTimeout(id));
        transferTimersRef.current = [];
        setTransferState(state);
        setTransferProgress(progress);
        if (state === "completed") {
          const resetTimer = window.setTimeout(() => {
            setTransferState("waiting");
            setTransferProgress(0);
          }, 3200);
          transferTimersRef.current = [resetTimer];
        }
      }

      if (envelope.event.type === "photoTransferred") {
        suppressWatcherUntilRef.current = Date.now() + 1200;
        const incoming = transferredPhotoToMediaItem(
          envelope.event.photo,
          resolvePreviewAssetUrl
        );
        setMediaItems((prev) => {
          const res = appendTransferredMediaItem(prev, incoming);
          return res.items;
        });
        if (!seenTransferredIdsRef.current.has(incoming.id)) {
          seenTransferredIdsRef.current.add(incoming.id);
          mediaDiskOffsetRef.current += 1;
          setMediaTotalCount((prev) => prev + 1);
        }
        if (
          envelope.event.photo.storageWarning &&
          Date.now() - lastLowDiskWarnAtRef.current > 30_000
        ) {
          lastLowDiskWarnAtRef.current = Date.now();
          pushNotification(
            "warning",
            "Low disk space",
            envelope.event.photo.storageWarning
          );
        }
        pushActivity(
          "transfer",
          "success",
          `Transferred ${incoming.filename}`,
          `Saved to ${incoming.folder}.`
        );
      }

      void syncLogs();
    }

    async function bootstrap() {
      unlisten = await subscribeCoreEvents(handleIncomingEnvelope);
      if (cancelled) {
        unlisten();
        return;
      }

      const initial = await getCameraSnapshot();
      if (cancelled) return;

      let reconciled = initial;
      let needsRecovery = false;
      for (const env of bufferedEvents) {
        if (env.sequence <= reconciled.sequence) {
          continue;
        }
        const applied = applyCoreEvent(reconciled, env);
        if (applied.needsRecovery) {
          needsRecovery = true;
          break;
        }
        reconciled = applied.snapshot;
      }
      bufferedEvents = [];
      snapshotLoaded = true;
      commitAuthoritativeSnapshot(reconciled);
      await syncLogs();

      if (needsRecovery) {
        await recoverSnapshot();
      }

      if (settings.autoDiscoverOnStart && isTauriRuntime() && !cancelled) {
        setIsCommandBusy(true);
        try {
          const discovered = await discoverDevices();
          if (!cancelled) {
            commitAuthoritativeSnapshot(discovered);
            await syncLogs();
          }
        } finally {
          if (!cancelled) setIsCommandBusy(false);
        }
      }
    }

    void bootstrap();
    return () => {
      cancelled = true;
      unlisten?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function runAction(
    action: () => Promise<CoreSnapshot>,
    onDone?: (result: CoreSnapshot) => void
  ) {
    setIsCommandBusy(true);
    try {
      const result = await action();
      commitAuthoritativeSnapshot(result);
      await syncLogs();
      onDone?.(result);
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      pushNotification("error", "Operation failed", message);
    } finally {
      setIsCommandBusy(false);
    }
  }

  function handleRefreshDevices() {
    isManagingDevicesRef.current = activeNavRef.current === "camera";
    void runAction(discoverDevices, (res) => {
      const err = formatUserFacingError(res.backendError ?? res.operationError);
      if (err) {
        pushNotification("error", err.title, err.message);
        pushActivity("connection", "error", err.title, err.message);
      } else if (res.devices.length > 0) {
        pushActivity(
          "connection",
          "info",
          "Camera detected",
          res.devices.length === 1
            ? getCleanDeviceDisplayName(res.devices[0])
            : `${res.devices.length} imaging devices detected.`
        );
      }
    });
  }

  function handleSelectCamera(deviceId: string, openStudio = false) {
    const target = snapshot.devices.find((d) => d.id === deviceId);
    if (!target || !canSelectCameraDevice(target)) {
      return;
    }
    selectedDeviceIdRef.current = deviceId;
    setSelectedDeviceId(deviceId);
    dismissedAutoStudioDeviceIdRef.current = null;
    if (openStudio) {
      isManagingDevicesRef.current = false;
      setActiveNav("studio");
    }
  }

  function handleConnectCamera(deviceId?: string) {
    const resolvedId = deviceId ?? selectedDeviceIdRef.current ?? undefined;
    void runAction(
      () => connectCamera(resolvedId),
      (res) => {
        const rawErr =
          res.connection.lastError ?? res.backendError ?? res.operationError;
        const err = formatUserFacingError(rawErr);
        if (err && res.connection.state !== "connected") {
          pushNotification("error", err.title, err.message);
          pushActivity("connection", "error", err.title, err.message);
        } else if (res.connection.state === "connected") {
          const connectedId =
            res.connection.activeDevice?.id ?? resolvedId ?? null;
          if (connectedId) {
            selectedDeviceIdRef.current = connectedId;
            setSelectedDeviceId(connectedId);
          }
          const name =
            res.connection.deviceInfo?.model ??
            (res.connection.activeDevice
              ? getCleanDeviceDisplayName(res.connection.activeDevice)
              : "Camera");
          if (activeNavRef.current === "studio") {
            sidebarAutoHiddenRef.current = true;
            setSidebarCollapsed(true);
          }
          setTransferState("waiting");
          setTransferProgress(0);
          pushNotification("success", "Camera connected", `${name} is ready.`);
        }
      }
    );
  }

  function handleDisconnectCamera() {
    const activeId =
      snapshotRef.current.connection.activeDevice?.id ??
      selectedDeviceIdRef.current;
    if (activeId) {
      autoConnectBlockedIdsRef.current.add(activeId);
    }
    void runAction(disconnectCamera, () => {
      pushNotification(
        "info",
        "Camera disconnected",
        "The camera session was closed cleanly."
      );
      pushActivity(
        "connection",
        "info",
        "Camera disconnected",
        "Camera session closed."
      );
    });
  }

  async function handleCancelOperation() {
    await cancelCameraOperation();
  }

  async function handleTriggerShutter() {
    try {
      await triggerShutter();
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      pushNotification("warning", "Remote shutter unavailable", message);
    }
  }

  function handleReadDeviceInfo() {
    void runAction(readDeviceInfo, (res) => {
      const err = formatUserFacingError(res.operationError);
      if (err) {
        pushNotification("warning", err.title, err.message);
      }
    });
  }

  function handleSwitchBackend(backendId: string) {
    void runAction(
      () => switchBackend(backendId),
      (res) => {
        const err = formatUserFacingError(res.backendError ?? res.operationError);
        if (err) {
          pushNotification("error", err.title, err.message);
        }
      }
    );
  }

  async function handleConfirmClearLogs() {
    setConfirmClearLogsOpen(false);
    const nextLogs = await clearDiagnosticLogs();
    setLogs(nextLogs);
  }

  function handleUpdateSettings(patch: Partial<AppSettings>) {
    setSettings((prev) => {
      const next = { ...prev, ...patch };
      void saveAppPreferences(next).catch(() => {});
      return next;
    });
  }

  function handleSetFlagBatch(ids: string[], flagged: boolean) {
    const idSet = new Set(ids);
    const affected = mediaItems.filter((item) => idSet.has(item.id));
    if (affected.length === 0) return;

    setMediaItems((prev) =>
      prev.map((item) =>
        idSet.has(item.id)
          ? { ...item, flagged, rejected: flagged ? false : Boolean(item.rejected) }
          : item
      )
    );
    for (const item of affected) {
      if (item.filePath && !item.isSimulated) {
        const nextRejected = flagged ? false : Boolean(item.rejected);
        void saveMediaMetadata(
          item.filePath,
          item.rating,
          flagged,
          item.folder,
          nextRejected
        ).catch(() => {});
      }
    }
  }

  function handleSetRejectBatch(ids: string[], rejected: boolean) {
    const idSet = new Set(ids);
    const affected = mediaItems.filter((item) => idSet.has(item.id));
    if (affected.length === 0) return;

    setMediaItems((prev) =>
      prev.map((item) =>
        idSet.has(item.id)
          ? { ...item, rejected, flagged: rejected ? false : item.flagged }
          : item
      )
    );
    for (const item of affected) {
      if (item.filePath && !item.isSimulated) {
        const nextFlagged = rejected ? false : item.flagged;
        void saveMediaMetadata(
          item.filePath,
          item.rating,
          nextFlagged,
          item.folder,
          rejected
        ).catch(() => {});
      }
    }
  }

  function handleSetRatingBatch(ids: string[], rating: number) {
    const idSet = new Set(ids);
    const affected = mediaItems.filter((item) => idSet.has(item.id));
    if (affected.length === 0) return;

    setMediaItems((prev) =>
      prev.map((item) => (idSet.has(item.id) ? { ...item, rating } : item))
    );
    for (const item of affected) {
      if (item.filePath && !item.isSimulated) {
        void saveMediaMetadata(
          item.filePath,
          rating,
          item.flagged,
          item.folder,
          Boolean(item.rejected)
        ).catch(() => {});
      }
    }
  }

  function handleToggleFlag(id: string) {
    const existing = mediaItems.find((item) => item.id === id);
    if (!existing) return;
    handleSetFlagBatch([id], !existing.flagged);
  }

  function handleToggleReject(id: string) {
    const existing = mediaItems.find((item) => item.id === id);
    if (!existing) return;
    handleSetRejectBatch([id], !existing.rejected);
  }

  function handleSetRating(id: string, rating: number) {
    handleSetRatingBatch([id], rating);
  }

  async function handleDeleteMedia(id: string, deleteFromDisk = false) {
    const target = mediaItems.find((m) => m.id === id);
    if (!target) return;

    if (deleteFromDisk && target.filePath && !target.isSimulated) {
      try {
        suppressWatcherUntilRef.current = Date.now() + 1200;
        await deleteSavedPhoto(target.filePath, true);
        setMediaItems((prev) => prev.filter((item) => item.id !== id));
        if (mediaDiskOffsetRef.current > 0) {
          mediaDiskOffsetRef.current -= 1;
        }
        setMediaTotalCount((prev) => Math.max(0, prev - 1));
        pushActivity("media", "info", "Moved to Recycle Bin", target.filename);
      } catch (err) {
        const message = err instanceof Error ? err.message : String(err);
        pushNotification("error", "Could not delete file", message);
      }
      return;
    }

    setMediaItems((prev) => prev.filter((item) => item.id !== id));
    setMediaTotalCount((prev) => Math.max(0, prev - 1));
    pushActivity("media", "info", "Photo removed", target.filename);
  }

  async function handleDeleteMediaBatch(
    ids: string[],
    deleteFromDisk = false
  ) {
    const idSet = new Set(ids);
    const targets = mediaItems.filter((m) => idSet.has(m.id));
    if (targets.length === 0) return;

    const removedIds = new Set<string>();
    let failedCount = 0;

    if (deleteFromDisk) {
      suppressWatcherUntilRef.current = Date.now() + 1800;
      for (const target of targets) {
        if (target.filePath && !target.isSimulated) {
          try {
            await deleteSavedPhoto(target.filePath, true);
            removedIds.add(target.id);
          } catch {
            failedCount += 1;
          }
        } else {
          removedIds.add(target.id);
        }
      }
    } else {
      for (const target of targets) {
        removedIds.add(target.id);
      }
    }

    if (removedIds.size > 0) {
      setMediaItems((prev) => prev.filter((item) => !removedIds.has(item.id)));
      if (deleteFromDisk) {
        mediaDiskOffsetRef.current = Math.max(
          0,
          mediaDiskOffsetRef.current - removedIds.size
        );
      }
      setMediaTotalCount((prev) => Math.max(0, prev - removedIds.size));
      pushActivity(
        "media",
        "info",
        deleteFromDisk ? "Moved to Recycle Bin" : "Removed from Library",
        removedIds.size === 1
          ? targets.find((t) => removedIds.has(t.id))?.filename ?? "1 photo"
          : `${removedIds.size} photos`
      );
    }

    if (failedCount > 0) {
      pushNotification(
        "error",
        "Some files could not be deleted",
        `${failedCount} photo${failedCount === 1 ? "" : "s"} could not be moved to the Recycle Bin.`
      );
    }
  }

  async function handleMovePhotosToFolder(
    filePaths: string[],
    folderName: string
  ) {
    try {
      suppressWatcherUntilRef.current = Date.now() + 1800;
      const res = await movePhotosToFolder(filePaths, folderName);
      await refreshSavedMedia(captureSettings.captureDir);
      pushNotification(
        "success",
        "Moved to session folder",
        `Moved ${res.movedCount} photo${res.movedCount === 1 ? "" : "s"} to /${res.folderName}.`
      );
      pushActivity(
        "media",
        "success",
        `Moved ${res.movedCount} photo${res.movedCount === 1 ? "" : "s"}`,
        `Folder: ${res.folderName}`
      );
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      pushNotification("error", "Could not move photos", message);
      throw err instanceof Error ? err : new Error(message);
    }
  }

  async function handleOpenPhotoFolder(filePath: string) {
    try {
      await openPhotoFolder(filePath);
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      pushNotification("warning", "Could not open folder", message);
    }
  }

  async function handleUpdateCaptureSettings(next: CaptureSettings) {
    try {
      const saved = await updateCaptureSettings(next);
      const dirChanged = saved.captureDir !== captureSettings.captureDir;
      setCaptureSettings(saved);
      saveCachedCaptureSettings(saved);
      void refreshCapturePathStatus();
      if (dirChanged) {
        await refreshSavedMedia(saved.captureDir);
      }
      pushNotification(
        "success",
        "Capture settings saved",
        dirChanged
          ? `New photos will save to ${saved.captureDir}`
          : "Capture settings updated."
      );
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      pushNotification("error", "Could not save capture settings", message);
      throw err instanceof Error ? err : new Error(message);
    }
  }

  async function handleOpenCaptureFolder() {
    try {
      await openCaptureFolder();
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      pushNotification("warning", "Could not open capture folder", message);
    }
  }

  async function handleExportPhotos(
    filePaths: string[],
    destinationDir?: string,
    criteria?: string
  ) {
    try {
      const res = await exportSelectedPhotos(
        filePaths,
        destinationDir,
        true,
        criteria
      );
      if (res.storageWarning) {
        pushNotification("warning", "Low disk space", res.storageWarning);
      }
      pushNotification(
        "success",
        "Export complete",
        `Exported ${res.exportedCount} photo${res.exportedCount === 1 ? "" : "s"} to ${res.destinationDir}.`
      );
      pushActivity(
        "media",
        "success",
        `Exported ${res.exportedCount} photo${res.exportedCount === 1 ? "" : "s"}`,
        res.destinationDir
      );
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      pushNotification("error", "Export failed", message);
    }
  }

  const isBusy = isCommandBusy || snapshot.activeOperation !== null;

  // Monitor capture destination health on startup, settings change, window focus, and periodically in Studio.
  useEffect(() => {
    if (!isTauriRuntime()) return;
    void refreshCapturePathStatus();

    const onFocus = () => {
      void refreshCapturePathStatus();
    };
    window.addEventListener("focus", onFocus);

    const intervalId =
      activeNav === "studio"
        ? window.setInterval(() => {
            void refreshCapturePathStatus();
          }, 5000)
        : null;

    return () => {
      window.removeEventListener("focus", onFocus);
      if (intervalId !== null) {
        window.clearInterval(intervalId);
      }
    };
  }, [activeNav, captureSettings.captureDir, captureSettings.sessionName, refreshCapturePathStatus]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    const candidate = shouldAutoConnectSingleCamera({
      snapshot,
      isBusy,
      blockedDeviceIds: autoConnectBlockedIdsRef.current,
    });
    if (!candidate) return;

    autoConnectBlockedIdsRef.current.add(candidate.id);
    selectedDeviceIdRef.current = candidate.id;
    setSelectedDeviceId(candidate.id);

    // If the camera was already powered on when reopening TetherDesk (or plugged in while on Home),
    // automatically open Studio mode unless the user explicitly navigated away or is managing devices/settings.
    const canEnterStudio =
      activeNavRef.current !== "studio" &&
      activeNavRef.current !== "camera" &&
      activeNavRef.current !== "settings" &&
      !isManagingDevicesRef.current &&
      !confirmClearLogsOpenRef.current &&
      lastAutoNavigatedDeviceIdRef.current !== candidate.id &&
      dismissedAutoStudioDeviceIdRef.current !== candidate.id;

    if (canEnterStudio) {
      lastAutoNavigatedDeviceIdRef.current = candidate.id;
      setActiveNav("studio");
      sidebarAutoHiddenRef.current = true;
      setSidebarCollapsed(true);
    }

    handleConnectCamera(candidate.id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [snapshot, isBusy]);

  const inventory = evaluateCameraInventory(snapshot.devices);
  const selectedDevice = resolveSelectedDevice(
    selectedDeviceId,
    snapshot.devices,
    snapshot.connection.activeDevice
  );
  const cameraStatus = deriveCameraStatus(snapshot, selectedDevice);
  const activeDeviceName =
    snapshot.connection.deviceInfo?.model ??
    (selectedDevice
      ? getCleanDeviceDisplayName(selectedDevice)
      : inventory.totalCount > 1
        ? `${inventory.totalCount} cameras`
        : snapshot.devices[0]
          ? getCleanDeviceDisplayName(snapshot.devices[0])
          : null);

  const value: WorkstationContextValue = {
    activeNav,
    sidebarCollapsed,
    onNavigate: handleNavigate,
    onToggleSidebar: handleToggleSidebar,
    settings,
    systemCompatibility,
    notifications,
    activities,
    confirmClearLogsOpen,
    setConfirmClearLogsOpen,
    onUpdateSettings: handleUpdateSettings,
    onMarkAllRead: () => {
      setNotifications((prev) => prev.map((n) => ({ ...n, read: true })));
      void markAllNotificationsReadDb().catch(() => {});
    },
    onClearNotifications: () => {
      setNotifications([]);
      void clearNotificationsDb().catch(() => {});
    },
    onNotify: pushNotification,
    snapshot,
    inventory,
    selectedDevice,
    cameraStatus,
    activeDeviceName,
    logs,
    isBusy,
    onRefreshDevices: handleRefreshDevices,
    onSelectCamera: handleSelectCamera,
    onConnectCamera: handleConnectCamera,
    onDisconnectCamera: handleDisconnectCamera,
    onCancelOperation: handleCancelOperation,
    onReadDeviceInfo: handleReadDeviceInfo,
    onTriggerShutter: handleTriggerShutter,
    onSwitchBackend: handleSwitchBackend,
    onConfirmClearLogs: handleConfirmClearLogs,
    transferState,
    transferProgress,
    webcamStatus,
    setWebcamStatus,
    mediaItems,
    mediaTotalCount: Math.max(mediaTotalCount, mediaItems.length),
    mediaSummary,
    mediaHasMore,
    isRefreshingMedia,
    isLoadingMoreMedia,
    captureSettings,
    capturePathStatus,
    onRefreshMedia: () => refreshSavedMedia(captureSettings.captureDir),
    onLoadMoreMedia: loadMoreSavedMedia,
    onToggleFlag: handleToggleFlag,
    onToggleReject: handleToggleReject,
    onSetRating: handleSetRating,
    onSetFlagBatch: handleSetFlagBatch,
    onSetRejectBatch: handleSetRejectBatch,
    onSetRatingBatch: handleSetRatingBatch,
    onDeleteMedia: handleDeleteMedia,
    onDeleteMediaBatch: handleDeleteMediaBatch,
    onMovePhotosToFolder: handleMovePhotosToFolder,
    onOpenPhotoFolder: handleOpenPhotoFolder,
    onExportPhotos: handleExportPhotos,
    onUpdateCaptureSettings: handleUpdateCaptureSettings,
    onOpenCaptureFolder: handleOpenCaptureFolder,
  };

  return (
    <WorkstationContext.Provider value={value}>
      {children}
    </WorkstationContext.Provider>
  );
}
