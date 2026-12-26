import { useEffect, useMemo, useRef, useState } from "react";
import { closeCleanFeedWindow } from "../services/cameraService";

/**
 * Dedicated borderless 16:9 Clean-Feed pop-out window (`?mode=cleanfeed`).
 * Designed for pixel-perfect OBS Window Capture or Zoom / Discord Screen Share.
 * Hover reveals a subtle close button; Esc closes immediately.
 */
export function CleanFeedWindow() {
  const params = useMemo(
    () => new URLSearchParams(window.location.search),
    []
  );
  const deviceId = params.get("deviceId") || "";
  const deviceName = params.get("name") || "Clean Feed";
  const width = Number(params.get("w")) || 1920;
  const height = Number(params.get("h")) || 1080;
  const fps = Number(params.get("fps")) || 30;
  const mirror = params.get("mirror") === "1";

  const videoRef = useRef<HTMLVideoElement | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === "Escape") {
        void closeCleanFeedWindow();
      }
    }
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  useEffect(() => {
    let active = true;
    let stream: MediaStream | null = null;

    async function startStream() {
      if (!navigator.mediaDevices?.getUserMedia) {
        setError("Video capture is unavailable in this runtime.");
        return;
      }

      const constraints: MediaTrackConstraints = {
        width: { ideal: width },
        height: { ideal: height },
        frameRate: { ideal: fps },
      };
      if (deviceId) {
        constraints.deviceId = { exact: deviceId };
      }

      try {
        stream = await navigator.mediaDevices.getUserMedia({
          video: constraints,
          audio: false,
        });
        if (!active) {
          stream.getTracks().forEach((t) => t.stop());
          return;
        }
        if (videoRef.current) {
          videoRef.current.srcObject = stream;
          await videoRef.current.play().catch(() => {});
        }
      } catch (err) {
        if (!active) return;
        const msg =
          err instanceof Error ? err.message : "Could not open video stream.";
        setError(msg);
      }
    }

    void startStream();
    return () => {
      active = false;
      if (stream) {
        stream.getTracks().forEach((t) => t.stop());
      }
    };
  }, [deviceId, width, height, fps]);

  return (
    <div className="clean-feed-window" data-tauri-drag-region>
      {error ? (
        <div className="clean-feed-error">
          <span className="mono">{deviceName}</span>
          <p>{error}</p>
        </div>
      ) : (
        <video
          ref={videoRef}
          autoPlay
          playsInline
          muted
          className={`clean-feed-video ${
            mirror ? "viewfinder-video--mirrored" : ""
          }`}
        />
      )}

      <div className="clean-feed-hover-bar" data-tauri-drag-region>
        <span className="clean-feed-hover-label mono">
          {deviceName} · {width}×{height} @ {fps} fps
        </span>
        <button
          type="button"
          className="clean-feed-close-btn"
          onClick={() => void closeCleanFeedWindow()}
          title="Close Clean Feed (Esc)"
          aria-label="Close Clean Feed"
        >
          ✕
        </button>
      </div>
    </div>
  );
}
