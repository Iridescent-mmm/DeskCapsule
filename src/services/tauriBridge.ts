import type {
  AppEntry,
  DesktopGridMetrics,
  HitRegionRect,
  InitialPayload,
  PersistedConfig,
  PrunedItemsPayload,
  RenameItemResult,
  ShellCommandItem,
  WallpaperInfo,
  WorkAreaRect,
} from '../types';
import { DEFAULT_GRID_METRICS, enforceExclusiveGridOccupancy, getGridBounds } from '../engine/gridEngine';

const BROWSER_STORAGE_KEY = 'deskcapsule_browser_fallback_v1';

export function isTauriEnvironment(): boolean {
  return (
    typeof window !== 'undefined' &&
    Boolean((window as unknown as Record<string, unknown>).__TAURI_INTERNALS__)
  );
}

export function createFactoryConfig(): PersistedConfig {
  return {
    alpha: 0.46,
    blur: 48,
    radius: 38,
    stiffness: 520,
    damping: 40,
    timeScale: 1.0,
    podGridMode: '2x2',
    engine: 'spring',
    closeOnLaunch: true,
    showGhostAnchor: false,
    showGridLines: false,
    hideNativeIcons: false,
    autoSuspend: true,
    autostart: false,
    folders: [],
    desktopApps: [],
  };
}

export function createDefaultShowcaseLayout(
  viewportWidth: number,
  viewportHeight: number
): Pick<PersistedConfig, 'folders' | 'desktopApps'> {
  const bounds = getGridBounds(viewportWidth, viewportHeight);
  const rCol = Math.max(2, bounds.cols - 1);
  const bRow = Math.max(2, bounds.rows - 1);

  const folders = [
    {
      id: 'f_dev',
      title: '开发工具',
      col: 0,
      row: 0,
      apps: [
        { id: 'a1', name: 'VS Code', path: 'demo://vscode', color: '#2563eb', glyph: 'code', isSystem: false },
        { id: 'a2', name: 'Terminal', path: 'demo://terminal', color: '#1e293b', glyph: 'term', isSystem: false },
        { id: 'a3', name: 'Docker', path: 'demo://docker', color: '#0284c7', glyph: 'whale', isSystem: false },
        { id: 'a4', name: 'Git 仓库', path: 'demo://git', color: '#ea580c', glyph: 'branch', isSystem: false },
        { id: 'a5', name: 'Figma', path: 'demo://figma', color: '#7c3aed', glyph: 'pen', isSystem: false },
        { id: 'a6', name: 'API 调试', path: 'demo://api', color: '#0d9488', glyph: 'bolt', isSystem: false },
        { id: 'a7', name: 'DataGrip', path: 'demo://datagrip', color: '#4338ca', glyph: 'db', isSystem: false },
        { id: 'a8', name: '开发文档', path: 'demo://docs', color: '#475569', glyph: 'doc', isSystem: false },
        { id: 'a9', name: 'AI Studio', path: 'demo://aistudio', color: '#1d4ed8', glyph: 'bolt', isSystem: false },
        { id: 'a10', name: '本地服务', path: 'demo://local', color: '#059669', glyph: 'gear', isSystem: false },
      ],
    },
    {
      id: 'f_office',
      title: '日常办公',
      col: rCol,
      row: 0,
      apps: [
        { id: 'b1', name: 'Edge 浏览器', path: 'demo://edge', color: '#0284c7', glyph: 'globe', isSystem: false },
        { id: 'b2', name: '数据表格', path: 'demo://excel', color: '#16a34a', glyph: 'grid', isSystem: false },
        { id: 'b3', name: '邮件中心', path: 'demo://mail', color: '#2563eb', glyph: 'mail', isSystem: false },
        { id: 'b4', name: '文献笔记', path: 'demo://notes', color: '#64748b', glyph: 'doc', isSystem: false },
        { id: 'b5', name: '日程规划', path: 'demo://calendar', color: '#db2777', glyph: 'grid', isSystem: false },
        { id: 'b6', name: '云端硬盘', path: 'demo://cloud', color: '#4f46e5', glyph: 'folder', isSystem: false },
      ],
    },
    {
      id: 'f_media',
      title: '灵感媒体',
      col: 0,
      row: bRow,
      apps: [
        { id: 'c1', name: 'Spotify', path: 'demo://spotify', color: '#16a34a', glyph: 'music', isSystem: false },
        { id: 'c2', name: '高清图库', path: 'demo://photos', color: '#f59e0b', glyph: 'image', isSystem: false },
        { id: 'c3', name: '色彩灵感', path: 'demo://palette', color: '#9333ea', glyph: 'pen', isSystem: false },
        { id: 'c4', name: '设计素材', path: 'demo://assets', color: '#db2777', glyph: 'folder', isSystem: false },
      ],
    },
    {
      id: 'f_sys',
      title: '系统效率',
      col: rCol,
      row: bRow,
      apps: [
        { id: 's1', name: '控制面板', path: 'demo://control', color: '#475569', glyph: 'gear', isSystem: true },
        { id: 's2', name: '性能监控', path: 'demo://perf', color: '#0891b2', glyph: 'bolt', isSystem: true },
        { id: 's3', name: '管理员终端', path: 'demo://pwsh', color: '#1e293b', glyph: 'term', isSystem: true },
        { id: 's4', name: '磁盘清理', path: 'demo://cleanmgr', color: '#059669', glyph: 'db', isSystem: true },
      ],
    },
  ];

  const desktopApps: AppEntry[] = [
    { id: 'd1', name: '此电脑', path: 'demo://thispc', color: '#2563eb', glyph: 'pc', isSystem: true, col: 1, row: 0 },
    { id: 'd2', name: '回收站', path: 'demo://recycle', color: '#475569', glyph: 'trash', isSystem: true, col: 0, row: 1 },
    { id: 'd3', name: '笔记文档.md', path: 'demo://notesmd', color: '#059669', glyph: 'doc', isSystem: false, col: 1, row: 1 },
    { id: 'd4', name: '数据报表', path: 'demo://report', color: '#ea580c', glyph: 'grid', isSystem: false, col: Math.max(1, rCol - 1), row: 0 },
    { id: 'd5', name: '采样音频', path: 'demo://audio', color: '#db2777', glyph: 'music', isSystem: false, col: 1, row: Math.max(1, bRow - 1) },
    { id: 'd6', name: '归档项目', path: 'demo://archive', color: '#4f46e5', glyph: 'folder', isSystem: false, col: Math.max(1, rCol - 1), row: bRow },
  ];

  return enforceExclusiveGridOccupancy(folders, desktopApps, bounds);
}

async function tauriInvoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke<T>(cmd, args);
}

let preloadedInitialPayload: Promise<InitialPayload> | null = null;
let preloadedConsumed = false;

/**
 * Starts the Rust `get_initial_payload` IPC call immediately at script startup
 * (concurrently with React mount) to shave cold-boot time-to-first-paint.
 * Retained across React.StrictMode double-mounts until `markInitialPayloadConsumed()`
 * is called so `--new-capsule` (`pendingNewCapsule`) is never dropped on first unmount.
 */
export function preloadInitialPayload(): Promise<InitialPayload> {
  if (!preloadedInitialPayload) {
    preloadedConsumed = false;
    const req = fetchInitialPayloadFresh();
    preloadedInitialPayload = req;
    // Clear failed preload so subsequent reload/retry fetches fresh state
    req.catch(() => {
      if (preloadedInitialPayload === req) {
        preloadedInitialPayload = null;
      }
    });
  }
  return preloadedInitialPayload;
}

export function markInitialPayloadConsumed(): void {
  preloadedConsumed = true;
  preloadedInitialPayload = null;
}

export async function fetchInitialPayload(): Promise<InitialPayload> {
  if (preloadedInitialPayload && !preloadedConsumed) {
    return preloadedInitialPayload;
  }
  return fetchInitialPayloadFresh();
}

async function fetchInitialPayloadFresh(): Promise<InitialPayload> {
  if (isTauriEnvironment()) {
    return tauriInvoke<InitialPayload>('get_initial_payload');
  }

  let saved: PersistedConfig | null = null;
  try {
    const raw = localStorage.getItem(BROWSER_STORAGE_KEY);
    if (raw) saved = JSON.parse(raw) as PersistedConfig;
  } catch {
    saved = null;
  }

  const base = createFactoryConfig();
  const showcase = createDefaultShowcaseLayout(window.innerWidth, window.innerHeight);
  const config: PersistedConfig = saved
    ? { ...base, ...saved }
    : { ...base, folders: showcase.folders, desktopApps: showcase.desktopApps };

  return {
    config,
    scannedItems: [],
    wallpaper: { dataUrl: null, isDark: false, sourcePath: null },
    workArea: { left: 0, top: 0, width: window.innerWidth, height: window.innerHeight },
    gridMetrics: DEFAULT_GRID_METRICS,
  };
}

export async function fetchDesktopGridMetrics(): Promise<DesktopGridMetrics> {
  if (isTauriEnvironment()) {
    return tauriInvoke<DesktopGridMetrics>('fetch_desktop_grid_metrics');
  }
  return DEFAULT_GRID_METRICS;
}

export async function swapNativeIconCell(
  fromCol: number,
  fromRow: number,
  toCol: number,
  toRow: number
): Promise<boolean> {
  if (isTauriEnvironment()) {
    return tauriInvoke<boolean>('swap_native_icon_cell', {
      fromCol,
      fromRow,
      toCol,
      toRow,
    });
  }
  return false;
}

export interface SerialSaveQueue<T> {
  enqueue: (value: T) => Promise<void>;
  flush: () => Promise<void>;
  runExclusive: <R>(fn: () => Promise<R>) => Promise<R>;
  rebasePending: (latest: T) => void;
  isIdle: () => boolean;
}

/**
 * Fault-tolerant coalesced serial save queue:
 * - Guarantees strictly ordered backend writes and coalesces bursty rapid edits.
 * - Retries transient write failures with bounded backoff.
 * - CRITICAL: If an in-flight batch fails after all retries, ONLY that batch's callers
 *   reject — any newer snapshot queued during the failure is NEVER dropped, and `flush()`
 *   automatically retries the last unsaved snapshot instead of permanently rejecting.
 * - `runExclusive(fn)` drains/retries pending writes and holds the queue barrier while
 *   backend-mutating commands (rename / recycle / restore) run so concurrent UI edits
 *   can never overwrite the backend's committed mutation with a stale snapshot.
 */
export function createSerialSaveQueue<T>(
  writer: (value: T) => Promise<void>,
  retryDelaysMs: number[] = [120, 320]
): SerialSaveQueue<T> {
  interface Waiter {
    resolve: () => void;
    reject: (err: unknown) => void;
  }

  let inFlight = false;
  let pausedByExclusive = false;
  let exclusiveChain: Promise<void> = Promise.resolve();
  let pendingValue: T | null = null;
  let pendingWaiters: Waiter[] = [];
  let idleWaiters: Waiter[] = [];
  // A drained queue may still have an unsaved snapshot. `flush()` retries it automatically.
  let unsaved: { value: T; error: unknown } | null = null;

  const sleep = (ms: number) =>
    ms > 0 ? new Promise<void>((r) => setTimeout(r, ms)) : Promise.resolve();

  const notifyIdle = () => {
    const list = idleWaiters;
    idleWaiters = [];
    for (const waiter of list) {
      if (unsaved) waiter.reject(unsaved.error);
      else waiter.resolve();
    }
  };

  const flushLoop = async () => {
    if (inFlight || pausedByExclusive) return;
    inFlight = true;
    try {
      while (pendingValue !== null && !pausedByExclusive) {
        const value = pendingValue;
        const waiters = pendingWaiters;
        pendingValue = null;
        pendingWaiters = [];

        let lastErr: unknown = null;
        let succeeded = false;
        for (let attempt = 0; attempt <= retryDelaysMs.length; attempt++) {
          try {
            await writer(value);
            succeeded = true;
            break;
          } catch (err) {
            lastErr = err;
            if (attempt < retryDelaysMs.length) {
              await sleep(retryDelaysMs[attempt]);
            }
          }
        }

        unsaved = succeeded ? null : { value, error: lastErr };
        if (succeeded) {
          for (const w of waiters) w.resolve();
        } else {
          for (const w of waiters) w.reject(lastErr);
          // Continue flushing any newer `pendingValue` that arrived during the failure
        }
      }
    } finally {
      inFlight = false;
      if (pendingValue === null || pausedByExclusive) {
        if (pendingValue === null) notifyIdle();
      } else {
        void flushLoop();
      }
    }
  };

  const enqueue = (value: T): Promise<void> => {
    return new Promise<void>((resolve, reject) => {
      pendingValue = value;
      pendingWaiters.push({ resolve, reject });
      if (!inFlight && !pausedByExclusive) {
        void flushLoop();
      }
    });
  };

  const flush = (): Promise<void> => {
    if (!inFlight && pendingValue === null) {
      if (unsaved) {
        const retryVal = unsaved.value;
        return enqueue(retryVal);
      }
      return Promise.resolve();
    }
    return new Promise<void>((resolve, reject) => {
      idleWaiters.push({ resolve, reject });
    });
  };

  const runExclusive = <R>(fn: () => Promise<R>): Promise<R> => {
    const run = exclusiveChain.then(async () => {
      // Loop until truly idle so an `enqueue()` arriving in the microtask between
      // `notifyIdle()` and resuming here can never bypass the exclusive barrier.
      while (inFlight || pendingValue !== null || unsaved) {
        await flush();
      }
      pausedByExclusive = true;
      try {
        return await fn();
      } finally {
        pausedByExclusive = false;
        if (pendingValue !== null && !inFlight) {
          void flushLoop();
        }
      }
    });
    exclusiveChain = run.then(
      () => undefined,
      () => undefined
    );
    return run;
  };

  /**
   * When a backend-mutating exclusive command succeeds and merges its result into local
   * state, rebase any UI snapshot that was queued while paused so releasing the barrier
   * never flushes a stale pre-mutation snapshot over the backend's committed state.
   */
  const rebasePending = (latest: T) => {
    if (pendingValue !== null) {
      pendingValue = latest;
    }
    if (unsaved !== null) {
      unsaved = { ...unsaved, value: latest };
    }
  };

  return {
    enqueue,
    flush,
    runExclusive,
    rebasePending,
    isIdle(): boolean {
      return !inFlight && !pausedByExclusive && pendingValue === null;
    },
  };
}

const tauriPersistQueue = createSerialSaveQueue<PersistedConfig>((next) =>
  tauriInvoke<void>('save_layout_config', { config: next })
);

export function rebasePendingPersist(latest: PersistedConfig): void {
  tauriPersistQueue.rebasePending(latest);
}

/**
 * Waits for (and retries any failed) `save_layout_config` calls to drain before running
 * backend-mutating commands.
 */
export async function flushPersistQueue(): Promise<void> {
  if (!isTauriEnvironment()) return;
  await tauriPersistQueue.flush();
}

/**
 * Runs a backend-authoritative config mutation (rename / recycle / restore) exclusively
 * against the serial save queue so concurrent `persistConfig` calls cannot race and
 * overwrite the backend's committed mutation with a stale snapshot.
 */
export async function runExclusiveConfigMutation<R>(fn: () => Promise<R>): Promise<R> {
  if (!isTauriEnvironment()) {
    return fn();
  }
  return tauriPersistQueue.runExclusive(fn);
}

/**
 * Coalesced, retry-capable serial config writer: guarantees rapid consecutive UI edits
 * never race out-of-order across IPC and a transient failure never drops queued updates.
 */
export async function persistConfig(config: PersistedConfig): Promise<void> {
  if (!isTauriEnvironment()) {
    try {
      localStorage.setItem(BROWSER_STORAGE_KEY, JSON.stringify(config));
    } catch {
      // Ignore storage quota errors in preview
    }
    return;
  }

  await tauriPersistQueue.enqueue(config);
}

export async function absorbDroppedPaths(paths: string[]): Promise<AppEntry[]> {
  if (isTauriEnvironment() && paths.length > 0) {
    return tauriInvoke<AppEntry[]>('absorb_dropped_paths', { paths });
  }
  return [];
}

export async function focusMainWindow(): Promise<void> {
  if (isTauriEnvironment()) {
    await tauriInvoke<void>('focus_main_window');
  }
}

export async function rescanDesktop(): Promise<AppEntry[]> {
  if (isTauriEnvironment()) {
    return tauriInvoke<AppEntry[]>('scan_desktop');
  }
  return [];
}

export async function pruneCapsuleItems(): Promise<PrunedItemsPayload> {
  if (isTauriEnvironment()) {
    return tauriInvoke<PrunedItemsPayload>('prune_capsule_items');
  }
  return { removedIds: [], removedPaths: [] };
}

export async function launchDesktopItem(path: string): Promise<void> {
  if (isTauriEnvironment() && !path.startsWith('demo://')) {
    await tauriInvoke<void>('launch_item', { path });
  }
}

export async function restoreVaultedItem(
  vaultPath: string,
  originalDesktopPath?: string | null,
  dropX?: number,
  dropY?: number
): Promise<string> {
  if (isTauriEnvironment() && !vaultPath.startsWith('demo://')) {
    return tauriInvoke<string>('restore_item_to_desktop', {
      vaultPath,
      originalDesktopPath: originalDesktopPath ?? null,
      dropX: dropX ?? null,
      dropY: dropY ?? null,
    });
  }
  return vaultPath;
}

export async function openNativeContextMenu(
  path: string,
  screenX: number,
  screenY: number
): Promise<void> {
  if (isTauriEnvironment() && path && !path.startsWith('demo://')) {
    // MouseEvent.screenX/Y arrive in CSS (DIP) pixels; TrackPopupMenuEx wants
    // physical screen pixels, so scale by the monitor factor (125%/150%/200%).
    const scale = window.devicePixelRatio || 1;
    await tauriInvoke<void>('show_item_context_menu', {
      path,
      screenX: Math.round(screenX * scale),
      screenY: Math.round(screenY * scale),
    });
  }
}

export async function runItemAsAdmin(path: string): Promise<void> {
  if (isTauriEnvironment() && path && !path.startsWith('demo://')) {
    await tauriInvoke<void>('run_item_admin', { path });
  }
}

export async function openItemLocation(path: string): Promise<void> {
  if (isTauriEnvironment() && path && !path.startsWith('demo://')) {
    await tauriInvoke<void>('open_item_file_location', { path });
  }
}

export async function showItemProperties(path: string): Promise<void> {
  if (isTauriEnvironment() && path && !path.startsWith('demo://')) {
    await tauriInvoke<void>('open_item_properties', { path });
  }
}

export async function queryShellCommands(path: string): Promise<ShellCommandItem[]> {
  if (isTauriEnvironment() && path && !path.startsWith('demo://')) {
    return tauriInvoke<ShellCommandItem[]>('query_shell_commands', { path });
  }
  return [];
}

export async function invokeShellCommand(
  path: string,
  clsid: string,
  subIndex?: number | null
): Promise<void> {
  if (isTauriEnvironment() && path && !path.startsWith('demo://')) {
    await tauriInvoke<void>('invoke_shell_command', {
      path,
      clsid,
      subIndex: subIndex ?? null,
    });
  }
}

export async function clipboardCopyOrCutItem(path: string, isCut: boolean): Promise<void> {
  if (isTauriEnvironment() && path && !path.startsWith('demo://')) {
    await tauriInvoke<void>('clipboard_copy_or_cut_item', { path, isCut });
  }
}

export async function shareCapsuleItem(path: string): Promise<void> {
  if (isTauriEnvironment() && path && !path.startsWith('demo://')) {
    await tauriInvoke<void>('share_capsule_item', { path });
  }
}

export async function renameCapsuleItem(
  path: string,
  newName: string
): Promise<RenameItemResult> {
  if (isTauriEnvironment() && path && !path.startsWith('demo://')) {
    return tauriInvoke<RenameItemResult>('rename_capsule_item', { path, newName });
  }
  return { oldPath: path, newPath: path, newName };
}

export async function deleteItemToRecycleBin(path: string): Promise<PrunedItemsPayload> {
  if (isTauriEnvironment() && path && !path.startsWith('demo://')) {
    return tauriInvoke<PrunedItemsPayload>('recycle_capsule_item', { path });
  }
  return { removedIds: [], removedPaths: [] };
}

export async function openAppDataDir(): Promise<void> {
  if (isTauriEnvironment()) {
    await tauriInvoke<void>('open_app_data_dir');
  }
}

export async function emergencyRestoreNativeDesktop(): Promise<void> {
  if (isTauriEnvironment()) {
    await tauriInvoke<void>('emergency_restore_native_desktop');
  }
}

export async function notifyFrontendReady(): Promise<void> {
  if (isTauriEnvironment()) {
    await tauriInvoke<void>('notify_frontend_ready');
  }
}

export async function syncHitRegions(
  rects: HitRegionRect[],
  fullWindow = rects.length === 0
): Promise<void> {
  if (isTauriEnvironment()) {
    await tauriInvoke<void>('sync_hit_regions', { rects, fullWindow });
  }
}

export async function setNativeIconsHidden(hide: boolean): Promise<void> {
  if (isTauriEnvironment()) {
    await tauriInvoke<void>('toggle_native_icons', { hide });
  }
}

export async function setAutoSuspendEnabled(enabled: boolean): Promise<void> {
  if (isTauriEnvironment()) {
    await tauriInvoke<void>('toggle_auto_suspend', { enabled });
  }
}

export async function setAutostartEnabled(enabled: boolean): Promise<void> {
  if (isTauriEnvironment()) {
    await tauriInvoke<void>('toggle_autostart', { enabled });
  }
}

export async function subscribeTauriEvent<T>(
  eventName: string,
  handler: (payload: T) => void
): Promise<() => void> {
  if (!isTauriEnvironment()) {
    return () => {};
  }
  const { listen } = await import('@tauri-apps/api/event');
  return listen<T>(eventName, (event) => handler(event.payload));
}

export type { WallpaperInfo, WorkAreaRect };


export function finishExit(restore: boolean): Promise<PersistedConfig | null> {
  if (!isTauriEnvironment()) {
    return Promise.resolve(null);
  }
  return tauriInvoke<PersistedConfig | null>('finish_exit', { restore });
}
