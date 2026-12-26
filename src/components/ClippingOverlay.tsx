import { useEffect, useRef } from "react";

interface ClippingOverlayProps {
  previewUrl: string | null | undefined;
  fillMode: boolean;
}

const MAX_MASK_DIM = 720;

/**
 * Draws a translucent red mask over blown highlights (R,G,B >= 253)
 * and blue mask over crushed shadows (R,G,B <= 2) directly over the active photo.
 */
export function ClippingOverlay({
  previewUrl,
  fillMode,
}: ClippingOverlayProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    if (!previewUrl) {
      ctx.clearRect(0, 0, canvas.width, canvas.height);
      return;
    }

    let cancelled = false;
    const img = new Image();
    img.crossOrigin = "anonymous";

    img.onload = () => {
      if (cancelled) return;
      const nw = img.naturalWidth || 1;
      const nh = img.naturalHeight || 1;
      const scale = Math.min(1, MAX_MASK_DIM / Math.max(nw, nh));
      const w = Math.max(1, Math.round(nw * scale));
      const h = Math.max(1, Math.round(nh * scale));

      canvas.width = w;
      canvas.height = h;

      const off = document.createElement("canvas");
      off.width = w;
      off.height = h;
      const offCtx = off.getContext("2d", { willReadFrequently: true });
      if (!offCtx) return;

      offCtx.drawImage(img, 0, 0, w, h);
      const src = offCtx.getImageData(0, 0, w, h).data;
      const outImg = ctx.createImageData(w, h);
      const dst = outImg.data;

      for (let i = 0; i < src.length; i += 4) {
        const r = src[i];
        const g = src[i + 1];
        const b = src[i + 2];

        if (r >= 253 && g >= 253 && b >= 253) {
          // Blown highlights -> vivid translucent red
          dst[i] = 239;
          dst[i + 1] = 68;
          dst[i + 2] = 68;
          dst[i + 3] = 175;
        } else if (r <= 2 && g <= 2 && b <= 2) {
          // Crushed shadows -> vivid translucent blue
          dst[i] = 59;
          dst[i + 1] = 130;
          dst[i + 2] = 246;
          dst[i + 3] = 175;
        } else {
          dst[i + 3] = 0;
        }
      }

      ctx.putImageData(outImg, 0, 0);
    };

    img.onerror = () => {
      if (!cancelled) {
        ctx.clearRect(0, 0, canvas.width, canvas.height);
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
    <canvas
      ref={canvasRef}
      aria-hidden="true"
      className={`clipping-overlay-canvas ${
        fillMode ? "clipping-overlay-canvas--fill" : ""
      }`}
    />
  );
}
