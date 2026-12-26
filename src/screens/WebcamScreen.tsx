import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type {
  CoreSnapshot,
  NavDestination,
  VideoCaptureDevice,
  VirtualCameraStatus,
  WebcamSourceType,
  WebcamStatus,
} from "../types/camera";
import {
  closeCleanFeedWindow,
  isTauriRuntime,
  listVideoCaptureDevices,
  openCleanFeedWindow,
  startVirtualCamera,
  stopVirtualCamera,
} from "../services/cameraService";
import { getCleanDeviceDisplayName } from "../services/cameraSelection";
import { CollapsibleSection, EmptyState } from "../components/WorkstationUI";
import {
  AlertCircleIcon,
  ArrowRightIcon,
  CheckCircleIcon,
  MaximizeIcon,
  MonitorIcon,
  RefreshIcon,
  ShieldIcon,
  UsbIcon,
  VideoIcon,
} from "../components/Icons";

interface WebcamScreenProps {
  snapshot: CoreSnapshot;
  webcamStatus: WebcamStatus;
  onWebcamStatusChange: (status: WebcamStatus) => void;
  onNavigate: (destination: NavDestination) => void;
}

interface ResolvedCaptureDevice {
  id: string;
  name: string;
  browserDeviceId: string | null;
  isCaptureCard: boolean;
  backend: string;
}

const COMPATIBLE_APPS = ["OBS Studio", "Discord", "Zoom", "Google Meet"];

function getWebcamStatusMeta(status: WebcamStatus): {
  label: string;
  tone: "neutral" | "busy" | "partial" | "success" | "error";
} {
  switch (status) {
    case "no_source":
      return { label: "No Source Available", tone: "neutral" };
    case "waiting":
      return { label: "Waiting for Source", tone: "busy" };
    case "source_connected":
      return { label: "Source Connected", tone: "partial" };
    case "preview_active":
      return { label: "Preview Active", tone: "partial" };
    case "starting":
      return { label: "Virtual Camera Starting…", tone: "busy" };
    case "running":
      return { label: "Virtual Camera Running", tone: "success" };
    case "stopped":
      return { label: "Virtual Camera Stopped", tone: "neutral" };
    case "disconnected":
      return { label: "Source Disconnected", tone: "error" };
    case "unsupported":
      return { label: "Unsupported Configuration", tone: "error" };
  }
}

function parseResolution(res: string): { width: number; height: number } {
  const [w, h] = res.split("x").map(Number);
  return {
    width: Number.isFinite(w) && w > 0 ? w : 1280,
    height: Number.isFinite(h) && h > 0 ? h : 720,
  };
}

function normalizeName(s: string): string {
  return s
    .toLowerCase()
    .replace(/\([^)]*\)/g, "")
    .replace(/[^a-z0-9]+/g, " ")
    .trim();
}

export function WebcamScreen({
  snapshot,
  webcamStatus,
  onWebcamStatusChange,
  onNavigate,
}: WebcamScreenProps) {
  const [source, setSource] = useState<WebcamSourceType>("hdmi_capture");
  const [captureDevices, setCaptureDevices] = useState<ResolvedCaptureDevice[]>(
    []
  );
  const [selectedDeviceId, setSelectedDeviceId] = useState<string>("");
  const [isScanningVideo, setIsScanningVideo] = useState(false);
  const [vcamStatus, setVcamStatus] = useState<VirtualCameraStatus | null>(null);
  const [streamError, setStreamError] = useState<string | null>(null);
  const [actualSignal, setActualSignal] = useState<{
    width: number;
    height: number;
    fps: number;
  } | null>(null);

  const [previewActive, setPreviewActive] = useState(false);
  const [popoutOpen, setPopoutOpen] = useState(false);
  const [resolution, setResolution] = useState("1920x1080");
  const [fps, setFps] = useState("30");
  const [aspect, setAspect] = useState("16:9");
  const [mirror, setMirror] = useState(false);
  const [cleanFeed, setCleanFeed] = useState(true);

  const videoRef = useRef<HTMLVideoElement | null>(null);
  const streamRef = useRef<MediaStream | null>(null);

  const { connection, devices } = snapshot;
  const isSessionReady = connection.state === "connected";

  // Gate Virtual Camera & Clean-Feed Pop-Out to Officially Supported and Partially Supported models.
  const modelSupport = useMemo(() => {
    const cam = connection.activeDevice ?? devices[0] ?? null;
    if (!cam) {
      return {
        tier: "none" as const,
        allowed: true,
        badgeLabel: "Official & Partial Models",
        badgeTone: "neutral" as const,
        detail:
          "Webcam & Virtual Camera is enabled for Officially Supported (Nikon D5000) and Partially Supported models (Nikon D3100–D750, Canon EOS 80D/R, Sony a7 III/IV).",
      };
    }

    const name =
      connection.deviceInfo?.model ?? getCleanDeviceDisplayName(cam);
    if (cam.compatibility === "supported") {
      const verificationTier =
        cam.transportDiagnostics?.metadata?.verificationTier;
      if (verificationTier === "hardware-verified") {
        return {
          tier: "official" as const,
          allowed: true,
          badgeLabel: `${name} · Officially Supported`,
          badgeTone: "success" as const,
          detail: `${name} is officially verified for HDMI Capture, Virtual Camera, and Clean-Feed Pop-Out.`,
        };
      }
      return {
        tier: "partial" as const,
        allowed: true,
        badgeLabel: `${name} · Partially Supported`,
        badgeTone: "partial" as const,
        detail: `${name} has partial webcam support: HDMI Capture & Clean-Feed Pop-Out are enabled; USB Live View depends on camera firmware.`,
      };
    }

    return {
      tier: "unsupported" as const,
      allowed: false,
      badgeLabel: `${name} · Not Supported`,
      badgeTone: "error" as const,
      detail: `${name} is not an Officially or Partially Supported model. Virtual Camera and Clean-Feed Pop-Out are disabled for unsupported cameras.`,
    };
  }, [connection.activeDevice, connection.deviceInfo?.model, devices]);

  // Drive USB Live View availability strictly from reported CameraCapabilities.
  const usbAvailable =
    isSessionReady &&
    modelSupport.allowed &&
    connection.capabilities.liveView === "supported";
  const hdmiAvailable = captureDevices.length > 0;

  const selectedCaptureDevice = useMemo(
    () =>
      captureDevices.find((d) => d.id === selectedDeviceId) ??
      captureDevices[0] ??
      null,
    [captureDevices, selectedDeviceId]
  );

  const isSelectedSourceAvailable =
    source === "usb_live_view" ? usbAvailable : hdmiAvailable;

  const isUnsupportedConfig =
    source === "usb_live_view" && resolution === "1920x1080";

  const canStartVirtualCam =
    isSelectedSourceAvailable && !isUnsupportedConfig && modelSupport.allowed;

  const isRunning = webcamStatus === "running";
  const isStarting = webcamStatus === "starting";
  const isLiveFeedVisible = (previewActive || isRunning) && canStartVirtualCam;

  const stopMediaStream = useCallback(() => {
    if (streamRef.current) {
      streamRef.current.getTracks().forEach((track) => track.stop());
      streamRef.current = null;
    }
    if (videoRef.current) {
      videoRef.current.srcObject = null;
    }
    setActualSignal(null);
  }, []);

  // Discover connected Windows UVC / HDMI capture cards via Rust Media Foundation
  // and match them against WebView2 MediaDevices so getUserMedia targets the exact card.
  const scanVideoDevices = useCallback(async () => {
    setIsScanningVideo(true);
    setStreamError(null);
    try {
      const [mfReport, browserDevices] = await Promise.all([
        listVideoCaptureDevices().catch(() => null),
        navigator.mediaDevices?.enumerateDevices
          ? navigator.mediaDevices.enumerateDevices().catch(() => [])
          : Promise.resolve([]),
      ]);

      if (mfReport) {
        setVcamStatus(mfReport.virtualCamera);
      }

      const browserVideoInputs = browserDevices.filter(
        (d) => d.kind === "videoinput"
      );

      const resolved: ResolvedCaptureDevice[] = [];
      const mfDevices: VideoCaptureDevice[] = mfReport?.devices ?? [];

      if (mfDevices.length > 0) {
        for (const mf of mfDevices) {
          const mfNorm = normalizeName(mf.name);
          const matchedBrowser = browserVideoInputs.find((b) => {
            if (!b.label) return false;
            const bNorm = normalizeName(b.label);
            return (
              bNorm === mfNorm ||
              bNorm.includes(mfNorm) ||
              mfNorm.includes(bNorm)
            );
          });
          resolved.push({
            id: mf.id,
            name: mf.name,
            browserDeviceId: matchedBrowser?.deviceId ?? null,
            isCaptureCard: mf.isCaptureCard,
            backend: mf.backend,
          });
        }
      } else {
        // Fallback when running in browser preview without Tauri Media Foundation
        for (let i = 0; i < browserVideoInputs.length; i++) {
          const b = browserVideoInputs[i];
          const label = b.label || `Video Input ${i + 1}`;
          if (label.toLowerCase().includes("virtual camera")) continue;
          resolved.push({
            id: b.deviceId || `browser-video-${i}`,
            name: label,
            browserDeviceId: b.deviceId || null,
            isCaptureCard: /cam link|elgato|hdmi|capture|usb video/i.test(label),
            backend: "WebView2 MediaDevices",
          });
        }
      }

      setCaptureDevices(resolved);
      setSelectedDeviceId((prev) => {
        if (prev && resolved.some((d) => d.id === prev)) return prev;
        return resolved[0]?.id ?? "";
      });
    } finally {
      setIsScanningVideo(false);
    }
  }, []);

  useEffect(() => {
    void scanVideoDevices();
    const mediaDevices = navigator.mediaDevices;
    const onDeviceChange = () => {
      void scanVideoDevices();
    };
    mediaDevices?.addEventListener?.("devicechange", onDeviceChange);
    return () => {
      mediaDevices?.removeEventListener?.("devicechange", onDeviceChange);
      stopMediaStream();
    };
  }, [scanVideoDevices, stopMediaStream]);

  // Start or restart real WebView2 <video> stream when HDMI capture preview is active
  const startHdmiStream = useCallback(
    async (
      device: ResolvedCaptureDevice,
      res: string,
      targetFps: string
    ): Promise<boolean> => {
      stopMediaStream();
      setStreamError(null);

      if (!navigator.mediaDevices?.getUserMedia) {
        setStreamError(
          "Live video capture is unavailable in this runtime environment."
        );
        return false;
      }

      const { width, height } = parseResolution(res);
      const fpsNum = Number(targetFps) || 30;

      const videoConstraints: MediaTrackConstraints = {
        width: { ideal: width },
        height: { ideal: height },
        frameRate: { ideal: fpsNum },
      };
      if (device.browserDeviceId) {
        videoConstraints.deviceId = { exact: device.browserDeviceId };
      }

      try {
        const stream = await navigator.mediaDevices.getUserMedia({
          video: videoConstraints,
          audio: false,
        });
        streamRef.current = stream;

        const track = stream.getVideoTracks()[0];
        if (track) {
          const settings = track.getSettings();
          setActualSignal({
            width: settings.width ?? width,
            height: settings.height ?? height,
            fps: Math.round(settings.frameRate ?? fpsNum),
          });
          track.onended = () => {
            stopMediaStream();
            setPreviewActive(false);
            onWebcamStatusChange("disconnected");
            void stopVirtualCamera().then(setVcamStatus).catch(() => {});
          };
        }

        if (videoRef.current) {
          videoRef.current.srcObject = stream;
          await videoRef.current.play().catch(() => {});
        }
        return true;
      } catch (err) {
        const msg =
          err instanceof Error ? err.message : "Could not open video stream.";
        setStreamError(
          msg.includes("NotAllowed") || msg.includes("Permission")
            ? "Camera access was denied. Allow camera access in Windows Privacy Settings for TetherDesk."
            : msg.includes("NotReadable") || msg.includes("busy")
              ? "This capture device is currently in use by another application (such as OBS or Zoom)."
              : `Could not start video stream: ${msg}`
        );
        return false;
      }
    },
    [stopMediaStream, onWebcamStatusChange]
  );

  // Re-negotiate stream when resolution/FPS/device changes while live on HDMI Capture
  useEffect(() => {
    if (
      source === "hdmi_capture" &&
      isLiveFeedVisible &&
      selectedCaptureDevice
    ) {
      void startHdmiStream(selectedCaptureDevice, resolution, fps);
    } else if (!isLiveFeedVisible || source !== "hdmi_capture") {
      stopMediaStream();
    }
  }, [
    source,
    isLiveFeedVisible,
    selectedCaptureDevice,
    resolution,
    fps,
    startHdmiStream,
    stopMediaStream,
  ]);

  // Keep status honest when camera or source changes
  useEffect(() => {
    if (isUnsupportedConfig && isSelectedSourceAvailable) {
      if (webcamStatus !== "unsupported") {
        onWebcamStatusChange("unsupported");
      }
      return;
    }

    if (!isSelectedSourceAvailable) {
      if (isRunning || previewActive) {
        setPreviewActive(false);
        stopMediaStream();
        onWebcamStatusChange("disconnected");
        void stopVirtualCamera().then(setVcamStatus).catch(() => {});
      } else if (
        webcamStatus !== "no_source" &&
        webcamStatus !== "disconnected"
      ) {
        onWebcamStatusChange("no_source");
      }
      return;
    }

    if (
      webcamStatus === "no_source" ||
      webcamStatus === "disconnected" ||
      webcamStatus === "unsupported"
    ) {
      onWebcamStatusChange(previewActive ? "preview_active" : "source_connected");
    }
  }, [
    isSelectedSourceAvailable,
    isUnsupportedConfig,
    isRunning,
    previewActive,
    webcamStatus,
    onWebcamStatusChange,
    stopMediaStream,
  ]);

  function handleSelectSource(next: WebcamSourceType) {
    if (next === source) return;
    stopMediaStream();
    setStreamError(null);
    setSource(next);
    setPreviewActive(false);
    if (next === "usb_live_view" && resolution === "1920x1080") {
      setResolution("1280x720");
    }
    if (isRunning) {
      onWebcamStatusChange("stopped");
      void stopVirtualCamera().then(setVcamStatus).catch(() => {});
    }
  }

  async function handleTogglePreview() {
    if (!isSelectedSourceAvailable || isUnsupportedConfig) return;
    const next = !previewActive;
    setPreviewActive(next);
    if (!next) {
      stopMediaStream();
    }
    if (!isRunning) {
      onWebcamStatusChange(next ? "preview_active" : "source_connected");
    }
  }

  async function handleToggleVirtualCamera() {
    if (!canStartVirtualCam) return;
    if (isRunning) {
      onWebcamStatusChange("stopped");
      try {
        const nextStatus = await stopVirtualCamera();
        setVcamStatus(nextStatus);
      } catch {
        // Keep UI stopped
      }
      return;
    }

    setPreviewActive(true);
    onWebcamStatusChange("starting");
    const { width, height } = parseResolution(resolution);
    const fpsNum = Number(fps) || 30;

    try {
      const nextStatus = await startVirtualCamera({
        sourceDeviceId:
          source === "hdmi_capture" ? selectedCaptureDevice?.id ?? null : null,
        sourceName:
          source === "hdmi_capture"
            ? selectedCaptureDevice?.name ?? "HDMI Capture"
            : activeSourceName,
        width,
        height,
        fps: fpsNum,
        mirror,
        cleanFeed,
      });
      setVcamStatus(nextStatus);
      onWebcamStatusChange("running");
    } catch (err) {
      setStreamError(
        err instanceof Error ? err.message : "Could not start virtual camera."
      );
      onWebcamStatusChange("stopped");
    }
  }

  async function handleTogglePopoutCleanFeed() {
    if (!canStartVirtualCam || source !== "hdmi_capture") return;
    if (popoutOpen) {
      await closeCleanFeedWindow().catch(() => {});
      setPopoutOpen(false);
      return;
    }
    const { width, height } = parseResolution(resolution);
    const fpsNum = Number(fps) || 30;
    try {
      const opened = await openCleanFeedWindow({
        deviceId: selectedCaptureDevice?.browserDeviceId ?? null,
        deviceName: selectedCaptureDevice?.name ?? "HDMI Clean Feed",
        width,
        height,
        fps: fpsNum,
        mirror,
      });
      if (opened) {
        setPopoutOpen(true);
      }
    } catch (err) {
      setStreamError(
        err instanceof Error
          ? err.message
          : "Could not open Clean-Feed pop-out window."
      );
    }
  }

  const statusMeta = getWebcamStatusMeta(webcamStatus);
  const activeSourceName =
    source === "usb_live_view"
      ? "USB Live View"
      : selectedCaptureDevice
        ? selectedCaptureDevice.name
        : "HDMI Capture";

  const aspectStyle =
    aspect === "4:3"
      ? { aspectRatio: "4 / 3" }
      : aspect === "3:2"
        ? { aspectRatio: "3 / 2" }
        : { aspectRatio: "16 / 9" };

  return (
    <div className="screen screen--wide">
      <header className="page-header page-header--compact">
        <div>
          <span className="page-eyebrow">Video Pipeline</span>
          <h1 className="page-title">Webcam</h1>
          <p className="page-description">
            Select a video source, verify the live preview, and publish your clean feed to a virtual camera.
          </p>
        </div>

        <div className="page-header-actions">
          <button
            type="button"
            className="btn btn--secondary btn--sm"
            onClick={() => void scanVideoDevices()}
            disabled={isScanningVideo}
          >
            <RefreshIcon
              size={14}
              className={isScanningVideo ? "spin" : undefined}
            />
            <span>{isScanningVideo ? "Scanning…" : "Scan Video Devices"}</span>
          </button>
          {!isSessionReady && (
            <button
              type="button"
              className="btn btn--secondary btn--sm"
              onClick={() => onNavigate("camera")}
            >
              <span>Connect Camera</span>
              <ArrowRightIcon size={14} />
            </button>
          )}
        </div>
      </header>

      {/* Model Support Tier Banner (Official & Partially Supported models) */}
      <div className="surface-section webcam-model-banner">
        <span
          className={`conn-badge conn-badge--compact conn-badge--${modelSupport.badgeTone}`}
        >
          {modelSupport.badgeLabel}
        </span>
        <span className="webcam-model-banner-text">{modelSupport.detail}</span>
      </div>

      {/* Step 1: Source Selection */}
      <section className="source-selector-grid" aria-label="Video source selection">
        <button
          type="button"
          className={`source-card ${
            source === "hdmi_capture" ? "source-card--selected" : ""
          }`}
          aria-pressed={source === "hdmi_capture"}
          onClick={() => handleSelectSource("hdmi_capture")}
        >
          <div className="source-card-top">
            <div className="source-card-title-row">
              <MonitorIcon size={16} />
              <span className="source-card-title">HDMI / UVC Capture</span>
            </div>
            <span
              className={`conn-badge conn-badge--compact ${
                hdmiAvailable ? "conn-badge--success" : "conn-badge--neutral"
              }`}
            >
              {hdmiAvailable
                ? `${captureDevices.length} Device${
                    captureDevices.length === 1 ? "" : "s"
                  } Ready`
                : "No Capture Card Detected"}
            </span>
          </div>
          <p className="source-card-desc">
            Uses your camera&apos;s HDMI output via a USB capture card (e.g. Cam Link) or Windows UVC video device for smooth full-HD video.
          </p>
        </button>

        <button
          type="button"
          className={`source-card ${
            source === "usb_live_view" ? "source-card--selected" : ""
          }`}
          aria-pressed={source === "usb_live_view"}
          onClick={() => handleSelectSource("usb_live_view")}
        >
          <div className="source-card-top">
            <div className="source-card-title-row">
              <UsbIcon size={16} />
              <span className="source-card-title">USB Live View</span>
            </div>
            <span
              className={`conn-badge conn-badge--compact ${
                usbAvailable ? "conn-badge--partial" : "conn-badge--neutral"
              }`}
            >
              {usbAvailable
                ? "Available"
                : connection.capabilities.liveView === "unsupported"
                  ? "Unsupported"
                  : "Not Verified"}
            </span>
          </div>
          <p className="source-card-desc">
            Uses your tethered USB cable. Convenient for short sessions, with lower resolution and DSLR sensor thermal limits.
          </p>
        </button>
      </section>

      <div className="studio-layout">
        {/* Step 2: Broadcast Video Monitor */}
        <section className="surface-section viewfinder-panel" aria-label="Video preview">
          <div className="viewfinder-toolbar">
            <div className="toolbar-group">
              <span className="section-title">{activeSourceName}</span>
              <span
                className={`conn-badge conn-badge--compact conn-badge--${statusMeta.tone}`}
              >
                {statusMeta.tone === "busy" && (
                  <RefreshIcon size={11} className="spin" />
                )}
                {statusMeta.tone === "success" && <CheckCircleIcon size={11} />}
                {statusMeta.tone === "error" && <AlertCircleIcon size={11} />}
                <span>{statusMeta.label}</span>
              </span>
            </div>

            <div className="signal-pills" aria-label="Signal format">
              <span className="signal-pill">
                {actualSignal
                  ? `${actualSignal.width}×${actualSignal.height}`
                  : resolution.replace("x", "×")}
              </span>
              <span className="signal-pill">
                {actualSignal ? `${actualSignal.fps} fps` : `${fps} fps`}
              </span>
              <span className="signal-pill">{aspect}</span>
            </div>
          </div>

          <div
            className={`viewfinder-stage ${
              isLiveFeedVisible
                ? isRunning
                  ? "viewfinder-stage--live viewfinder-stage--onair"
                  : "viewfinder-stage--live"
                : ""
            }`}
            style={aspectStyle}
          >
            {isLiveFeedVisible && !cleanFeed && (
              <div className="tally-badge" aria-live="polite">
                <span
                  className={`tally-dot ${isRunning ? "tally-dot--live" : ""}`}
                />
                <span>{isRunning ? "ON AIR" : "PREVIEW"}</span>
              </div>
            )}

            {isLiveFeedVisible && source === "hdmi_capture" ? (
              <video
                ref={videoRef}
                autoPlay
                playsInline
                muted
                className={`viewfinder-video ${
                  mirror ? "viewfinder-video--mirrored" : ""
                }`}
              />
            ) : (
              <EmptyState
                compact
                icon={<VideoIcon size={22} className="text-muted" />}
                title={
                  streamError
                    ? "Video stream unavailable"
                    : isUnsupportedConfig && isSelectedSourceAvailable
                      ? "1080p is not supported over USB Live View"
                      : source === "hdmi_capture"
                        ? hdmiAvailable
                          ? "Capture device ready"
                          : "No HDMI / UVC capture device detected"
                        : usbAvailable
                          ? "USB Live View is ready"
                          : isSessionReady
                            ? "USB Live View capability is not available"
                            : "No video source available"
                }
                description={
                  streamError
                    ? streamError
                    : isUnsupportedConfig && isSelectedSourceAvailable
                      ? "Switch Output Resolution to 1280 × 720 for USB Live View, or use an external HDMI Capture device for 1080p."
                      : source === "hdmi_capture"
                        ? hdmiAvailable
                          ? `Detected ${selectedCaptureDevice?.name}. Click Start Preview or Start Virtual Camera to open the live video feed.`
                          : "Connect a USB HDMI capture card (such as Elgato Cam Link or a generic USB HDMI capture dongle) and click Scan Video Devices."
                        : usbAvailable
                          ? "USB Live View is reported as supported by your camera."
                          : isSessionReady
                            ? "The connected camera does not report USB Live View support. Connect an external HDMI capture card to stream live video."
                            : "Connect your camera on the Camera page, or connect an HDMI capture card."
                }
              />
            )}
          </div>

          <div className="viewfinder-footer">
            <span className="policy-inline">
              <ShieldIcon size={14} className="text-accent" />
              <span>
                {source === "hdmi_capture" && vcamStatus
                  ? vcamStatus.detail
                  : "Thermal safety: legacy DSLRs automatically pause Live View to protect the image sensor."}
              </span>
            </span>
          </div>
        </section>

        {/* Step 3 & 4: Broadcast Controls + Output Readiness */}
        <aside className="surface-section studio-controls" aria-label="Webcam controls">
          <div className="section-header">
            <h2 className="section-title">Video Controls</h2>
            <span className="section-meta">
              {isSelectedSourceAvailable ? "Ready" : "Unavailable"}
            </span>
          </div>

          <button
            type="button"
            className={`btn btn--full ${
              isRunning ? "btn--ghost-danger" : "btn--primary"
            }`}
            disabled={!canStartVirtualCam || isStarting}
            onClick={() => void handleToggleVirtualCamera()}
          >
            <VideoIcon size={15} />
            <span>
              {isStarting
                ? "Starting Virtual Camera…"
                : isRunning
                  ? "Stop Virtual Camera"
                  : "Start Virtual Camera"}
            </span>
          </button>

          <button
            type="button"
            className="btn btn--secondary btn--sm btn--full"
            disabled={!canStartVirtualCam || isRunning}
            onClick={() => void handleTogglePreview()}
          >
            {previewActive ? "Stop Preview" : "Start Preview"}
          </button>

          {source === "hdmi_capture" && isTauriRuntime() && (
            <button
              type="button"
              className="btn btn--secondary btn--sm btn--full"
              disabled={!canStartVirtualCam}
              onClick={() => void handleTogglePopoutCleanFeed()}
              title="Open a borderless 16:9 clean-feed window for instant OBS Window Capture or Zoom Screen Share"
            >
              <MaximizeIcon size={13} />
              <span>
                {popoutOpen ? "Close Clean-Feed Pop-Out" : "Pop-Out Clean Feed (16:9)"}
              </span>
            </button>
          )}

          {source === "hdmi_capture" && (
            <div className="control-block">
              <label className="control-label" htmlFor="webcam-device">
                Capture Device
              </label>
              <select
                id="webcam-device"
                className="select-input capture-device-select"
                value={selectedCaptureDevice?.id ?? ""}
                disabled={!hdmiAvailable}
                onChange={(e) => setSelectedDeviceId(e.currentTarget.value)}
              >
                {captureDevices.length === 0 ? (
                  <option value="">No video devices found</option>
                ) : (
                  captureDevices.map((dev) => (
                    <option key={dev.id} value={dev.id}>
                      {dev.isCaptureCard ? `${dev.name} (HDMI/UVC)` : dev.name}
                    </option>
                  ))
                )}
              </select>
            </div>
          )}

          <div className="control-block">
            <label className="control-label" htmlFor="webcam-res">
              Resolution
            </label>
            <select
              id="webcam-res"
              className="select-input mono"
              value={resolution}
              onChange={(e) => setResolution(e.currentTarget.value)}
            >
              <option value="1920x1080">
                1920 × 1080 (Full HD — HDMI/UVC)
              </option>
              <option value="1280x720">1280 × 720 (HD)</option>
              <option value="1024x576">1024 × 576 (SD Wide)</option>
            </select>
          </div>

          <div className="control-block">
            <label className="control-label" htmlFor="webcam-fps">
              Frame Rate
            </label>
            <select
              id="webcam-fps"
              className="select-input mono"
              value={fps}
              onChange={(e) => setFps(e.currentTarget.value)}
            >
              {source === "hdmi_capture" && <option value="60">60 fps</option>}
              <option value="30">30 fps</option>
              <option value="24">24 fps</option>
            </select>
          </div>

          <div className="control-toggle-row">
            <span className="control-label">Mirror preview</span>
            <label className="toggle">
              <input
                type="checkbox"
                checked={mirror}
                onChange={(e) => setMirror(e.currentTarget.checked)}
              />
              <span className="toggle-track" aria-hidden="true" />
              <span className="sr-only">Mirror preview</span>
            </label>
          </div>

          <div className="side-block">
            <div className="side-block-header">
              <span className="micro-label">Virtual Output Sink</span>
              <span className="section-meta">
                {vcamStatus?.sinkAvailable
                  ? vcamStatus.sinkName
                  : isRunning
                    ? "Clean Feed Active"
                    : "Standby"}
              </span>
            </div>
            <div className="compat-apps-list">
              {COMPATIBLE_APPS.map((app) => (
                <span
                  key={app}
                  className={`compat-app-chip ${
                    isRunning ? "compat-app-chip--ready" : ""
                  }`}
                >
                  {app}
                </span>
              ))}
            </div>
          </div>

          <CollapsibleSection title="Advanced Video Settings" compact>
            <div className="control-block">
              <label className="control-label" htmlFor="webcam-aspect">
                Aspect Ratio
              </label>
              <select
                id="webcam-aspect"
                className="select-input mono"
                value={aspect}
                onChange={(e) => setAspect(e.currentTarget.value)}
              >
                <option value="16:9">16:9 Widescreen</option>
                <option value="4:3">4:3 Standard</option>
                <option value="3:2">3:2 Native DSLR</option>
              </select>
            </div>

            <div className="control-toggle-row">
              <span className="control-label">Clean feed (hide overlay)</span>
              <label className="toggle">
                <input
                  type="checkbox"
                  checked={cleanFeed}
                  onChange={(e) => setCleanFeed(e.currentTarget.checked)}
                />
                <span className="toggle-track" aria-hidden="true" />
                <span className="sr-only">Clean feed</span>
              </label>
            </div>

            <p className="control-footnote">
              Windows Media Foundation enumerates connected UVC / HDMI capture cards automatically. For system-wide Virtual Camera output in Zoom, Discord, and Meet, pair with OBS Virtual Camera.
            </p>
          </CollapsibleSection>
        </aside>
      </div>
    </div>
  );
}
