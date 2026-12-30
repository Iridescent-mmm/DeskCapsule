import { useLayoutEffect, useReducer, useRef } from 'react';
import { createHitRegionWriter } from '../engine/hitRegionSync';
import { cellToPixel } from '../engine/gridEngine';
import { syncHitRegions } from '../services/tauriBridge';
import type { DesktopGridMetrics, HitRegionRect, PersistedConfig } from '../types';

interface UseHitRegionsArgs {
  isTauri: boolean;
  hydrated: boolean;
  initError: string | null;
  config: PersistedConfig;
  gridMetrics: DesktopGridMetrics;
  viewport: { width: number; height: number };
  settingsOpen: boolean;
  openFolderId: string | null;
  hasActiveDrag: boolean;
  hasModal: boolean;
  hasContextMenu: boolean;
  closingCount: number;
  exiting: boolean;
}

/**
 * Synchronizes DeskCapsule's hybrid transparent Win32 `SetWindowRgn` hit regions
 * with the Rust backend so desktop clicks pass straight through to Explorer while
 * capsules, open panels, modals, settings drawer, and context menus stay crisp.
 */
export function useHitRegions({
  isTauri,
  hydrated,
  initError,
  config,
  gridMetrics,
  viewport,
  settingsOpen,
  openFolderId,
  hasActiveDrag,
  hasModal,
  hasContextMenu,
  closingCount,
  exiting,
}: UseHitRegionsArgs) {
  const [generation, invalidateHitRegions] = useReducer((n: number) => n + 1, 0);
  const writer = useRef<ReturnType<typeof createHitRegionWriter> | null>(null);

  useLayoutEffect(() => {
    if (!isTauri) return;
    const current = createHitRegionWriter(syncHitRegions);
    writer.current = current;
    return () => {
      current.dispose();
      writer.current = null;
    };
  }, [isTauri]);

  useLayoutEffect(() => {
    if (!isTauri || (!hydrated && !initError)) return;
    const needFullWindow =
      Boolean(initError) ||
      exiting ||
      config.hideNativeIcons ||
      openFolderId !== null ||
      hasActiveDrag ||
      hasModal ||
      hasContextMenu ||
      closingCount > 0;

    if (needFullWindow) {
      writer.current?.update(generation + '@FULL', [], true);
      return;
    }

    const rects: HitRegionRect[] = [];
    for (const f of config.folders) {
      const pos = cellToPixel(f.col, f.row, gridMetrics);
      rects.push({
        x: Math.round(pos.x),
        y: Math.round(pos.y),
        width: Math.round(gridMetrics.cellW),
        height: Math.round(gridMetrics.cellH),
        radius: 18,
      });
    }
    if (settingsOpen) {
      rects.push({
        x: Math.max(0, Math.round(viewport.width) - 356),
        y: 12,
        width: 344,
        height: Math.max(200, Math.round(viewport.height) - 24),
        radius: 24,
      });
    }

    const dpr = Math.round((window.devicePixelRatio || 1) * 100);
    const key = generation + '@PASS@' + dpr + ':' +
      rects.map((r) => [r.x, r.y, r.width, r.height, r.radius].join(',')).join('|');
    writer.current?.update(key, rects, false);
  }, [
    generation,
    viewport.width,
    viewport.height,
    isTauri,
    hydrated,
    initError,
    exiting,
    config.hideNativeIcons,
    config.folders,
    gridMetrics,
    settingsOpen,
    openFolderId,
    hasActiveDrag,
    hasModal,
    hasContextMenu,
    closingCount,
  ]);

  return { invalidateHitRegions };
}
