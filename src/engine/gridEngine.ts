import type { AppEntry, DesktopGridMetrics, FolderCapsule } from '../types';

export const CELL_W = 104;
export const CELL_H = 108;
export const GRID_PAD_X = 20;
export const GRID_PAD_Y = 16;
export const POD_SIZE = 56;
export const SHORTCUT_SIZE = 56;

export const DEFAULT_GRID_METRICS: DesktopGridMetrics = {
  originX: GRID_PAD_X,
  originY: GRID_PAD_Y,
  cellW: CELL_W,
  cellH: CELL_H,
  iconTop: 8,
  podSize: POD_SIZE,
  shortcutSize: SHORTCUT_SIZE,
  occupiedCells: [],
  autoArrange: false,
};

export interface GridBounds {
  cols: number;
  rows: number;
}

export interface GridCell {
  col: number;
  row: number;
}

export function getGridBounds(
  viewportWidth: number,
  viewportHeight: number,
  metrics: DesktopGridMetrics = DEFAULT_GRID_METRICS
): GridBounds {
  const safeCellW = Math.max(1, metrics.cellW || CELL_W);
  const safeCellH = Math.max(1, metrics.cellH || CELL_H);
  const usableW = viewportWidth - Math.max(0, metrics.originX);
  const usableH = viewportHeight - Math.max(0, metrics.originY);
  return {
    cols: Math.max(1, Math.floor(usableW / safeCellW)),
    rows: Math.max(1, Math.floor(usableH / safeCellH)),
  };
}

// Only cache coordinates. Restoring an old screen must never resurrect deleted
// folders, revert a rename or overwrite changes to the contents of a capsule.
export function switchGridLayout<T extends Pick<import('../types').PersistedConfig,
  'folders' | 'activeGrid' | 'gridLayouts'>>(config: T, bounds: GridBounds): T {
  const key = `${bounds.cols}x${bounds.rows}`;
  if (key === config.activeGrid) return config;
  const layouts = config.gridLayouts ?? [];
  const saved = layouts.find(layout => layout.grid === key);
  const positions = new Map(saved?.positions.map(([id, col, row]) => [id, { col, row }]));
  const history = layouts.filter(layout => layout.grid !== key && layout.grid !== config.activeGrid);
  if (config.activeGrid) {
    history.unshift({
      grid: config.activeGrid,
      positions: config.folders.map(f => [f.id, f.col, f.row]),
    });
  }
  const [oldCols, oldRows] = (config.activeGrid ?? '').split('x').map(Number);
  // On a new device size, preserve distance to the nearer edge (including right/bottom
  // clusters) while keeping left/top and right/bottom halves from crossing over each other.
  const anchor = (cell: number, from: number, to: number) => {
    if (!(from > 1)) return cell;
    if (to <= 1) return 0;
    if (cell >= from / 2) {
      return Math.max(Math.floor(to / 2), to - (from - cell));
    }
    return Math.min(Math.max(0, Math.ceil(to / 2) - 1), Math.max(0, cell));
  };
  const folders = config.folders.map(f => ({
    ...f,
    ...(positions.get(f.id) ?? {
      col: anchor(f.col, oldCols, bounds.cols),
      row: anchor(f.row, oldRows, bounds.rows),
    }),
  }));
  // Give existing positions priority over new or displaced folders.
  const priority = (f: FolderCapsule) => positions.has(f.id) ? 0 :
    f.col < bounds.cols && f.row < bounds.rows ? 1 : 2;
  const ordered = [...folders].sort((a, b) => priority(a) - priority(b));
  const fixed = enforceExclusiveGridOccupancy(ordered, [], bounds).folders;
  const byId = new Map(fixed.map(f => [f.id, f]));
  return { ...config, activeGrid: key, gridLayouts: history.slice(0, 12),
    folders: folders.map(f => byId.get(f.id) ?? f) };
}

export function cellToPixel(
  col: number,
  row: number,
  metrics: DesktopGridMetrics = DEFAULT_GRID_METRICS
): { x: number; y: number } {
  return {
    x: metrics.originX + col * metrics.cellW,
    y: metrics.originY + row * metrics.cellH,
  };
}

export function pixelToClampedCell(
  px: number,
  py: number,
  bounds: GridBounds,
  metrics: DesktopGridMetrics = DEFAULT_GRID_METRICS
): GridCell {
  const safeCellW = Math.max(1, metrics.cellW || CELL_W);
  const safeCellH = Math.max(1, metrics.cellH || CELL_H);
  return {
    col: Math.min(
      bounds.cols - 1,
      Math.max(0, Math.round((px - metrics.originX) / safeCellW))
    ),
    row: Math.min(
      bounds.rows - 1,
      Math.max(0, Math.round((py - metrics.originY) / safeCellH))
    ),
  };
}

export function getPodViewportRect(
  folder: FolderCapsule,
  podRadius: number,
  metrics: DesktopGridMetrics = DEFAULT_GRID_METRICS
) {
  const pos = cellToPixel(folder.col, folder.row, metrics);
  return {
    x: pos.x + (metrics.cellW - metrics.podSize) / 2,
    y: pos.y + metrics.iconTop,
    w: metrics.podSize,
    h: metrics.podSize,
    r: podRadius,
  };
}

export type GridOccupant =
  | { kind: 'folder'; item: FolderCapsule }
  | { kind: 'shortcut'; item: AppEntry };

export function findOccupantAt(
  folders: FolderCapsule[],
  desktopApps: AppEntry[],
  col: number,
  row: number,
  excludeId?: string
): GridOccupant | null {
  for (const f of folders) {
    if (f.id !== excludeId && f.col === col && f.row === row) {
      return { kind: 'folder', item: f };
    }
  }
  for (const a of desktopApps) {
    if (a.id !== excludeId && a.col === col && a.row === row) {
      return { kind: 'shortcut', item: a };
    }
  }
  return null;
}

export function isNativeCellOccupied(
  occupiedCells: [number, number][],
  col: number,
  row: number
): boolean {
  return occupiedCells.some(([c, r]) => c === col && r === row);
}

/**
 * Searches strictly within the visible desktop grid (`0 <= col < bounds.cols`,
 * `0 <= row < bounds.rows`) for the nearest unoccupied cell. Returns `null` when
 * every visible cell is full so callers can handle full-grid states explicitly
 * without silently pushing capsules off-screen.
 */
export function findNearestFreeVisibleCell(
  folders: FolderCapsule[],
  desktopApps: AppEntry[],
  preferCol: number,
  preferRow: number,
  bounds: GridBounds,
  excludeId?: string,
  extraOccupiedCells: [number, number][] = []
): GridCell | null {
  const startC = Math.min(bounds.cols - 1, Math.max(0, preferCol));
  const startR = Math.min(bounds.rows - 1, Math.max(0, preferRow));

  const isTaken = (c: number, r: number) =>
    Boolean(findOccupantAt(folders, desktopApps, c, r, excludeId)) ||
    isNativeCellOccupied(extraOccupiedCells, c, r);

  if (!isTaken(startC, startR)) {
    return { col: startC, row: startR };
  }

  let best: GridCell | null = null;
  let bestDist = Infinity;

  for (let r = 0; r < bounds.rows; r++) {
    for (let c = 0; c < bounds.cols; c++) {
      if (!isTaken(c, r)) {
        const dist = Math.hypot(c - startC, r - startR);
        if (dist < bestDist) {
          bestDist = dist;
          best = { col: c, row: r };
        }
      }
    }
  }

  return best;
}

export function findNearestFreeCell(
  folders: FolderCapsule[],
  desktopApps: AppEntry[],
  preferCol: number,
  preferRow: number,
  bounds: GridBounds,
  excludeId?: string,
  extraOccupiedCells: [number, number][] = []
): GridCell {
  const visible = findNearestFreeVisibleCell(
    folders,
    desktopApps,
    preferCol,
    preferRow,
    bounds,
    excludeId,
    extraOccupiedCells
  );
  if (visible) return visible;

  // Visible grid is 100% full (e.g. small display or desktop packed with icons).
  // Prefer a visible cell free of other DeskCapsule items rather than pushing the
  // capsule off-screen (`row >= bounds.rows`) where `overflow: hidden` hides it!
  if (extraOccupiedCells.length > 0) {
    const visibleWithoutExtra = findNearestFreeVisibleCell(
      folders,
      desktopApps,
      preferCol,
      preferRow,
      bounds,
      excludeId,
      []
    );
    if (visibleWithoutExtra) return visibleWithoutExtra;
  }

  return {
    col: Math.min(bounds.cols - 1, Math.max(0, preferCol)),
    row: Math.min(bounds.rows - 1, Math.max(0, preferRow)),
  };
}

/**
 * Enforces strict 1x1 exclusive grid occupancy across all capsules and desktop shortcuts,
 * keeping every item strictly within visible viewport bounds (`0 <= col < bounds.cols`,
 * `0 <= row < bounds.rows`) so capsules never vanish off-screen when a monitor shrinks
 * or the desktop grid is saturated.
 */
export function enforceExclusiveGridOccupancy(
  folders: FolderCapsule[],
  desktopApps: AppEntry[],
  bounds: GridBounds,
  extraOccupiedCells: [number, number][] = []
): { folders: FolderCapsule[]; desktopApps: AppEntry[] } {
  const used = new Set<string>();
  const usedByCapsules = new Set<string>();
  for (const [c, r] of extraOccupiedCells) {
    used.add(`${c},${r}`);
  }

  const claimCell = (prefCol: number, prefRow: number): GridCell => {
    const startC = Math.min(bounds.cols - 1, Math.max(0, prefCol));
    const startR = Math.min(bounds.rows - 1, Math.max(0, prefRow));
    const directKey = `${startC},${startR}`;
    if (!used.has(directKey)) {
      used.add(directKey);
      usedByCapsules.add(directKey);
      return { col: startC, row: startR };
    }

    let best: GridCell | null = null;
    let bestDist = Infinity;
    for (let r = 0; r < bounds.rows; r++) {
      for (let c = 0; c < bounds.cols; c++) {
        const k = `${c},${r}`;
        if (!used.has(k)) {
          const dist = Math.hypot(c - startC, r - startR);
          if (dist < bestDist) {
            bestDist = dist;
            best = { col: c, row: r };
          }
        }
      }
    }

    if (best) {
      used.add(`${best.col},${best.row}`);
      usedByCapsules.add(`${best.col},${best.row}`);
      return best;
    }

    // Fallback when all visible cells are full: pick a visible cell not taken by another
    // DeskCapsule item (never push off-screen past `bounds.rows`!)
    let fallback: GridCell | null = null;
    let fallbackDist = Infinity;
    for (let r = 0; r < bounds.rows; r++) {
      for (let c = 0; c < bounds.cols; c++) {
        const k = `${c},${r}`;
        if (!usedByCapsules.has(k)) {
          const dist = Math.hypot(c - startC, r - startR);
          if (dist < fallbackDist) {
            fallbackDist = dist;
            fallback = { col: c, row: r };
          }
        }
      }
    }

    const chosen = fallback ?? { col: startC, row: startR };
    usedByCapsules.add(`${chosen.col},${chosen.row}`);
    return chosen;
  };

  const nextFolders = folders.map((f) => {
    const cell = claimCell(f.col, f.row);
    return { ...f, col: cell.col, row: cell.row };
  });

  const nextApps = desktopApps.map((a, idx) => {
    const prefCol = typeof a.col === 'number' ? a.col : Math.floor(idx / bounds.rows);
    const prefRow = typeof a.row === 'number' ? a.row : idx % bounds.rows;
    const cell = claimCell(prefCol, prefRow);
    return { ...a, col: cell.col, row: cell.row };
  });

  return { folders: nextFolders, desktopApps: nextApps };
}

function getNormalizedParentDir(filePath: string): string {
  const lower = filePath.toLowerCase();
  const idx = Math.max(lower.lastIndexOf('\\'), lower.lastIndexOf('/'));
  return idx > 0 ? lower.slice(0, idx) : '';
}

/**
 * Reconciles newly scanned Windows desktop items with persisted folders and shortcuts,
 * preserving user groupings and (col, row) positions while placing new desktop files
 * into nearest free 1x1 slots.
 */
export function reconcileScannedDesktopItems(
  persistedFolders: FolderCapsule[],
  persistedApps: AppEntry[],
  scannedItems: AppEntry[],
  bounds: GridBounds
): { folders: FolderCapsule[]; desktopApps: AppEntry[] } {
  if (scannedItems.length === 0) {
    return enforceExclusiveGridOccupancy(persistedFolders, persistedApps, bounds);
  }

  const scannedByPath = new Map<string, AppEntry>();
  const scannedParentDirs = new Set<string>();
  for (const item of scannedItems) {
    scannedByPath.set(item.path.toLowerCase(), item);
    const dir = getNormalizedParentDir(item.path);
    if (dir) scannedParentDirs.add(dir);
  }

  const accountedPaths = new Set<string>();

  const nextFolders = persistedFolders.map((folder) => {
    const updatedApps = folder.apps
      .map((existing) => {
        const key = existing.path.toLowerCase();
        const fresh = scannedByPath.get(key);
        if (fresh) {
          accountedPaths.add(key);
          return {
            ...fresh,
            id: existing.id,
            vaulted: existing.vaulted,
            originalDesktopPath: existing.originalDesktopPath,
            col: existing.col,
            row: existing.row,
            slot: existing.slot,
          };
        }
        // Keep virtual/custom entries, vaulted desktop items, and non-desktop files dragged in from Explorer
        const parentDir = getNormalizedParentDir(existing.path);
        const isUnvaultedDesktopFile = parentDir !== '' && scannedParentDirs.has(parentDir);
        if (
          !existing.path ||
          existing.path.startsWith('demo://') ||
          existing.vaulted ||
          Boolean(existing.originalDesktopPath) ||
          key.includes('\\vault\\') ||
          key.includes('\\.deskcapsulevault\\') ||
          !isUnvaultedDesktopFile
        ) {
          return existing;
        }
        return null;
      })
      .filter((x): x is AppEntry => x !== null);

    return { ...folder, apps: updatedApps };
  });

  const keptApps: AppEntry[] = [];
  for (const existing of persistedApps) {
    const key = existing.path.toLowerCase();
    const fresh = scannedByPath.get(key);
    if (fresh) {
      accountedPaths.add(key);
      keptApps.push({
        ...fresh,
        id: existing.id,
        col: existing.col,
        row: existing.row,
      });
    } else if (!existing.path || existing.path.startsWith('demo://')) {
      keptApps.push(existing);
    }
  }

  // Add newly discovered desktop files that aren't already inside a capsule or on desktop
  for (const fresh of scannedItems) {
    const key = fresh.path.toLowerCase();
    if (!accountedPaths.has(key)) {
      keptApps.push(fresh);
    }
  }

  return enforceExclusiveGridOccupancy(nextFolders, keptApps, bounds);
}

/**
 * Ensures every app inside a capsule owns a unique non-negative grid slot index,
 * preserving user-chosen positions while assigning new items to the earliest free slot.
 */
export function normalizeFolderSlots(apps: AppEntry[]): AppEntry[] {
  const used = new Set<number>();
  const result: AppEntry[] = new Array(apps.length);

  apps.forEach((app, i) => {
    if (typeof app.slot === 'number' && app.slot >= 0 && Number.isInteger(app.slot) && !used.has(app.slot)) {
      used.add(app.slot);
      result[i] = app;
    }
  });

  let nextFree = 0;
  apps.forEach((app, i) => {
    if (!result[i]) {
      while (used.has(nextFree)) nextFree++;
      used.add(nextFree);
      result[i] = { ...app, slot: nextFree };
    }
  });

  return result;
}

export function findFirstFreeFolderSlot(apps: AppEntry[], startFrom = 0): number {
  const used = new Set<number>();
  apps.forEach((a, idx) => {
    used.add(typeof a.slot === 'number' && a.slot >= 0 ? a.slot : idx);
  });
  let slot = Math.max(0, startFrom);
  while (used.has(slot)) slot++;
  return slot;
}

/**
 * Match paired scan results so delayed events spare renamed and replacement entries.
 * Legacy single-field payloads still match by their one available field.
 */
export function pruneRemovedItemsFromState(
  folders: FolderCapsule[],
  desktopApps: AppEntry[],
  removedIds: string[],
  removedPaths: string[]
): { folders: FolderCapsule[]; desktopApps: AppEntry[]; changed: boolean } {
  if (removedIds.length === 0 && removedPaths.length === 0) {
    return { folders, desktopApps, changed: false };
  }
  const paths = removedPaths.map((p) => p.toLowerCase());
  const shouldKeep = (app: AppEntry) => {
    const path = app.path.toLowerCase();
    if (!removedIds.length) return !paths.includes(path);
    if (!paths.length) return !removedIds.includes(app.id);
    return !removedIds.some((id, i) =>
      id === app.id && (paths.length === 1 ? paths[0] : paths[i]) === path
    );
  };

  let changed = false;
  const nextFolders = folders.map((f) => {
    const kept = f.apps.filter(shouldKeep);
    if (kept.length !== f.apps.length) {
      changed = true;
      return { ...f, apps: kept };
    }
    return f;
  });

  const nextDesktopApps = desktopApps.filter(shouldKeep);
  if (nextDesktopApps.length !== desktopApps.length) {
    changed = true;
  }

  return {
    folders: changed ? nextFolders : folders,
    desktopApps: changed ? nextDesktopApps : desktopApps,
    changed,
  };
}
