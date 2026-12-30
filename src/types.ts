export type PodGridMode = '2x2' | '3x3';
export type AnimEngine = 'spring' | 'bezier';
export type AnchorCorner = 'tl' | 'tr' | 'bl' | 'br';

export interface AppEntry {
  id: string;
  name: string;
  path: string;
  color: string;
  glyph: string;
  iconDataUrl?: string | null;
  isSystem: boolean;
  vaulted?: boolean;
  originalDesktopPath?: string | null;
  col?: number | null;
  row?: number | null;
  slot?: number | null;
}

export interface FolderCapsule {
  id: string;
  title: string;
  col: number;
  row: number;
  apps: AppEntry[];
}

export interface PersistedConfig {
  activeGrid?: string;
  gridLayouts?: { grid: string; positions: [string, number, number][] }[];
  alpha: number;
  blur: number;
  radius: number;
  stiffness: number;
  damping: number;
  timeScale: number;
  podGridMode: PodGridMode;
  engine: AnimEngine;
  closeOnLaunch: boolean;
  showGhostAnchor: boolean;
  showGridLines: boolean;
  hideNativeIcons: boolean;
  autoSuspend: boolean;
  autostart: boolean;
  folders: FolderCapsule[];
  desktopApps: AppEntry[];
}

export interface WorkAreaRect {
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface DesktopGridMetrics {
  originX: number;
  originY: number;
  cellW: number;
  cellH: number;
  iconTop: number;
  podSize: number;
  shortcutSize: number;
  occupiedCells: [number, number][];
  autoArrange: boolean;
}

export interface WallpaperInfo {
  dataUrl: string | null;
  isDark: boolean;
  sourcePath: string | null;
  wallpaperStyle?: string;
  monitorLeft?: number;
  monitorTop?: number;
  monitorWidth?: number;
  monitorHeight?: number;
}

export interface HitRegionRect {
  x: number;
  y: number;
  width: number;
  height: number;
  radius: number;
}

export interface PrunedItemsPayload {
  removedIds: string[];
  removedPaths: string[];
}

export interface ShellSubCommandItem {
  index: number;
  title: string;
  iconUrl?: string | null;
  disabled: boolean;
}

export interface ShellCommandItem {
  clsid: string;
  title: string;
  iconUrl?: string | null;
  disabled: boolean;
  hasSubcommands: boolean;
  subcommands: ShellSubCommandItem[];
}

export interface RenameItemResult {
  oldPath: string;
  newPath: string;
  newName: string;
  newOriginalDesktopPath?: string | null;
  newIconDataUrl?: string | null;
}

export interface InitialPayload {
  config: PersistedConfig;
  scannedItems: AppEntry[];
  wallpaper: WallpaperInfo;
  workArea: WorkAreaRect;
  gridMetrics: DesktopGridMetrics;
  pendingNewCapsule?: boolean;
  pendingMoves?: boolean;
}

export interface MorphRect {
  x: number;
  y: number;
  w: number;
  h: number;
  r: number;
  alpha: number;
}

export interface MorphVelocity {
  x: number;
  y: number;
  w: number;
  h: number;
  r: number;
  alpha: number;
}

export interface AnchorTargetRect {
  x: number;
  y: number;
  w: number;
  h: number;
  r: number;
  corner: AnchorCorner;
  label: string;
  growRight: boolean;
  growDown: boolean;
}
