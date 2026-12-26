import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type {
  CameraDevice,
  CapturePathStatus,
  CoreSnapshot,
  LogLevel,
  MediaItem,
  NavDestination,
  TransferState,
} from "../types/camera";
import { ConnectionStatusBadge } from "../components/ConnectionStatusBadge";
import { ClippingOverlay } from "../components/ClippingOverlay";
import { RgbHistogram } from "../components/RgbHistogram";
import {
  INACTIVE_COMPARE_STATE,
  applyPointerDeltaToNormalizedPan,
  computeZoomTowardCursorPan,
  deriveCameraStatus,
  enterCompareMode,
  exitCompareMode,
  formatUserFacingError,
  getCleanDeviceDisplayName,
  normalizedPanToPixels,
  reconcileCompareMode,
  selectCompareCandidate,
  setCompareReference,
  stackRawJpegMediaItems,
  stepCompareCandidate,
  type CompareActiveSide,
  type CompareModeState,
  type NormalizedPan,
  type PanelImageGeometry,
  type StudioFilmstripEntry,
} from "../services/cameraSelection";
import { CollapsibleSection, EmptyState } from "../components/WorkstationUI";
import {
  getSessionNotes,
  pickFolder,
  saveSessionNote,
} from "../services/cameraService";
import {
  AlertCircleIcon,
  ArrowRightIcon,
  BatteryIcon,
  CameraIcon,
  CheckCircleIcon,
  ChevronDownIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  ColumnsIcon,
  ExternalLinkIcon,
  FlagIcon,
  FolderIcon,
  GridIcon,
  ImageIcon,
  PanelBottomIcon,
  PanelRightIcon,
  RefreshIcon,
  SdCardIcon,
  ZoomInIcon,
  ZoomOutIcon,
} from "../components/Icons";

interface StudioScreenProps {
  snapshot: CoreSnapshot;
  selectedDevice: CameraDevice | null;
  isAmbiguous: boolean;
  isBusy: boolean;
  items: MediaItem[];
  captureDir: string;
  capturePathStatus?: CapturePathStatus | null;
  sessionName: string;
  transferState: TransferState;
  transferProgress: number;
  onConnectDevice: (deviceId?: string) => void;
  onDisconnect: () => void;
  onCancelOperation: () => void;
  onTriggerShutter?: () => Promise<void>;
  onSetFlagBatch: (ids: string[], flagged: boolean) => void;
  onSetRejectBatch: (ids: string[], rejected: boolean) => void;
  onSetRatingBatch: (ids: string[], rating: number) => void;
  onNotify?: (level: LogLevel, title: string, message: string) => void;
  onChangeCaptureDir: (dir: string) => Promise<void>;
  onOpenCaptureFolder: () => void;
  onChangeSessionName: (name: string) => void;
  onNavigate: (destination: NavDestination) => void;
}

const SESSION_NOTES_STORAGE_KEY = "tetherdesk.sessionNotes.v1";

function loadSessionNotesMap(): Record<string, string> {
  try {
    const raw = window.localStorage.getItem(SESSION_NOTES_STORAGE_KEY);
    return raw ? (JSON.parse(raw) as Record<string, string>) : {};
  } catch {
    return {};
  }
}

function saveSessionNotesMap(map: Record<string, string>) {
  try {
    window.localStorage.setItem(SESSION_NOTES_STORAGE_KEY, JSON.stringify(map));
  } catch {
    // Ignore storage quota errors
  }
}

type PreviewFitMode = "fit" | "fill" | "zoom";
type FilmstripFilter = "all" | "picked" | "rated" | "rejected";

function getTransferPresentation(state: TransferState): {
  label: string;
  tone: "neutral" | "busy" | "success" | "error";
  detail: string;
} {
  switch (state) {
    case "waiting":
      return {
        label: "Waiting for image",
        tone: "neutral",
        detail: "Press the physical shutter on your camera to capture.",
      };
    case "detected":
      return {
        label: "Detecting new photograph",
        tone: "busy",
        detail: "New photograph detected on camera. Reading metadata…",
      };
    case "transferring":
      return {
        label: "Receiving photograph",
        tone: "busy",
        detail: "Transferring original image from camera over USB/PTP…",
      };
    case "saving":
      return {
        label: "Saving photograph",
        tone: "busy",
        detail: "Validating payload and saving photograph locally…",
      };
    case "completed":
      return {
        label: "Transfer complete",
        tone: "success",
        detail: "Photograph saved and ready for review.",
      };
    case "failed":
      return {
        label: "Transfer failed",
        tone: "error",
        detail:
          "Check the USB cable and camera power. Your photo remains safely on the camera card.",
      };
    case "disconnected":
      return {
        label: "Camera disconnected",
        tone: "error",
        detail:
          "Camera disconnected. Reconnect it via USB and connect in Studio to resume shooting.",
      };
  }
}

export function StudioScreen({
  snapshot,
  selectedDevice,
  isAmbiguous,
  isBusy,
  items,
  captureDir,
  capturePathStatus,
  sessionName,
  transferState,
  transferProgress,
  onConnectDevice,
  onDisconnect,
  onCancelOperation,
  onTriggerShutter,
  onSetFlagBatch,
  onSetRejectBatch,
  onSetRatingBatch,
  onNotify,
  onChangeCaptureDir,
  onOpenCaptureFolder,
  onChangeSessionName,
  onNavigate,
}: StudioScreenProps) {
  const [selectedId, setSelectedId] = useState<string | null>(
    items[0]?.id ?? null
  );
  const [compareState, setCompareState] = useState<CompareModeState>(
    INACTIVE_COMPARE_STATE
  );
  const [filmstripFilter, setFilmstripFilter] =
    useState<FilmstripFilter>("all");
  const [stackPairs, setStackPairs] = useState(true);
  const [autoAdvance, setAutoAdvance] = useState(false);
  const [showClipping, setShowClipping] = useState(false);
  const [fitMode, setFitMode] = useState<PreviewFitMode>("fit");
  const [zoomPercent, setZoomPercent] = useState(100);
  const [normalizedPan, setNormalizedPan] = useState<NormalizedPan>({
    x: 0,
    y: 0,
  });
  const [isPanning, setIsPanning] = useState(false);
  const normalizedPanRef = useRef<NormalizedPan>({ x: 0, y: 0 });
  const rafPanRef = useRef<number | null>(null);
  const panDragRef = useRef<{
    pointerId: number;
    panel: "single" | CompareActiveSide;
    startX: number;
    startY: number;
    originPan: NormalizedPan;
  } | null>(null);

  const singleCanvasRef = useRef<HTMLDivElement | null>(null);
  const singleFrameRef = useRef<HTMLDivElement | null>(null);
  const refPanelRef = useRef<HTMLDivElement | null>(null);
  const refFrameRef = useRef<HTMLDivElement | null>(null);
  const candPanelRef = useRef<HTMLDivElement | null>(null);
  const candFrameRef = useRef<HTMLDivElement | null>(null);

  const [panelSizes, setPanelSizes] = useState<{
    single: { width: number; height: number };
    reference: { width: number; height: number };
    candidate: { width: number; height: number };
  }>({
    single: { width: 800, height: 520 },
    reference: { width: 420, height: 480 },
    candidate: { width: 420, height: 480 },
  });
  const imageDimsRef = useRef<Record<string, { width: number; height: number }>>(
    {}
  );
  const [, setImageDimsVersion] = useState(0);

  const filmstripItemRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const [showGrid, setShowGrid] = useState(false);
  const [panelOpen, setPanelOpen] = useState(true);
  const [filmstripOpen, setFilmstripOpen] = useState(true);
  const [failedPreviewIds, setFailedPreviewIds] = useState<Record<string, boolean>>({});
  const [lastTopItemId, setLastTopItemId] = useState<string | null>(
    items[0]?.id ?? null
  );
  const [sessionDraft, setSessionDraft] = useState(sessionName);
  const [isChangingCaptureDir, setIsChangingCaptureDir] = useState(false);
  const [isTriggeringShutter, setIsTriggeringShutter] = useState(false);
  const [notesMap, setNotesMap] = useState<Record<string, string>>(
    loadSessionNotesMap
  );
  const noteSaveTimerRef = useRef<number | null>(null);

  useEffect(() => {
    let cancelled = false;
    void getSessionNotes()
      .then((dbNotes) => {
        if (cancelled || Object.keys(dbNotes).length === 0) return;
        setNotesMap((prev) => {
          const merged = { ...prev, ...dbNotes };
          saveSessionNotesMap(merged);
          return merged;
        });
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      if (noteSaveTimerRef.current !== null) {
        window.clearTimeout(noteSaveTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    setSessionDraft(sessionName);
  }, [sessionName]);

  const effectiveCaptureDir = useMemo(() => {
    const base = captureDir.replace(/[\\/]+$/, "");
    const sub = sessionName.trim();
    if (!sub) return captureDir;
    return base ? `${base}\\${sub}` : sub;
  }, [captureDir, sessionName]);

  const isTransferInFlight =
    transferState === "detected" ||
    transferState === "transferring" ||
    transferState === "saving";

  async function handleBrowseCaptureFolder() {
    const picked = await pickFolder(
      "Select Capture Save Folder",
      captureDir
    ).catch(() => null);
    if (!picked) return;
    setIsChangingCaptureDir(true);
    try {
      await onChangeCaptureDir(picked);
    } catch {
      // Error notification already surfaced by App
    } finally {
      setIsChangingCaptureDir(false);
    }
  }

  const activeSessionKey = sessionName.trim() || "__default__";
  const currentShootNotes = notesMap[activeSessionKey] ?? "";

  function handleUpdateShootNotes(value: string) {
    setNotesMap((prev) => {
      const next = { ...prev, [activeSessionKey]: value };
      saveSessionNotesMap(next);
      return next;
    });
    if (noteSaveTimerRef.current !== null) {
      window.clearTimeout(noteSaveTimerRef.current);
    }
    const key = activeSessionKey;
    noteSaveTimerRef.current = window.setTimeout(() => {
      void saveSessionNote(key, value).catch(() => {});
    }, 350);
  }

  const stackedEntries = useMemo(
    () => stackRawJpegMediaItems(items, stackPairs),
    [items, stackPairs]
  );

  const stackedPairCount = useMemo(
    () => stackedEntries.filter((e) => e.isStacked).length,
    [stackedEntries]
  );

  const pickedCount = useMemo(
    () => stackedEntries.filter((entry) => entry.primary.flagged).length,
    [stackedEntries]
  );
  const ratedCount = useMemo(
    () => stackedEntries.filter((entry) => entry.primary.rating > 0).length,
    [stackedEntries]
  );
  const rejectedCount = useMemo(
    () => stackedEntries.filter((entry) => Boolean(entry.primary.rejected)).length,
    [stackedEntries]
  );
  const visibleEntries = useMemo(() => {
    if (filmstripFilter === "picked") {
      return stackedEntries.filter((entry) => entry.primary.flagged);
    }
    if (filmstripFilter === "rated") {
      return stackedEntries.filter((entry) => entry.primary.rating > 0);
    }
    if (filmstripFilter === "rejected") {
      return stackedEntries.filter((entry) => Boolean(entry.primary.rejected));
    }
    return stackedEntries;
  }, [stackedEntries, filmstripFilter]);

  const { connection, activeOperation } = snapshot;
  const isSessionReady = connection.state === "connected";
  const isConnecting = connection.state === "connecting";
  const canConnectSelected =
    selectedDevice !== null &&
    selectedDevice.compatibility === "supported" &&
    !isSessionReady;
  const canTransfer =
    isSessionReady && connection.capabilities.tetheredTransfer === "supported";
  const canRemoteShutter =
    isSessionReady &&
    connection.capabilities.remoteShutter === "supported" &&
    Boolean(onTriggerShutter);
  const telemetry = isSessionReady ? connection.telemetry ?? null : null;
  const hasCapturePathIssue = Boolean(
    capturePathStatus &&
      (!capturePathStatus.exists ||
        !capturePathStatus.writable ||
        capturePathStatus.warning)
  );
  const isCapturePathMissing = Boolean(
    capturePathStatus && (!capturePathStatus.exists || !capturePathStatus.writable)
  );

  const showStandbyBanner =
    !isSessionReady &&
    !isConnecting &&
    Boolean(connection.standbyDetected);

  const handleRemoteShutterClick = useCallback(async () => {
    if (!canRemoteShutter || !onTriggerShutter || isTriggeringShutter) return;
    setIsTriggeringShutter(true);
    try {
      await onTriggerShutter();
    } finally {
      setIsTriggeringShutter(false);
    }
  }, [canRemoteShutter, onTriggerShutter, isTriggeringShutter]);

  const displayError = formatUserFacingError(
    connection.lastError ?? snapshot.operationError
  );
  const cameraStatus = deriveCameraStatus(snapshot, selectedDevice);

  useEffect(() => {
    const topId = items[0]?.id ?? null;
    if (topId && topId !== lastTopItemId) {
      setLastTopItemId(topId);
      setFilmstripFilter("all");
      const matchingEntry = stackedEntries.find((e) =>
        e.memberIds.includes(topId)
      );
      const canonicalTopId = matchingEntry ? matchingEntry.primary.id : topId;
      if (compareState.active) {
        setCompareState((prev) =>
          selectCompareCandidate(prev, stackedEntries, canonicalTopId)
        );
      } else {
        setSelectedId(canonicalTopId);
      }
    } else if (
      !compareState.active &&
      visibleEntries.length > 0 &&
      (!selectedId ||
        !visibleEntries.some(
          (e) => e.primary.id === selectedId || e.memberIds.includes(selectedId)
        ))
    ) {
      setSelectedId(visibleEntries[0].primary.id);
    }
  }, [
    items,
    lastTopItemId,
    stackedEntries,
    visibleEntries,
    selectedId,
    compareState.active,
  ]);

  useEffect(() => {
    if (!compareState.active) return;
    const { nextState, referenceMissing } = reconcileCompareMode(
      compareState,
      visibleEntries
    );
    if (referenceMissing) {
      setCompareState(INACTIVE_COMPARE_STATE);
      onNotify?.(
        "warning",
        "Compare Mode closed",
        "The pinned Reference photograph is no longer available in the current view."
      );
      return;
    }
    if (
      nextState.referenceId !== compareState.referenceId ||
      nextState.candidateId !== compareState.candidateId ||
      nextState.activeSide !== compareState.activeSide
    ) {
      setCompareState(nextState);
    }
  }, [compareState, visibleEntries, onNotify]);

  useEffect(() => {
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver((entries) => {
      setPanelSizes((prev) => {
        let changed = false;
        const next = { ...prev };
        for (const entry of entries) {
          const w = Math.max(1, Math.round(entry.contentRect.width));
          const h = Math.max(1, Math.round(entry.contentRect.height));
          if (entry.target === singleCanvasRef.current) {
            if (prev.single.width !== w || prev.single.height !== h) {
              next.single = { width: w, height: h };
              changed = true;
            }
          } else if (entry.target === refPanelRef.current) {
            if (prev.reference.width !== w || prev.reference.height !== h) {
              next.reference = { width: w, height: h };
              changed = true;
            }
          } else if (entry.target === candPanelRef.current) {
            if (prev.candidate.width !== w || prev.candidate.height !== h) {
              next.candidate = { width: w, height: h };
              changed = true;
            }
          }
        }
        return changed ? next : prev;
      });
    });

    if (singleCanvasRef.current) observer.observe(singleCanvasRef.current);
    if (refPanelRef.current) observer.observe(refPanelRef.current);
    if (candPanelRef.current) observer.observe(candPanelRef.current);

    return () => {
      observer.disconnect();
      if (rafPanRef.current !== null) {
        window.cancelAnimationFrame(rafPanRef.current);
        rafPanRef.current = null;
      }
    };
  }, [compareState.active, panelOpen, filmstripOpen]);

  const activeIndex = visibleEntries.findIndex(
    (entry) =>
      entry.primary.id === selectedId ||
      (selectedId !== null && entry.memberIds.includes(selectedId))
  );
  const singleActiveEntry =
    (activeIndex >= 0 ? visibleEntries[activeIndex] : visibleEntries[0]) ??
    null;

  const referenceEntry: StudioFilmstripEntry | null = compareState.active
    ? visibleEntries.find(
        (e) =>
          e.primary.id === compareState.referenceId ||
          (compareState.referenceId !== null &&
            e.memberIds.includes(compareState.referenceId))
      ) ?? null
    : null;

  const candidateEntry: StudioFilmstripEntry | null = compareState.active
    ? visibleEntries.find(
        (e) =>
          e.primary.id === compareState.candidateId ||
          (compareState.candidateId !== null &&
            e.memberIds.includes(compareState.candidateId))
      ) ?? null
    : null;

  const candidatePool = useMemo(() => {
    if (!compareState.active || !referenceEntry) return [];
    return visibleEntries.filter(
      (e) => e.primary.id !== referenceEntry.primary.id
    );
  }, [compareState.active, referenceEntry, visibleEntries]);

  const candidatePoolIndex = candidateEntry
    ? candidatePool.findIndex((e) => e.primary.id === candidateEntry.primary.id)
    : -1;
  const hasPrevCandidate = candidatePoolIndex > 0;
  const hasNextCandidate =
    candidatePoolIndex >= 0 && candidatePoolIndex < candidatePool.length - 1;

  const activeEntry = compareState.active
    ? compareState.activeSide === "reference"
      ? referenceEntry ?? candidateEntry
      : candidateEntry ?? referenceEntry
    : singleActiveEntry;
  const activeItem = activeEntry?.primary ?? null;
  const displayIndex =
    activeIndex >= 0 ? activeIndex + 1 : visibleEntries.length > 0 ? 1 : 0;

  useEffect(() => {
    normalizedPanRef.current = normalizedPan;
  }, [normalizedPan]);

  useEffect(() => {
    if (!compareState.active) {
      normalizedPanRef.current = { x: 0, y: 0 };
      setNormalizedPan({ x: 0, y: 0 });
      setIsPanning(false);
      panDragRef.current = null;
    }
  }, [singleActiveEntry?.primary.id, compareState.active]);

  const filmstripScrollTargetId = compareState.active
    ? candidateEntry?.primary.id ?? referenceEntry?.primary.id ?? null
    : singleActiveEntry?.primary.id ?? null;

  useEffect(() => {
    if (filmstripScrollTargetId) {
      const el = filmstripItemRefs.current[filmstripScrollTargetId];
      el?.scrollIntoView({
        inline: "nearest",
        block: "nearest",
        behavior: "smooth",
      });
    }
  }, [filmstripScrollTargetId]);

  const toggleCompareMode = useCallback(() => {
    setCompareState((prev) => {
      if (prev.active) {
        const { nextState, restoreSelectedId } = exitCompareMode(prev);
        if (restoreSelectedId) {
          setSelectedId(restoreSelectedId);
        }
        return nextState;
      }
      return enterCompareMode(visibleEntries, selectedId);
    });
  }, [visibleEntries, selectedId]);

  const handleExitCompareMode = useCallback(() => {
    setCompareState((prev) => {
      if (!prev.active) return prev;
      const { nextState, restoreSelectedId } = exitCompareMode(prev);
      if (restoreSelectedId) {
        setSelectedId(restoreSelectedId);
      }
      return nextState;
    });
  }, []);

  const advanceIfEnabled = useCallback(() => {
    if (!autoAdvance) return;
    if (compareState.active) {
      setCompareState((prev) => stepCompareCandidate(prev, visibleEntries, 1));
      return;
    }
    if (activeIndex >= 0 && activeIndex < visibleEntries.length - 1) {
      setSelectedId(visibleEntries[activeIndex + 1].primary.id);
    }
  }, [autoAdvance, compareState.active, activeIndex, visibleEntries]);

  const previewScale = fitMode === "zoom" ? zoomPercent / 100 : 1;
  const isLoupeActive = fitMode === "zoom" && zoomPercent >= 200;
  const canPan =
    fitMode === "zoom" &&
    zoomPercent > 100 &&
    (compareState.active
      ? referenceEntry !== null || candidateEntry !== null
      : activeItem !== null);

  const toggleLoupe = useCallback(() => {
    if (!activeItem && !referenceEntry) return;
    if (fitMode === "zoom" && zoomPercent >= 200) {
      setFitMode("fit");
      setZoomPercent(100);
      normalizedPanRef.current = { x: 0, y: 0 };
      setNormalizedPan({ x: 0, y: 0 });
    } else {
      setFitMode("zoom");
      setZoomPercent(200);
      normalizedPanRef.current = { x: 0, y: 0 };
      setNormalizedPan({ x: 0, y: 0 });
    }
  }, [activeItem, referenceEntry, fitMode, zoomPercent]);

  const getPanelGeometry = useCallback(
    (panel: "single" | CompareActiveSide): PanelImageGeometry => {
      const box = panelSizes[panel];
      const item =
        panel === "reference"
          ? referenceEntry?.primary
          : panel === "candidate"
            ? candidateEntry?.primary
            : singleActiveEntry?.primary;
      const cachedDims = item ? imageDimsRef.current[item.id] : undefined;
      return {
        containerWidth: box.width,
        containerHeight: box.height,
        imageWidth: cachedDims?.width ?? 3,
        imageHeight: cachedDims?.height ?? 2,
        scale: previewScale,
        fitMode,
      };
    },
    [
      panelSizes,
      referenceEntry,
      candidateEntry,
      singleActiveEntry,
      previewScale,
      fitMode,
    ]
  );

  const applyPanToDomFrames = useCallback(
    (pan: NormalizedPan) => {
      if (compareState.active) {
        if (refFrameRef.current) {
          const { tx, ty } = normalizedPanToPixels(
            pan,
            getPanelGeometry("reference")
          );
          refFrameRef.current.style.transform =
            previewScale !== 1
              ? `translate(${tx}px, ${ty}px) scale(${previewScale})`
              : "";
        }
        if (candFrameRef.current) {
          const { tx, ty } = normalizedPanToPixels(
            pan,
            getPanelGeometry("candidate")
          );
          candFrameRef.current.style.transform =
            previewScale !== 1
              ? `translate(${tx}px, ${ty}px) scale(${previewScale})`
              : "";
        }
      } else if (singleFrameRef.current) {
        const { tx, ty } = normalizedPanToPixels(
          pan,
          getPanelGeometry("single")
        );
        singleFrameRef.current.style.transform =
          previewScale !== 1
            ? `translate(${tx}px, ${ty}px) scale(${previewScale})`
            : "";
      }
    },
    [compareState.active, getPanelGeometry, previewScale]
  );

  useEffect(() => {
    function handleKeyDown(e: KeyboardEvent) {
      const target = e.target as HTMLElement | null;
      if (
        target instanceof HTMLInputElement ||
        target instanceof HTMLSelectElement ||
        target instanceof HTMLTextAreaElement ||
        target?.isContentEditable ||
        e.ctrlKey ||
        e.metaKey ||
        e.altKey
      ) {
        return;
      }

      if (e.key === "Escape" && compareState.active) {
        e.preventDefault();
        handleExitCompareMode();
        return;
      }

      if (e.code === "Space" && canRemoteShutter) {
        if (target instanceof HTMLButtonElement) return;
        e.preventDefault();
        void handleRemoteShutterClick();
        return;
      }

      if (e.key === "c" || e.key === "C") {
        if (visibleEntries.length > 0 || compareState.active) {
          e.preventDefault();
          toggleCompareMode();
        }
        return;
      }

      if (e.key === "f" || e.key === "F") {
        e.preventDefault();
        setFilmstripOpen((v) => !v);
        return;
      }

      if (e.key === "i" || e.key === "I") {
        e.preventDefault();
        setPanelOpen((v) => !v);
        return;
      }

      if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
        const delta: -1 | 1 = e.key === "ArrowRight" ? 1 : -1;
        if (compareState.active) {
          e.preventDefault();
          setCompareState((prev) =>
            stepCompareCandidate(prev, visibleEntries, delta)
          );
          return;
        }
        if (!activeEntry || visibleEntries.length <= 1) return;
        const idx = visibleEntries.findIndex(
          (entry) => entry.primary.id === activeEntry.primary.id
        );
        if (idx === -1) return;
        if (delta === 1 && idx < visibleEntries.length - 1) {
          setSelectedId(visibleEntries[idx + 1].primary.id);
        } else if (delta === -1 && idx > 0) {
          setSelectedId(visibleEntries[idx - 1].primary.id);
        }
        return;
      }

      if (!activeEntry || !activeItem) return;

      if (e.key === "z" || e.key === "Z") {
        e.preventDefault();
        toggleLoupe();
        return;
      }

      if (e.key === "j" || e.key === "J") {
        e.preventDefault();
        setShowClipping((prev) => !prev);
        return;
      }

      if (e.key === "p" || e.key === "P") {
        e.preventDefault();
        onSetFlagBatch(activeEntry.memberIds, !activeItem.flagged);
        advanceIfEnabled();
        return;
      }

      if (e.key === "x" || e.key === "X") {
        e.preventDefault();
        onSetRejectBatch(activeEntry.memberIds, !activeItem.rejected);
        advanceIfEnabled();
        return;
      }

      if (e.key >= "1" && e.key <= "5") {
        const star = Number(e.key);
        onSetRatingBatch(
          activeEntry.memberIds,
          activeItem.rating === star ? 0 : star
        );
        advanceIfEnabled();
        return;
      }

      if (e.key === "0") {
        onSetRatingBatch(activeEntry.memberIds, 0);
      }
    }
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [
    compareState.active,
    visibleEntries,
    activeEntry,
    activeItem,
    onSetFlagBatch,
    onSetRejectBatch,
    onSetRatingBatch,
    toggleCompareMode,
    handleExitCompareMode,
    toggleLoupe,
    advanceIfEnabled,
    canRemoteShutter,
    handleRemoteShutterClick,
  ]);

  const transferMeta = getTransferPresentation(transferState);

  function handleZoomIn() {
    setFitMode("zoom");
    setZoomPercent((z) => Math.min(400, z + 25));
  }

  function handleZoomOut() {
    setFitMode("zoom");
    setZoomPercent((z) => {
      const next = Math.max(50, z - 25);
      if (next <= 100) {
        normalizedPanRef.current = { x: 0, y: 0 };
        setNormalizedPan({ x: 0, y: 0 });
      }
      return next;
    });
  }

  const handleCanvasWheel = useCallback(
    (panel: "single" | CompareActiveSide, e: WheelEvent) => {
      const hasImage =
        panel === "reference"
          ? referenceEntry !== null
          : panel === "candidate"
            ? candidateEntry !== null
            : activeItem !== null;
      if (!hasImage) return;

      e.preventDefault();
      const targetEl = e.currentTarget as HTMLElement | null;
      if (!targetEl) return;

      const rect = targetEl.getBoundingClientRect();
      const cursorOffsetX = e.clientX - rect.left - rect.width / 2;
      const cursorOffsetY = e.clientY - rect.top - rect.height / 2;

      const currentZoom = fitMode === "zoom" ? zoomPercent : 100;
      const rawNext = e.ctrlKey
        ? currentZoom * Math.exp(-e.deltaY * 0.004)
        : currentZoom + (e.deltaY < 0 ? 20 : -20);
      const nextZoom = Math.max(50, Math.min(400, Math.round(rawNext)));
      if (nextZoom === currentZoom && fitMode === "zoom") return;

      const oldGeometry = getPanelGeometry(panel);
      const nextPan = computeZoomTowardCursorPan(
        normalizedPanRef.current,
        oldGeometry,
        nextZoom / 100,
        cursorOffsetX,
        cursorOffsetY
      );

      normalizedPanRef.current = nextPan;
      setFitMode("zoom");
      setZoomPercent(nextZoom);
      setNormalizedPan(nextPan);
    },
    [
      activeItem,
      referenceEntry,
      candidateEntry,
      fitMode,
      zoomPercent,
      getPanelGeometry,
    ]
  );

  useEffect(() => {
    const bindings: Array<{
      el: HTMLDivElement | null;
      panel: "single" | CompareActiveSide;
    }> = compareState.active
      ? [
          { el: refPanelRef.current, panel: "reference" },
          { el: candPanelRef.current, panel: "candidate" },
        ]
      : [{ el: singleCanvasRef.current, panel: "single" }];

    const cleanups: Array<() => void> = [];
    for (const { el, panel } of bindings) {
      if (!el) continue;
      const listener = (e: WheelEvent) => handleCanvasWheel(panel, e);
      el.addEventListener("wheel", listener, { passive: false });
      cleanups.push(() => el.removeEventListener("wheel", listener));
    }
    return () => {
      cleanups.forEach((fn) => fn());
    };
  }, [compareState.active, handleCanvasWheel]);

  function handleSelectFit(mode: "fit" | "fill") {
    setFitMode(mode);
    setZoomPercent(100);
    normalizedPanRef.current = { x: 0, y: 0 };
    setNormalizedPan({ x: 0, y: 0 });
  }

  function handlePanelPointerDown(
    panel: "single" | CompareActiveSide,
    e: React.PointerEvent<HTMLDivElement>
  ) {
    if (panel === "reference" || panel === "candidate") {
      if (compareState.activeSide !== panel) {
        setCompareState((prev) => ({ ...prev, activeSide: panel }));
      }
    }
    if (!canPan || e.button !== 0) return;
    if ((e.target as HTMLElement).closest("button")) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    panDragRef.current = {
      pointerId: e.pointerId,
      panel,
      startX: e.clientX,
      startY: e.clientY,
      originPan: normalizedPanRef.current,
    };
    setIsPanning(true);
  }

  function handlePanelPointerMove(e: React.PointerEvent<HTMLDivElement>) {
    const drag = panDragRef.current;
    if (!drag || drag.pointerId !== e.pointerId) return;
    const dx = e.clientX - drag.startX;
    const dy = e.clientY - drag.startY;
    const nextPan = applyPointerDeltaToNormalizedPan(
      drag.originPan,
      dx,
      dy,
      getPanelGeometry(drag.panel)
    );
    normalizedPanRef.current = nextPan;

    if (rafPanRef.current === null) {
      rafPanRef.current = window.requestAnimationFrame(() => {
        rafPanRef.current = null;
        applyPanToDomFrames(normalizedPanRef.current);
      });
    }
  }

  function handlePanelPointerUp(e: React.PointerEvent<HTMLDivElement>) {
    const drag = panDragRef.current;
    if (!drag || drag.pointerId !== e.pointerId) return;
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
    panDragRef.current = null;
    setIsPanning(false);
    setNormalizedPan(normalizedPanRef.current);
  }

  function handleImageLoaded(
    itemId: string,
    e: React.SyntheticEvent<HTMLImageElement>
  ) {
    const nw = e.currentTarget.naturalWidth;
    const nh = e.currentTarget.naturalHeight;
    if (nw > 0 && nh > 0) {
      const prev = imageDimsRef.current[itemId];
      if (!prev || prev.width !== nw || prev.height !== nh) {
        imageDimsRef.current[itemId] = { width: nw, height: nh };
        setImageDimsVersion((v) => v + 1);
      }
    }
  }

  const singlePanPixels = normalizedPanToPixels(
    normalizedPan,
    getPanelGeometry("single")
  );
  const refPanPixels = normalizedPanToPixels(
    normalizedPan,
    getPanelGeometry("reference")
  );
  const candPanPixels = normalizedPanToPixels(
    normalizedPan,
    getPanelGeometry("candidate")
  );

  const hasPrev = activeIndex > 0;
  const hasNext = activeIndex >= 0 && activeIndex < visibleEntries.length - 1;
  const hasRealPreview = Boolean(
    activeItem?.previewUrl && !failedPreviewIds[activeItem.id]
  );
  const hasRealExif = Boolean(
    activeItem &&
      (activeItem.shutterSpeed !== "—" ||
        activeItem.aperture !== "—" ||
        activeItem.iso !== "—")
  );

  return (
    <div className="screen screen--workspace">
      <header className="studio-topbar">
        <div className="studio-topbar-left">
          <h1 className="studio-topbar-title">Studio</h1>
          <span className="preview-index-pill">
            {items.length === 0
              ? "0 shots"
              : `${items.length.toLocaleString()} ${
                  items.length === 1 ? "shot" : "shots"
                }`}
          </span>
          {isSessionReady && (
            <span
              className={`conn-badge conn-badge--compact conn-badge--${transferMeta.tone}`}
              title={transferMeta.detail}
            >
              {transferMeta.tone === "busy" && (
                <RefreshIcon size={11} className="spin" />
              )}
              {transferMeta.tone === "success" && <CheckCircleIcon size={11} />}
              {transferMeta.tone === "error" && <AlertCircleIcon size={11} />}
              <span>{transferMeta.label}</span>
            </span>
          )}
          {telemetry && (
            <div className="studio-telemetry-pills" aria-label="Camera telemetry">
              {telemetry.batteryPercent !== null && (
                <span
                  className={`studio-telemetry-pill mono ${
                    telemetry.batteryPercent <= 20
                      ? "studio-telemetry-pill--low"
                      : ""
                  }`}
                  title="Camera battery level"
                >
                  <BatteryIcon size={12} />
                  <span>{telemetry.batteryPercent}%</span>
                </span>
              )}
              {telemetry.remainingShots !== null ? (
                <span
                  className="studio-telemetry-pill mono"
                  title="Estimated remaining shots on camera SD card"
                >
                  <SdCardIcon size={12} />
                  <span>~{telemetry.remainingShots.toLocaleString()} left</span>
                </span>
              ) : telemetry.storageFreeBytes !== null ? (
                <span
                  className="studio-telemetry-pill mono"
                  title="Free space on camera SD card"
                >
                  <SdCardIcon size={12} />
                  <span>
                    {(telemetry.storageFreeBytes / (1024 * 1024 * 1024)).toFixed(1)} GB
                  </span>
                </span>
              ) : null}
            </div>
          )}
        </div>

        <div className="page-header-actions">
          {canRemoteShutter && (
            <button
              type="button"
              className="btn btn--primary btn--sm"
              onClick={() => void handleRemoteShutterClick()}
              disabled={isBusy || isTriggeringShutter}
              title="Trigger remote camera shutter (Space)"
            >
              <CameraIcon size={14} />
              <span>
                {isTriggeringShutter ? "Capturing…" : "Capture (Space)"}
              </span>
            </button>
          )}
          <div className="studio-session-control" aria-label="Camera session control">
            <ConnectionStatusBadge status={cameraStatus} compact />

            {isConnecting && activeOperation?.cancellable ? (
              <button
                type="button"
                className="btn btn--secondary btn--xs"
                onClick={onCancelOperation}
                title="Cancel connection attempt"
              >
                <span>Cancel</span>
              </button>
            ) : isSessionReady ? (
              <button
                type="button"
                className="btn btn--secondary btn--xs"
                onClick={onDisconnect}
                disabled={isBusy}
                title="Safely close the active camera session"
              >
                <span>End Session</span>
              </button>
            ) : canConnectSelected ? (
              <button
                type="button"
                className="btn btn--primary btn--xs"
                onClick={() => onConnectDevice(selectedDevice.id)}
                disabled={isBusy}
              >
                <RefreshIcon size={12} className={isBusy ? "spin" : undefined} />
                <span>{isBusy ? "Connecting…" : "Connect Camera"}</span>
              </button>
            ) : (
              <button
                type="button"
                className="btn btn--secondary btn--xs"
                onClick={() => onNavigate("camera")}
              >
                <span>{isAmbiguous ? "Select Camera" : "Camera"}</span>
                <ArrowRightIcon size={12} />
              </button>
            )}
          </div>

          <button
            type="button"
            className={`icon-btn-subtle ${
              filmstripOpen ? "icon-btn-subtle--active" : ""
            }`}
            onClick={() => setFilmstripOpen((v) => !v)}
            aria-pressed={filmstripOpen}
            title={
              filmstripOpen
                ? "Collapse filmstrip (F)"
                : "Expand filmstrip (F)"
            }
            aria-label="Toggle filmstrip"
          >
            <PanelBottomIcon size={15} />
          </button>

          <button
            type="button"
            className={`btn btn--sm ${
              panelOpen ? "btn--secondary" : "btn--primary"
            }`}
            onClick={() => setPanelOpen((v) => !v)}
            aria-pressed={panelOpen}
            title={panelOpen ? "Hide Inspector (I)" : "Show Inspector (I)"}
          >
            <PanelRightIcon size={14} />
            <span>Inspector</span>
          </button>
        </div>
      </header>

      {hasCapturePathIssue && capturePathStatus && (
        <div
          className={`studio-path-warning-banner ${
            isCapturePathMissing ? "studio-path-warning-banner--error" : ""
          }`}
          role="alert"
        >
          <div className="studio-standby-copy">
            <AlertCircleIcon
              size={15}
              className={isCapturePathMissing ? "text-error" : "text-warning"}
            />
            <span>
              <strong>
                {!capturePathStatus.exists
                  ? "Save folder missing or moved:"
                  : !capturePathStatus.writable
                    ? "Save folder not writable:"
                    : "Storage warning:"}
              </strong>{" "}
              {capturePathStatus.warning ??
                `Verify ${capturePathStatus.path} before shooting.`}
            </span>
          </div>
          <button
            type="button"
            className="btn btn--primary btn--xs"
            disabled={isChangingCaptureDir}
            onClick={() => void handleBrowseCaptureFolder()}
          >
            <FolderIcon size={12} />
            <span>
              {isChangingCaptureDir ? "Validating…" : "Choose Folder"}
            </span>
          </button>
        </div>
      )}

      {showStandbyBanner && (
        <div className="studio-standby-banner" role="status">
          <div className="studio-standby-copy">
            <AlertCircleIcon size={15} className="text-warning" />
            <span>
              <strong>Camera entered standby.</strong> Half-press your camera shutter to wake it, then click Reconnect to resume tethering.
            </span>
          </div>
          {canConnectSelected && selectedDevice && (
            <button
              type="button"
              className="btn btn--primary btn--xs"
              disabled={isBusy}
              onClick={() => onConnectDevice(selectedDevice.id)}
            >
              <RefreshIcon size={12} className={isBusy ? "spin" : undefined} />
              <span>Reconnect</span>
            </button>
          )}
        </div>
      )}

      <div
        className={`studio-workspace ${
          panelOpen ? "" : "studio-workspace--expanded"
        }`}
      >
        {/* Left/Center: Main Preview + Bottom Filmstrip */}
        <div className="studio-stage-column">
          <section className="studio-preview-card" aria-label="Image preview">
            <div className="preview-toolbar">
              <div className="toolbar-zone">
                {compareState.active ? (
                  <>
                    <span className="preview-filename">2-Up Compare Loupe</span>
                    {candidatePool.length > 0 && candidatePoolIndex >= 0 && (
                      <span className="preview-index-pill">
                        Cand {candidatePoolIndex + 1} / {candidatePool.length}
                      </span>
                    )}
                  </>
                ) : (
                  <>
                    <span className="preview-filename mono">
                      {activeItem ? activeItem.filename : "Stage Ready"}
                    </span>
                    {visibleEntries.length > 0 && (
                      <span className="preview-index-pill">
                        {displayIndex} / {visibleEntries.length}
                      </span>
                    )}
                    {activeEntry?.isStacked && (
                      <span className="mode-tag">RAW+JPG</span>
                    )}
                  </>
                )}
              </div>

              <div className="toolbar-zone">
                <button
                  type="button"
                  className={`btn btn--xs ${
                    compareState.active ? "btn--primary" : "btn--secondary"
                  }`}
                  onClick={toggleCompareMode}
                  disabled={visibleEntries.length === 0 && !compareState.active}
                  aria-pressed={compareState.active}
                  title="Toggle 2-Up Side-by-Side Compare View (C)"
                >
                  <ColumnsIcon size={13} />
                  <span>Compare</span>
                </button>

                <span className="toolbar-sep" aria-hidden="true" />

                <div
                  className="segmented-control"
                  role="group"
                  aria-label="Preview fit mode"
                >
                  <button
                    type="button"
                    className={`segmented-btn ${
                      fitMode === "fit" ? "segmented-btn--active" : ""
                    }`}
                    onClick={() => handleSelectFit("fit")}
                    disabled={!activeItem}
                  >
                    Fit
                  </button>
                  <button
                    type="button"
                    className={`segmented-btn ${
                      fitMode === "fill" ? "segmented-btn--active" : ""
                    }`}
                    onClick={() => handleSelectFit("fill")}
                    disabled={!activeItem}
                  >
                    Fill
                  </button>
                  <button
                    type="button"
                    className={`segmented-btn mono ${
                      isLoupeActive ? "segmented-btn--active" : ""
                    }`}
                    onClick={toggleLoupe}
                    disabled={!activeItem}
                    title="Toggle 1:1 Focus-Check Loupe (Z)"
                  >
                    1:1
                  </button>
                </div>

                <div className="zoom-controls" aria-label="Zoom controls">
                  <button
                    type="button"
                    className="icon-btn-subtle"
                    onClick={handleZoomOut}
                    disabled={
                      !activeItem || (fitMode === "zoom" && zoomPercent <= 50)
                    }
                    title="Zoom out"
                    aria-label="Zoom out"
                  >
                    <ZoomOutIcon size={13} />
                  </button>
                  <button
                    type="button"
                    className="zoom-readout mono"
                    onClick={() => {
                      setFitMode("zoom");
                      setZoomPercent(100);
                    }}
                    disabled={!activeItem}
                    title="Reset zoom to 100%"
                  >
                    {fitMode === "fit"
                      ? "Fit"
                      : fitMode === "fill"
                        ? "Fill"
                        : `${zoomPercent}%`}
                  </button>
                  <button
                    type="button"
                    className="icon-btn-subtle"
                    onClick={handleZoomIn}
                    disabled={
                      !activeItem || (fitMode === "zoom" && zoomPercent >= 400)
                    }
                    title="Zoom in (or scroll wheel on image)"
                    aria-label="Zoom in"
                  >
                    <ZoomInIcon size={13} />
                  </button>
                </div>

                <span className="toolbar-sep" aria-hidden="true" />

                <button
                  type="button"
                  className={`icon-btn-subtle ${
                    showGrid ? "icon-btn-subtle--active" : ""
                  }`}
                  onClick={() => setShowGrid((g) => !g)}
                  disabled={!activeItem}
                  aria-pressed={showGrid}
                  title="Toggle rule-of-thirds composition grid"
                  aria-label="Toggle rule-of-thirds grid"
                >
                  <GridIcon size={14} />
                </button>

                <button
                  type="button"
                  className={`btn btn--xs ${
                    showClipping ? "btn--primary" : "btn--secondary"
                  }`}
                  onClick={() => setShowClipping((v) => !v)}
                  disabled={!hasRealPreview}
                  aria-pressed={showClipping}
                  title="Toggle Highlight/Shadow Clipping Overlay (J)"
                >
                  <span className="mono">Clip</span>
                </button>

                {!compareState.active && activeEntry && activeItem && (
                  <>
                    <span className="toolbar-sep" aria-hidden="true" />

                    <button
                      type="button"
                      className={`btn btn--xs ${
                        activeItem.flagged
                          ? "btn--pick-active"
                          : "btn--secondary"
                      }`}
                      onClick={() => {
                        onSetFlagBatch(
                          activeEntry.memberIds,
                          !activeItem.flagged
                        );
                        advanceIfEnabled();
                      }}
                      aria-pressed={activeItem.flagged}
                      title="Toggle Pick (P)"
                    >
                      <FlagIcon size={11} />
                      <span>{activeItem.flagged ? "Picked" : "Pick"}</span>
                    </button>

                    <button
                      type="button"
                      className={`btn btn--xs ${
                        activeItem.rejected
                          ? "btn--ghost-danger btn--reject-active"
                          : "btn--secondary"
                      }`}
                      onClick={() => {
                        onSetRejectBatch(
                          activeEntry.memberIds,
                          !activeItem.rejected
                        );
                        advanceIfEnabled();
                      }}
                      aria-pressed={Boolean(activeItem.rejected)}
                      title="Toggle Reject (X)"
                    >
                      <span>{activeItem.rejected ? "Rejected" : "Reject"}</span>
                    </button>

                    <div
                      className="rating-group"
                      role="group"
                      aria-label="Star rating"
                    >
                      {[1, 2, 3, 4, 5].map((star) => (
                        <button
                          key={star}
                          type="button"
                          className={`star-btn ${
                            activeItem.rating >= star ? "star-btn--active" : ""
                          }`}
                          aria-label={`Rate ${star} star${star === 1 ? "" : "s"}`}
                          title={`Rate ${star} star${star === 1 ? "" : "s"} (${star})`}
                          onClick={() =>
                            onSetRatingBatch(
                              activeEntry.memberIds,
                              activeItem.rating === star ? 0 : star
                            )
                          }
                        >
                          ★
                        </button>
                      ))}
                    </div>
                  </>
                )}
              </div>
            </div>

            {(transferState === "detected" ||
              transferState === "transferring" ||
              transferState === "saving") && (
              <div
                className="transfer-progress-bar"
                role="progressbar"
                aria-valuenow={transferProgress}
                aria-valuemin={0}
                aria-valuemax={100}
              >
                <div
                  className="transfer-progress-fill"
                  style={{ width: `${transferProgress}%` }}
                />
              </div>
            )}

            {compareState.active ? (
              <div className="studio-compare-grid" aria-label="Side-by-side comparison">
                {(["reference", "candidate"] as CompareActiveSide[]).map(
                  (side) => {
                    const entry =
                      side === "reference" ? referenceEntry : candidateEntry;
                    const item = entry?.primary ?? null;
                    const isFocused = compareState.activeSide === side;
                    const panelRef =
                      side === "reference" ? refPanelRef : candPanelRef;
                    const frameRef =
                      side === "reference" ? refFrameRef : candFrameRef;
                    const panPx =
                      side === "reference" ? refPanPixels : candPanPixels;
                    const panelHasPreview = Boolean(
                      item?.previewUrl && !failedPreviewIds[item.id]
                    );
                    const metaTokens = item
                      ? [
                          item.capturedAt,
                          item.shutterSpeed !== "—" ? item.shutterSpeed : null,
                          item.aperture !== "—" ? item.aperture : null,
                          item.iso !== "—" ? item.iso : null,
                          item.focalLength !== "Not reported"
                            ? item.focalLength
                            : null,
                          item.dimensions !== "Not reported"
                            ? item.dimensions
                            : null,
                          item.lens !== "Not reported" ? item.lens : null,
                        ].filter((v): v is string => Boolean(v))
                      : [];

                    return (
                      <div
                        key={side}
                        className={`compare-panel ${
                          isFocused ? "compare-panel--active" : ""
                        }`}
                        onClick={() => {
                          if (compareState.activeSide !== side) {
                            setCompareState((prev) => ({
                              ...prev,
                              activeSide: side,
                            }));
                          }
                        }}
                      >
                        <div className="compare-panel-header">
                          <div className="compare-panel-title">
                            <span
                              className={`compare-role-pill compare-role-pill--${side}`}
                            >
                              {side === "reference" ? "REFERENCE" : "CANDIDATE"}
                            </span>
                            <span className="compare-filename mono">
                              {item ? item.filename : "None"}
                            </span>
                            {entry?.isStacked && (
                              <span className="mode-tag">RAW+JPG</span>
                            )}
                          </div>

                          {entry && item && (
                            <div className="compare-panel-actions">
                              {side === "candidate" && (
                                <button
                                  type="button"
                                  className="btn btn--secondary btn--xs"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    setCompareState((prev) =>
                                      setCompareReference(
                                        prev,
                                        visibleEntries,
                                        entry.primary.id
                                      )
                                    );
                                  }}
                                  title="Pin this Candidate as the Reference photograph"
                                >
                                  <span>Pin as Ref</span>
                                </button>
                              )}
                              <button
                                type="button"
                                className={`btn btn--xs ${
                                  item.flagged
                                    ? "btn--primary"
                                    : "btn--secondary"
                                }`}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  onSetFlagBatch(
                                    entry.memberIds,
                                    !item.flagged
                                  );
                                  if (side === "candidate") advanceIfEnabled();
                                }}
                                aria-pressed={item.flagged}
                                title={`Toggle Pick for ${side}`}
                              >
                                <FlagIcon size={11} />
                                <span>{item.flagged ? "Picked" : "Pick"}</span>
                              </button>
                              <button
                                type="button"
                                className={`btn btn--xs ${
                                  item.rejected
                                    ? "btn--ghost-danger btn--reject-active"
                                    : "btn--secondary"
                                }`}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  onSetRejectBatch(
                                    entry.memberIds,
                                    !item.rejected
                                  );
                                  if (side === "candidate") advanceIfEnabled();
                                }}
                                aria-pressed={Boolean(item.rejected)}
                                title={`Toggle Reject for ${side}`}
                              >
                                <span>{item.rejected ? "Rejected" : "Reject"}</span>
                              </button>
                              <div
                                className="rating-group"
                                role="group"
                                aria-label={`${side} star rating`}
                                onClick={(e) => e.stopPropagation()}
                              >
                                {[1, 2, 3, 4, 5].map((star) => (
                                  <button
                                    key={star}
                                    type="button"
                                    className={`star-btn ${
                                      item.rating >= star
                                        ? "star-btn--active"
                                        : ""
                                    }`}
                                    aria-label={`Rate ${side} ${star} star${
                                      star === 1 ? "" : "s"
                                    }`}
                                    onClick={() =>
                                      onSetRatingBatch(
                                        entry.memberIds,
                                        item.rating === star ? 0 : star
                                      )
                                    }
                                  >
                                    ★
                                  </button>
                                ))}
                              </div>
                            </div>
                          )}
                        </div>

                        <div
                          ref={panelRef}
                          className={`compare-viewport ${
                            !item ? "compare-viewport--empty" : ""
                          } ${canPan && item ? "studio-canvas--pannable" : ""} ${
                            isPanning ? "studio-canvas--panning" : ""
                          }`}
                          onPointerDown={(e) => handlePanelPointerDown(side, e)}
                          onPointerMove={handlePanelPointerMove}
                          onPointerUp={handlePanelPointerUp}
                          onPointerCancel={handlePanelPointerUp}
                          onDoubleClick={toggleLoupe}
                        >
                          {side === "candidate" && candidatePool.length > 1 && (
                            <>
                              <button
                                type="button"
                                className="studio-canvas-nav studio-canvas-nav--prev"
                                disabled={!hasPrevCandidate}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  setCompareState((prev) =>
                                    stepCompareCandidate(
                                      prev,
                                      visibleEntries,
                                      -1
                                    )
                                  );
                                }}
                                aria-label="Previous candidate"
                                title="Previous candidate (←)"
                              >
                                <ChevronLeftIcon size={18} />
                              </button>
                              <button
                                type="button"
                                className="studio-canvas-nav studio-canvas-nav--next"
                                disabled={!hasNextCandidate}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  setCompareState((prev) =>
                                    stepCompareCandidate(
                                      prev,
                                      visibleEntries,
                                      1
                                    )
                                  );
                                }}
                                aria-label="Next candidate"
                                title="Next candidate (→)"
                              >
                                <ChevronRightIcon size={18} />
                              </button>
                            </>
                          )}

                          {item ? (
                            <div
                              ref={frameRef}
                              className={`studio-photo-frame compare-photo-frame ${
                                panelHasPreview
                                  ? ""
                                  : `studio-photo-frame--simulated media-thumb--${item.tone}`
                              } ${
                                fitMode === "fill"
                                  ? "studio-photo-frame--fill"
                                  : ""
                              }`}
                              style={
                                fitMode === "zoom"
                                  ? {
                                      transform: `translate(${panPx.tx}px, ${panPx.ty}px) scale(${previewScale})`,
                                    }
                                  : undefined
                              }
                            >
                              {panelHasPreview && item.previewUrl && (
                                <img
                                  key={item.id}
                                  src={item.previewUrl}
                                  alt={item.filename}
                                  draggable={false}
                                  className={`studio-photo-img compare-photo-img ${
                                    fitMode === "fill"
                                      ? "studio-photo-img--fill"
                                      : ""
                                  }`}
                                  onLoad={(e) => handleImageLoaded(item.id, e)}
                                  onError={() =>
                                    setFailedPreviewIds((prev) => ({
                                      ...prev,
                                      [item.id]: true,
                                    }))
                                  }
                                />
                              )}
                              {showClipping &&
                                panelHasPreview &&
                                item.previewUrl && (
                                  <ClippingOverlay
                                    previewUrl={item.previewUrl}
                                    fillMode={fitMode === "fill"}
                                  />
                                )}
                              {showGrid && (
                                <div
                                  className="thirds-grid"
                                  aria-hidden="true"
                                />
                              )}
                              {!panelHasPreview && (
                                <>
                                  <div className="photo-frame-overlay-top">
                                    <span className="media-format-badge mono">
                                      {item.format}
                                    </span>
                                    {item.dimensions !== "Not reported" && (
                                      <span className="photo-dimensions mono">
                                        {item.dimensions}
                                      </span>
                                    )}
                                  </div>
                                  <div
                                    className="optical-reticle"
                                    aria-hidden="true"
                                  >
                                    <span className="optical-reticle-dot" />
                                  </div>
                                </>
                              )}
                            </div>
                          ) : (
                            <EmptyState
                              compact
                              icon={<ImageIcon size={22} className="text-muted" />}
                              title="Second photograph needed"
                              description="Capture or select another photograph to compare side by side with your Reference image."
                            />
                          )}
                        </div>

                        <div className="compare-meta-bar mono">
                          {metaTokens.length > 0 ? (
                            metaTokens.map((tok, i) => (
                              <span key={`${side}-meta-${i}`}>{tok}</span>
                            ))
                          ) : (
                            <span>—</span>
                          )}
                        </div>
                      </div>
                    );
                  }
                )}
              </div>
            ) : (
              <div
                ref={singleCanvasRef}
                className={`studio-canvas ${
                  !activeItem ? "studio-canvas--empty" : ""
                } ${canPan ? "studio-canvas--pannable" : ""} ${
                  isPanning ? "studio-canvas--panning" : ""
                }`}
                onPointerDown={(e) => handlePanelPointerDown("single", e)}
                onPointerMove={handlePanelPointerMove}
                onPointerUp={handlePanelPointerUp}
                onPointerCancel={handlePanelPointerUp}
                onDoubleClick={toggleLoupe}
              >
                {activeItem && visibleEntries.length > 1 && (
                  <>
                    <button
                      type="button"
                      className="studio-canvas-nav studio-canvas-nav--prev"
                      disabled={!hasPrev}
                      onClick={() =>
                        hasPrev &&
                        setSelectedId(
                          visibleEntries[activeIndex - 1].primary.id
                        )
                      }
                      aria-label="Previous photograph"
                      title="Previous photograph (←)"
                    >
                      <ChevronLeftIcon size={18} />
                    </button>
                    <button
                      type="button"
                      className="studio-canvas-nav studio-canvas-nav--next"
                      disabled={!hasNext}
                      onClick={() =>
                        hasNext &&
                        setSelectedId(
                          visibleEntries[activeIndex + 1].primary.id
                        )
                      }
                      aria-label="Next photograph"
                      title="Next photograph (→)"
                    >
                      <ChevronRightIcon size={18} />
                    </button>
                  </>
                )}

                {activeItem ? (
                  <div
                    ref={singleFrameRef}
                    className={`studio-photo-frame ${
                      hasRealPreview
                        ? ""
                        : `studio-photo-frame--simulated media-thumb--${activeItem.tone}`
                    } ${fitMode === "fill" ? "studio-photo-frame--fill" : ""}`}
                    style={
                      fitMode === "zoom"
                        ? {
                            transform: `translate(${singlePanPixels.tx}px, ${singlePanPixels.ty}px) scale(${previewScale})`,
                          }
                        : undefined
                    }
                  >
                    {hasRealPreview && activeItem.previewUrl && (
                      <img
                        key={activeItem.id}
                        src={activeItem.previewUrl}
                        alt={activeItem.filename}
                        draggable={false}
                        className={`studio-photo-img ${
                          fitMode === "fill" ? "studio-photo-img--fill" : ""
                        }`}
                        onLoad={(e) => handleImageLoaded(activeItem.id, e)}
                        onError={() =>
                          setFailedPreviewIds((prev) => ({
                            ...prev,
                            [activeItem.id]: true,
                          }))
                        }
                      />
                    )}
                    {showClipping && hasRealPreview && activeItem.previewUrl && (
                      <ClippingOverlay
                        previewUrl={activeItem.previewUrl}
                        fillMode={fitMode === "fill"}
                      />
                    )}
                    {showGrid && (
                      <div className="thirds-grid" aria-hidden="true" />
                    )}
                    {!hasRealPreview && (
                      <>
                        <div className="photo-frame-overlay-top">
                          <span className="media-format-badge mono">
                            {activeItem.format}
                          </span>
                          <span className="photo-dimensions mono">
                            {activeItem.dimensions}
                          </span>
                        </div>
                        <div className="optical-reticle" aria-hidden="true">
                          <span className="optical-reticle-dot" />
                        </div>
                      </>
                    )}
                    {hasRealExif && (
                      <div className="photo-frame-exif mono">
                        <span>{activeItem.shutterSpeed}</span>
                        <span>{activeItem.aperture}</span>
                        <span>{activeItem.iso}</span>
                        <span>{activeItem.focalLength}</span>
                      </div>
                    )}
                  </div>
                ) : (
                  <EmptyState
                    icon={<ImageIcon size={24} className="text-muted" />}
                    title={
                      isAmbiguous && !selectedDevice
                        ? "Multiple cameras detected"
                        : canConnectSelected
                          ? `${selectedDevice.displayName} is ready`
                          : "Waiting for your first photograph"
                    }
                    description={
                      canTransfer
                        ? "Press the shutter button on your camera. Transferred photographs will appear here automatically."
                        : isSessionReady
                          ? "The connected camera does not currently report tethered transfer support."
                          : isAmbiguous && !selectedDevice
                            ? "More than one camera is connected over USB. Open Camera to select which supported camera to use in Studio."
                            : canConnectSelected
                              ? "USB camera is detected and selected. Click Connect to establish a PTP session before shooting."
                              : "Connect your camera on the Camera page, then take a photo using your camera shutter to review it here."
                    }
                    actions={
                      canConnectSelected ? (
                        <button
                          type="button"
                          className="btn btn--primary btn--sm"
                          onClick={() => onConnectDevice(selectedDevice.id)}
                          disabled={isBusy}
                        >
                          <CameraIcon size={14} />
                          <span>{isBusy ? "Connecting…" : "Connect Camera"}</span>
                        </button>
                      ) : !isSessionReady ? (
                        <button
                          type="button"
                          className="btn btn--primary btn--sm"
                          onClick={() => onNavigate("camera")}
                        >
                          <CameraIcon size={14} />
                          <span>
                            {isAmbiguous ? "Choose Camera" : "Open Camera"}
                          </span>
                        </button>
                      ) : undefined
                    }
                  />
                )}
              </div>
            )}
          </section>

          {/* Collapsible Bottom Filmstrip */}
          <section
            className={`filmstrip-bar ${
              filmstripOpen ? "" : "filmstrip-bar--collapsed"
            }`}
            aria-label="Session filmstrip"
          >
            <div className="filmstrip-header">
              <div className="filmstrip-header-left">
                <button
                  type="button"
                  className="btn-link"
                  onClick={() => setFilmstripOpen((v) => !v)}
                  aria-expanded={filmstripOpen}
                  title={
                    filmstripOpen
                      ? "Collapse filmstrip (F)"
                      : "Expand filmstrip (F)"
                  }
                >
                  <ChevronDownIcon
                    size={13}
                    className={`disclosure-chevron ${
                      filmstripOpen ? "" : "disclosure-chevron--open"
                    }`}
                  />
                  <span className="filmstrip-title">
                    Filmstrip ({stackedEntries.length})
                  </span>
                </button>

                {filmstripOpen && items.length > 0 && (
                  <div
                    className="segmented-control"
                    role="group"
                    aria-label="Filter filmstrip"
                  >
                    <button
                      type="button"
                      className={`segmented-btn ${
                        filmstripFilter === "all" ? "segmented-btn--active" : ""
                      }`}
                      onClick={() => setFilmstripFilter("all")}
                    >
                      All ({stackedEntries.length})
                    </button>
                    <button
                      type="button"
                      className={`segmented-btn ${
                        filmstripFilter === "picked"
                          ? "segmented-btn--active"
                          : ""
                      }`}
                      onClick={() => setFilmstripFilter("picked")}
                    >
                      Picked ({pickedCount})
                    </button>
                    <button
                      type="button"
                      className={`segmented-btn ${
                        filmstripFilter === "rated"
                          ? "segmented-btn--active"
                          : ""
                      }`}
                      onClick={() => setFilmstripFilter("rated")}
                    >
                      Rated ({ratedCount})
                    </button>
                    {rejectedCount > 0 && (
                      <button
                        type="button"
                        className={`segmented-btn ${
                          filmstripFilter === "rejected"
                            ? "segmented-btn--active"
                            : ""
                        }`}
                        onClick={() => setFilmstripFilter("rejected")}
                      >
                        Rejected ({rejectedCount})
                      </button>
                    )}
                  </div>
                )}
                {filmstripOpen && items.length > 1 && (
                  <>
                    <button
                      type="button"
                      className={`btn btn--xs ${
                        stackPairs ? "btn--primary" : "btn--secondary"
                      }`}
                      onClick={() => setStackPairs((v) => !v)}
                      aria-pressed={stackPairs}
                      title="Group matching RAW and JPEG pairs into a single filmstrip frame"
                    >
                      <span>
                        Stack RAW+JPG
                        {stackPairs && stackedPairCount > 0
                          ? ` (${stackedPairCount})`
                          : ""}
                      </span>
                    </button>
                    <button
                      type="button"
                      className={`btn btn--xs ${
                        autoAdvance ? "btn--primary" : "btn--secondary"
                      }`}
                      onClick={() => setAutoAdvance((v) => !v)}
                      aria-pressed={autoAdvance}
                      title="Automatically advance to the next frame after Pick (P), Reject (X), or Rating (1–5)"
                    >
                      <span>Auto-Advance</span>
                    </button>
                  </>
                )}
              </div>

              <div className="filmstrip-header-right">
                <span className="section-meta">
                  {items.length === 0
                    ? "Waiting for captures"
                    : compareState.active
                      ? "← → candidate · Shift+Click pin ref · C / Esc exit"
                      : "← → step · C compare · P/X cull · 1–5 rate · Z 1:1 · ? help"}
                </span>
              </div>
            </div>

            {filmstripOpen &&
              (items.length === 0 ? (
                <div className="filmstrip-empty">
                  Transferred photographs line up here automatically as you shoot.
                </div>
              ) : visibleEntries.length === 0 ? (
                <div className="filmstrip-empty">
                  No {filmstripFilter} frames yet.{" "}
                  <button
                    type="button"
                    className="btn-link"
                    onClick={() => setFilmstripFilter("all")}
                  >
                    Show all ({stackedEntries.length})
                  </button>
                </div>
              ) : (
                <div
                  className="filmstrip-track"
                  role="listbox"
                  aria-label="Transferred photographs"
                >
                  {visibleEntries.map((entry, index) => {
                    const item = entry.primary;
                    const isRef =
                      compareState.active &&
                      referenceEntry?.primary.id === item.id;
                    const isCand =
                      compareState.active &&
                      candidateEntry?.primary.id === item.id;
                    const isSelected = compareState.active
                      ? isRef || isCand
                      : activeEntry?.primary.id === item.id;
                    return (
                      <button
                        key={item.id}
                        ref={(el) => {
                          filmstripItemRefs.current[item.id] = el;
                        }}
                        type="button"
                        role="option"
                        aria-selected={isSelected}
                        className={`filmstrip-item ${
                          !compareState.active && isSelected
                            ? "filmstrip-item--selected"
                            : ""
                        } ${isRef ? "filmstrip-item--ref" : ""} ${
                          isCand ? "filmstrip-item--cand" : ""
                        } ${item.rejected ? "filmstrip-item--rejected" : ""}`}
                        onClick={(e) => {
                          if (compareState.active) {
                            if (e.shiftKey) {
                              setCompareState((prev) =>
                                setCompareReference(prev, visibleEntries, item.id)
                              );
                            } else {
                              setCompareState((prev) =>
                                selectCompareCandidate(
                                  prev,
                                  visibleEntries,
                                  item.id
                                )
                              );
                            }
                          } else {
                            setSelectedId(item.id);
                          }
                        }}
                        title={
                          compareState.active
                            ? "Click to compare as Candidate · Shift+Click to pin as Reference"
                            : item.filename
                        }
                      >
                        <div
                          className={`filmstrip-thumb media-thumb--${item.tone}`}
                        >
                          {item.previewUrl && !failedPreviewIds[item.id] && (
                            <img
                              src={item.previewUrl}
                              alt=""
                              className="filmstrip-thumb-img"
                              loading="lazy"
                              decoding="async"
                            />
                          )}
                          {isRef && (
                            <span className="filmstrip-role-pill filmstrip-role-pill--ref mono">
                              REF
                            </span>
                          )}
                          {isCand && (
                            <span className="filmstrip-role-pill filmstrip-role-pill--cand mono">
                              CAND
                            </span>
                          )}
                          <span
                            className={`filmstrip-format mono ${
                              entry.isStacked ? "filmstrip-format--stacked" : ""
                            }`}
                          >
                            {entry.badgeLabel}
                          </span>
                          {item.flagged && (
                            <span className="filmstrip-flag" title="Picked">
                              <FlagIcon size={9} />
                            </span>
                          )}
                          {item.rejected && (
                            <span
                              className="filmstrip-reject mono"
                              title="Rejected"
                            >
                              ×
                            </span>
                          )}
                          {item.rating > 0 && (
                            <span className="filmstrip-rating mono">
                              ★{item.rating}
                            </span>
                          )}
                          <span className="filmstrip-index mono">
                            #{String(index + 1).padStart(2, "0")}
                          </span>
                        </div>
                        <span className="filmstrip-name mono">
                          {item.filename}
                        </span>
                      </button>
                    );
                  })}
                </div>
              ))}
          </section>
        </div>

        {/* Docked Histogram-First Darkroom Inspector (Independently Scrollable) */}
        {panelOpen && (
          <aside
            className="surface-section studio-side-panel"
            aria-label="Frame histogram, session, and capture details"
          >
            <div className="side-block">
              <div className="side-block-header">
                <h2 className="section-title">
                  {compareState.active
                    ? `Active: ${
                        compareState.activeSide === "reference"
                          ? "Reference"
                          : "Candidate"
                      }`
                    : "Frame Optics & Histogram"}
                </h2>
                {activeItem && (
                  <span className="preview-index-pill mono">
                    {activeEntry?.isStacked ? "RAW+JPG" : activeItem.format}
                  </span>
                )}
              </div>

              {activeEntry && activeItem ? (
                <>
                  {hasRealPreview && (
                    <RgbHistogram previewUrl={activeItem.previewUrl} />
                  )}

                  <div
                    className="exposure-strip exposure-strip--four"
                    aria-label="Exposure settings"
                  >
                    <div className="exposure-chip">
                      <span className="exposure-chip-label">Shutter</span>
                      <span className="exposure-chip-val">
                        {activeItem.shutterSpeed}
                      </span>
                    </div>
                    <div className="exposure-chip">
                      <span className="exposure-chip-label">Aperture</span>
                      <span className="exposure-chip-val">
                        {activeItem.aperture}
                      </span>
                    </div>
                    <div className="exposure-chip">
                      <span className="exposure-chip-label">ISO</span>
                      <span className="exposure-chip-val">
                        {activeItem.iso.replace(/^ISO\s*/i, "")}
                      </span>
                    </div>
                    <div className="exposure-chip">
                      <span className="exposure-chip-label">Focal</span>
                      <span className="exposure-chip-val">
                        {activeItem.focalLength !== "Not reported"
                          ? activeItem.focalLength
                          : "—"}
                      </span>
                    </div>
                  </div>

                  <div className="inspector-cull-row">
                    <div style={{ display: "flex", gap: 5 }}>
                      <button
                        type="button"
                        className={`btn btn--xs ${
                          activeItem.flagged
                            ? "btn--pick-active"
                            : "btn--secondary"
                        }`}
                        onClick={() =>
                          onSetFlagBatch(
                            activeEntry.memberIds,
                            !activeItem.flagged
                          )
                        }
                      >
                        <FlagIcon size={11} />
                        <span>{activeItem.flagged ? "Picked" : "Pick"}</span>
                      </button>

                      <button
                        type="button"
                        className={`btn btn--xs ${
                          activeItem.rejected
                            ? "btn--ghost-danger btn--reject-active"
                            : "btn--secondary"
                        }`}
                        onClick={() =>
                          onSetRejectBatch(
                            activeEntry.memberIds,
                            !activeItem.rejected
                          )
                        }
                      >
                        <span>{activeItem.rejected ? "Rejected" : "Reject"}</span>
                      </button>
                    </div>

                    <div
                      className="rating-group"
                      role="group"
                      aria-label="Frame star rating"
                    >
                      {[1, 2, 3, 4, 5].map((star) => (
                        <button
                          key={star}
                          type="button"
                          className={`star-btn ${
                            activeItem.rating >= star ? "star-btn--active" : ""
                          }`}
                          aria-label={`Rate ${star} star${star === 1 ? "" : "s"}`}
                          onClick={() =>
                            onSetRatingBatch(
                              activeEntry.memberIds,
                              activeItem.rating === star ? 0 : star
                            )
                          }
                        >
                          ★
                        </button>
                      ))}
                    </div>
                  </div>

                  <dl className="inspector-exif">
                    <div className="exif-row">
                      <dt>Filename</dt>
                      <dd className="mono">{activeItem.filename}</dd>
                    </div>
                    <div className="exif-row">
                      <dt>Dimensions</dt>
                      <dd className="mono">{activeItem.dimensions}</dd>
                    </div>
                    <div className="exif-row">
                      <dt>File Size</dt>
                      <dd className="mono">{activeItem.fileSize}</dd>
                    </div>
                  </dl>

                  <CollapsibleSection title="Camera & Lens EXIF" compact>
                    <dl className="inspector-exif inspector-exif--compact">
                      <div className="exif-row">
                        <dt>Camera</dt>
                        <dd>{activeItem.cameraModel}</dd>
                      </div>
                      <div className="exif-row">
                        <dt>Lens</dt>
                        <dd>{activeItem.lens}</dd>
                      </div>
                      <div className="exif-row">
                        <dt>Captured</dt>
                        <dd className="mono">
                          {activeItem.capturedDate} {activeItem.capturedAt}
                        </dd>
                      </div>
                      <div className="exif-row">
                        <dt>Folder</dt>
                        <dd>{activeItem.folder}</dd>
                      </div>
                    </dl>
                  </CollapsibleSection>
                </>
              ) : (
                <p className="side-note">
                  Capture or select a photograph to inspect its live RGB histogram, exposure triangle, and EXIF metadata.
                </p>
              )}
            </div>

            <div className="side-block">
              <div className="side-block-header">
                <h2 className="section-title">Capture Destination</h2>
                {sessionName && (
                  <span
                    className="session-folder-pill mono"
                    title="Active capture subfolder"
                  >
                    /{sessionName}
                  </span>
                )}
              </div>
              <div
                className={`studio-capture-path mono ${
                  isCapturePathMissing ? "studio-capture-path--warn" : ""
                }`}
                title={effectiveCaptureDir}
              >
                {effectiveCaptureDir}
              </div>
              {isCapturePathMissing && (
                <p className="side-note text-error" role="alert">
                  {!capturePathStatus?.exists
                    ? "Folder was deleted, renamed, or drive is disconnected. Choose a valid folder."
                    : "Folder is read-only or access is denied."}
                </p>
              )}
              <div className="studio-capture-actions">
                <button
                  type="button"
                  className="btn btn--secondary btn--xs"
                  disabled={isChangingCaptureDir}
                  onClick={() => void handleBrowseCaptureFolder()}
                  title="Change capture destination folder without disconnecting the camera"
                >
                  <FolderIcon size={12} />
                  <span>
                    {isChangingCaptureDir ? "Validating…" : "Browse"}
                  </span>
                </button>
                <button
                  type="button"
                  className="btn btn--secondary btn--xs"
                  onClick={onOpenCaptureFolder}
                  title="Open active capture folder in Windows Explorer"
                >
                  <ExternalLinkIcon size={11} />
                  <span>Explorer</span>
                </button>
              </div>
              {isTransferInFlight && (
                <p className="side-note">
                  In-progress transfer finishes in its original folder; new shots save to the updated path.
                </p>
              )}
              <div className="session-name-row">
                <input
                  type="text"
                  className="text-input session-name-input"
                  value={sessionDraft}
                  onChange={(e) => setSessionDraft(e.currentTarget.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      onChangeSessionName(sessionDraft);
                    }
                  }}
                  placeholder="Subfolder (e.g. Look_01)"
                  aria-label="Shoot session name"
                />
                <button
                  type="button"
                  className="btn btn--secondary btn--xs"
                  disabled={sessionDraft.trim() === sessionName.trim()}
                  onClick={() => onChangeSessionName(sessionDraft)}
                >
                  Set
                </button>
              </div>

              <CollapsibleSection
                title="Session Shoot Notes"
                defaultOpen={Boolean(currentShootNotes.trim())}
                compact
              >
                <textarea
                  className="text-input session-notes-input"
                  rows={3}
                  value={currentShootNotes}
                  onChange={(e) => handleUpdateShootNotes(e.currentTarget.value)}
                  placeholder="Lighting setup, modifiers, client notes…"
                  aria-label="Session shoot notes"
                />
              </CollapsibleSection>
            </div>

            <div className="side-block">
              <div className="side-block-header">
                <h2 className="section-title">Tether Hardware</h2>
                <ConnectionStatusBadge status={cameraStatus} compact />
              </div>
              <div className="session-name">
                {connection.deviceInfo?.model ??
                  (selectedDevice
                    ? getCleanDeviceDisplayName(selectedDevice)
                    : isAmbiguous
                      ? "Selection Required"
                      : "No Camera Selected")}
              </div>
              <div className="session-sub">
                {transferMeta.detail}
              </div>

              {displayError && (
                <p className="side-note text-error">{displayError.message}</p>
              )}

              {canConnectSelected && (
                <button
                  type="button"
                  className="btn btn--primary btn--sm btn--full"
                  disabled={isBusy}
                  onClick={() => onConnectDevice(selectedDevice.id)}
                >
                  <RefreshIcon size={13} className={isBusy ? "spin" : undefined} />
                  <span>{isBusy ? "Connecting…" : "Connect Camera"}</span>
                </button>
              )}
            </div>
          </aside>
        )}
      </div>
    </div>
  );
}
