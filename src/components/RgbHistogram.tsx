import { useEffect, useRef, useState } from "react";

interface RgbHistogramProps {
  previewUrl: string | null | undefined;
}

interface HistogramStats {
  shadowClipPct: number;
  highlightClipPct: number;
}

const CANVAS_W = 256;
const CANVAS_H = 68;
const SAMPLE_MAX_DIM = 240;

export function RgbHistogram({ previewUrl }: RgbHistogramProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [stats, setStats] = useState<HistogramStats | null>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    if (!previewUrl) {
      ctx.clearRect(0, 0, CANVAS_W, CANVAS_H);
      setStats(null);
      return;
    }

    let cancelled = false;
    const img = new Image();
    img.crossOrigin = "anonymous";

    img.onload = () => {
      if (cancelled) return;
      const scale = Math.min(
        1,
        SAMPLE_MAX_DIM / Math.max(img.naturalWidth || 1, img.naturalHeight || 1)
      );
      const sw = Math.max(1, Math.round((img.naturalWidth || 1) * scale));
      const sh = Math.max(1, Math.round((img.naturalHeight || 1) * scale));

      const offscreen = document.createElement("canvas");
      offscreen.width = sw;
      offscreen.height = sh;
      const offCtx = offscreen.getContext("2d", { willReadFrequently: true });
      if (!offCtx) return;

      offCtx.drawImage(img, 0, 0, sw, sh);
      const pixels = offCtx.getImageData(0, 0, sw, sh).data;

      const rBins = new Uint32Array(256);
      const gBins = new Uint32Array(256);
      const bBins = new Uint32Array(256);
      const lBins = new Uint32Array(256);

      const totalPixels = sw * sh;
      let shadowClip = 0;
      let highlightClip = 0;

      for (let i = 0; i < pixels.length; i += 4) {
        const r = pixels[i];
        const g = pixels[i + 1];
        const b = pixels[i + 2];
        const l = Math.min(255, Math.round(0.2126 * r + 0.7152 * g + 0.0722 * b));

        rBins[r]++;
        gBins[g]++;
        bBins[b]++;
        lBins[l]++;

        if (r <= 2 && g <= 2 && b <= 2) shadowClip++;
        if (r >= 253 && g >= 253 && b >= 253) highlightClip++;
      }

      // Normalize against 98th-percentile-like peak (ignoring extreme 0 and 255 spikes)
      let maxVal = 1;
      for (let i = 2; i < 254; i++) {
        if (rBins[i] > maxVal) maxVal = rBins[i];
        if (gBins[i] > maxVal) maxVal = gBins[i];
        if (bBins[i] > maxVal) maxVal = bBins[i];
        if (lBins[i] > maxVal) maxVal = lBins[i];
      }

      ctx.clearRect(0, 0, CANVAS_W, CANVAS_H);

      // Subtle quarter-tone vertical gridlines
      ctx.strokeStyle = "rgba(255, 255, 255, 0.07)";
      ctx.lineWidth = 1;
      for (const x of [64, 128, 192]) {
        ctx.beginPath();
        ctx.moveTo(x + 0.5, 0);
        ctx.lineTo(x + 0.5, CANVAS_H);
        ctx.stroke();
      }

      const drawChannel = (bins: Uint32Array, fill: string, stroke: string) => {
        ctx.beginPath();
        ctx.moveTo(0, CANVAS_H);
        for (let i = 0; i < 256; i++) {
          const norm = Math.min(1, bins[i] / maxVal);
          const y = CANVAS_H - norm * (CANVAS_H - 4);
          ctx.lineTo(i, y);
        }
        ctx.lineTo(255, CANVAS_H);
        ctx.closePath();
        ctx.fillStyle = fill;
        ctx.fill();
        ctx.strokeStyle = stroke;
        ctx.lineWidth = 1;
        ctx.stroke();
      };

      ctx.globalCompositeOperation = "screen";
      drawChannel(rBins, "rgba(239, 68, 68, 0.34)", "rgba(248, 113, 113, 0.65)");
      drawChannel(gBins, "rgba(34, 197, 94, 0.34)", "rgba(74, 222, 128, 0.65)");
      drawChannel(bBins, "rgba(59, 130, 246, 0.38)", "rgba(96, 165, 250, 0.7)");
      ctx.globalCompositeOperation = "source-over";
      drawChannel(lBins, "rgba(255, 255, 255, 0.08)", "rgba(255, 255, 255, 0.35)");

      setStats({
        shadowClipPct: totalPixels > 0 ? (shadowClip / totalPixels) * 100 : 0,
        highlightClipPct:
          totalPixels > 0 ? (highlightClip / totalPixels) * 100 : 0,
      });
    };

    img.onerror = () => {
      if (!cancelled) {
        ctx.clearRect(0, 0, CANVAS_W, CANVAS_H);
        setStats(null);
      }
    };

    img.src = previewUrl;
    return () => {
      cancelled = true;
    };
  }, [previewUrl]);

  if (!previewUrl) {
    return null;
  }

  return (
    <div className="histogram-box" aria-label="RGB Histogram">
      <div className="histogram-header">
        <span className="histogram-title">RGB Histogram</span>
        {stats && (
          <span className="histogram-clip mono">
            <span
              className={stats.shadowClipPct >= 1 ? "text-warning" : undefined}
              title="Clipped shadows"
            >
              S {stats.shadowClipPct.toFixed(1)}%
            </span>
            <span>·</span>
            <span
              className={stats.highlightClipPct >= 1 ? "text-error" : undefined}
              title="Clipped highlights"
            >
              H {stats.highlightClipPct.toFixed(1)}%
            </span>
          </span>
        )}
      </div>
      <canvas
        ref={canvasRef}
        width={CANVAS_W}
        height={CANVAS_H}
        className="histogram-canvas"
      />
    </div>
  );
}
