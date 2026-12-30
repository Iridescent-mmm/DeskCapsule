import { describe, expect, it } from 'vitest';
import {
  DEFAULT_GRID_METRICS,
  enforceExclusiveGridOccupancy,
  findFirstFreeFolderSlot,
  findNearestFreeCell,
  findNearestFreeVisibleCell,
  findOccupantAt,
  getGridBounds,
  switchGridLayout,
  normalizeFolderSlots,
  pixelToClampedCell,
  pruneRemovedItemsFromState,
  reconcileScannedDesktopItems,
} from '../gridEngine';
import { createSerialSaveQueue } from '../../services/tauriBridge';
import { computeInPlaceExpansionTarget } from '../quadrantAnchor';
import { ZERO_VEL, getMiniSlotRect, stepSpringMorph } from '../springMath';
import type { AppEntry, FolderCapsule, MorphRect, MorphVelocity } from '../../types';

describe('1x1 Exclusive Grid Engine', () => {
  it('fits small screens without inventing extra rows or columns', () => {
    expect(getGridBounds(320, 240)).toEqual({ cols: 2, rows: 2 });
  });

  it('restores per-grid coordinates after restart without restoring stale contents', () => {
    const wide = { cols: 18, rows: 9 };
    const narrow = { cols: 10, rows: 6 };
    const original = switchGridLayout({ folders: [
      { id: 'a', title: 'A', col: 16, row: 8, apps: [] },
      { id: 'b', title: 'B', col: 1, row: 1, apps: [] },
    ] }, wide);
    const small = switchGridLayout(original, narrow);
    expect(small.folders[0]).toMatchObject({ col: 8, row: 5 });
    expect(switchGridLayout(small, narrow)).toBe(small);
    const edited = { ...small, folders: [{ ...small.folders[0], title: 'new', col: 4 }] };
    const restored = switchGridLayout(JSON.parse(JSON.stringify(edited)), wide);
    expect(restored.folders).toEqual([{ ...original.folders[0], title: 'new' }]);
    expect(switchGridLayout(restored, narrow).folders).toEqual(edited.folders);
  });

  it('keeps capsules visible and distinct at common resolution and scaling combinations', () => {
    const folders = Array.from({length: 12}, (_, i) =>
      ({ id: String(i), title: '', col: 17 - i % 4, row: 8 - Math.floor(i / 4), apps: [] }));
    const initial = switchGridLayout({ folders }, { cols: 18, rows: 9 });
    for (const [width, height, scale] of [
      [1366, 768, 1.25], [1920, 1080, 1.5], [2560, 1600, 1.75],
      [3840, 2160, 2], [1080, 1920, 1.25], [1280, 720, 1.5],
    ]) {
      const bounds = getGridBounds(width / scale, height / scale - 48);
      const result = switchGridLayout(initial, bounds);
      const seen = new Set<string>();
      for (const {col, row} of result.folders) {
        expect(col >= 0 && col < bounds.cols && row >= 0 && row < bounds.rows).toBe(true);
        seen.add([col, row].join(','));
      }
      expect(seen.size).toBe(folders.length);
    }
  });

  it('keeps left-half and right-half capsules on their own sides when shrinking to narrow portrait grids', () => {
    const wide = switchGridLayout({
      folders: [
        { id: 'leftMid', title: 'LM', col: 7, row: 3, apps: [] },
        { id: 'rightMid', title: 'RM', col: 9, row: 5, apps: [] },
        { id: 'rightEdge', title: 'RE', col: 17, row: 8, apps: [] },
      ],
    }, { cols: 18, rows: 9 });
    const portrait = switchGridLayout(wide, { cols: 8, rows: 14 });
    const byId = new Map(portrait.folders.map((f) => [f.id, f]));
    expect(byId.get('leftMid')!.col).toBeLessThan(4);
    expect(byId.get('rightMid')!.col).toBeGreaterThanOrEqual(4);
    expect(byId.get('rightEdge')!.col).toBe(7);
    expect(byId.get('leftMid')!.col).toBeLessThan(byId.get('rightMid')!.col);
  });

  it('eliminates any overlapping capsules or shortcuts into unique (col, row) slots', () => {
    const folders: FolderCapsule[] = [
      { id: 'f1', title: 'Dev', col: 0, row: 0, apps: [] },
      { id: 'f2', title: 'Media', col: 0, row: 0, apps: [] },
    ];
    const apps: AppEntry[] = [
      { id: 'a1', name: 'App1', path: 'C:\\a1.lnk', color: '#000', glyph: 'code', isSystem: false, col: 0, row: 0 },
      { id: 'a2', name: 'App2', path: 'C:\\a2.lnk', color: '#000', glyph: 'doc', isSystem: false, col: 0, row: 0 },
    ];

    const res = enforceExclusiveGridOccupancy(folders, apps, { cols: 8, rows: 6 });
    const seen = new Set<string>();
    for (const f of res.folders) {
      const k = `${f.col},${f.row}`;
      expect(seen.has(k)).toBe(false);
      seen.add(k);
    }
    for (const a of res.desktopApps) {
      const k = `${a.col},${a.row}`;
      expect(seen.has(k)).toBe(false);
      seen.add(k);
    }
    expect(seen.size).toBe(4);
  });

  it('finds nearest free cell when preferred cell is occupied', () => {
    const folders: FolderCapsule[] = [{ id: 'f1', title: 'Dev', col: 0, row: 0, apps: [] }];
    const apps: AppEntry[] = [
      { id: 'a1', name: 'App1', path: 'p1', color: '#000', glyph: 'doc', isSystem: false, col: 1, row: 0 },
    ];
    const free = findNearestFreeCell(folders, apps, 0, 0, { cols: 6, rows: 4 });
    expect(free).toEqual({ col: 0, row: 1 });
    expect(findOccupantAt(folders, apps, free.col, free.row)).toBeNull();
  });

  it('reconciles scanned desktop items while keeping capsule assignments intact', () => {
    const folders: FolderCapsule[] = [
      {
        id: 'f1',
        title: 'Dev',
        col: 0,
        row: 0,
        apps: [
          { id: 'old_in_pod', name: 'VSCode', path: 'C:\\Users\\u\\Desktop\\VSCode.lnk', color: '#2563eb', glyph: 'code', isSystem: false },
        ],
      },
    ];
    const scanned: AppEntry[] = [
      { id: 's1', name: 'VSCode', path: 'C:\\Users\\u\\Desktop\\VSCode.lnk', color: '#2563eb', glyph: 'code', iconDataUrl: 'data:image/png;base64,abc', isSystem: false },
      { id: 's2', name: 'Notes', path: 'C:\\Users\\u\\Desktop\\Notes.txt', color: '#059669', glyph: 'doc', isSystem: false },
    ];

    const res = reconcileScannedDesktopItems(folders, [], scanned, { cols: 8, rows: 6 });
    expect(res.folders[0].apps).toHaveLength(1);
    expect(res.folders[0].apps[0].iconDataUrl).toBe('data:image/png;base64,abc');
    expect(res.desktopApps).toHaveLength(1);
    expect(res.desktopApps[0].name).toBe('Notes');
    expect(`${res.desktopApps[0].col},${res.desktopApps[0].row}`).not.toBe('0,0');
  });

  it('preserves vaulted and non-desktop files inside capsules across restarts/scans', () => {
    const folders: FolderCapsule[] = [
      {
        id: 'f1',
        title: 'AI',
        col: 2,
        row: 0,
        apps: [
          {
            id: 'v1',
            name: 'Codex',
            path: 'C:\\Users\\u\\AppData\\Roaming\\com.deskcapsule.desktop\\vault\\Codex.lnk',
            color: '#2563eb',
            glyph: 'bolt',
            isSystem: false,
            vaulted: true,
            originalDesktopPath: 'D:\\Desktop\\Codex.lnk',
            slot: 0,
          },
          {
            id: 'd1',
            name: 'spec.pdf',
            path: 'D:\\Documents\\spec.pdf',
            color: '#059669',
            glyph: 'doc',
            isSystem: false,
            vaulted: false,
            slot: 1,
          },
        ],
      },
    ];
    const scanned: AppEntry[] = [
      { id: 's1', name: 'Other', path: 'D:\\Desktop\\Other.lnk', color: '#000', glyph: 'doc', isSystem: false },
    ];

    const res = reconcileScannedDesktopItems(folders, [], scanned, { cols: 8, rows: 6 });
    expect(res.folders[0].apps.map((a) => a.id)).toEqual(['v1', 'd1']);
  });

  it('avoids extraOccupiedCells when enforcing exclusive capsule placement', () => {
    const folders: FolderCapsule[] = [{ id: 'f1', title: 'AI', col: 1, row: 1, apps: [] }];
    const res = enforceExclusiveGridOccupancy(folders, [], { cols: 8, rows: 6 }, [[1, 1]]);
    expect(`${res.folders[0].col},${res.folders[0].row}`).not.toBe('1,1');
  });

  it('prunes deleted or uninstalled capsule apps by id or case-insensitive path without shifting surviving slots', () => {
    const folders: FolderCapsule[] = [
      {
        id: 'f1',
        title: 'IDEA&Tool',
        col: 1,
        row: 3,
        apps: [
          {
            id: 'a1',
            name: 'VS Code',
            path: 'C:\\vault\\VSCode.lnk',
            color: '#2563eb',
            glyph: 'code',
            isSystem: false,
            vaulted: true,
            slot: 0,
          },
          {
            id: 'a2',
            name: 'HBuilder X',
            path: 'C:\\vault\\HBuilder X.lnk',
            color: '#2563eb',
            glyph: 'bolt',
            isSystem: false,
            vaulted: true,
            slot: 1,
          },
          {
            id: 'a3',
            name: 'PyCharm',
            path: 'C:\\vault\\PyCharm.lnk',
            color: '#2563eb',
            glyph: 'bolt',
            isSystem: false,
            vaulted: true,
            slot: 2,
          },
        ],
      },
    ];
    const res = pruneRemovedItemsFromState(folders, [], ['a2'], ['c:\\vault\\hbuilder x.lnk']);
    expect(res.changed).toBe(true);
    expect(res.folders[0].apps.map((a) => ({ id: a.id, slot: a.slot }))).toEqual([
      { id: 'a1', slot: 0 },
      { id: 'a3', slot: 2 },
    ]);

    const stale = pruneRemovedItemsFromState(folders, [], ['a2', 'other'],
      ['C:\\vault\\before-rename.lnk', folders[0].apps[1].path]);
    expect(stale.changed).toBe(false);
    expect(stale.folders).toBe(folders);
    const noop = pruneRemovedItemsFromState(res.folders, [], ['nonexistent'], []);
    expect(noop.changed).toBe(false);
    expect(noop.folders).toBe(res.folders);
  });

  it('normalizes duplicate or missing capsule slots without moving valid slots and finds earliest free slot', () => {
    const apps: AppEntry[] = [
      { id: 'a', name: 'A', path: 'p1', color: '#000', glyph: 'doc', isSystem: false, slot: 2 },
      { id: 'b', name: 'B', path: 'p2', color: '#000', glyph: 'doc', isSystem: false, slot: 2 },
      { id: 'c', name: 'C', path: 'p3', color: '#000', glyph: 'doc', isSystem: false, slot: 0 },
      { id: 'd', name: 'D', path: 'p4', color: '#000', glyph: 'doc', isSystem: false },
    ];
    const normalized = normalizeFolderSlots(apps);
    expect(normalized.map((x) => ({ id: x.id, slot: x.slot }))).toEqual([
      { id: 'a', slot: 2 },
      { id: 'b', slot: 1 },
      { id: 'c', slot: 0 },
      { id: 'd', slot: 3 },
    ]);
    expect(findFirstFreeFolderSlot(normalized)).toBe(4);
    expect(findFirstFreeFolderSlot(normalized.filter((x) => x.id !== 'b'))).toBe(1);
  });

  it('preserves same-volume .DeskCapsuleVault folders/documents during desktop reconciliation', () => {
    const folders: FolderCapsule[] = [
      {
        id: 'f_file',
        title: 'File',
        col: 0,
        row: 2,
        apps: [
          {
            id: 'item_operating',
            name: 'operating',
            path: 'D:\\example-user\\.DeskCapsuleVault\\operating',
            color: '#4f46e5',
            glyph: 'folder',
            isSystem: false,
            vaulted: true,
            originalDesktopPath: 'D:\\example-user\\Desktop\\operating',
            slot: 0,
          },
          {
            id: 'item_doc',
            name: 'report.docx',
            path: 'D:\\example-user\\.DeskCapsuleVault\\report.docx',
            color: '#059669',
            glyph: 'doc',
            isSystem: false,
            vaulted: false,
            slot: 1,
          },
        ],
      },
    ];
    const scanned: AppEntry[] = [
      {
        id: 'item_chrome',
        name: 'Chrome',
        path: 'D:\\example-user\\Desktop\\Chrome.lnk',
        color: '#2563eb',
        glyph: 'bolt',
        isSystem: false,
      },
    ];
    const res = reconcileScannedDesktopItems(folders, [], scanned, { cols: 12, rows: 7 });
    expect(res.folders[0].apps.map((a) => a.name)).toEqual(['operating', 'report.docx']);
  });

  it('never pushes new or relocated capsules off-screen when the 3x3 desktop grid is saturated', () => {
    const bounds = { cols: 3, rows: 3 };
    const allNineNative: [number, number][] = [];
    for (let c = 0; c < 3; c++) {
      for (let r = 0; r < 3; r++) {
        allNineNative.push([c, r]);
      }
    }

    // Explicit visible probe reports null when saturated
    expect(findNearestFreeVisibleCell([], [], 0, 0, bounds, undefined, allNineNative)).toBeNull();

    // Fallback placement MUST stay strictly inside visible bounds (col < 3, row < 3)
    const placed = findNearestFreeCell([], [], 1, 1, bounds, undefined, allNineNative);
    expect(placed.col).toBeGreaterThanOrEqual(0);
    expect(placed.col).toBeLessThan(3);
    expect(placed.row).toBeGreaterThanOrEqual(0);
    expect(placed.row).toBeLessThan(3);

    // Enforcement on saturated desktop keeps every capsule inside visible viewport
    const saturatedFolders: FolderCapsule[] = [
      { id: 'f1', title: 'A', col: 0, row: 0, apps: [] },
      { id: 'f2', title: 'B', col: 5, row: 5, apps: [] },
    ];
    const enforced = enforceExclusiveGridOccupancy(saturatedFolders, [], bounds, allNineNative);
    for (const f of enforced.folders) {
      expect(f.col).toBeGreaterThanOrEqual(0);
      expect(f.col).toBeLessThan(3);
      expect(f.row).toBeGreaterThanOrEqual(0);
      expect(f.row).toBeLessThan(3);
    }
    // Capsules still do not overlap each other
    expect(`${enforced.folders[0].col},${enforced.folders[0].row}`).not.toBe(
      `${enforced.folders[1].col},${enforced.folders[1].row}`
    );
  });
});

describe('Fault-Tolerant Serial Config Save Queue (P1 #7)', () => {
  it('still delivers queued request B even when in-flight request A fails permanently', async () => {
    const received: number[] = [];
    let releaseFirst!: () => void;
    const firstBlocked = new Promise<void>((r) => {
      releaseFirst = r;
    });

    const queue = createSerialSaveQueue<number>(
      async (val) => {
        received.push(val);
        if (val === 1) {
          await firstBlocked;
          throw new Error('simulated disk lock failure');
        }
      },
      [] // zero retries to test permanent batch A rejection cleanly
    );

    const pA = queue.enqueue(1);
    const pB = queue.enqueue(2);
    releaseFirst();

    await expect(pA).rejects.toThrow('simulated disk lock failure');
    await expect(pB).resolves.toBeUndefined();
    expect(received).toEqual([1, 2]);
    expect(queue.isIdle()).toBe(true);
  });

  it('automatically recovers from transient save failures via bounded retry', async () => {
    let attempts = 0;
    const queue = createSerialSaveQueue<string>(
      async () => {
        attempts++;
        if (attempts < 2) {
          throw new Error('transient AV lock');
        }
      },
      [1, 1]
    );

    await expect(queue.enqueue('layout-v2')).resolves.toBeUndefined();
    expect(attempts).toBe(2);
  });

  it('keeps a failed flush visible until a newer snapshot is saved', async () => {
    const queue = createSerialSaveQueue<string>(async (value) => {
      if (value === 'bad') throw new Error('disk full');
    }, []);
    const write = queue.enqueue('bad');
    await Promise.all([
      expect(write).rejects.toThrow('disk full'),
      expect(queue.flush()).rejects.toThrow('disk full'),
    ]);
    await expect(queue.flush()).rejects.toThrow('disk full');
    await queue.enqueue('new');
    await expect(queue.flush()).resolves.toBeUndefined();
  });

  it('automatically retries the last unsaved snapshot on flush() once transient failure clears and serializes runExclusive()', async () => {
    let diskLocked = true;
    const events: string[] = [];
    const queue = createSerialSaveQueue<string>(async (val) => {
      events.push(`write:${val}`);
      if (diskLocked) throw new Error('disk busy');
    }, []);

    await expect(queue.enqueue('snap1')).rejects.toThrow('disk busy');
    // Disk unlocks -> flush() must retry 'snap1' instead of rejecting forever
    diskLocked = false;
    await expect(queue.flush()).resolves.toBeUndefined();
    expect(events).toEqual(['write:snap1', 'write:snap1']);

    // runExclusive() holds concurrent enqueue() until backend mutation finishes
    let releaseBackend!: () => void;
    const backendGate = new Promise<void>((r) => {
      releaseBackend = r;
    });
    const excl = queue.runExclusive(async () => {
      events.push('exclusive:start');
      await backendGate;
      events.push('exclusive:end');
      return 'renamed';
    });
    await Promise.resolve();
    await Promise.resolve();
    const concurrentSave = queue.enqueue('snap2');
    await Promise.resolve();
    expect(events).toEqual(['write:snap1', 'write:snap1', 'exclusive:start']);
    releaseBackend();
    await expect(excl).resolves.toBe('renamed');
    await expect(concurrentSave).resolves.toBeUndefined();
    expect(events).toEqual([
      'write:snap1',
      'write:snap1',
      'exclusive:start',
      'exclusive:end',
      'write:snap2',
    ]);
  });

  it('closes microtask gap in runExclusive() and rebases stale snapshots via rebasePending()', async () => {
    const events: string[] = [];
    let releaseFirst!: () => void;
    const firstGate = new Promise<void>((r) => {
      releaseFirst = r;
    });
    let releaseBackend!: () => void;
    const backendGate = new Promise<void>((r) => {
      releaseBackend = r;
    });

    const queue = createSerialSaveQueue<string>(async (val) => {
      events.push(`write:${val}`);
      if (val === 'first') await firstGate;
    }, []);

    const firstWrite = queue.enqueue('first');
    const excl = queue.runExclusive(async () => {
      events.push('exclusive:start');
      await backendGate;
      // Backend committed rename; rebase any concurrent stale UI edit before releasing barrier
      queue.rebasePending('merged-after-rename');
      events.push('exclusive:end');
    });

    // Inject a microtask enqueue right as the first write settles
    releaseFirst();
    const microtaskWrite = queue.enqueue('microtask-sneak');
    await firstWrite;
    await microtaskWrite;

    // Wait until exclusive body is running, then simulate a concurrent stale UI edit
    await Promise.resolve();
    await Promise.resolve();
    const staleUiEdit = queue.enqueue('stale-before-rename');
    releaseBackend();
    await excl;
    await staleUiEdit;

    // 'microtask-sneak' drained BEFORE exclusive:start, and 'stale-before-rename' was rebased!
    expect(events).toEqual([
      'write:first',
      'write:microtask-sneak',
      'exclusive:start',
      'exclusive:end',
      'write:merged-after-rename',
    ]);
  });

  it('guards getGridBounds and pixelToClampedCell against zero or negative cell dimensions', () => {
    const badMetrics = { ...DEFAULT_GRID_METRICS, cellW: 0, cellH: -10 };
    const bounds = getGridBounds(1920, 1080, badMetrics);
    expect(Number.isFinite(bounds.cols) && bounds.cols >= 3).toBe(true);
    expect(Number.isFinite(bounds.rows) && bounds.rows >= 3).toBe(true);
    const cell = pixelToClampedCell(250, 300, bounds, badMetrics);
    expect(Number.isFinite(cell.col) && cell.col >= 0 && cell.col < bounds.cols).toBe(true);
    expect(Number.isFinite(cell.row) && cell.row >= 0 && cell.row < bounds.rows).toBe(true);
  });

  it('preserves vaulted metadata when reconciling matched desktop entries', () => {
    const folders: FolderCapsule[] = [
      {
        id: 'f_proj',
        title: 'Projects',
        col: 0,
        row: 0,
        apps: [
          {
            id: 'dir1',
            name: 'course-desgin',
            path: 'D:\\Desktop\\course-desgin',
            color: '#4f46e5',
            glyph: 'folder',
            isSystem: false,
            vaulted: true,
            originalDesktopPath: 'D:\\Desktop\\course-desgin',
            slot: 0,
          },
        ],
      },
    ];
    const scanned: AppEntry[] = [
      {
        id: 'fresh_dir1',
        name: 'course-desgin',
        path: 'D:\\Desktop\\course-desgin',
        color: '#4f46e5',
        glyph: 'folder',
        isSystem: false,
        vaulted: false,
      },
    ];
    const res = reconcileScannedDesktopItems(folders, [], scanned, { cols: 8, rows: 6 });
    expect(res.folders[0].apps[0].vaulted).toBe(true);
    expect(res.folders[0].apps[0].originalDesktopPath).toBe('D:\\Desktop\\course-desgin');
  });

  it('flush() waits for all in-flight and queued saves to finish', async () => {
    const order: string[] = [];
    let releaseFirst!: () => void;
    const firstGate = new Promise<void>((r) => {
      releaseFirst = r;
    });

    const queue = createSerialSaveQueue<string>(async (val) => {
      if (val === 'first') await firstGate;
      order.push(val);
    }, []);

    const p1 = queue.enqueue('first');
    const p2 = queue.enqueue('second');
    let flushed = false;
    const flushPromise = queue.flush().then(() => {
      flushed = true;
    });

    await Promise.resolve();
    expect(flushed).toBe(false);
    releaseFirst();
    await Promise.all([p1, p2, flushPromise]);
    expect(flushed).toBe(true);
    expect(order).toEqual(['first', 'second']);
    expect(queue.isIdle()).toBe(true);
  });
});

describe('Edge-Aware Quadrant Anchor', () => {
  const bounds = { safeLeft: 14, safeRight: 1266, safeTop: 14, safeBottom: 706 };

  it('anchors top-left when pod is at top-left corner', () => {
    const dest = computeInPlaceExpansionTarget({ x: 42, y: 24, w: 60, h: 60 }, bounds, 38);
    expect(dest.corner).toBe('tl');
    expect(dest.x).toBe(42);
    expect(dest.y).toBe(24);
    expect(dest.r).toBe(38);
  });

  it('anchors bottom-right when pod is near bottom-right corner', () => {
    const dest = computeInPlaceExpansionTarget({ x: 1180, y: 630, w: 60, h: 60 }, bounds, 38);
    expect(dest.corner).toBe('br');
    expect(dest.x + dest.w).toBe(1180 + 60);
    expect(dest.y + dest.h).toBe(630 + 60);
  });

  it('unconditionally clamps expanded panel into safe bounds even for negative or out-of-range pod origins', () => {
    const negOrigin = computeInPlaceExpansionTarget({ x: -50, y: -40, w: 60, h: 60 }, bounds, 38);
    expect(negOrigin.x).toBeGreaterThanOrEqual(bounds.safeLeft);
    expect(negOrigin.y).toBeGreaterThanOrEqual(bounds.safeTop);
    expect(negOrigin.x + negOrigin.w).toBeLessThanOrEqual(bounds.safeRight);
    expect(negOrigin.y + negOrigin.h).toBeLessThanOrEqual(bounds.safeBottom);

    const overflowOrigin = computeInPlaceExpansionTarget({ x: 1400, y: 900, w: 60, h: 60 }, bounds, 38);
    expect(overflowOrigin.x).toBeGreaterThanOrEqual(bounds.safeLeft);
    expect(overflowOrigin.y).toBeGreaterThanOrEqual(bounds.safeTop);
    expect(overflowOrigin.x + overflowOrigin.w).toBeLessThanOrEqual(bounds.safeRight);
    expect(overflowOrigin.y + overflowOrigin.h).toBeLessThanOrEqual(bounds.safeBottom);
  });
});

describe('Locked Spring Integrator (stiffness=520, damping=29)', () => {
  it('converges smoothly to target without diverging', () => {
    const curr: MorphRect = { x: 42, y: 24, w: 60, h: 60, r: 24, alpha: 0 };
    const vel: MorphVelocity = { ...ZERO_VEL };
    const target: MorphRect = { x: 42, y: 24, w: 428, h: 312, r: 38, alpha: 1 };

    let settled = false;
    for (let i = 0; i < 180; i++) {
      settled = stepSpringMorph(curr, vel, target, 520, 29, 1 / 60);
      if (settled) break;
    }

    expect(settled).toBe(true);
    expect(Math.abs(curr.w - 428)).toBeLessThan(1);
    expect(Math.abs(curr.h - 312)).toBeLessThan(1);
    expect(Math.abs(curr.r - 38)).toBeLessThan(0.6);
    expect(Math.abs(curr.alpha - 1)).toBeLessThan(0.02);
  });

  it('settles briskly without undershoot or long tail when closing', () => {
    const curr: MorphRect = { x: 42, y: 24, w: 428, h: 312, r: 38, alpha: 1 };
    const vel: MorphVelocity = { ...ZERO_VEL };
    const target: MorphRect = { x: 42, y: 24, w: 56, h: 56, r: 22, alpha: 0 };

    let settledStep = -1;
    for (let i = 0; i < 60; i++) {
      const rest = stepSpringMorph(curr, vel, target, 520, 29, 1 / 60, { isClosing: true });
      expect(curr.w).toBeGreaterThanOrEqual(56);
      expect(curr.h).toBeGreaterThanOrEqual(56);
      expect(curr.alpha).toBeGreaterThanOrEqual(0);
      if (rest) {
        settledStep = i;
        break;
      }
    }

    expect(settledStep).toBeGreaterThan(0);
    expect(settledStep).toBeLessThan(35);
  });

  it('remains unconditionally stable without rebound even at high timeScale/dt (360/39 @ 1.8x)', () => {
    const curr: MorphRect = { x: 42, y: 24, w: 56, h: 56, r: 22, alpha: 0 };
    const vel: MorphVelocity = { ...ZERO_VEL };
    const target: MorphRect = { x: 42, y: 24, w: 428, h: 312, r: 26, alpha: 1 };

    let maxW = 0;
    let settled = false;
    for (let i = 0; i < 60; i++) {
      // Simulate heavy frame delta 32ms * 1.8x timeScale = 57.6ms
      settled = stepSpringMorph(curr, vel, target, 360, 39, 0.032 * 1.8);
      maxW = Math.max(maxW, curr.w);
      if (settled) break;
    }

    expect(settled).toBe(true);
    // Critically/over-damped analytical spring must not rebound wildly past 428px
    expect(maxW).toBeLessThanOrEqual(429);
    expect(Math.abs(curr.w - 428)).toBeLessThan(1);
  });

  it('positions 2x2 and 3x3 mini-icon slots cleanly inside the 56px capsule pod', () => {
    for (let i = 0; i < 4; i++) {
      const slot = getMiniSlotRect(i, '2x2', true);
      expect(slot.size).toBeGreaterThanOrEqual(18);
      expect(slot.x).toBeGreaterThanOrEqual(4);
      expect(slot.y).toBeGreaterThanOrEqual(4);
      expect(slot.x + slot.size).toBeLessThanOrEqual(52);
      expect(slot.y + slot.size).toBeLessThanOrEqual(52);
    }
    for (let i = 0; i < 9; i++) {
      const slot = getMiniSlotRect(i, '3x3', true);
      expect(slot.size).toBeGreaterThanOrEqual(11);
      expect(slot.x).toBeGreaterThanOrEqual(4);
      expect(slot.y).toBeGreaterThanOrEqual(4);
      expect(slot.x + slot.size).toBeLessThanOrEqual(52);
      expect(slot.y + slot.size).toBeLessThanOrEqual(52);
    }
  });
});
