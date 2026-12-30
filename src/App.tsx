import { invoke } from '@tauri-apps/api/core';
import React, { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  DEFAULT_GRID_METRICS,
  cellToPixel,
  enforceExclusiveGridOccupancy,
  findFirstFreeFolderSlot,
  findNearestFreeCell,
  findNearestFreeVisibleCell,
  findOccupantAt,
  getGridBounds,
  switchGridLayout,
  getPodViewportRect,
  isNativeCellOccupied,
  normalizeFolderSlots,
  pixelToClampedCell,
  pruneRemovedItemsFromState,
  reconcileScannedDesktopItems,
} from './engine/gridEngine';
import {
  computeInPlaceExpansionTarget,
  panelScaleForHeight,
  getSafeViewportBounds,
} from './engine/quadrantAnchor';
import {
  ZERO_VEL,
  stepBezierMorph,
  stepSpringMorph,
} from './engine/springMath';
import {
  absorbDroppedPaths,
  clipboardCopyOrCutItem,
  createDefaultShowcaseLayout,
  createFactoryConfig,
  deleteItemToRecycleBin,
  fetchDesktopGridMetrics,
  fetchInitialPayload,
  focusMainWindow,
  invokeShellCommand,
  isTauriEnvironment,
  launchDesktopItem,
  markInitialPayloadConsumed,
  notifyFrontendReady,
  openItemLocation,
  openNativeContextMenu,
  persistConfig,
  finishExit,
  pruneCapsuleItems,
  queryShellCommands,
  rebasePendingPersist,
  renameCapsuleItem,
  rescanDesktop,
  restoreVaultedItem,
  runExclusiveConfigMutation,
  runItemAsAdmin,
  setAutoSuspendEnabled,
  setAutostartEnabled,
  setNativeIconsHidden,
  shareCapsuleItem,
  showItemProperties,
  subscribeTauriEvent,
  swapNativeIconCell,
} from './services/tauriBridge';
import type {
  AnchorTargetRect,
  AppEntry,
  DesktopGridMetrics,
  FolderCapsule,
  MorphRect,
  MorphVelocity,
  PersistedConfig,
  PrunedItemsPayload,
  ShellCommandItem,
  WallpaperInfo,
  WorkAreaRect,
} from './types';
import {
  CapsuleContextMenu,
  DesktopContextMenu,
  ItemContextMenu,
  type CapsuleMenuState,
  type DesktopMenuState,
  type ItemMenuState,
} from './components/ContextMenus';
import { DesktopShortcut } from './components/DesktopShortcut';
import { ExpandedCapsulePanel } from './components/ExpandedCapsulePanel';
import { FolderPod } from './components/FolderPod';
import { GLYPH_KEYS } from './components/IconGlyph';
import { NoticeBanner } from './components/NoticeBanner';
import { RecoveryModal } from './components/RecoveryModal';
import { startPointerSession } from './engine/pointerSession';
import { useHitRegions } from './hooks/useHitRegions';
import { getGlassBackdropStyle, useWallpaperGlass } from './hooks/useWallpaperGlass';

const SettingsDrawer = lazy(() =>
  import('./components/SettingsDrawer').then((m) => ({ default: m.SettingsDrawer }))
);
const CreateModal = lazy(() =>
  import('./components/CreateModal').then((m) => ({ default: m.CreateModal }))
);

interface FlipMetric {
  tile: HTMLElement;
  iconEl: HTMLElement;
  labelEl: HTMLElement;
  endCenterX: number;
  endCenterY: number;
  endSize: number;
  startOriginOffsetX: number;
  startOriginOffsetY: number;
  startScale: number;
  isPreview: boolean;
  idx: number;
}

interface ClosingInstance {
  folderId: string;
  el: HTMLDivElement;
  curr: MorphRect;
  vel: MorphVelocity;
  origin: { x: number; y: number; w: number; h: number; r: number };
  destSnap: { x: number; y: number; w: number; h: number };
  startSnap: MorphRect;
  startTime: number;
  lastTime: number;
  rafId: number | null;
  stallTimer?: number;
  flyIcons: {
    el: HTMLDivElement;
    isPreview: boolean;
    slot: { x: number; y: number; size: number };
    endLocalCenterX: number;
    endLocalCenterY: number;
    baseSize: number;
  }[];
}

function disposeClosing(inst: ClosingInstance) {
  if (inst.rafId !== null) cancelAnimationFrame(inst.rafId);
  window.clearTimeout(inst.stallTimer);
  inst.el.remove();
}

export const App: React.FC = () => {
  const isTauri = useMemo(() => isTauriEnvironment(), []);
  const [config, setConfig] = useState<PersistedConfig>(() => createFactoryConfig());
  const [wallpaper, setWallpaper] = useState<WallpaperInfo>({
    dataUrl: null,
    isDark: false,
    sourcePath: null,
  });
  const wallpaperIsDarkRef = useRef(wallpaper.isDark);
  wallpaperIsDarkRef.current = wallpaper.isDark;
  const resizeSeqRef = useRef(0);
  const morphAnimTokenRef = useRef(0);
  const settingsToggleBusyRef = useRef(false);
  const [viewport, setViewport] = useState(() => ({
    width: window.innerWidth,
    height: window.innerHeight,
  }));
  const [workArea, setWorkArea] = useState<WorkAreaRect>(() => ({
    left: 0,
    top: 0,
    width: window.innerWidth,
    height: window.innerHeight,
  }));
  const [gridMetrics, setGridMetrics] = useState<DesktopGridMetrics>(() => DEFAULT_GRID_METRICS);
  const [panelTone, setPanelTone] = useState<'dark' | 'light'>('light');
  const panelToneRef = useRef<'dark' | 'light'>('light');
  panelToneRef.current = panelTone;
  const [panelSlotTones, setPanelSlotTones] = useState<('dark' | 'light')[]>([]);
  const [footerTone, setFooterTone] = useState<'dark' | 'light'>('light');

  const [openFolderId, setOpenFolderId] = useState<string | null>(null);
  const [animPhase, setAnimPhase] = useState<'idle' | 'opening' | 'open' | 'closing'>('idle');
  const [closingIds, setClosingIds] = useState<string[]>([]);
  const [currentPage, setCurrentPage] = useState(0);
  const [searchQuery, setSearchQuery] = useState('');
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [modalMode, setModalMode] = useState<'folder' | 'app' | 'rename' | 'renameItem' | null>(null);
  const [renameFolderId, setRenameFolderId] = useState<string | null>(null);
  const [renameTargetItem, setRenameTargetItem] = useState<{
    app: AppEntry;
    folderId: string | null;
  } | null>(null);
  const [nativeDropTargetId, setNativeDropTargetId] = useState<string | null>(null);
  const [capsuleMenu, setCapsuleMenu] = useState<CapsuleMenuState | null>(null);
  const [desktopMenu, setDesktopMenu] = useState<DesktopMenuState | null>(null);
  const [itemMenu, setItemMenu] = useState<ItemMenuState | null>(null);
  const [itemMenuExtensions, setItemMenuExtensions] = useState<ShellCommandItem[]>([]);
  const shellCmdCacheRef = useRef<Map<string, { ts: number; items: ShellCommandItem[] }>>(new Map());
  const shellCmdSeqRef = useRef(0);
  const [pendingNewFolderCell, setPendingNewFolderCell] = useState<{
    col: number;
    row: number;
  } | null>(null);
  const [isSuspended, setIsSuspended] = useState(false);
  const [hydrated, setHydrated] = useState(false);
  const [initError, setInitError] = useState<string | null>(null);
  const [coveredCount, setCoveredCount] = useState(0);
  const [interceptedClicks, setInterceptedClicks] = useState(0);

  const [dragState, setDragState] = useState<{
    id: string;
    kind: 'folder' | 'shortcut' | 'panelApp';
    px: number;
    py: number;
    targetCol: number;
    targetRow: number;
    hoverMode: 'empty' | 'absorb' | 'swap' | 'blocked';
    hoverTargetId?: string;
    insidePanel?: boolean;
    hoverPanelSlot?: number | null;
  } | null>(null);

  // Refs for 60/120Hz rAF animations without React re-render overhead
  const configRef = useRef(config);
  configRef.current = config;

  const gridMetricsRef = useRef(gridMetrics);
  gridMetricsRef.current = gridMetrics;

  const viewportRef = useRef(viewport);
  viewportRef.current = viewport;

  const openFolderIdRef = useRef<string | null>(null);
  openFolderIdRef.current = openFolderId;

  const animPhaseRef = useRef<'idle' | 'opening' | 'open' | 'closing'>('idle');
  animPhaseRef.current = animPhase;

  const settingsOpenRef = useRef(settingsOpen);
  settingsOpenRef.current = settingsOpen;

  const modalModeRef = useRef(modalMode);
  modalModeRef.current = modalMode;

  const menuOpenRef = useRef(false);
  menuOpenRef.current = Boolean(capsuleMenu || desktopMenu || itemMenu);

  const draggingRef = useRef(false);
  draggingRef.current = dragState !== null;

  const resettingRef = useRef(false);

  const currentPageRef = useRef(currentPage);
  currentPageRef.current = currentPage;
  const safePageRef = useRef(0);
  const totalPagesRef = useRef(1);

  const searchQueryRef = useRef(searchQuery);
  searchQueryRef.current = searchQuery;

  const shortcutLockUntilRef = useRef(0);
  const suppressTileClickRef = useRef(false);
  const animRafRef = useRef<number | null>(null);
  const morphStallTimerRef = useRef<number | null>(null);
  const morphSeqRef = useRef(0);
  const activeDragCancelRef = useRef<(() => void) | null>(null);
  const gridDragSeqRef = useRef(0);
  const morphCurrRef = useRef<MorphRect>({
    x: 0,
    y: 0,
    w: DEFAULT_GRID_METRICS.podSize,
    h: DEFAULT_GRID_METRICS.podSize,
    r: 22,
    alpha: 0,
  });
  const morphVelRef = useRef<MorphVelocity>({ ...ZERO_VEL });
  const morphTargetRef = useRef<MorphRect>({ x: 0, y: 0, w: 428, h: 312, r: 38, alpha: 1 });
  const anchorInfoRef = useRef<{
    corner: 'tl' | 'tr' | 'bl' | 'br';
    label: string;
    originRect: { x: number; y: number; w: number; h: number; r: number } | null;
    destRect: AnchorTargetRect | null;
  }>({ corner: 'tl', label: '左上锚点 ↘', originRect: null, destRect: null });

  const closingPoolRef = useRef<Map<string, ClosingInstance>>(new Map());
  const flipMetricsRef = useRef<FlipMetric[]>([]);
  const busyFolderIdsRef = useRef<Set<string>>(new Set());

  const morphPanelRef = useRef<HTMLDivElement>(null);
  const panelGlassRef = useRef<HTMLDivElement>(null);
  const panelInnerRef = useRef<HTMLDivElement>(null);
  const originGhostRef = useRef<HTMLDivElement>(null);
  const anchorDotRef = useRef<HTMLDivElement>(null);
  const anchorBadgeRef = useRef<HTMLSpanElement>(null);
  const panelFooterRef = useRef<HTMLDivElement>(null);
  const pagesViewportRef = useRef<HTMLDivElement>(null);
  const pagesTrackRef = useRef<HTMLDivElement>(null);
  const closingLayerRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLDivElement>(null);

  const [notice, setNotice] = useState('');
  const [exiting, setExiting] = useState(false);
  const exitingRef = useRef(false);
  const toastTimer = useRef<number>();
  // Visible frosted-glass notice strictly for actionable warnings, errors & recovery alerts
  const showNotice = useCallback((message: string) => {
    window.clearTimeout(toastTimer.current);
    setNotice(message);
    toastTimer.current = window.setTimeout(() => setNotice(''), 4500);
  }, []);
  // Keep routine everyday operations (launching apps, swapping slots) silent & distraction-free
  const showToast = useCallback((_message: string) => {}, []);
  useEffect(() => () => window.clearTimeout(toastTimer.current), []);
  const hydratedRef = useRef(false);

  useEffect(() => {
    if (!isTauri || !hydrated) return;
    let frame = 0;
    const pulse = () => {
      // Alternate a tiny border highlight scoped to .desktop-canvas (avoids full-document style recalc).
      frame = (frame % 65534) + 1;
      (canvasRef.current ?? document.documentElement).style.setProperty(
        '--pod-probe',
        frame % 2 ? '#e0e0e0' : '#a0a0a0'
      );
      const points: number[] = [];
      const passive =
        !configRef.current.folders.length ||
        Boolean(openFolderIdRef.current) ||
        Boolean(modalModeRef.current) ||
        settingsOpenRef.current ||
        menuOpenRef.current ||
        draggingRef.current ||
        exitingRef.current ||
        closingPoolRef.current.size > 0;
      if (!passive) {
        const vp = viewportRef.current;
        for (const pod of document.querySelectorAll<HTMLElement>('.folder-pod')) {
          const mark = pod.querySelector('.pod-probe');
          if (!mark) continue;
          const box = mark.getBoundingClientRect();
          const style = getComputedStyle(pod);
          if (!box.width || !box.height || style.visibility !== 'visible' || Number(style.opacity) <= 0) {
            continue;
          }
          const visLeft = Math.max(1, box.left);
          const visRight = Math.min(vp.width - 1, box.right);
          const visTop = Math.max(1, box.top);
          const visBottom = Math.min(vp.height - 1, box.bottom);
          if (visLeft >= visRight || visTop >= visBottom) continue;
          const x = (visLeft + visRight) / 2;
          const y = (visTop + visBottom) / 2;
          // Ensure no internal overlay/banner sits on top of this probe pixel
          const stack = document.elementsFromPoint?.(x, y) ?? [];
          if (stack.length > 0 && !pod.contains(stack[0])) continue;
          points.push(Math.round(y * devicePixelRatio) * 65536 + Math.round(x * devicePixelRatio));
          if (points.length === 8) break;
        }
      }
      void invoke('desktop_pulse', { visible: passive || points.length > 0, points, frame }).catch(() => {});
    };
    pulse();
    const timer = window.setInterval(pulse, 4000);
    return () => window.clearInterval(timer);
  }, [isTauri, hydrated]);

  const podRadius = useMemo(
    () => Math.round(gridMetrics.podSize * 0.28),
    [gridMetrics.podSize]
  );

  const isHybridTransparent = isTauri && !config.hideNativeIcons;
  const wallpaperGlass = useWallpaperGlass(
    wallpaper,
    workArea,
    viewport,
    config.blur,
    isHybridTransparent,
    isTauri
  );
  const wallpaperGlassRef = useRef(wallpaperGlass);
  wallpaperGlassRef.current = wallpaperGlass;

  const syncOpenPanelGlass = useCallback((dest: { x: number; y: number; w: number; h: number }) => {
    const glass = wallpaperGlassRef.current;
    const glassEl = panelGlassRef.current;
    if (glassEl) {
      if (glass.blurredUrl) {
        glassEl.style.backgroundImage = `url("${glass.blurredUrl}")`;
        glassEl.style.backgroundSize = `${glass.monitorWidth.toFixed(2)}px ${glass.monitorHeight.toFixed(2)}px`;
        glassEl.style.backgroundPosition = `${(glass.monitorOffsetX - dest.x).toFixed(2)}px ${(glass.monitorOffsetY - dest.y).toFixed(2)}px`;
        glassEl.style.backgroundRepeat = 'no-repeat';
      } else {
        glassEl.style.backgroundImage = '';
        glassEl.style.backgroundSize = '';
        glassEl.style.backgroundPosition = '';
      }
    }
    const panelLuma = glass.blurredUrl ? glass.sampleRegionLuma(dest) : null;
    const nextTone: 'dark' | 'light' =
      panelLuma !== null
        ? panelLuma < 156
          ? 'dark'
          : 'light'
        : wallpaperIsDarkRef.current
        ? 'dark'
        : 'light';
    if (panelToneRef.current !== nextTone) {
      panelToneRef.current = nextTone;
      setPanelTone(nextTone);
    }

    // Per-slot label luminance protection for mixed dark/bright-white backgrounds
    const cols = viewportRef.current.width <= 720 ? 3 : 4;
    const rows = 2;
    const slotCount = cols * rows;
    const innerW = Math.max(40, dest.w - 44);
    const innerH = Math.max(40, dest.h - 44);
    const cellW = innerW / cols;
    const cellH = innerH / rows;
    const nextSlots: ('dark' | 'light')[] = [];
    for (let idx = 0; idx < slotCount; idx++) {
      if (!glass.blurredUrl) {
        nextSlots.push(nextTone);
        continue;
      }
      const r = Math.floor(idx / cols);
      const c = idx % cols;
      const labelLuma = glass.sampleRegionLuma({
        x: dest.x + 22 + c * cellW + 6,
        y: dest.y + 20 + r * cellH + cellH * 0.62,
        w: Math.max(12, cellW - 12),
        h: Math.max(10, cellH * 0.34),
      });
      if (labelLuma === null) {
        nextSlots.push(nextTone);
      } else if (nextTone === 'dark' && labelLuma >= 186) {
        // Bright white spot inside a mostly dark panel -> switch this label to crisp dark ink
        nextSlots.push('light');
      } else if (nextTone === 'light' && labelLuma <= 116) {
        // Deep dark patch inside a mostly bright panel -> switch this label to crisp white ink
        nextSlots.push('dark');
      } else {
        nextSlots.push(nextTone);
      }
    }
    setPanelSlotTones((prev) =>
      prev.length === nextSlots.length && prev.every((v, i) => v === nextSlots[i])
        ? prev
        : nextSlots
    );

    const footerLuma = glass.blurredUrl
      ? glass.sampleRegionLuma({
          x: dest.x + dest.w * 0.3,
          y: dest.y + dest.h - 32,
          w: dest.w * 0.4,
          h: 24,
        })
      : null;
    const nextFooterTone: 'dark' | 'light' =
      footerLuma !== null ? (footerLuma < 156 ? 'dark' : 'light') : nextTone;
    setFooterTone((prev) => (prev === nextFooterTone ? prev : nextFooterTone));
  }, []);

  useEffect(() => {
    if (openFolderIdRef.current && anchorInfoRef.current.destRect) {
      syncOpenPanelGlass(anchorInfoRef.current.destRect);
    }
  }, [wallpaperGlass, syncOpenPanelGlass]);

  // Apply locked CSS custom properties & live Windows desktop grid metrics
  useEffect(() => {
    const root = document.documentElement;
    root.style.setProperty('--glass-alpha', config.alpha.toFixed(2));
    root.style.setProperty('--glass-blur', `${config.blur}px`);
    root.style.setProperty('--card-radius', `${config.radius}px`);
    root.style.setProperty('--pod-radius', `${podRadius}px`);
    root.style.setProperty('--cell-w', `${gridMetrics.cellW}px`);
    root.style.setProperty('--cell-h', `${gridMetrics.cellH}px`);
    root.style.setProperty('--grid-pad-x', `${gridMetrics.originX}px`);
    root.style.setProperty('--grid-pad-y', `${gridMetrics.originY}px`);
    root.style.setProperty('--pod-size', `${gridMetrics.podSize}px`);
    root.style.setProperty('--slot-icon-top', `${gridMetrics.iconTop}px`);
    root.dataset.dark = wallpaper.isDark ? 'true' : 'false';
  }, [config.alpha, config.blur, config.radius, podRadius, wallpaper.isDark, gridMetrics]);

  // Apply backend-authoritative state updates synchronously without re-persisting
  // or causing side-effects inside a React state updater under StrictMode.
  const applyExternalConfigUpdate = useCallback(
    (updater: (prev: PersistedConfig) => PersistedConfig) => {
      const next = updater(configRef.current);
      if (next === configRef.current) return;
      configRef.current = next;
      setConfig(next);
      // Rebase any queued UI snapshot so releasing an exclusive barrier never overwrites
      // the backend's committed mutation (rename / recycle / toggle) with stale state.
      rebasePendingPersist(next);
    },
    []
  );

  const closeAllMenus = useCallback(() => {
    shellCmdSeqRef.current += 1;
    setItemMenu(null);
    setItemMenuExtensions([]);
    setCapsuleMenu(null);
    setDesktopMenu(null);
  }, []);

  const closeModal = useCallback(() => {
    setModalMode(null);
    setRenameFolderId(null);
    setRenameTargetItem(null);
    setPendingNewFolderCell(null);
  }, []);

  const cacheShellCommands = useCallback((key: string, items: ShellCommandItem[]) => {
    const now = Date.now();
    const cache = shellCmdCacheRef.current;
    for (const [k, v] of cache) {
      if (now - v.ts >= 30_000) cache.delete(k);
    }
    cache.delete(key);
    if (cache.size >= 64) {
      const oldest = cache.keys().next().value;
      if (oldest !== undefined) cache.delete(oldest);
    }
    cache.set(key, { ts: now, items });
  }, []);

  const repositionOpenPanel = useCallback((vw: number, vh: number) => {
    const openId = openFolderIdRef.current;
    const phase = animPhaseRef.current;
    if (!openId || (phase !== 'open' && phase !== 'opening')) return;
    const folder = configRef.current.folders.find((f) => f.id === openId);
    if (!folder) return;
    const gm = gridMetricsRef.current;
    const rPod = Math.round(gm.podSize * 0.28);
    const origin = getPodViewportRect(folder, rPod, gm);
    const safeBounds = getSafeViewportBounds(vw, vh, settingsOpenRef.current);
    const dest = computeInPlaceExpansionTarget(origin, safeBounds, configRef.current.radius);
    anchorInfoRef.current = {
      corner: dest.corner,
      label: dest.label,
      originRect: origin,
      destRect: dest,
    };
    morphTargetRef.current = { x: dest.x, y: dest.y, w: dest.w, h: dest.h, r: dest.r, alpha: 1 };
    const panel = morphPanelRef.current;
    if (panel) {
      panel.style.width = `${Math.max(48, dest.w).toFixed(2)}px`;
      panel.style.height = `${Math.max(48, dest.h).toFixed(2)}px`;
      panel.style.borderRadius = `${Math.max(12, dest.r).toFixed(2)}px`;
    }
    syncOpenPanelGlass(dest);
    if (phase === 'open') {
      morphCurrRef.current = { ...morphTargetRef.current };
      if (panel) {
        panel.style.transform = `translate3d(${dest.x.toFixed(2)}px, ${dest.y.toFixed(2)}px, 0)`;
      }
    }
  }, [syncOpenPanelGlass]);

  useEffect(() => {
    repositionOpenPanel(viewportRef.current.width, viewportRef.current.height);
  }, [settingsOpen, config.radius, repositionOpenPanel]);

  // Helper to commit config updates & persist cleanly outside React state updater
  // (avoids duplicate persistConfig calls under React.StrictMode double-invocation).
  const commitConfig = useCallback(
    (updater: (prev: PersistedConfig) => PersistedConfig) => {
      if (exitingRef.current || !hydratedRef.current) return;
      const next = updater(configRef.current);
      if (next === configRef.current) return;
      configRef.current = next;
      setConfig(next);
      void persistConfig(next).catch(() =>
        showNotice('布局未保存，请检查磁盘空间和权限。退出时将重试。')
      );
    },
    [showNotice]
  );

  // Load initial payload from Tauri backend or browser preview
  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const payload = await fetchInitialPayload();
        if (cancelled) return;
        if (payload.pendingMoves) {
          showNotice('检测到中断的文件操作，已暂停自动放回。请检查数据目录中的 pending-moves。');
        }

      // Win32 SPI_GETWORKAREA is reported in physical pixels; the webview lays out in
      // CSS pixels, so divide by the monitor scale factor under Tauri.
      const scale = isTauri ? window.devicePixelRatio || 1 : 1;
      const vw = payload.workArea.width ? payload.workArea.width / scale : window.innerWidth;
      const vh = payload.workArea.height ? payload.workArea.height / scale : window.innerHeight;
      setWorkArea(payload.workArea);
      setViewport({ width: vw, height: vh });
      viewportRef.current = { width: vw, height: vh };
      setWallpaper(payload.wallpaper);

      const metrics = payload.gridMetrics ?? DEFAULT_GRID_METRICS;
      setGridMetrics(metrics);
      gridMetricsRef.current = metrics;

      const bounds = getGridBounds(vw, vh, metrics);
      const adapted = switchGridLayout(payload.config, bounds);
      let folders = adapted.folders;
      let desktopApps = payload.config.desktopApps;

      if (isTauri) {
        const DEMO_IDS = new Set(['f_dev', 'f_office', 'f_media', 'f_sys']);
        folders = folders
          .map((f) => ({
            ...f,
            apps: f.apps.filter((a) => Boolean(a.path) && !a.path.startsWith('demo://')),
          }))
          .filter((f) => !(DEMO_IDS.has(f.id) && f.apps.length === 0));
        desktopApps = desktopApps.filter(
          (a) => Boolean(a.path) && !a.path.startsWith('demo://')
        );

        if (folders.length === 0) {
          const occupied = new Set(metrics.occupiedCells.map(([c, r]) => `${c},${r}`));
          let chosen = { col: Math.max(0, bounds.cols - 2), row: 0 };
          if (occupied.has(`${chosen.col},${chosen.row}`)) {
            outer: for (let c = bounds.cols - 1; c >= 0; c--) {
              for (let r = 0; r < bounds.rows; r++) {
                if (!occupied.has(`${c},${r}`)) {
                  chosen = { col: c, row: r };
                  break outer;
                }
              }
            }
          }
          folders = [
            {
              id: `f_${Date.now()}`,
              title: '收纳盒',
              col: chosen.col,
              row: chosen.row,
              apps: [],
            },
          ];
        }
      }

      if (payload.scannedItems.length > 0) {
        const reconciled = reconcileScannedDesktopItems(
          folders,
          desktopApps,
          payload.scannedItems,
          bounds
        );
        folders = reconciled.folders;
        desktopApps =
          isTauri && !payload.config.hideNativeIcons ? [] : reconciled.desktopApps;
      } else if (!isTauri && folders.length === 0 && desktopApps.length === 0) {
        const showcase = createDefaultShowcaseLayout(vw, vh);
        folders = showcase.folders;
        desktopApps = showcase.desktopApps;
      } else {
        // In hybrid mode when Explorer auto-arrange is OFF, NEVER displace user capsules
        // at boot; the backend evicts any colliding native icons via IFolderView + SaveViewState.
        const extra =
          isTauri && !payload.config.hideNativeIcons && metrics.autoArrange
            ? metrics.occupiedCells
            : [];
        const normalized = enforceExclusiveGridOccupancy(folders, desktopApps, bounds, extra);
        folders = normalized.folders;
        desktopApps = normalized.desktopApps;
      }

      if (
        isTauri &&
        !payload.config.hideNativeIcons &&
        metrics.autoArrange &&
        metrics.occupiedCells.length > 0
      ) {
        const cleanFolders = enforceExclusiveGridOccupancy(
          folders,
          [],
          bounds,
          metrics.occupiedCells
        ).folders;
        folders = cleanFolders;
      }

      const migratedDamping =
        payload.config.stiffness === 520 && payload.config.damping === 29
          ? 40
          : payload.config.damping;
      const hydrated: PersistedConfig = {
        ...adapted,
        damping: migratedDamping,
        folders,
        desktopApps,
      };
      setConfig(hydrated);
      configRef.current = hydrated;
      hydratedRef.current = true;
      setHydrated(true);
      markInitialPayloadConsumed();
      if (isTauri) {
        void notifyFrontendReady().catch(() => {});
      }
      const layoutChangedOnBoot =
        adapted !== payload.config ||
        migratedDamping !== payload.config.damping ||
        folders.length !== payload.config.folders.length ||
        desktopApps.length !== payload.config.desktopApps.length ||
        folders.some(
          (f, idx) =>
            f.id !== payload.config.folders[idx]?.id ||
            f.col !== payload.config.folders[idx]?.col ||
            f.row !== payload.config.folders[idx]?.row ||
            f.apps.length !== payload.config.folders[idx]?.apps.length
        );
      if (layoutChangedOnBoot) {
        void persistConfig(hydrated).catch(() =>
          showNotice('启动布局保存失败，请检查磁盘空间和权限')
        );
      }
      if (payload.pendingNewCapsule) {
        setModalMode('folder');
      }
      } catch (err) {
        if (!cancelled) {
          setInitError(String(err));
        }
      }
    })();

    return () => {
      cancelled = true;
    };
  }, []);

  const clampCapsulesToBounds = useCallback(
    (vw: number, vh: number, gm: DesktopGridMetrics) => {
      if (!hydratedRef.current) return;
      const bounds = getGridBounds(vw, vh, gm);
      commitConfig((prev) => {
        const adapted = switchGridLayout(prev, bounds);
        const hybrid = isTauri && !prev.hideNativeIcons;
        const occupied = hybrid && gm.autoArrange ? gm.occupiedCells : [];
        const fixed = enforceExclusiveGridOccupancy(
          adapted.folders, hybrid ? [] : prev.desktopApps, bounds, occupied
        );
        const moved = fixed.folders.some((f, i) =>
          f.col !== prev.folders[i].col || f.row !== prev.folders[i].row
        ) || fixed.desktopApps.some((app, i) =>
          app.col !== prev.desktopApps[i].col || app.row !== prev.desktopApps[i].row
        );
        if (!moved && adapted === prev) return prev;
        return { ...adapted, ...fixed };
      });
    },
    [commitConfig, isTauri]
  );

  // Resize handler: keeps viewport synced, repositions any open panel, and clamps off-screen capsules
  useEffect(() => {
    const onResize = () => {
      const vw = window.innerWidth;
      const vh = window.innerHeight;
      // Ignore transient minimized/display-switch 0x0 or tiny viewports to protect layout coordinates
      if (vw < 320 || vh < 240) return;
      setViewport({ width: vw, height: vh });
      viewportRef.current = { width: vw, height: vh };
      if (isTauri) {
        repositionOpenPanel(vw, vh);
        const reqSeq = ++resizeSeqRef.current;
        void fetchDesktopGridMetrics()
          .then((m) => {
            if (resizeSeqRef.current !== reqSeq) return;
            const vpNow = viewportRef.current;
            setGridMetrics(m);
            gridMetricsRef.current = m;
            clampCapsulesToBounds(vpNow.width, vpNow.height, m);
            repositionOpenPanel(vpNow.width, vpNow.height);
          })
          .catch(() => {
            if (resizeSeqRef.current !== reqSeq) return;
            const vpNow = viewportRef.current;
            clampCapsulesToBounds(vpNow.width, vpNow.height, gridMetricsRef.current);
            repositionOpenPanel(vpNow.width, vpNow.height);
          });
      } else {
        clampCapsulesToBounds(vw, vh, gridMetricsRef.current);
        repositionOpenPanel(vw, vh);
      }
    };
    window.addEventListener('resize', onResize);
    return () => {
      resizeSeqRef.current += 1;
      window.removeEventListener('resize', onResize);
    };
  }, [clampCapsulesToBounds, isTauri, repositionOpenPanel]);

  // Sync Windows hybrid SetWindowRgn hit regions when native icons remain visible
  const { invalidateHitRegions } = useHitRegions({
    isTauri,
    hydrated,
    initError,
    config,
    gridMetrics,
    viewport,
    settingsOpen,
    openFolderId,
    hasActiveDrag: dragState !== null,
    hasModal: modalMode !== null,
    hasContextMenu: capsuleMenu !== null || desktopMenu !== null || itemMenu !== null,
    closingCount: closingIds.length,
    exiting,
  });

  // Discard transient input only. Keep an open folder, the layout and any
  // unfinished rename intact across display changes and suspension.
  const resetTransientInput = useCallback(() => {
    gridDragSeqRef.current += 1;
    activeDragCancelRef.current?.();
    setNativeDropTargetId(null);
    closeAllMenus();
    if (closingPoolRef.current.size) {
      for (const inst of closingPoolRef.current.values()) disposeClosing(inst);
      closingPoolRef.current.clear();
      setClosingIds([]);
      if (!openFolderIdRef.current) setCoveredCount(0);
    }
    invalidateHitRegions();
  }, [closeAllMenus, invalidateHitRegions]);

  useEffect(() => {
    const onVisibilityChange = () => {
      if (document.hidden) resetTransientInput();
      else invalidateHitRegions();
    };
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => document.removeEventListener('visibilitychange', onVisibilityChange);
  }, [invalidateHitRegions, resetTransientInput]);

  // Ensure text inputs inside rename/create modal can immediately receive keyboard input
  useEffect(() => {
    if (modalMode && isTauri) {
      void focusMainWindow();
    }
  }, [modalMode, isTauri]);

  // Hit-tests a logical (CSS pixel) coordinate against the open panel or any 1x1 capsule slot
  const findCapsuleAtPoint = useCallback((x: number, y: number): string | null => {
    const openId = openFolderIdRef.current;
    if (openId && animPhaseRef.current !== 'idle') {
      const m = morphCurrRef.current;
      if (x >= m.x && x <= m.x + m.w && y >= m.y && y <= m.y + m.h) {
        return openId;
      }
    }
    const pad = 6;
    const gm = gridMetricsRef.current;
    for (const f of configRef.current.folders) {
      const pos = cellToPixel(f.col, f.row, gm);
      if (
        x >= pos.x - pad &&
        x <= pos.x + gm.cellW + pad &&
        y >= pos.y - pad &&
        y <= pos.y + gm.cellH + pad
      ) {
        return f.id;
      }
    }
    return null;
  }, []);

  // Subscribe to Tauri tray & monitor events individually so a single failure never leaks
  // other listeners and `disposed` guards every handler across mount/unmount boundaries.
  useEffect(() => {
    let disposed = false;
    const cleanups: (() => void)[] = [];
    const register = <T,>(event: string, handler: (payload: T) => void) => {
      void subscribeTauriEvent<T>(event, (payload) => {
        if (disposed) return;
        handler(payload);
      })
        .then((unsub) => {
          if (disposed) {
            unsub();
          } else {
            cleanups.push(unsub);
          }
        })
        .catch(() => {});
    };

    register<string>('layout-warning', showNotice);
    register<boolean>('prepare-exit', (restore) => {
      if (exitingRef.current) return;
      if (!hydratedRef.current) {
        if (!restore) {
          void finishExit(false).catch(() => showNotice('退出失败'));
        } else {
          showNotice('配置尚未完成加载，请稍后重试放回并退出');
        }
        return;
      }
      if (busyFolderIdsRef.current.size) {
        showNotice('正在移动文件，请完成后再退出');
        return;
      }
      exitingRef.current = true;
      setExiting(true);
      void (async () => {
        try {
          // Enqueue a final snapshot behind pending writes, including retries.
          await persistConfig(configRef.current);
          const updated = await finishExit(restore);
          if (updated) {
            configRef.current = updated;
            setConfig(updated);
            await persistConfig(updated);
            showNotice('已同步恢复结果，请检查未放回的项目');
          }
        } catch (error) {
          showNotice('保存或退出失败，程序已保留。' + String(error));
        } finally {
          exitingRef.current = false;
          setExiting(false);
        }
      })();
    });
    register<WallpaperInfo>('wallpaper-changed', (info) => {
      setWallpaper(info);
    });
    register<WorkAreaRect>('work-area-changed', (nextWorkArea) => {
      if (!nextWorkArea || !nextWorkArea.width || !nextWorkArea.height) return;
      const scale = isTauri ? window.devicePixelRatio || 1 : 1;
      const nextW = nextWorkArea.width / scale;
      const nextH = nextWorkArea.height / scale;
      if (nextW < 320 || nextH < 240) return;
      resetTransientInput();
      setWorkArea(nextWorkArea);
      setViewport({ width: nextW, height: nextH });
      viewportRef.current = { width: nextW, height: nextH };
      if (isTauri) {
        repositionOpenPanel(nextW, nextH);
        const reqSeq = ++resizeSeqRef.current;
        void fetchDesktopGridMetrics()
          .then((m) => {
            if (disposed || resizeSeqRef.current !== reqSeq) return;
            const vpNow = viewportRef.current;
            setGridMetrics(m);
            gridMetricsRef.current = m;
            clampCapsulesToBounds(vpNow.width, vpNow.height, m);
            repositionOpenPanel(vpNow.width, vpNow.height);
          })
          .catch(() => {
            if (disposed || resizeSeqRef.current !== reqSeq) return;
            const vpNow = viewportRef.current;
            clampCapsulesToBounds(vpNow.width, vpNow.height, gridMetricsRef.current);
            repositionOpenPanel(vpNow.width, vpNow.height);
          });
      } else {
        clampCapsulesToBounds(nextW, nextH, gridMetricsRef.current);
        repositionOpenPanel(nextW, nextH);
      }
    });
    register<void>('desktop-input-reset', resetTransientInput);
    register<boolean>('suspend-state-changed', (suspended) => {
      resetTransientInput();
      setIsSuspended(suspended);
    });
    register<void>('tray-new-capsule', () => {
      setPendingNewFolderCell(null);
      setRenameFolderId(null);
      setRenameTargetItem(null);
      closeAllMenus();
      if (isTauri && !configRef.current.hideNativeIcons) {
        void fetchDesktopGridMetrics()
          .then((freshGm) => {
            if (disposed) return;
            setGridMetrics(freshGm);
            gridMetricsRef.current = freshGm;
          })
          .catch(() => {});
      }
      setModalMode('folder');
    });
    register<{ x: number; y: number }>('desktop-new-capsule', ({ x, y }) => {
      const gm = gridMetricsRef.current;
      const vp = viewportRef.current;
      const bounds = getGridBounds(vp.width, vp.height, gm);
      const cell = pixelToClampedCell(
        Math.max(0, x - gm.cellW * 0.5),
        Math.max(0, y - gm.cellH * 0.5),
        bounds,
        gm
      );
      setPendingNewFolderCell(cell);
      setRenameFolderId(null);
      setRenameTargetItem(null);
      closeAllMenus();
      if (isTauri && !configRef.current.hideNativeIcons) {
        void fetchDesktopGridMetrics()
          .then((freshGm) => {
            if (disposed) return;
            setGridMetrics(freshGm);
            gridMetricsRef.current = freshGm;
          })
          .catch(() => {});
      }
      setModalMode('folder');
    });
    register<void>('tray-toggle-settings', () => {
      setSettingsOpen((prev) => !prev);
    });
    register<boolean>('native-icons-toggled', (hide) => {
      applyExternalConfigUpdate((prev) =>
        prev.hideNativeIcons === hide ? prev : { ...prev, hideNativeIcons: hide }
      );
      if (!hide) {
        invalidateHitRegions();
      } else if (isTauri) {
        void rescanDesktop()
          .then((fresh) => {
            if (disposed || fresh.length === 0) return;
            const gm = gridMetricsRef.current;
            const vp = viewportRef.current;
            const bounds = getGridBounds(vp.width, vp.height, gm);
            commitConfig((prev) => {
              if (!prev.hideNativeIcons) return prev;
              const reconciled = reconcileScannedDesktopItems(
                prev.folders,
                prev.desktopApps,
                fresh,
                bounds
              );
              return {
                ...prev,
                folders: reconciled.folders,
                desktopApps: reconciled.desktopApps,
              };
            });
          })
          .catch(() => {});
      }
    });
    register<boolean>('auto-suspend-toggled', (enabled) => {
      applyExternalConfigUpdate((prev) =>
        prev.autoSuspend === enabled ? prev : { ...prev, autoSuspend: enabled }
      );
    });
    register<boolean>('autostart-toggled', (enabled) => {
      applyExternalConfigUpdate((prev) =>
        prev.autostart === enabled ? prev : { ...prev, autostart: enabled }
      );
    });
    register<Record<string, string>>('icons-compacted', (replacements) => {
      if (!replacements || Object.keys(replacements).length === 0) return;
      applyExternalConfigUpdate((prev) => {
        let changed = false;
        const folders = prev.folders.map((f) => {
          let fChanged = false;
          const apps = f.apps.map((a) => {
            const compacted = replacements[a.id];
            if (compacted && compacted !== a.iconDataUrl) {
              fChanged = true;
              changed = true;
              return { ...a, iconDataUrl: compacted };
            }
            return a;
          });
          return fChanged ? { ...f, apps } : f;
        });
        return changed ? { ...prev, folders } : prev;
      });
    });
    register<DesktopGridMetrics>('native-grid-changed', (freshGm) => {
      if (!freshGm) return;
      setGridMetrics(freshGm);
      gridMetricsRef.current = freshGm;
      const vp = viewportRef.current;
      resizeSeqRef.current += 1;
      clampCapsulesToBounds(vp.width, vp.height, freshGm);
      repositionOpenPanel(vp.width, vp.height);
    });
    register<PrunedItemsPayload>('capsule-items-pruned', (payload) => {
      if (!payload || (payload.removedIds.length === 0 && payload.removedPaths.length === 0)) {
        return;
      }
      applyExternalConfigUpdate((prev) => {
        const res = pruneRemovedItemsFromState(
          prev.folders,
          prev.desktopApps,
          payload.removedIds,
          payload.removedPaths
        );
        return res.changed ? { ...prev, folders: res.folders, desktopApps: res.desktopApps } : prev;
      });
    });
    register<AppEntry[]>('desktop-items-changed', (items) => {
      if (!items || items.length === 0) return;
      const vp = viewportRef.current;
      const bounds = getGridBounds(vp.width, vp.height, gridMetricsRef.current);
      commitConfig((prev) => {
        const reconciled = reconcileScannedDesktopItems(
          prev.folders,
          prev.desktopApps,
          items,
          bounds
        );
        return {
          ...prev,
          folders: reconciled.folders,
          desktopApps: isTauri && !prev.hideNativeIcons ? [] : reconciled.desktopApps,
        };
      });
    });
    register<{ x: number; y: number }>('native-drag-over', ({ x, y }) => {
      const hit = findCapsuleAtPoint(x, y);
      setNativeDropTargetId(hit);
    });
    register<void>('native-drag-leave', () => {
      setNativeDropTargetId(null);
    });
    register<{ paths: string[]; x: number; y: number }>(
      'native-drag-drop',
      ({ paths, x, y }) => {
        setNativeDropTargetId(null);
        if (!paths || paths.length === 0) return;
        const targetId = findCapsuleAtPoint(x, y);
        if (!targetId) return;

        if (!hydratedRef.current || exitingRef.current) return;
        if (busyFolderIdsRef.current.has(targetId)) {
          showNotice('此收纳盒正在处理文件，请稍后重新拖入');
          return;
        }
        busyFolderIdsRef.current.add(targetId);
        void (async () => {
          try {
            const items = await absorbDroppedPaths(paths);
            const partial = items.length !== paths.length;
            if (!items.length) {
              showNotice('文件未能收纳，请检查原位置和数据目录中的操作记录');
              return;
            }

            // Race guard: if target capsule was somehow removed while files were moving,
            // immediately restore vaulted items back to Desktop so zero files become orphaned.
            const targetStillExists = configRef.current.folders.some(
              (f) => f.id === targetId
            );
            if (!targetStillExists) {
              for (const item of items) {
                if (isTauri && item.vaulted) {
                  await restoreVaultedItem(item.path, item.originalDesktopPath).catch(
                    () => showNotice('自动放回失败，请检查托管目录')
                  );
                }
              }
              return;
            }

            let targetTitle = '';
            let addedCount = 0;
            const removedOriginals = new Set(
              items
                .map((it) => it.originalDesktopPath?.toLowerCase())
                .filter((p): p is string => Boolean(p))
            );
            commitConfig((prev) => ({
              ...prev,
              desktopApps: prev.desktopApps.filter(
                (a) => !removedOriginals.has(a.path.toLowerCase())
              ),
              folders: prev.folders.map((f) => {
                if (f.id !== targetId) return f;
                targetTitle = f.title;
                const cleaned = f.apps.filter(
                  (a) => !removedOriginals.has(a.path.toLowerCase())
                );
                const existingPaths = new Set(cleaned.map((a) => a.path.toLowerCase()));
                const toAdd = items.filter((it) => !existingPaths.has(it.path.toLowerCase()));
                addedCount = toAdd.length;
                if (toAdd.length === 0 && cleaned.length === f.apps.length) return f;
                const nextApps = normalizeFolderSlots(cleaned);
                for (const item of toAdd) {
                  const slot = findFirstFreeFolderSlot(nextApps);
                  nextApps.push({ ...item, slot });
                }
                return { ...f, apps: nextApps };
              }),
            }));
            if (partial) {
              showNotice('部分项目未能收纳，请检查原位置与数据目录中的操作记录');
            } else if (addedCount > 0) {
              showToast(`已将 ${addedCount} 项放入「${targetTitle}」（点击即可打开）`);
            } else if (targetTitle) {
              showToast(`「${targetTitle}」内已包含该图标`);
            }
          } catch (error) {
            showNotice('收纳失败，请检查原文件与托管目录。' + String(error));
          } finally {
            busyFolderIdsRef.current.delete(targetId);
          }
        })();
      }
    );

    return () => {
      disposed = true;
      cleanups.forEach((fn) => fn());
    };
  }, [
    applyExternalConfigUpdate,
    clampCapsulesToBounds,
    closeAllMenus,
    commitConfig,
    findCapsuleAtPoint,
    isTauri,
    invalidateHitRegions,
    resetTransientInput,
    repositionOpenPanel,
    showNotice,
    showToast,
  ]);

  const isShortcutInteractionLocked = useCallback(() => {
    return (
      openFolderIdRef.current !== null ||
      animPhaseRef.current !== 'idle' ||
      closingPoolRef.current.size > 0 ||
      performance.now() < shortcutLockUntilRef.current
    );
  }, []);

  // Counts how many stationary desktop items sit behind the blurred card(s)
  const updateCoveredCount = useCallback(() => {
    if (!settingsOpenRef.current) {
      setCoveredCount((prev) => (prev === 0 ? prev : 0));
      return;
    }
    const hasActive =
      (openFolderIdRef.current !== null && animPhaseRef.current !== 'idle') ||
      closingPoolRef.current.size > 0;
    if (!hasActive) {
      setCoveredCount((prev) => (prev === 0 ? prev : 0));
      return;
    }

    let count = 0;
    const gm = gridMetricsRef.current;
    const checkRect = (col: number, row: number) => {
      const pos = cellToPixel(col, row, gm);
      const baseLeft = pos.x + 14;
      const baseTop = pos.y + 8;
      const baseRight = baseLeft + Math.max(60, gm.cellW - 28);
      const baseBottom = baseTop + Math.max(70, gm.cellH - 20);

      if (openFolderIdRef.current && animPhaseRef.current !== 'idle') {
        const m = morphCurrRef.current;
        if (!(baseRight < m.x || baseLeft > m.x + m.w || baseBottom < m.y || baseTop > m.y + m.h)) {
          return true;
        }
      }
      for (const inst of closingPoolRef.current.values()) {
        const c = inst.curr;
        if (!(baseRight < c.x || baseLeft > c.x + c.w || baseBottom < c.y || baseTop > c.y + c.h)) {
          return true;
        }
      }
      return false;
    };

    for (const f of configRef.current.folders) {
      if (f.id === openFolderIdRef.current || closingPoolRef.current.has(f.id)) continue;
      if (checkRect(f.col, f.row)) count++;
    }
    for (const a of configRef.current.desktopApps) {
      if (typeof a.col === 'number' && typeof a.row === 'number') {
        if (checkRect(a.col, a.row)) count++;
      }
    }
    setCoveredCount((prev) => (prev === count ? prev : count));
  }, []);

  const commitMorphFrame = useCallback(() => {
    const panel = morphPanelRef.current;
    const c = morphCurrRef.current;
    const dest = anchorInfoRef.current.destRect ?? morphTargetRef.current;
    if (panel) {
      const destW = Math.max(48, dest.w);
      const destH = Math.max(48, dest.h);
      const sx = Math.max(0.08, c.w / destW);
      const sy = Math.max(0.08, c.h / destH);
      const settledOpen =
        animPhaseRef.current === 'open' && Math.abs(sx - 1) < 0.002 && Math.abs(sy - 1) < 0.002;
      panel.style.transform = settledOpen
        ? `translate3d(${c.x.toFixed(2)}px, ${c.y.toFixed(2)}px, 0)`
        : `translate3d(${c.x.toFixed(2)}px, ${c.y.toFixed(2)}px, 0) scale(${sx.toFixed(4)}, ${sy.toFixed(4)})`;
      panel.style.opacity = settledOpen
        ? '1'
        : Math.min(1, Math.max(0.08, c.alpha / 0.28)).toFixed(3);
    }

    if (originGhostRef.current && anchorInfoRef.current.originRect) {
      const ox = anchorInfoRef.current.originRect.x - c.x;
      const oy = anchorInfoRef.current.originRect.y - c.y;
      originGhostRef.current.style.transform = `translate3d(${ox.toFixed(1)}px, ${oy.toFixed(1)}px, 0)`;
      originGhostRef.current.style.opacity = Math.min(0.85, Math.max(0, c.alpha * 0.85)).toFixed(2);
    }
  }, []);

  const runMorphAnimation = useCallback(
    (target: MorphRect, onSettled: () => void) => {
      if (animRafRef.current) {
        cancelAnimationFrame(animRafRef.current);
        animRafRef.current = null;
      }
      if (morphStallTimerRef.current !== null) {
        window.clearTimeout(morphStallTimerRef.current);
        morphStallTimerRef.current = null;
      }

      const animToken = ++morphAnimTokenRef.current;
      morphTargetRef.current = target;
      const startSnap: MorphRect = { ...morphCurrRef.current };
      const startTime = performance.now();
      let lastTime = startTime;
      let frames = 0;
      let finished = false;

      const finish = () => {
        if (finished || morphAnimTokenRef.current !== animToken) return;
        finished = true;
        if (animRafRef.current !== null) {
          cancelAnimationFrame(animRafRef.current);
          animRafRef.current = null;
        }
        if (morphStallTimerRef.current !== null) {
          window.clearTimeout(morphStallTimerRef.current);
          morphStallTimerRef.current = null;
        }
        morphCurrRef.current = { ...morphTargetRef.current };
        morphVelRef.current = { ...ZERO_VEL };
        commitMorphFrame();
        onSettled();
      };

      // Stall guard: if WebView2 pauses rAF during an open morph, snap cleanly to settled state
      const checkStall = () => {
        if (finished || morphAnimTokenRef.current !== animToken) return;
        const remaining = 1200 - (performance.now() - lastTime);
        if (remaining <= 0) {
          finish();
        } else {
          morphStallTimerRef.current = window.setTimeout(checkStall, Math.ceil(remaining));
        }
      };
      morphStallTimerRef.current = window.setTimeout(checkStall, 1200);

      const step = (now: number) => {
        if (finished || morphAnimTokenRef.current !== animToken) return;
        const rawDt = Math.min(0.032, Math.max(0.001, (now - lastTime) / 1000));
        lastTime = now;
        frames++;
        const cfg = configRef.current;
        const dt = rawDt * cfg.timeScale;

        if (cfg.engine === 'bezier') {
          const totalMs = 280 / cfg.timeScale;
          const p = Math.min(1, (now - startTime) / totalMs);
          stepBezierMorph(startSnap, morphTargetRef.current, morphCurrRef.current, p);
          morphVelRef.current = { ...ZERO_VEL };
          commitMorphFrame();
          if (p < 1) {
            animRafRef.current = requestAnimationFrame(step);
          } else {
            finish();
          }
          return;
        }

        const allRest = stepSpringMorph(
          morphCurrRef.current,
          morphVelRef.current,
          morphTargetRef.current,
          cfg.stiffness,
          cfg.damping,
          dt
        );
        commitMorphFrame();

        if (!allRest && frames < 600) {
          animRafRef.current = requestAnimationFrame(step);
        } else {
          finish();
        }
      };

      animRafRef.current = requestAnimationFrame(step);
    },
    [commitMorphFrame]
  );

  const reopenFolderRef = useRef<(fid: string) => void>(() => {});

  // Hand off currently open capsule into concurrent closing pool when closing or switching capsules
  const handoffCurrentOpenFolderToClosingPool = useCallback(() => {
      const prevFolderId = openFolderIdRef.current;
      if (!prevFolderId || animPhaseRef.current === 'idle') return;
      const folder = configRef.current.folders.find((f) => f.id === prevFolderId);
      const layer = closingLayerRef.current;
      if (!folder || !layer) return;

      morphAnimTokenRef.current += 1;
      if (animRafRef.current) {
        cancelAnimationFrame(animRafRef.current);
        animRafRef.current = null;
      }
      if (morphStallTimerRef.current !== null) {
        window.clearTimeout(morphStallTimerRef.current);
        morphStallTimerRef.current = null;
      }

      if (window.matchMedia?.('(prefers-reduced-motion: reduce)').matches) {
        return;
      }

      const rPod = Math.round(gridMetricsRef.current.podSize * 0.28);
      const origin = getPodViewportRect(folder, rPod, gridMetricsRef.current);
      const snapCurr: MorphRect = { ...morphCurrRef.current };
      const snapVel: MorphVelocity = { ...morphVelRef.current };
      const destSnap = anchorInfoRef.current.destRect
        ? { ...anchorInfoRef.current.destRect }
        : { ...snapCurr };

      const ghostEl = document.createElement('div');
      const hasGlass = Boolean(wallpaperGlassRef.current.blurredUrl);
      ghostEl.className = hasGlass
        ? 'closing-ghost-panel has-glass-refract'
        : 'closing-ghost-panel';
      ghostEl.dataset.panelTone = panelToneRef.current;
      ghostEl.style.width = `${Math.max(48, destSnap.w).toFixed(2)}px`;
      ghostEl.style.height = `${Math.max(48, destSnap.h).toFixed(2)}px`;
      ghostEl.style.borderRadius = `${Math.max(12, configRef.current.radius).toFixed(2)}px`;
      if (hasGlass && panelGlassRef.current) {
        const glassClone = panelGlassRef.current.cloneNode(false) as HTMLElement;
        ghostEl.appendChild(glassClone);
      }
      if (panelInnerRef.current) {
        const snapshot = panelInnerRef.current.cloneNode(true) as HTMLElement;
        snapshot.style.pointerEvents = 'none';
        ghostEl.appendChild(snapshot);
      }
      layer.appendChild(ghostEl);

      ghostEl.addEventListener('pointerdown', (e) => {
        e.stopPropagation();
        reopenFolderRef.current(prevFolderId);
      });

      const existing = closingPoolRef.current.get(prevFolderId);
      if (existing) disposeClosing(existing);

      const inst: ClosingInstance = {
        folderId: prevFolderId,
        el: ghostEl,
        curr: snapCurr,
        vel: snapVel,
        origin,
        destSnap,
        startSnap: { ...snapCurr },
        startTime: performance.now(),
        lastTime: performance.now(),
        rafId: null,
        flyIcons: [],
      };
      closingPoolRef.current.set(prevFolderId, inst);
      setClosingIds(Array.from(closingPoolRef.current.keys()));

      const renderClosingFrame = () => {
        const c = inst.curr;
        const destW = Math.max(48, inst.destSnap.w);
        const destH = Math.max(48, inst.destSnap.h);
        const sx = Math.max(0.08, c.w / destW);
        const sy = Math.max(0.08, c.h / destH);
        const p = Math.min(1, Math.max(0, c.alpha));
        ghostEl.style.transform = `translate3d(${c.x.toFixed(2)}px, ${c.y.toFixed(2)}px, 0) scale(${sx.toFixed(4)}, ${sy.toFixed(4)})`;
        ghostEl.style.opacity = Math.min(1, Math.max(0, p / 0.35)).toFixed(3);
      };

      const finishClosing = () => {
        if (closingPoolRef.current.get(prevFolderId) !== inst) return;
        closingPoolRef.current.delete(prevFolderId);
        disposeClosing(inst);
        shortcutLockUntilRef.current = Math.max(
          shortcutLockUntilRef.current,
          performance.now() + 120
        );
        setClosingIds(Array.from(closingPoolRef.current.keys()));
        updateCoveredCount();
      };

      // A hidden/occluded WebView can stop drawing before the last frame. An
      // invisible closing panel must not keep the entire desktop hit-testable.
      const checkProgress = () => {
        if (closingPoolRef.current.get(prevFolderId) !== inst) return;
        const remaining = 1200 - (performance.now() - inst.lastTime);
        if (remaining <= 0) finishClosing();
        else inst.stallTimer = window.setTimeout(checkProgress, Math.ceil(remaining));
      };
      inst.stallTimer = window.setTimeout(checkProgress, 1200);

      let closingFrames = 0;
      const stepClosing = (now: number) => {
        if (closingPoolRef.current.get(prevFolderId) !== inst) return;
        closingFrames++;
        const cfg = configRef.current;
        const rawDt = Math.min(0.032, Math.max(0.001, (now - inst.lastTime) / 1000));
        inst.lastTime = now;
        const dt = rawDt * cfg.timeScale;
        const target: MorphRect = {
          x: inst.origin.x,
          y: inst.origin.y,
          w: inst.origin.w,
          h: inst.origin.h,
          r: inst.origin.r,
          alpha: 0,
        };

        if (cfg.engine === 'bezier') {
          const totalMs = 260 / cfg.timeScale;
          const t = Math.min(1, (now - inst.startTime) / totalMs);
          stepBezierMorph(inst.startSnap, target, inst.curr, t);
          renderClosingFrame();
          if (t < 1 && closingFrames < 600) {
            inst.rafId = requestAnimationFrame(stepClosing);
          } else {
            inst.curr = { ...target };
            renderClosingFrame();
            finishClosing();
          }
          return;
        }

        const rest = stepSpringMorph(inst.curr, inst.vel, target, cfg.stiffness, cfg.damping, dt, {
          isClosing: true,
        });
        renderClosingFrame();

        if (!rest && closingFrames < 600) {
          inst.rafId = requestAnimationFrame(stepClosing);
        } else {
          inst.curr = { ...target };
          renderClosingFrame();
          finishClosing();
        }
      };

      renderClosingFrame();
      inst.rafId = requestAnimationFrame(stepClosing);
    },
    [updateCoveredCount]
  );

  const closeFolderWithMorph = useCallback(() => {
    const fid = openFolderIdRef.current;
    if (!fid || animPhaseRef.current === 'idle') return;

    morphSeqRef.current += 1;
    if (animRafRef.current) {
      cancelAnimationFrame(animRafRef.current);
      animRafRef.current = null;
    }
    if (morphStallTimerRef.current !== null) {
      window.clearTimeout(morphStallTimerRef.current);
      morphStallTimerRef.current = null;
    }
    activeDragCancelRef.current?.();
    closeAllMenus();
    handoffCurrentOpenFolderToClosingPool();
    if (panelGlassRef.current) {
      panelGlassRef.current.style.backgroundImage = '';
    }
    animPhaseRef.current = 'idle';
    setAnimPhase('idle');
    setOpenFolderId(null);
    openFolderIdRef.current = null;
    // 120ms anti-passthrough cooldown after collapse
    shortcutLockUntilRef.current = performance.now() + 120;
    updateCoveredCount();
  }, [closeAllMenus, handoffCurrentOpenFolderToClosingPool, updateCoveredCount]);

  const openFolderWithMorph = useCallback(
    (folderId: string) => {
      if (busyFolderIdsRef.current.has(folderId)) {
        showNotice('此收纳盒正在处理文件，请稍候');
        return;
      }
      const folder = configRef.current.folders.find((f) => f.id === folderId);
      if (!folder) return;

      const rPod = Math.round(gridMetricsRef.current.podSize * 0.28);
      const origin = getPodViewportRect(folder, rPod, gridMetricsRef.current);
      const vpNow = viewportRef.current;
      const safeBounds = getSafeViewportBounds(
        vpNow.width,
        vpNow.height,
        settingsOpenRef.current
      );
      const dest = computeInPlaceExpansionTarget(origin, safeBounds, configRef.current.radius);

      if (openFolderIdRef.current === folderId && animPhaseRef.current !== 'idle') {
        if (animPhaseRef.current === 'closing') {
          const seq = ++morphSeqRef.current;
          anchorInfoRef.current = {
            corner: dest.corner,
            label: dest.label,
            originRect: origin,
            destRect: dest,
          };
          setAnimPhase('opening');
          animPhaseRef.current = 'opening';
          runMorphAnimation(
            { x: dest.x, y: dest.y, w: dest.w, h: dest.h, r: dest.r, alpha: 1 },
            () => {
              if (morphSeqRef.current !== seq || openFolderIdRef.current !== folderId) return;
              animPhaseRef.current = 'open';
              setAnimPhase('open');
              commitMorphFrame();
            }
          );
        } else {
          closeFolderWithMorph();
        }
        return;
      }

      if (
        openFolderIdRef.current &&
        openFolderIdRef.current !== folderId &&
        animPhaseRef.current !== 'idle'
      ) {
        handoffCurrentOpenFolderToClosingPool();
      }

      closeAllMenus();
      flipMetricsRef.current = [];
      pagesViewportRef.current?.classList.remove('is-morphing');

      morphAnimTokenRef.current += 1;
      if (animRafRef.current) {
        cancelAnimationFrame(animRafRef.current);
        animRafRef.current = null;
      }
      if (morphStallTimerRef.current !== null) {
        window.clearTimeout(morphStallTimerRef.current);
        morphStallTimerRef.current = null;
      }
      const seq = ++morphSeqRef.current;
      const reducedMotion = Boolean(
        window.matchMedia?.('(prefers-reduced-motion: reduce)').matches
      );

      const closingInst = closingPoolRef.current.get(folderId);
      if (closingInst) {
        disposeClosing(closingInst);
        closingPoolRef.current.delete(folderId);
        setClosingIds(Array.from(closingPoolRef.current.keys()));
        morphCurrRef.current = reducedMotion
          ? { x: dest.x, y: dest.y, w: dest.w, h: dest.h, r: dest.r, alpha: 1 }
          : { ...closingInst.curr };
        morphVelRef.current = reducedMotion ? { ...ZERO_VEL } : { ...closingInst.vel };
      } else {
        morphCurrRef.current = reducedMotion
          ? { x: dest.x, y: dest.y, w: dest.w, h: dest.h, r: dest.r, alpha: 1 }
          : { x: origin.x, y: origin.y, w: origin.w, h: origin.h, r: origin.r, alpha: 0 };
        morphVelRef.current = { ...ZERO_VEL };
      }

      if (morphPanelRef.current) {
        const c = morphCurrRef.current;
        const destW = Math.max(48, dest.w);
        const destH = Math.max(48, dest.h);
        const sx = Math.max(0.08, c.w / destW);
        const sy = Math.max(0.08, c.h / destH);
        morphPanelRef.current.style.width = `${destW.toFixed(2)}px`;
        morphPanelRef.current.style.height = `${destH.toFixed(2)}px`;
        morphPanelRef.current.style.borderRadius = `${Math.max(12, dest.r).toFixed(2)}px`;
        morphPanelRef.current.style.transform = reducedMotion
          ? `translate3d(${dest.x.toFixed(2)}px, ${dest.y.toFixed(2)}px, 0)`
          : `translate3d(${c.x.toFixed(2)}px, ${c.y.toFixed(2)}px, 0) scale(${sx.toFixed(4)}, ${sy.toFixed(4)})`;
        morphPanelRef.current.style.opacity = reducedMotion
          ? '1'
          : Math.min(1, Math.max(0.08, c.alpha / 0.28)).toFixed(3);
      }

      anchorInfoRef.current = {
        corner: dest.corner,
        label: dest.label,
        originRect: origin,
        destRect: dest,
      };
      syncOpenPanelGlass(dest);
      if (anchorDotRef.current) anchorDotRef.current.dataset.corner = dest.corner;
      if (anchorBadgeRef.current) anchorBadgeRef.current.textContent = dest.label;

      // Auto-select first non-empty page if page 0 was emptied
      const pageSizeNow = vpNow.width <= 720 ? 6 : 8;
      const normalizedApps = normalizeFolderSlots(folder.apps);
      let initialPage = 0;
      if (normalizedApps.length > 0) {
        const minSlot = normalizedApps.reduce((mn, a) => Math.min(mn, a.slot ?? 0), Infinity);
        if (Number.isFinite(minSlot) && minSlot >= pageSizeNow) {
          initialPage = Math.floor(minSlot / pageSizeNow);
        }
      }

      openFolderIdRef.current = folderId;
      currentPageRef.current = initialPage;
      searchQueryRef.current = '';
      animPhaseRef.current = reducedMotion ? 'open' : 'opening';
      shortcutLockUntilRef.current = performance.now() + 220;

      setOpenFolderId(folderId);
      setCurrentPage(initialPage);
      setSearchQuery('');
      setAnimPhase(reducedMotion ? 'open' : 'opening');

      if (reducedMotion) {
        morphTargetRef.current = { x: dest.x, y: dest.y, w: dest.w, h: dest.h, r: dest.r, alpha: 1 };
        commitMorphFrame();
        updateCoveredCount();
        return;
      }

      animRafRef.current = requestAnimationFrame(() => {
        animRafRef.current = null;
        if (morphSeqRef.current !== seq || openFolderIdRef.current !== folderId) return;
        commitMorphFrame();
        runMorphAnimation(
          { x: dest.x, y: dest.y, w: dest.w, h: dest.h, r: dest.r, alpha: 1 },
          () => {
            if (morphSeqRef.current !== seq || openFolderIdRef.current !== folderId) return;
            animPhaseRef.current = 'open';
            setAnimPhase('open');
            commitMorphFrame();
            updateCoveredCount();
          }
        );
      });
    },
    [
      closeAllMenus,
      closeFolderWithMorph,
      commitMorphFrame,
      handoffCurrentOpenFolderToClosingPool,
      runMorphAnimation,
      showNotice,
      syncOpenPanelGlass,
      updateCoveredCount,
    ]
  );

  reopenFolderRef.current = openFolderWithMorph;

  // Unmount cleanup: stop all rAF loops, closing pool DOM nodes, and active drag listeners
  useEffect(() => {
    return () => {
      activeDragCancelRef.current?.();
      if (animRafRef.current) {
        cancelAnimationFrame(animRafRef.current);
        animRafRef.current = null;
      }
      if (morphStallTimerRef.current !== null) {
        window.clearTimeout(morphStallTimerRef.current);
        morphStallTimerRef.current = null;
      }
      for (const inst of closingPoolRef.current.values()) {
        disposeClosing(inst);
      }
      closingPoolRef.current.clear();
    };
  }, []);

  // Keyboard Escape & multi-page Arrow navigation handler
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key === 'Escape') {
        if (activeDragCancelRef.current) {
          e.preventDefault();
          activeDragCancelRef.current();
          return;
        }
        if (itemMenu || capsuleMenu || desktopMenu) {
          closeAllMenus();
        } else if (modalMode) {
          closeModal();
        } else if (openFolderIdRef.current) {
          closeFolderWithMorph();
        }
        return;
      }
      if (!modalMode && !menuOpenRef.current && openFolderIdRef.current) {
        const tag = (e.target as HTMLElement | null)?.tagName;
        if (tag === 'INPUT' || tag === 'TEXTAREA') return;
        if (e.key === 'ArrowRight') {
          e.preventDefault();
          setCurrentPage((p) => Math.min(Math.max(0, totalPagesRef.current - 1), p + 1));
        } else if (e.key === 'ArrowLeft') {
          e.preventDefault();
          setCurrentPage((p) => Math.max(0, p - 1));
        }
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [capsuleMenu, closeAllMenus, closeFolderWithMorph, closeModal, desktopMenu, itemMenu, modalMode]);

  // 1x1 Exclusive Grid Pointer Drag Handler (Capsules + Shortcuts)
  const startGridItemDrag = useCallback(
    (
      e: React.PointerEvent,
      item: FolderCapsule | AppEntry,
      kind: 'folder' | 'shortcut'
    ) => {
      if (e.button !== 0 || (e.pointerType === 'touch' && !e.isPrimary)) return;

      if (kind === 'shortcut' && isShortcutInteractionLocked()) {
        e.preventDefault();
        e.stopPropagation();
        setInterceptedClicks((c) => c + 1);
        showToast(`已拦截连点穿透：底层「${(item as AppEntry).name}」受保护未误触`);
        return;
      }

      e.stopPropagation();
      gridDragSeqRef.current += 1;
      const targetEl = e.currentTarget as HTMLElement;
      const pointerId = e.pointerId;
      const gm = gridMetricsRef.current;
      if (isTauri && !configRef.current.hideNativeIcons) {
        void fetchDesktopGridMetrics()
          .then((freshGm) => {
            setGridMetrics(freshGm);
            gridMetricsRef.current = freshGm;
          })
          .catch(() => {});
      }
      const origCol = typeof item.col === 'number' ? item.col : 0;
      const origRow = typeof item.row === 'number' ? item.row : 0;
      const startPos = cellToPixel(origCol, origRow, gm);
      const startX = e.clientX;
      const startY = e.clientY;

      let moved = false;
      let latestTargetCol = origCol;
      let latestTargetRow = origRow;

      const onPointerMove = (ev: PointerEvent) => {
        if (kind === 'folder' && openFolderIdRef.current !== null) return;
        const dx = ev.clientX - startX;
        const dy = ev.clientY - startY;
        if (!moved && Math.hypot(dx, dy) > 5) {
          moved = true;
        }
        if (!moved) return;

        const latestGm = gridMetricsRef.current;
        const vp = viewportRef.current;
        const bounds = getGridBounds(vp.width, vp.height, latestGm);
        const nextX = Math.min(Math.max(4, startPos.x + dx), Math.max(4, vp.width - latestGm.cellW));
        const nextY = Math.min(Math.max(4, startPos.y + dy), Math.max(4, vp.height - latestGm.cellH));
        const cell = pixelToClampedCell(nextX, nextY, bounds, latestGm);
        latestTargetCol = cell.col;
        latestTargetRow = cell.row;

        const hybridMode = isTauri && !configRef.current.hideNativeIcons;
        const occupant = findOccupantAt(
          configRef.current.folders,
          hybridMode ? [] : configRef.current.desktopApps,
          cell.col,
          cell.row,
          item.id
        );

        let hoverMode: 'empty' | 'absorb' | 'swap' | 'blocked' = 'empty';
        let hoverTargetId: string | undefined;
        if (occupant) {
          hoverTargetId = occupant.item.id;
          hoverMode = kind === 'shortcut' && occupant.kind === 'folder' ? 'absorb' : 'swap';
        } else if (
          kind === 'folder' &&
          hybridMode &&
          isNativeCellOccupied(latestGm.occupiedCells, cell.col, cell.row)
        ) {
          hoverMode = latestGm.autoArrange ? 'blocked' : 'swap';
        }

        setDragState({
          id: item.id,
          kind,
          px: nextX,
          py: nextY,
          targetCol: cell.col,
          targetRow: cell.row,
          hoverMode,
          hoverTargetId,
        });
      };

      const onPointerUp = () => {
        if (!moved) {
          if (kind === 'folder') {
            openFolderWithMorph(item.id);
          } else {
            if (isShortcutInteractionLocked()) {
              setInterceptedClicks((c) => c + 1);
              return;
            }
            const appItem = item as AppEntry;
            if (isTauri && !appItem.path.startsWith('demo://')) {
              void launchDesktopItem(appItem.path).catch((err) =>
                showNotice(`无法打开「${appItem.name}」：${String(err)}`)
              );
            }
            showToast(`已启动桌面图标：${appItem.name}`);
          }
          return;
        }

        const latestGm = gridMetricsRef.current;
        const hybridMode = isTauri && !configRef.current.hideNativeIcons;
        const occupant = findOccupantAt(
          configRef.current.folders,
          hybridMode ? [] : configRef.current.desktopApps,
          latestTargetCol,
          latestTargetRow,
          item.id
        );

        // 1. Drop shortcut onto capsule -> absorb into capsule
        if (kind === 'shortcut' && occupant && occupant.kind === 'folder') {
          gridDragSeqRef.current += 1;
          const targetFolder = occupant.item;
          if (exitingRef.current || busyFolderIdsRef.current.has(targetFolder.id)) {
            showNotice('目标收纳盒正在处理文件，请稍后再试');
            return;
          }
          commitConfig((prev) => {
            const latestApp = prev.desktopApps.find((a) => a.id === item.id);
            if (!latestApp || !prev.folders.some((f) => f.id === targetFolder.id)) return prev;
            return {
              ...prev,
              desktopApps: prev.desktopApps.filter((a) => a.id !== latestApp.id),
              folders: prev.folders.map((f) => {
                if (f.id !== targetFolder.id) return f;
                const nextApps = normalizeFolderSlots(f.apps);
                const existing = nextApps.some(
                  (a) => a.path.toLowerCase() === latestApp.path.toLowerCase()
                );
                if (existing) return { ...f, apps: nextApps };
                const slot = findFirstFreeFolderSlot(nextApps);
                return { ...f, apps: [...nextApps, { ...latestApp, col: null, row: null, slot }] };
              }),
            };
          });
          showToast(`已将「${(item as AppEntry).name}」收纳进「${targetFolder.title}」`);
          return;
        }

        // 2. Drop onto occupied DeskCapsule slot -> swap slots cleanly (never overlap!)
        if (occupant) {
          gridDragSeqRef.current += 1;
          commitConfig((prev) => ({
            ...prev,
            folders: prev.folders.map((f) => {
              if (f.id === item.id) return { ...f, col: latestTargetCol, row: latestTargetRow };
              if (f.id === occupant.item.id) return { ...f, col: origCol, row: origRow };
              return f;
            }),
            desktopApps: prev.desktopApps.map((a) => {
              if (a.id === item.id) return { ...a, col: latestTargetCol, row: latestTargetRow };
              if (a.id === occupant.item.id) return { ...a, col: origCol, row: origRow };
              return a;
            }),
          }));
          const selfName = kind === 'folder' ? (item as FolderCapsule).title : (item as AppEntry).name;
          const occName =
            occupant.kind === 'folder' ? occupant.item.title : occupant.item.name;
          showToast(`单格独占：已将「${selfName}」与「${occName}」互换格子`);
          return;
        }

        // 3. Hybrid mode: target slot is occupied by a native Windows desktop icon!
        // Never allow the capsule to overlap a native desktop icon: either swap the
        // native icon into the capsule's previous cell, or deflect to nearest free cell.
        if (
          kind === 'folder' &&
          hybridMode &&
          isNativeCellOccupied(latestGm.occupiedCells, latestTargetCol, latestTargetRow)
        ) {
          const swapSeq = ++gridDragSeqRef.current;
          void (async () => {
            try {
              const swapped =
                !latestGm.autoArrange &&
                (await swapNativeIconCell(latestTargetCol, latestTargetRow, origCol, origRow));
              if (swapSeq !== gridDragSeqRef.current) return;
              if (!configRef.current.folders.some((f) => f.id === item.id)) return;
              if (swapped) {
                commitConfig((prev) => ({
                  ...prev,
                  folders: prev.folders.map((f) =>
                    f.id === item.id ? { ...f, col: latestTargetCol, row: latestTargetRow } : f
                  ),
                }));
                void fetchDesktopGridMetrics()
                  .then((fresh) => {
                    setGridMetrics(fresh);
                    gridMetricsRef.current = fresh;
                  })
                  .catch(() => {});
                showToast('已与桌面图标互换格子位置');
              } else {
                const liveGm = gridMetricsRef.current;
                const liveVp = viewportRef.current;
                const liveBounds = getGridBounds(liveVp.width, liveVp.height, liveGm);
                const safeCell = findNearestFreeCell(
                  configRef.current.folders,
                  [],
                  latestTargetCol,
                  latestTargetRow,
                  liveBounds,
                  item.id,
                  liveGm.occupiedCells
                );
                commitConfig((prev) => ({
                  ...prev,
                  folders: prev.folders.map((f) =>
                    f.id === item.id ? { ...f, col: safeCell.col, row: safeCell.row } : f
                  ),
                }));
                showToast('该位置已有桌面图标，收纳盒已自动落座最近空闲格');
              }
            } catch (err) {
              showNotice(`互换桌面图标位置失败：${String(err)}`);
            }
          })();
          return;
        }

        // 4. Drop onto empty slot
        gridDragSeqRef.current += 1;
        commitConfig((prev) => ({
          ...prev,
          folders: prev.folders.map((f) =>
            f.id === item.id ? { ...f, col: latestTargetCol, row: latestTargetRow } : f
          ),
          desktopApps: prev.desktopApps.map((a) =>
            a.id === item.id ? { ...a, col: latestTargetCol, row: latestTargetRow } : a
          ),
        }));
      };

      startPointerSession({
        target: targetEl,
        pointerId,
        active: activeDragCancelRef,
        captureImmediately: true,
        onMove: onPointerMove,
        onUp: onPointerUp,
        onEnd: () => setDragState(null),
      });
    },
    [commitConfig, isShortcutInteractionLocked, isTauri, openFolderWithMorph, showToast]
  );

  // Drag an icon inside the expanded capsule panel to freely reposition/swap it
  // across any 4x2 grid slot, OR drag it outside the panel onto the desktop (at the
  // exact cursor position) or into another un-occluded capsule.
  const startPanelItemDrag = useCallback(
    (e: React.PointerEvent, app: AppEntry) => {
      if (e.button !== 0 || (e.pointerType === 'touch' && !e.isPrimary)) return;
      const sourceFolderId = openFolderIdRef.current;
      if (!sourceFolderId || animPhaseRef.current !== 'open') return;
      if ((e.target as HTMLElement).closest('.eject-btn')) return;
      if (exitingRef.current || busyFolderIdsRef.current.has(sourceFolderId)) {
        showNotice('当前收纳盒正在处理文件，请稍候');
        return;
      }

      const targetEl = e.currentTarget as HTMLElement;
      const pointerId = e.pointerId;
      const startX = e.clientX;
      const startY = e.clientY;
      let moved = false;
      let insidePanel = true;
      let hoverPanelSlot: number | null = typeof app.slot === 'number' ? app.slot : null;
      let dropCell = { col: 0, row: 0 };
      let dropScreenPos = { x: startX, y: startY };
      let absorbTargetId: string | null = null;

      const onPointerMove = (ev: PointerEvent) => {
        const dx = ev.clientX - startX;
        const dy = ev.clientY - startY;
        if (!moved && Math.hypot(dx, dy) > 6) {
          moved = true;
          try {
            targetEl.setPointerCapture(pointerId);
          } catch {
            // Ignore
          }
        }
        if (!moved) return;

        dropScreenPos = { x: ev.clientX, y: ev.clientY };
        const panelBox = morphPanelRef.current?.getBoundingClientRect();
        const isInside = Boolean(
          panelBox &&
            ev.clientX >= panelBox.left &&
            ev.clientX <= panelBox.right &&
            ev.clientY >= panelBox.top &&
            ev.clientY <= panelBox.bottom
        );
        insidePanel = isInside;
        const vp = viewportRef.current;
        const colsPerPage = vp.width <= 720 ? 3 : 4;
        const pageSizeNow = vp.width <= 720 ? 6 : 8;

        if (isInside) {
          absorbTargetId = null;
          const vpBox = pagesViewportRef.current?.getBoundingClientRect() ?? panelBox!;
          const relX = Math.min(Math.max(0, ev.clientX - vpBox.left), vpBox.width - 1);
          const relY = Math.min(Math.max(0, ev.clientY - vpBox.top), vpBox.height - 1);
          const colIdx = Math.min(
            colsPerPage - 1,
            Math.max(0, Math.floor((relX / Math.max(1, vpBox.width)) * colsPerPage))
          );
          const rowIdx = Math.min(
            1,
            Math.max(0, Math.floor((relY / Math.max(1, vpBox.height)) * 2))
          );
          const slotOnPage = rowIdx * colsPerPage + colIdx;
          hoverPanelSlot = safePageRef.current * pageSizeNow + slotOnPage;

          setDragState({
            id: app.id,
            kind: 'panelApp',
            px: ev.clientX,
            py: ev.clientY,
            targetCol: 0,
            targetRow: 0,
            hoverMode: 'empty',
            insidePanel: true,
            hoverPanelSlot,
          });
          return;
        }

        hoverPanelSlot = null;
        const latestGm = gridMetricsRef.current;
        const bounds = getGridBounds(vp.width, vp.height, latestGm);
        const hybridMode = isTauri && !configRef.current.hideNativeIcons;
        const cell = pixelToClampedCell(
          ev.clientX - latestGm.cellW / 2,
          ev.clientY - latestGm.cellH / 2,
          bounds,
          latestGm
        );
        const occupant = findOccupantAt(
          configRef.current.folders,
          hybridMode ? [] : configRef.current.desktopApps,
          cell.col,
          cell.row
        );

        absorbTargetId = null;
        let target = cell;
        if (occupant && occupant.kind === 'folder' && occupant.item.id !== sourceFolderId) {
          absorbTargetId = occupant.item.id;
          target = { col: occupant.item.col, row: occupant.item.row };
        } else if (
          occupant ||
          (hybridMode && isNativeCellOccupied(latestGm.occupiedCells, cell.col, cell.row))
        ) {
          target = findNearestFreeCell(
            configRef.current.folders,
            hybridMode ? [] : configRef.current.desktopApps,
            cell.col,
            cell.row,
            bounds,
            undefined,
            hybridMode ? latestGm.occupiedCells : []
          );
        }
        dropCell = target;

        setDragState({
          id: app.id,
          kind: 'panelApp',
          px: ev.clientX,
          py: ev.clientY,
          targetCol: target.col,
          targetRow: target.row,
          hoverMode: absorbTargetId ? 'absorb' : 'empty',
          hoverTargetId: absorbTargetId ?? undefined,
          insidePanel: false,
          hoverPanelSlot: null,
        });
      };

      const onPointerUp = () => {
        if (!moved) {
          suppressTileClickRef.current = false;
          return;
        }

        const srcId = sourceFolderId;
        if (exitingRef.current || busyFolderIdsRef.current.has(srcId) ||
            (absorbTargetId && busyFolderIdsRef.current.has(absorbTargetId))) {
          showNotice('文件正在处理中，请稍后再试');
          return;
        }

        // Case A: Released inside expanded capsule -> freely place / swap slot!
        if (insidePanel && hoverPanelSlot !== null) {
          const targetSlot = hoverPanelSlot;
          commitConfig((prev) => ({
            ...prev,
            folders: prev.folders.map((f) => {
              if (f.id !== srcId) return f;
              const normalized = normalizeFolderSlots(f.apps);
              const draggedItem = normalized.find((a) => a.id === app.id);
              if (!draggedItem) return f;
              const oldSlot = draggedItem.slot ?? 0;
              if (oldSlot === targetSlot) return { ...f, apps: normalized };
              const occupantItem = normalized.find(
                (a) => a.id !== app.id && a.slot === targetSlot
              );
              const updated = normalized.map((a) => {
                if (a.id === app.id) return { ...a, slot: targetSlot };
                if (occupantItem && a.id === occupantItem.id) return { ...a, slot: oldSlot };
                return a;
              });
              return { ...f, apps: updated };
            }),
          }));
          return;
        }

        // Case B: Released onto another un-occluded capsule
        if (absorbTargetId) {
          const targetId = absorbTargetId;
          const targetFolder = configRef.current.folders.find((f) => f.id === targetId);
          if (!targetFolder) {
            showNotice('目标收纳盒已不存在，操作已取消');
            return;
          }
          const targetTitle = targetFolder.title;
          commitConfig((prev) => {
            const latestApp = prev.folders
              .find((f) => f.id === srcId)
              ?.apps.find((a) => a.id === app.id);
            if (!latestApp || !prev.folders.some((f) => f.id === targetId)) return prev;
            return {
              ...prev,
              folders: prev.folders.map((f) => {
                if (f.id === srcId) {
                  return { ...f, apps: f.apps.filter((a) => a.id !== latestApp.id) };
                }
                if (f.id === targetId) {
                  const nextApps = normalizeFolderSlots(f.apps);
                  if (nextApps.some((a) => a.path.toLowerCase() === latestApp.path.toLowerCase())) {
                    return { ...f, apps: nextApps };
                  }
                  const slot = findFirstFreeFolderSlot(nextApps);
                  return { ...f, apps: [...nextApps, { ...latestApp, col: null, row: null, slot }] };
                }
                return f;
              }),
            };
          });
          showToast(`已将「${app.name}」移入「${targetTitle}」`);
        } else {
          // Case C: Released onto desktop -> restore right at mouse drop coordinates!
          const latestApp = configRef.current.folders
            .find((f) => f.id === srcId)
            ?.apps.find((a) => a.id === app.id);
          if (!latestApp) return;
          busyFolderIdsRef.current.add(srcId);
          void (async () => {
            try {
              const finalPath = await runExclusiveConfigMutation(async () => {
                if (isTauri && latestApp.vaulted) {
                  return restoreVaultedItem(
                    latestApp.path,
                    latestApp.originalDesktopPath,
                    dropScreenPos.x,
                    dropScreenPos.y
                  );
                }
                return latestApp.path;
              });
              commitConfig((prev) => ({
                ...prev,
                folders: prev.folders.map((f) =>
                  f.id === srcId ? { ...f, apps: f.apps.filter((a) => a.id !== latestApp.id) } : f
                ),
                desktopApps:
                  isTauri && !prev.hideNativeIcons
                    ? prev.desktopApps
                    : [
                        ...prev.desktopApps,
                        {
                          ...latestApp,
                          path: finalPath,
                          vaulted: false,
                          originalDesktopPath: null,
                          slot: null,
                          col: dropCell.col,
                          row: dropCell.row,
                        },
                      ],
              }));
              showToast(`已将「${latestApp.name}」放回桌面`);
            } catch {
              // Keep item safely inside the capsule if the file cannot be moved back right now
              showNotice(`「${latestApp.name}」暂时无法移回桌面，已保留在收纳盒中`);
            }
          })().finally(() => busyFolderIdsRef.current.delete(srcId));
        }
      };

      startPointerSession({
        target: targetEl,
        pointerId,
        active: activeDragCancelRef,
        captureImmediately: false,
        onMove: onPointerMove,
        onUp: onPointerUp,
        onEnd: () => {
          // A released capture can still generate a synthetic click on the tile.
          suppressTileClickRef.current = true;
          setDragState(null);
        },
      });
    },
    [commitConfig, isTauri, showNotice, showToast]
  );

  const triggerNativeShellMenu = useCallback(
    async (app: AppEntry, screenX: number, screenY: number) => {
      if (!isTauri || !app.path || app.path.startsWith('demo://')) {
        showToast(`右键菜单仅在 Windows 桌面真机环境下调起原生 IContextMenu (${app.name})`);
        return;
      }
      try {
        await openNativeContextMenu(app.path, screenX, screenY);
        const pruned = await pruneCapsuleItems();
        if (pruned.removedIds.length > 0 || pruned.removedPaths.length > 0) {
          applyExternalConfigUpdate((prev) => {
            const res = pruneRemovedItemsFromState(
              prev.folders,
              prev.desktopApps,
              pruned.removedIds,
              pruned.removedPaths
            );
            return res.changed
              ? { ...prev, folders: res.folders, desktopApps: res.desktopApps }
              : prev;
          });
        }
        // Only rescan desktop when DeskCapsule owns the desktop icons (never bloat hybrid mode)
        if (configRef.current.hideNativeIcons) {
          const fresh = await rescanDesktop();
          if (fresh.length > 0) {
            const gm = gridMetricsRef.current;
            const vpNow = viewportRef.current;
            const bounds = getGridBounds(vpNow.width, vpNow.height, gm);
            commitConfig((prev) => {
              const reconciled = reconcileScannedDesktopItems(
                prev.folders,
                prev.desktopApps,
                fresh,
                bounds
              );
              return {
                ...prev,
                folders: reconciled.folders,
                desktopApps: isTauri && !prev.hideNativeIcons ? [] : reconciled.desktopApps,
              };
            });
          }
        }
      } catch (err) {
        showNotice(`右键菜单调起失败: ${String(err)}`);
      }
    },
    [applyExternalConfigUpdate, commitConfig, isTauri, showNotice, showToast]
  );

  // Instant (<5ms) Windows 11 Fluent context menu + async Win11 IExplorerCommand hydration;
  // Shift+Right-Click jumps straight to classic full Windows IContextMenu
  const handleItemContextMenu = useCallback(
    (e: React.MouseEvent, app: AppEntry, folderId: string | null) => {
      e.preventDefault();
      e.stopPropagation();
      closeAllMenus();
      if (e.shiftKey && isTauri && app.path && !app.path.startsWith('demo://')) {
        void triggerNativeShellMenu(app, e.screenX, e.screenY);
        return;
      }

      const menuW = 288;
      const menuH = 290;
      const x = Math.min(e.clientX, Math.max(8, viewport.width - menuW - 8));
      const y = Math.min(e.clientY, Math.max(8, viewport.height - menuH - 8));
      setItemMenu({
        app,
        folderId,
        x,
        y,
        screenX: e.screenX,
        screenY: e.screenY,
      });

      if (isTauri) {
        void focusMainWindow();
      }

      const reqSeq = ++shellCmdSeqRef.current;
      if (isTauri && app.path && !app.path.startsWith('demo://') && !app.isSystem) {
        const cacheKey = app.path.toLowerCase();
        const cached = shellCmdCacheRef.current.get(cacheKey);
        if (cached && Date.now() - cached.ts < 30_000) {
          setItemMenuExtensions(cached.items);
        } else {
          setItemMenuExtensions([]);
          void queryShellCommands(app.path)
            .then((items) => {
              cacheShellCommands(cacheKey, items);
              if (shellCmdSeqRef.current === reqSeq) {
                setItemMenuExtensions(items);
              }
            })
            .catch(() => {
              if (shellCmdSeqRef.current === reqSeq) {
                setItemMenuExtensions([]);
              }
            });
        }
      } else {
        setItemMenuExtensions([]);
      }
    },
    [cacheShellCommands, closeAllMenus, isTauri, triggerNativeShellMenu, viewport]
  );

  // Open folder derived data
  const activeFolder = useMemo(
    () => config.folders.find((f) => f.id === openFolderId) ?? null,
    [config.folders, openFolderId]
  );

  const filteredApps = useMemo(() => {
    if (!activeFolder) return [];
    const normalized = normalizeFolderSlots(activeFolder.apps);
    const q = searchQuery.trim().toLowerCase();
    const list = q ? normalized.filter((a) => a.name.toLowerCase().includes(q)) : normalized;
    return [...list].sort((a, b) => (a.slot ?? 0) - (b.slot ?? 0));
  }, [activeFolder, searchQuery]);

  const colsPerPage = viewport.width <= 720 ? 3 : 4;
  const pageSize = colsPerPage * 2;
  const maxSlot = filteredApps.reduce(
    (mx, a, idx) => Math.max(mx, typeof a.slot === 'number' ? a.slot : idx),
    0
  );
  const totalPages =
    filteredApps.length === 0 ? 1 : Math.max(1, Math.ceil((maxSlot + 1) / pageSize));
  const safePage = Math.min(currentPage, totalPages - 1);
  totalPagesRef.current = totalPages;
  safePageRef.current = safePage;

  useEffect(() => {
    if (currentPage > totalPages - 1) {
      setCurrentPage(Math.max(0, totalPages - 1));
    }
  }, [currentPage, totalPages]);

  const miniLimit = config.podGridMode === '3x3' ? 9 : 4;
  const miniGlyphSize = config.podGridMode === '3x3' ? 8 : 11;
  const isModalScrimActive = openFolderId !== null || closingIds.length > 0;

  if (initError) {
    return (
      <RecoveryModal
        title="DeskCapsule 初始化异常"
        description={`未能读取桌面配置，已暂停自动操作以保护您的桌面文件安全。（${initError}）`}
      />
    );
  }

  return (
    <div
      className="desktop-root"
      onPointerDownCapture={() => {
        suppressTileClickRef.current = false;
      }}
      data-dark={wallpaper.isDark ? 'true' : 'false'}
      onContextMenu={(e) => {
        const tag = (e.target as HTMLElement | null)?.tagName;
        if (tag !== 'INPUT' && tag !== 'TEXTAREA') {
          e.preventDefault();
        }
        if (
          openFolderIdRef.current ||
          closingPoolRef.current.size > 0 ||
          settingsOpenRef.current ||
          dragState ||
          modalMode
        ) {
          return;
        }
        const gm = gridMetricsRef.current;
        const bounds = getGridBounds(viewport.width, viewport.height, gm);
        const cell = pixelToClampedCell(
          Math.max(0, e.clientX - gm.cellW * 0.5),
          Math.max(0, e.clientY - gm.cellH * 0.5),
          bounds,
          gm
        );
        const menuW = 190;
        const menuH = 56;
        const x = Math.min(e.clientX, Math.max(8, viewport.width - menuW - 8));
        const y = Math.min(e.clientY, Math.max(8, viewport.height - menuH - 8));
        closeAllMenus();
        setDesktopMenu({ x, y, col: cell.col, row: cell.row });
      }}
    >
      <NoticeBanner notice={notice} exiting={exiting} />
      {/* 底层真实壁纸层（与桌面图标同一 WebView，确保 blur(48px) 对后方图标与壁纸稳定生效） */}
      <div
        className={`wallpaper-backdrop ${wallpaper.dataUrl ? 'has-image' : ''} ${isHybridTransparent ? 'is-hybrid-transparent' : ''}`}
        data-dark={wallpaper.isDark ? 'true' : 'false'}
        style={
          wallpaper.dataUrl && !isHybridTransparent
            ? { backgroundImage: `url("${wallpaper.dataUrl}")` }
            : undefined
        }
      />

      <div
        className={`grid-overlay ${
          config.showGridLines || (dragState && !(dragState.kind === 'panelApp' && dragState.insidePanel))
            ? 'is-visible'
            : ''
        }`}
      />

      {/* 1x1 单格独占网格画布 */}
      <div ref={canvasRef} className={`desktop-canvas ${isModalScrimActive ? 'is-modal-locked' : ''}`}>
        <div
          className={`cell-drop-indicator ${
            dragState && !(dragState.kind === 'panelApp' && dragState.insidePanel) ? 'is-shown' : ''
          } ${dragState?.hoverMode === 'blocked' ? 'is-blocked' : ''}`}
          style={
            dragState
              ? {
                  left: cellToPixel(dragState.targetCol, dragState.targetRow, gridMetrics).x + 4,
                  top: cellToPixel(dragState.targetCol, dragState.targetRow, gridMetrics).y + 4,
                }
              : undefined
          }
        />

        {/* 收起态 1x1 胶囊 (z-index: 29) */}
        {config.folders.map((folder) => {
          const stack = config.folders.filter((f) => f.col === folder.col && f.row === folder.row);
          if (stack[0].id !== folder.id) return null;
          const isDragging = dragState?.id === folder.id;
          const pos = cellToPixel(folder.col, folder.row, gridMetrics);
          const isHiddenForMorph = openFolderId === folder.id && animPhase !== 'idle';
          const isDropTarget =
            (dragState?.hoverMode === 'absorb' && dragState.hoverTargetId === folder.id) ||
            nativeDropTargetId === folder.id;
          const isSwapTarget =
            dragState?.hoverMode === 'swap' && dragState.hoverTargetId === folder.id;
          const renderLeft = isDragging && dragState ? dragState.px : pos.x;
          const renderTop = isDragging && dragState ? dragState.py : pos.y;
          const podBoxLeft = renderLeft + (gridMetrics.cellW - gridMetrics.podSize) / 2;
          const podBoxTop = renderTop + gridMetrics.iconTop;
          const podGlassStyle = getGlassBackdropStyle(wallpaperGlass, podBoxLeft, podBoxTop);
          const podTone: 'dark' | 'light' | undefined = podGlassStyle
            ? wallpaperGlass.sampleRegionIsDark({
                x: podBoxLeft,
                y: podBoxTop,
                w: gridMetrics.podSize,
                h: gridMetrics.podSize,
              })
              ? 'dark'
              : 'light'
            : undefined;

          return (
            <FolderPod
              key={folder.id}
              folder={folder}
              stackCount={stack.length}
              left={renderLeft}
              top={renderTop}
              podGridMode={config.podGridMode}
              miniLimit={miniLimit}
              miniGlyphSize={miniGlyphSize}
              isDragging={isDragging}
              isHiddenForMorph={isHiddenForMorph}
              isDropTarget={isDropTarget}
              isSwapTarget={isSwapTarget}
              glassStyle={podGlassStyle}
              podTone={podTone}
              onPointerDown={(e) => startGridItemDrag(e, folder, 'folder')}
              onActivate={() => openFolderWithMorph(folder.id)}
              onContextMenu={(e) => {
                e.preventDefault();
                e.stopPropagation();
                const menuW = 200;
                const menuH = 230;
                const x = Math.min(e.clientX, Math.max(8, viewport.width - menuW - 8));
                const y = Math.min(e.clientY, Math.max(8, viewport.height - menuH - 8));
                closeAllMenus();
                setCapsuleMenu({ folderId: folder.id, x, y });
              }}
              onCycleStack={() =>
                commitConfig((prev) => {
                  const current = prev.folders.find((f) => f.id === folder.id);
                  if (!current) return prev;
                  return {
                    ...prev,
                    folders: [...prev.folders.filter((f) => f.id !== folder.id), current],
                  };
                })
              }
            />
          );
        })}

        {/* 普通 1x1 桌面图标 (z-index: 11，展开卡片时保持原位不动呈现于毛玻璃后方) */}
        {!isHybridTransparent &&
          config.desktopApps.map((app) => {
            const col = typeof app.col === 'number' ? app.col : 0;
            const row = typeof app.row === 'number' ? app.row : 0;
            const pos = cellToPixel(col, row, gridMetrics);
            const isDragging = dragState?.id === app.id;
            const isSwapTarget =
              dragState?.hoverMode === 'swap' && dragState.hoverTargetId === app.id;

            return (
              <DesktopShortcut
                key={app.id}
                app={app}
                left={isDragging && dragState ? dragState.px : pos.x}
                top={isDragging && dragState ? dragState.py : pos.y}
                isDragging={isDragging}
                isSwapTarget={isSwapTarget}
                onPointerDown={(e) => startGridItemDrag(e, app, 'shortcut')}
                onActivate={() => {
                  if (isShortcutInteractionLocked()) {
                    setInterceptedClicks((c) => c + 1);
                    return;
                  }
                  if (isTauri && !app.path.startsWith('demo://')) {
                    void launchDesktopItem(app.path).catch((err) =>
                      showNotice(`无法打开「${app.name}」：${String(err)}`)
                    );
                  }
                }}
                onContextMenu={(e) => handleItemContextMenu(e, app, null)}
              />
            );
          })}
      </div>

      {/* Z-index 28: 全画布透明模态拦截盾 */}
      <div
        className={`folder-backdrop-scrim ${isModalScrimActive ? 'is-active' : ''}`}
        onPointerDown={(e) => {
          e.preventDefault();
          e.stopPropagation();
          if (closingPoolRef.current.size > 0 && !openFolderIdRef.current) {
            setInterceptedClicks((c) => c + 1);
            showToast('收缩动画进行中：已拦截空白连点，防止穿透误触底层图标');
            return;
          }
          closeFolderWithMorph();
        }}
      />

      {/* Z-index 30: 多胶囊并发收缩实例池 */}
      <div ref={closingLayerRef} className="closing-morphs-layer" />

      <ExpandedCapsulePanel
        panelScale={panelScaleForHeight(viewport.height)}
        openFolderId={openFolderId}
        activeFolder={activeFolder}
        nativeDropTargetId={nativeDropTargetId}
        filteredApps={filteredApps}
        totalPages={totalPages}
        safePage={safePage}
        pageSize={pageSize}
        colsPerPage={colsPerPage}
        panelDragState={dragState?.kind === 'panelApp' ? dragState : null}
        morphPanelRef={morphPanelRef}
        panelGlassRef={panelGlassRef}
        panelInnerRef={panelInnerRef}
        pagesViewportRef={pagesViewportRef}
        pagesTrackRef={pagesTrackRef}
        panelFooterRef={panelFooterRef}
        hasGlassRefract={Boolean(wallpaperGlass.blurredUrl)}
        panelTone={panelTone}
        slotTones={panelSlotTones}
        footerTone={footerTone}
        onBackdropClick={(e) => {
          e.stopPropagation();
          if (suppressTileClickRef.current && typeof e.detail === 'number' && e.detail !== 0) {
            suppressTileClickRef.current = false;
            return;
          }
          const target = e.target as HTMLElement | null;
          if (target?.closest('.app-tile, button, input, .dots-nav')) return;
          closeFolderWithMorph();
        }}
        onPageChange={setCurrentPage}
        onStartPanelItemDrag={startPanelItemDrag}
        onItemContextMenu={handleItemContextMenu}
        onItemClick={(e, app) => {
          e.stopPropagation();
          // Keyboard Enter/Space passes KeyboardEvent (detail === undefined); only suppress
          // synthetic pointer clicks (numeric detail !== 0) immediately after a drag release.
          if (suppressTileClickRef.current) {
            suppressTileClickRef.current = false;
            if (typeof e.detail === 'number' && e.detail !== 0) {
              return;
            }
          }
          if (openFolderIdRef.current && busyFolderIdsRef.current.has(openFolderIdRef.current)) {
            showNotice('收纳盒正在处理文件，请稍候再打开');
            return;
          }
          if (isTauri && !app.path.startsWith('demo://')) {
            void launchDesktopItem(app.path).catch((err) =>
              showNotice(`无法打开「${app.name}」：${String(err)}`)
            );
          }
          if (config.closeOnLaunch) {
            showToast(`已启动「${app.name}」并收起（120ms 防连点穿透锁生效）`);
            closeFolderWithMorph();
          } else {
            showToast(`已启动应用：${app.name}`);
          }
        }}
      />

      {settingsOpen && (
        <Suspense fallback={null}>
          <SettingsDrawer
            open={settingsOpen}
            config={config}
            isDarkWallpaper={wallpaper.isDark}
            isTauri={isTauri}
            isSuspended={isSuspended}
            coveredCount={coveredCount}
            interceptedClicks={interceptedClicks}
            glassStyle={getGlassBackdropStyle(
              wallpaperGlass,
              Math.max(16, viewport.width - 348),
              16
            )}
            onClose={() => setSettingsOpen(false)}
            onUpdate={(patch) => commitConfig((prev) => ({ ...prev, ...patch }))}
            onToggleNativeIcons={(hide) => {
              if (settingsToggleBusyRef.current) return;
              settingsToggleBusyRef.current = true;
              void (async () => {
                try {
                  if (isTauri) {
                    await runExclusiveConfigMutation(async () => {
                      await setNativeIconsHidden(hide);
                      applyExternalConfigUpdate((prev) => ({ ...prev, hideNativeIcons: hide }));
                    });
                    if (!hide) {
                      invalidateHitRegions();
                    } else {
                      const fresh = await rescanDesktop();
                      if (fresh.length > 0) {
                        const gm = gridMetricsRef.current;
                        const vpNow = viewportRef.current;
                        const bounds = getGridBounds(vpNow.width, vpNow.height, gm);
                        commitConfig((prev) => {
                          if (!prev.hideNativeIcons) return prev;
                          const reconciled = reconcileScannedDesktopItems(
                            prev.folders,
                            prev.desktopApps,
                            fresh,
                            bounds
                          );
                          return {
                            ...prev,
                            folders: reconciled.folders,
                            desktopApps: reconciled.desktopApps,
                          };
                        });
                      }
                    }
                  } else {
                    commitConfig((prev) => ({ ...prev, hideNativeIcons: hide }));
                  }
                } catch (err) {
                  showNotice(`切换原生桌面图标失败：${String(err)}`);
                } finally {
                  settingsToggleBusyRef.current = false;
                }
              })();
            }}
            onToggleAutoSuspend={(enabled) => {
              if (settingsToggleBusyRef.current) return;
              settingsToggleBusyRef.current = true;
              void (async () => {
                try {
                  if (isTauri) {
                    await runExclusiveConfigMutation(async () => {
                      await setAutoSuspendEnabled(enabled);
                      applyExternalConfigUpdate((prev) => ({ ...prev, autoSuspend: enabled }));
                    });
                  } else {
                    commitConfig((prev) => ({ ...prev, autoSuspend: enabled }));
                  }
                } catch (err) {
                  showNotice(`切换自动休眠失败：${String(err)}`);
                } finally {
                  settingsToggleBusyRef.current = false;
                }
              })();
            }}
            onToggleAutostart={(enabled) => {
              if (settingsToggleBusyRef.current) return;
              settingsToggleBusyRef.current = true;
              void (async () => {
                try {
                  if (isTauri) {
                    await runExclusiveConfigMutation(async () => {
                      await setAutostartEnabled(enabled);
                      applyExternalConfigUpdate((prev) => ({ ...prev, autostart: enabled }));
                    });
                  } else {
                    commitConfig((prev) => ({ ...prev, autostart: enabled }));
                  }
                } catch (err) {
                  showNotice(`切换开机自启失败：${String(err)}`);
                } finally {
                  settingsToggleBusyRef.current = false;
                }
              })();
            }}
            onNewCapsule={() => setModalMode('folder')}
            onArrangeCorners={() => {
              if (openFolderId) closeFolderWithMorph();
              const showcase = createDefaultShowcaseLayout(viewport.width, viewport.height);
              commitConfig((prev) => ({
                ...prev,
                folders: showcase.folders,
                desktopApps: showcase.desktopApps,
              }));
              showToast('已按 1×1 单格独占网格重置四角冲突阵型');
            }}
            onResetLayout={() => {
              if (busyFolderIdsRef.current.size || exitingRef.current || resettingRef.current) return;
              if (isTauri && configRef.current.folders.some((f) => f.apps.some((a) => a.vaulted))) {
                showNotice('请先从托盘放回所有托管文件，再重置布局');
                return;
              }
              if (openFolderId) closeFolderWithMorph();
              setInterceptedClicks(0);
              const factory = createFactoryConfig();
              if (isTauri) {
                resettingRef.current = true;
                void (async () => {
                  try {
                    const prevCfg = configRef.current;
                    if (prevCfg.hideNativeIcons !== factory.hideNativeIcons) {
                      await setNativeIconsHidden(factory.hideNativeIcons);
                      if (!factory.hideNativeIcons) invalidateHitRegions();
                    }
                    if (prevCfg.autoSuspend !== factory.autoSuspend) {
                      await setAutoSuspendEnabled(factory.autoSuspend);
                    }
                    if (prevCfg.autostart !== factory.autostart) {
                      await setAutostartEnabled(factory.autostart);
                    }
                    // Re-check after awaits so concurrent drops aren't silently wiped
                    if (configRef.current.folders.some((f) => f.apps.some((a) => a.vaulted))) {
                      showNotice('检测到收纳盒中有新托管文件，已取消重置');
                      return;
                    }
                    const gm = gridMetricsRef.current;
                    const vp = viewportRef.current;
                    const bounds = getGridBounds(vp.width, vp.height, gm);
                    const freeCell =
                      findNearestFreeVisibleCell(
                        [],
                        [],
                        Math.max(0, bounds.cols - 2),
                        0,
                        bounds,
                        undefined,
                        gm.occupiedCells
                      ) ?? { col: 0, row: 0 };
                    const defaultFolder: FolderCapsule = {
                      id: `f_${Date.now()}`,
                      title: '收纳盒',
                      col: freeCell.col,
                      row: freeCell.row,
                      apps: [],
                    };
                    let folders = [defaultFolder];
                    let desktopApps: AppEntry[] = [];
                    if (factory.hideNativeIcons) {
                      const fresh = await rescanDesktop();
                      const reconciled = reconcileScannedDesktopItems(
                        folders,
                        [],
                        fresh,
                        bounds
                      );
                      folders = reconciled.folders;
                      desktopApps = reconciled.desktopApps;
                    }
                    commitConfig(() => ({
                      ...factory,
                      folders,
                      desktopApps,
                    }));
                    showToast('已重置为干净的初始收纳盒');
                  } catch (err) {
                    showNotice(`重置布局失败：${String(err)}`);
                  } finally {
                    resettingRef.current = false;
                  }
                })();
              } else {
                const showcase = createDefaultShowcaseLayout(viewport.width, viewport.height);
                commitConfig(() => ({
                  ...factory,
                  folders: showcase.folders,
                  desktopApps: showcase.desktopApps,
                }));
                showToast('已恢复出厂锁定基准参数与初始桌面');
              }
            }}
            onRescanDesktop={() => {
              void (async () => {
                try {
                  const fresh = await rescanDesktop();
                  if (fresh.length === 0) {
                    showToast('未检测到新的桌面文件');
                    return;
                  }
                  const gm = gridMetricsRef.current;
                  const vpNow = viewportRef.current;
                  const bounds = getGridBounds(vpNow.width, vpNow.height, gm);
                  commitConfig((prev) => {
                    const reconciled = reconcileScannedDesktopItems(
                      prev.folders,
                      prev.desktopApps,
                      fresh,
                      bounds
                    );
                    return {
                      ...prev,
                      folders: reconciled.folders,
                      desktopApps: isTauri && !prev.hideNativeIcons ? [] : reconciled.desktopApps,
                    };
                  });
                  showToast(`已扫描并同步 ${fresh.length} 个桌面项目`);
                } catch (err) {
                  showNotice(`重新扫描桌面失败：${String(err)}`);
                }
              })();
            }}
            onCopyCss={() => {
              const rgbStr = wallpaper.isDark ? '24, 32, 48' : '250, 253, 255';
              const snippet = `slot-cell: 104px × 108px (exclusive 1×1);\nbackground: rgba(${rgbStr}, ${config.alpha.toFixed(2)});\nbackdrop-filter: blur(${config.blur}px) saturate(175%);\nborder-radius: ${config.radius}px;\ntransition: spring(stiffness: ${config.stiffness}, damping: ${config.damping});`;
              void navigator.clipboard?.writeText(snippet).catch(() => {});
              showToast('已复制当前基准 CSS 与动效参数');
            }}
          />
        </Suspense>
      )}

      {modalMode && (
        <Suspense fallback={null}>
          <CreateModal
            mode={modalMode}
            initialName={
              modalMode === 'rename'
                ? config.folders.find((f) => f.id === renameFolderId)?.title ?? ''
                : modalMode === 'renameItem'
                ? renameTargetItem?.app.name ?? ''
                : undefined
            }
            onCancel={closeModal}
            onConfirm={(name, color) => {
              if (modalMode === 'rename' && renameFolderId) {
                commitConfig((prev) => ({
                  ...prev,
                  folders: prev.folders.map((f) =>
                    f.id === renameFolderId ? { ...f, title: name } : f
                  ),
                }));
                closeModal();
                showToast(`已重命名为「${name}」`);
              } else if (modalMode === 'renameItem' && renameTargetItem) {
                const target = renameTargetItem;
                closeModal();
                if (isTauri && target.app.path && !target.app.path.startsWith('demo://')) {
                  const busyKey = target.folderId ?? target.app.path;
                  if (exitingRef.current || busyFolderIdsRef.current.has(busyKey)) {
                    showNotice('当前收纳盒正忙，请稍后重试重命名');
                    return;
                  }
                  busyFolderIdsRef.current.add(busyKey);
                  void (async () => {
                    try {
                      await runExclusiveConfigMutation(async () => {
                        const res = await renameCapsuleItem(target.app.path, name);
                        shellCmdCacheRef.current.delete(target.app.path.toLowerCase());
                        const oldLower = res.oldPath.toLowerCase();
                        applyExternalConfigUpdate((prev) => ({
                          ...prev,
                          folders: prev.folders.map((f) => ({
                            ...f,
                            apps: f.apps.map((a) =>
                              a.path.toLowerCase() === oldLower
                                ? {
                                    ...a,
                                    name: res.newName,
                                    path: res.newPath,
                                    iconDataUrl: res.newIconDataUrl ?? a.iconDataUrl,
                                    originalDesktopPath:
                                      res.newOriginalDesktopPath ?? a.originalDesktopPath,
                                  }
                                : a
                            ),
                          })),
                        }));
                      });
                    } catch (err) {
                      showNotice(`重命名失败：${String(err)}`);
                    } finally {
                      busyFolderIdsRef.current.delete(busyKey);
                    }
                  })();
                } else if (target.folderId === null) {
                  commitConfig((prev) => ({
                    ...prev,
                    desktopApps: prev.desktopApps.map((a) =>
                      a.id === target.app.id ? { ...a, name } : a
                    ),
                  }));
                } else {
                  commitConfig((prev) => ({
                    ...prev,
                    folders: prev.folders.map((f) =>
                      f.id === target.folderId
                        ? {
                            ...f,
                            apps: f.apps.map((a) =>
                              a.id === target.app.id ? { ...a, name } : a
                            ),
                          }
                        : f
                    ),
                  }));
                }
              } else if (modalMode === 'folder') {
                const gm = gridMetricsRef.current;
                const bounds = getGridBounds(viewport.width, viewport.height, gm);
                const prefCol = pendingNewFolderCell
                  ? pendingNewFolderCell.col
                  : Math.max(0, bounds.cols - 2);
                const prefRow = pendingNewFolderCell ? pendingNewFolderCell.row : 0;
                const freeCell = findNearestFreeVisibleCell(
                  configRef.current.folders,
                  isHybridTransparent ? [] : configRef.current.desktopApps,
                  prefCol,
                  prefRow,
                  bounds,
                  undefined,
                  isHybridTransparent ? gm.occupiedCells : []
                );
                if (!freeCell) {
                  showNotice('桌面没有空位，请先移动图标或整理收纳盒');
                  return;
                }
                const newFolder: FolderCapsule = {
                  id: `f_${Date.now()}`,
                  title: name,
                  col: freeCell.col,
                  row: freeCell.row,
                  apps: [],
                };
                commitConfig((prev) => ({
                  ...prev,
                  folders: [...prev.folders, newFolder],
                }));
                setPendingNewFolderCell(null);
                setModalMode(null);
                showToast(`已创建收纳盒「${name}」，落座单格 (${freeCell.col + 1}, ${freeCell.row + 1})`);
              } else if (modalMode === 'app' && activeFolder) {
                const glyph = GLYPH_KEYS[activeFolder.apps.length % GLYPH_KEYS.length];
                const newApp: AppEntry = {
                  id: `app_${Date.now()}`,
                  name,
                  path: `demo://${encodeURIComponent(name)}`,
                  color,
                  glyph,
                  isSystem: false,
                };
                commitConfig((prev) => ({
                  ...prev,
                  folders: prev.folders.map((f) =>
                    f.id === activeFolder.id ? { ...f, apps: [...f.apps, newApp] } : f
                  ),
                }));
                setModalMode(null);
                showToast(`已添加「${name}」`);
              }
            }}
          />
        </Suspense>
      )}

      {/* 胶囊右键菜单 */}
      {capsuleMenu &&
        (() => {
          const targetFolder = config.folders.find((f) => f.id === capsuleMenu.folderId);
          if (!targetFolder) return null;
          return (
            <CapsuleContextMenu
              menu={capsuleMenu}
              folder={targetFolder}
              isOpen={openFolderId === targetFolder.id}
              podGridMode={config.podGridMode}
              onClose={() => setCapsuleMenu(null)}
              onToggleOpen={(fid) => openFolderWithMorph(fid)}
              onRename={(fid) => {
                setRenameFolderId(fid);
                setModalMode('rename');
              }}
              onToggleGridMode={() =>
                commitConfig((prev) => ({
                  ...prev,
                  podGridMode: prev.podGridMode === '2x2' ? '3x3' : '2x2',
                }))
              }
              onNewCapsuleNear={(col, row) => {
                setPendingNewFolderCell({ col, row });
                if (isTauri && !configRef.current.hideNativeIcons) {
                  void fetchDesktopGridMetrics()
                    .then((freshGm) => {
                      setGridMetrics(freshGm);
                      gridMetricsRef.current = freshGm;
                    })
                    .catch(() => {});
                }
                setModalMode('folder');
              }}
              onDissolve={(folder) => {
                const fid = folder.id;
                if (exitingRef.current || busyFolderIdsRef.current.has(fid)) return;
                closeAllMenus();
                const gm = gridMetricsRef.current;
                const vp = viewportRef.current;
                const bounds = getGridBounds(vp.width, vp.height, gm);
                if (openFolderIdRef.current === fid) closeFolderWithMorph();
                busyFolderIdsRef.current.add(fid);
                void (async () => {
                  try {
                    const { folderToDissolve, restoredApps, failedApps } =
                      await runExclusiveConfigMutation(async () => {
                        const target = configRef.current.folders.find((f) => f.id === fid);
                        if (!target) {
                          return {
                            folderToDissolve: null,
                            restoredApps: [] as AppEntry[],
                            failedApps: [] as AppEntry[],
                          };
                        }
                        const restored: AppEntry[] = [];
                        const failed: AppEntry[] = [];
                        for (const app of target.apps) {
                          let finalPath = app.path;
                          if (isTauri && app.vaulted) {
                            try {
                              finalPath = await restoreVaultedItem(
                                app.path,
                                app.originalDesktopPath
                              );
                            } catch {
                              failed.push(app);
                              continue;
                            }
                          }
                          restored.push({
                            ...app,
                            path: finalPath,
                            vaulted: false,
                            originalDesktopPath: null,
                          });
                        }
                        return {
                          folderToDissolve: target,
                          restoredApps: restored,
                          failedApps: failed,
                        };
                      });
                    if (!folderToDissolve) return;

                    commitConfig((prev) => {
                      const remainingFolders =
                        failedApps.length > 0
                          ? prev.folders.map((f) =>
                              f.id === fid ? { ...f, apps: failedApps } : f
                            )
                          : prev.folders.filter((f) => f.id !== fid);
                      if (isTauri && !prev.hideNativeIcons) {
                        return { ...prev, folders: remainingFolders };
                      }
                      const nextApps = [...prev.desktopApps];
                      for (const app of restoredApps) {
                        const free = findNearestFreeCell(
                          remainingFolders,
                          nextApps,
                          folderToDissolve.col,
                          folderToDissolve.row,
                          bounds
                        );
                        nextApps.push({ ...app, col: free.col, row: free.row });
                      }
                      return {
                        ...prev,
                        folders: remainingFolders,
                        desktopApps: nextApps,
                      };
                    });
                    if (failedApps.length > 0) {
                      showNotice(`还有 ${failedApps.length} 项未能放回，已保留收纳盒`);
                    }
                  } catch (err) {
                    showNotice(`解散收纳盒失败：${String(err)}`);
                  } finally {
                    busyFolderIdsRef.current.delete(fid);
                  }
                })();
              }}
            />
          );
        })()}

      {/* 桌面空白处右键菜单 */}
      {desktopMenu && (
        <DesktopContextMenu
          menu={desktopMenu}
          onClose={() => setDesktopMenu(null)}
          onNewCapsuleAt={(col, row) => {
            setPendingNewFolderCell({ col, row });
            if (isTauri && !configRef.current.hideNativeIcons) {
              void fetchDesktopGridMetrics()
                .then((freshGm) => {
                  setGridMetrics(freshGm);
                  gridMetricsRef.current = freshGm;
                })
                .catch(() => {});
            }
            setModalMode('folder');
          }}
        />
      )}

      {/* 胶囊内图标 Windows 11 现代快速右键菜单（瞬时弹出 + 动态现代扩展；目标被外部删除时自动失效关闭） */}
      {itemMenu &&
        (() => {
          const liveApp =
            itemMenu.folderId === null
              ? config.desktopApps.find((a) => a.id === itemMenu.app.id)
              : config.folders
                  .find((f) => f.id === itemMenu.folderId)
                  ?.apps.find((a) => a.id === itemMenu.app.id);
          if (!liveApp) return null;
          const liveMenu = liveApp === itemMenu.app ? itemMenu : { ...itemMenu, app: liveApp };
          return (
            <ItemContextMenu
              menu={liveMenu}
              isTauri={isTauri}
              viewport={viewport}
              extensions={itemMenuExtensions}
              onClose={() => {
                shellCmdSeqRef.current += 1;
                setItemMenu(null);
                setItemMenuExtensions([]);
              }}
              onCut={(app) => {
                void clipboardCopyOrCutItem(app.path, true).catch((err) =>
                  showNotice(`剪切失败：${String(err)}`)
                );
              }}
              onCopy={(app) => {
                void clipboardCopyOrCutItem(app.path, false).catch((err) =>
                  showNotice(`复制失败：${String(err)}`)
                );
              }}
              onRenameItem={(app, folderId) => {
                setRenameTargetItem({ app, folderId });
                setModalMode('renameItem');
              }}
              onShare={(app) => {
                void shareCapsuleItem(app.path).catch(() => {
                  // Graceful fallback if Windows Modern Share is disabled on this system
                  void clipboardCopyOrCutItem(app.path, false).catch(() => {});
                  showNotice('系统共享面板不可用，已将文件复制到剪贴板');
                });
              }}
              onOpen={(app, isRealItem) => {
                if (isRealItem) {
                  void launchDesktopItem(app.path).catch((err) =>
                    showNotice(`无法打开「${app.name}」：${String(err)}`)
                  );
                }
                if (config.closeOnLaunch && openFolderIdRef.current) {
                  closeFolderWithMorph();
                }
              }}
              onRunAsAdmin={(app) => {
                void runItemAsAdmin(app.path).catch((err) => {
                  const msg = String(err);
                  // Ignore user-initiated UAC prompt cancellation (ERROR_CANCELLED = 1223)
                  if (!msg.includes('1223') && !msg.toLowerCase().includes('cancel')) {
                    showNotice(`无法以管理员身份运行「${app.name}」：${msg}`);
                  }
                });
                if (config.closeOnLaunch && openFolderIdRef.current) {
                  closeFolderWithMorph();
                }
              }}
              onOpenLocation={(app) => {
                void openItemLocation(app.path).catch((err) =>
                  showNotice(`无法打开文件所在位置：${String(err)}`)
                );
                if (config.closeOnLaunch && openFolderIdRef.current) {
                  closeFolderWithMorph();
                }
              }}
              onCopyPath={(app) => {
                const quoted = `"${app.path}"`;
                void navigator.clipboard?.writeText(quoted).catch(() => {});
              }}
              onShowProperties={(app) => {
                void showItemProperties(app.path).catch((err) =>
                  showNotice(`无法打开属性窗口：${String(err)}`)
                );
              }}
              onInvokeExtension={(app, clsid, subIndex) => {
                void invokeShellCommand(app.path, clsid, subIndex).catch((err) =>
                  showNotice(`扩展执行失败：${String(err)}`)
                );
              }}
              onOpenNativeShellMenu={(app, screenX, screenY) => {
                void triggerNativeShellMenu(app, screenX, screenY);
              }}
              onDeleteOrRemove={(app, folderId, isRealItem) => {
                if (isRealItem && app.vaulted) {
                  const key = folderId ?? app.path;
                  if (exitingRef.current || busyFolderIdsRef.current.has(key)) return;
                  busyFolderIdsRef.current.add(key);
                  void (async () => {
                    try {
                      await runExclusiveConfigMutation(async () => {
                        const pruned = await deleteItemToRecycleBin(app.path);
                        shellCmdCacheRef.current.delete(app.path.toLowerCase());
                        applyExternalConfigUpdate((prev) => {
                          const res = pruneRemovedItemsFromState(
                            prev.folders,
                            prev.desktopApps,
                            pruned.removedIds.length > 0 ? pruned.removedIds : [app.id],
                            pruned.removedPaths.length > 0 ? pruned.removedPaths : [app.path]
                          );
                          return res.changed
                            ? { ...prev, folders: res.folders, desktopApps: res.desktopApps }
                            : prev;
                        });
                      });
                    } catch {
                      showNotice('移至回收站或保存记录失败，请检查文件状态');
                    } finally {
                      busyFolderIdsRef.current.delete(key);
                    }
                  })();
                } else if (folderId !== null) {
                  commitConfig((prev) => ({
                    ...prev,
                    folders: prev.folders.map((f) =>
                      f.id === folderId ? { ...f, apps: f.apps.filter((a) => a.id !== app.id) } : f
                    ),
                  }));
                  if (isRealItem) {
                    showNotice(`已从收纳盒移除「${app.name}」（原位置文件未删除）`);
                  }
                }
              }}
            />
          );
        })()}
    </div>
  );
};

export default App;
