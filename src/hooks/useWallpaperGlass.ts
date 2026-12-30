import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type React from 'react';
import type { WallpaperInfo, WorkAreaRect } from '../types';

export interface WallpaperGlassState {
  blurredUrl: string | null;
  monitorOffsetX: number;
  monitorOffsetY: number;
  monitorWidth: number;
  monitorHeight: number;
  sampleRegionLuma: (rect: { x: number; y: number; w: number; h: number }) => number | null;
  sampleRegionIsDark: (rect: { x: number; y: number; w: number; h: number }) => boolean;
}

const MAX_GLASS_CANVAS_SIDE = 960;
const LUMA_COLS = 32;
const LUMA_ROWS = 18;

function drawWallpaperWithStyle(
  ctx: CanvasRenderingContext2D,
  img: HTMLImageElement,
  cw: number,
  ch: number,
  style: string,
  physCanvasScale: number
) {
  const iw = img.naturalWidth || img.width;
  const ih = img.naturalHeight || img.height;
  if (!iw || !ih) return;

  ctx.clearRect(0, 0, cw, ch);
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = 'high';

  switch (style) {
    case 'stretch':
      ctx.drawImage(img, 0, 0, cw, ch);
      return;
    case 'fit': {
      const s = Math.min(cw / iw, ch / ih);
      const dw = iw * s;
      const dh = ih * s;
      ctx.drawImage(img, (cw - dw) / 2, (ch - dh) / 2, dw, dh);
      return;
    }
    case 'center': {
      const dw = iw * physCanvasScale;
      const dh = ih * physCanvasScale;
      ctx.drawImage(img, (cw - dw) / 2, (ch - dh) / 2, dw, dh);
      return;
    }
    case 'tile': {
      const tileCanvas = document.createElement('canvas');
      try {
        tileCanvas.width = Math.max(1, Math.round(iw * physCanvasScale));
        tileCanvas.height = Math.max(1, Math.round(ih * physCanvasScale));
        const tctx = tileCanvas.getContext('2d');
        if (tctx) {
          tctx.drawImage(img, 0, 0, tileCanvas.width, tileCanvas.height);
          const pat = ctx.createPattern(tileCanvas, 'repeat');
          if (pat) {
            ctx.fillStyle = pat;
            ctx.fillRect(0, 0, cw, ch);
            return;
          }
        }
        ctx.drawImage(img, 0, 0, cw, ch);
      } finally {
        tileCanvas.width = 0;
        tileCanvas.height = 0;
      }
      return;
    }
    case 'fill':
    case 'span':
    default: {
      const s = Math.max(cw / iw, ch / ih);
      const dw = iw * s;
      const dh = ih * s;
      ctx.drawImage(img, (cw - dw) / 2, (ch - dh) / 2, dw, dh);
    }
  }
}

/**
 * Generates a compact (~2 MiB GPU texture, ~40–90 KB JPEG blob), pixel-aligned,
 * edge-clamped optical Gaussian blurred wallpaper texture for DeskCapsule's hybrid
 * transparent mode. Because Chromium/WebView2 cannot apply CSS `backdrop-filter` to
 * pixels behind a transparent Win32 HWND, this gives capsules, expanded panels, and
 * drawers authentic, silky-smooth optical frosted-glass refraction with zero dot-grid
 * artifacts and zero per-frame blur overhead.
 */
export function useWallpaperGlass(
  wallpaper: WallpaperInfo,
  workArea: WorkAreaRect,
  viewport: { width: number; height: number },
  blurPx: number,
  enabled: boolean,
  isTauri: boolean
): WallpaperGlassState {
  const [blurredUrl, setBlurredUrl] = useState<string | null>(null);
  const loadedImgRef = useRef<{ url: string; img: HTMLImageElement } | null>(null);
  const imgEvictTimerRef = useRef<number | null>(null);
  const lumaGridRef = useRef<Float32Array | null>(null);
  const activeObjectUrlRef = useRef<string | null>(null);
  const pendingRevokeTimersRef = useRef<Map<number, string>>(new Map());
  const renderSeqRef = useRef(0);

  const scale = isTauri ? window.devicePixelRatio || 1 : 1;
  const monitorWidth =
    wallpaper.monitorWidth && wallpaper.monitorWidth > 0
      ? wallpaper.monitorWidth / scale
      : viewport.width;
  const monitorHeight =
    wallpaper.monitorHeight && wallpaper.monitorHeight > 0
      ? wallpaper.monitorHeight / scale
      : viewport.height;
  const monitorOffsetX =
    wallpaper.monitorWidth && wallpaper.monitorWidth > 0
      ? ((wallpaper.monitorLeft ?? 0) - workArea.left) / scale
      : 0;
  const monitorOffsetY =
    wallpaper.monitorHeight && wallpaper.monitorHeight > 0
      ? ((wallpaper.monitorTop ?? 0) - workArea.top) / scale
      : 0;

  const wallpaperStyle = wallpaper.wallpaperStyle || 'fill';

  const clearDecodedImgCache = useCallback(() => {
    if (imgEvictTimerRef.current !== null) {
      window.clearTimeout(imgEvictTimerRef.current);
      imgEvictTimerRef.current = null;
    }
    if (loadedImgRef.current) {
      loadedImgRef.current.img.onload = null;
      loadedImgRef.current.img.onerror = null;
      loadedImgRef.current = null;
    }
  }, []);

  const scheduleDecodedImgEviction = useCallback(() => {
    if (imgEvictTimerRef.current !== null) {
      window.clearTimeout(imgEvictTimerRef.current);
    }
    // Release the uncompressed decoded wallpaper bitmap after short idle so the renderer
    // never pins 10–33 MiB RGBA memory once the compact blurred JPEG Blob is ready.
    imgEvictTimerRef.current = window.setTimeout(() => {
      imgEvictTimerRef.current = null;
      if (loadedImgRef.current) {
        loadedImgRef.current.img.onload = null;
        loadedImgRef.current.img.onerror = null;
        loadedImgRef.current = null;
      }
    }, 8000);
  }, []);

  const revokeAllUrls = useCallback(() => {
    for (const [tid, pendingUrl] of pendingRevokeTimersRef.current.entries()) {
      window.clearTimeout(tid);
      URL.revokeObjectURL(pendingUrl);
    }
    pendingRevokeTimersRef.current.clear();
    if (activeObjectUrlRef.current) {
      URL.revokeObjectURL(activeObjectUrlRef.current);
      activeObjectUrlRef.current = null;
    }
  }, []);

  useEffect(() => {
    return () => {
      // Invalidate any in-flight img.onload / canvas.toBlob callback before revoking URLs
      renderSeqRef.current += 1;
      clearDecodedImgCache();
      lumaGridRef.current = null;
      revokeAllUrls();
    };
  }, [clearDecodedImgCache, revokeAllUrls]);

  useEffect(() => {
    // Always bump sequence BEFORE early return so in-flight async callbacks can never
    // resurrect a leaked Blob URL after disabling hybrid glass or clearing wallpaper.
    const seq = ++renderSeqRef.current;

    if (!enabled || !wallpaper.dataUrl || monitorWidth < 64 || monitorHeight < 64) {
      clearDecodedImgCache();
      lumaGridRef.current = null;
      revokeAllUrls();
      setBlurredUrl(null);
      return;
    }

    const url = wallpaper.dataUrl;
    let debounceTimer: number | null = null;
    let loadingImg: HTMLImageElement | null = null;

    const runBlurPass = (img: HTMLImageElement) => {
      if (renderSeqRef.current !== seq) return;
      const canvasScale = Math.min(
        1,
        MAX_GLASS_CANVAS_SIDE / Math.max(monitorWidth, monitorHeight)
      );
      const cw = Math.max(64, Math.round(monitorWidth * canvasScale));
      const ch = Math.max(64, Math.round(monitorHeight * canvasScale));
      // Physical-pixel to canvas ratio so `center` & `tile` align 1:1 on 125%/150%/200% DPI
      const physCanvasScale =
        wallpaper.monitorWidth && wallpaper.monitorWidth > 0
          ? cw / wallpaper.monitorWidth
          : canvasScale / scale;

      const baseCanvas = document.createElement('canvas');
      const padded = document.createElement('canvas');
      const outCanvas = document.createElement('canvas');
      let handoffToBlob = false;

      try {
        baseCanvas.width = cw;
        baseCanvas.height = ch;
        const baseCtx = baseCanvas.getContext('2d', { alpha: false });
        if (!baseCtx) return;
        drawWallpaperWithStyle(baseCtx, img, cw, ch, wallpaperStyle, physCanvasScale);

        // Calibrated Apple crystal-clear frosted glass: Canvas2D blur() takes Gaussian sigma
        // (visual radius ≈ 2× sigma), so ~7.8px sigma at blur=64 equals a crisp ~16px macOS/Figma
        // frosted blur without turning the wallpaper into opaque grey haze.
        const opticalCssBlur = Math.max(3, Math.min(10, blurPx * 0.122));
        const sigma = opticalCssBlur * canvasScale;
        const pad = Math.min(80, Math.max(6, Math.ceil(sigma * 2.6)));

        // Pad & clamp outer 1px edge strips before blurring so glass near monitor edges
        // never exhibits dark/transparent vignette seams
        padded.width = cw + pad * 2;
        padded.height = ch + pad * 2;
        const pctx = padded.getContext('2d', { alpha: false });
        if (!pctx) return;

        pctx.drawImage(baseCanvas, pad, pad);
        pctx.drawImage(baseCanvas, 0, 0, cw, 1, pad, 0, cw, pad);
        pctx.drawImage(baseCanvas, 0, ch - 1, cw, 1, pad, pad + ch, cw, pad);
        pctx.drawImage(baseCanvas, 0, 0, 1, ch, 0, pad, pad, ch);
        pctx.drawImage(baseCanvas, cw - 1, 0, 1, ch, pad + cw, pad, pad, ch);
        pctx.drawImage(baseCanvas, 0, 0, 1, 1, 0, 0, pad, pad);
        pctx.drawImage(baseCanvas, cw - 1, 0, 1, 1, pad + cw, 0, pad, pad);
        pctx.drawImage(baseCanvas, 0, ch - 1, 1, 1, 0, pad + ch, pad, pad);
        pctx.drawImage(baseCanvas, cw - 1, ch - 1, 1, 1, pad + cw, pad + ch, pad, pad);
        baseCanvas.width = 0;
        baseCanvas.height = 0;

        outCanvas.width = cw;
        outCanvas.height = ch;
        const outCtx = outCanvas.getContext('2d', { alpha: false });
        if (!outCtx) return;

        // Crystal-clear glass radiance: vivid saturation + clean micro-contrast + subtle lift
        outCtx.filter = `blur(${sigma.toFixed(2)}px) saturate(175%) contrast(1.07) brightness(1.05)`;
        outCtx.drawImage(padded, -pad, -pad);
        outCtx.filter = 'none';
        padded.width = 0;
        padded.height = 0;

        // Sample 32x18 luminance map directly from the rendered glass texture so adaptive text
        // and pagination-dot contrast matches the exact perceived glass brightness behind labels.
        const lumaCanvas = document.createElement('canvas');
        try {
          lumaCanvas.width = LUMA_COLS;
          lumaCanvas.height = LUMA_ROWS;
          const lctx = lumaCanvas.getContext('2d', { willReadFrequently: true });
          if (lctx) {
            lctx.drawImage(outCanvas, 0, 0, LUMA_COLS, LUMA_ROWS);
            const pixels = lctx.getImageData(0, 0, LUMA_COLS, LUMA_ROWS).data;
            const grid = new Float32Array(LUMA_COLS * LUMA_ROWS);
            for (let i = 0; i < grid.length; i++) {
              const o = i * 4;
              grid[i] = 0.299 * pixels[o] + 0.587 * pixels[o + 1] + 0.114 * pixels[o + 2];
            }
            lumaGridRef.current = grid;
          }
        } catch {
          // Ignore if canvas readback is restricted
        } finally {
          lumaCanvas.width = 0;
          lumaCanvas.height = 0;
        }

        handoffToBlob = true;
        outCanvas.toBlob(
          (blob) => {
            outCanvas.width = 0;
            outCanvas.height = 0;
            if (!blob || renderSeqRef.current !== seq) return;
            const nextUrl = URL.createObjectURL(blob);
            const prevUrl = activeObjectUrlRef.current;
            activeObjectUrlRef.current = nextUrl;
            setBlurredUrl(nextUrl);
            if (prevUrl) {
              const tid = window.setTimeout(() => {
                pendingRevokeTimersRef.current.delete(tid);
                URL.revokeObjectURL(prevUrl);
              }, 800);
              pendingRevokeTimersRef.current.set(tid, prevUrl);
            }
            scheduleDecodedImgEviction();
          },
          'image/jpeg',
          0.92
        );
      } finally {
        baseCanvas.width = 0;
        baseCanvas.height = 0;
        padded.width = 0;
        padded.height = 0;
        if (!handoffToBlob) {
          outCanvas.width = 0;
          outCanvas.height = 0;
        }
      }
    };

    const cached = loadedImgRef.current;
    if (cached && cached.url === url && cached.img.complete && cached.img.naturalWidth > 0) {
      debounceTimer = window.setTimeout(() => {
        debounceTimer = null;
        runBlurPass(cached.img);
      }, 20);
    } else {
      const img = new Image();
      loadingImg = img;
      img.crossOrigin = 'anonymous';
      img.onload = () => {
        img.onload = null;
        img.onerror = null;
        if (renderSeqRef.current !== seq) return;
        loadedImgRef.current = { url, img };
        runBlurPass(img);
      };
      img.onerror = () => {
        img.onload = null;
        img.onerror = null;
        if (renderSeqRef.current !== seq) return;
        clearDecodedImgCache();
        lumaGridRef.current = null;
        revokeAllUrls();
        setBlurredUrl(null);
      };
      img.src = url;
    }

    return () => {
      renderSeqRef.current += 1;
      if (debounceTimer !== null) {
        window.clearTimeout(debounceTimer);
      }
      if (loadingImg) {
        loadingImg.onload = null;
        loadingImg.onerror = null;
        loadingImg = null;
      }
    };
  }, [
    enabled,
    wallpaper.dataUrl,
    wallpaper.monitorWidth,
    wallpaperStyle,
    monitorWidth,
    monitorHeight,
    scale,
    blurPx,
    clearDecodedImgCache,
    revokeAllUrls,
    scheduleDecodedImgEviction,
  ]);

  const sampleRegionLuma = useCallback(
    (rect: { x: number; y: number; w: number; h: number }): number | null => {
      const grid = lumaGridRef.current;
      if (!grid || monitorWidth <= 0 || monitorHeight <= 0) {
        return null;
      }
      const x0 = Math.max(0, Math.min(1, (rect.x - monitorOffsetX) / monitorWidth));
      const y0 = Math.max(0, Math.min(1, (rect.y - monitorOffsetY) / monitorHeight));
      const x1 = Math.max(x0, Math.min(1, (rect.x + rect.w - monitorOffsetX) / monitorWidth));
      const y1 = Math.max(y0, Math.min(1, (rect.y + rect.h - monitorOffsetY) / monitorHeight));

      const c0 = Math.min(LUMA_COLS - 1, Math.max(0, Math.floor(x0 * LUMA_COLS)));
      const c1 = Math.min(LUMA_COLS - 1, Math.max(c0, Math.ceil(x1 * LUMA_COLS) - 1));
      const r0 = Math.min(LUMA_ROWS - 1, Math.max(0, Math.floor(y0 * LUMA_ROWS)));
      const r1 = Math.min(LUMA_ROWS - 1, Math.max(r0, Math.ceil(y1 * LUMA_ROWS) - 1));

      let sum = 0;
      let count = 0;
      for (let r = r0; r <= r1; r++) {
        for (let c = c0; c <= c1; c++) {
          sum += grid[r * LUMA_COLS + c];
          count++;
        }
      }
      if (count === 0) return null;
      return sum / count;
    },
    [monitorWidth, monitorHeight, monitorOffsetX, monitorOffsetY]
  );

  const sampleRegionIsDark = useCallback(
    (rect: { x: number; y: number; w: number; h: number }): boolean => {
      const luma = sampleRegionLuma(rect);
      if (luma === null) return wallpaper.isDark;
      return luma < 156;
    },
    [sampleRegionLuma, wallpaper.isDark]
  );

  return useMemo(
    () => ({
      blurredUrl,
      monitorOffsetX,
      monitorOffsetY,
      monitorWidth,
      monitorHeight,
      sampleRegionLuma,
      sampleRegionIsDark,
    }),
    [
      blurredUrl,
      monitorOffsetX,
      monitorOffsetY,
      monitorWidth,
      monitorHeight,
      sampleRegionLuma,
      sampleRegionIsDark,
    ]
  );
}

export function getGlassBackdropStyle(
  glass: WallpaperGlassState,
  elemLeft: number,
  elemTop: number
): React.CSSProperties | undefined {
  if (!glass.blurredUrl) return undefined;
  return {
    backgroundImage: `url("${glass.blurredUrl}")`,
    backgroundSize: `${glass.monitorWidth.toFixed(2)}px ${glass.monitorHeight.toFixed(2)}px`,
    backgroundPosition: `${(glass.monitorOffsetX - elemLeft).toFixed(2)}px ${(glass.monitorOffsetY - elemTop).toFixed(2)}px`,
    backgroundRepeat: 'no-repeat',
  };
}
