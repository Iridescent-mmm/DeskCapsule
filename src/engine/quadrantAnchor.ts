import type { AnchorCorner, AnchorTargetRect } from '../types';

export interface SafeViewportBounds {
  safeLeft: number;
  safeRight: number;
  safeTop: number;
  safeBottom: number;
}

export function panelScaleForHeight(height: number): number {
  return Math.min(1.12, Math.max(0.9, 1 + (height - 928) / 3000));
}

export function getSafeViewportBounds(
  viewportWidth: number,
  viewportHeight: number,
  settingsDrawerOpen: boolean
): SafeViewportBounds {
  const safeLeft = 14;
  const safeRight =
    settingsDrawerOpen && viewportWidth > 540
      ? Math.max(safeLeft + 260, viewportWidth - 356)
      : viewportWidth - 14;
  const safeTop = 14;
  const safeBottom = viewportHeight - 14;

  return { safeLeft, safeRight, safeTop, safeBottom };
}

/**
 * Edge-aware quadrant anchor & safe-area clamp:
 * Locks the outer corner of the 60x60 pod and expands in-place without overflowing
 * the work area or taskbar boundary.
 */
export function computeInPlaceExpansionTarget(
  originRect: { x: number; y: number; w: number; h: number },
  bounds: SafeViewportBounds,
  targetRadius: number
): AnchorTargetRect {
  const { safeLeft, safeRight, safeTop, safeBottom } = bounds;

  const availW = Math.max(120, safeRight - safeLeft);
  const availH = Math.max(120, safeBottom - safeTop);
  // Use logical work height. Windows already scales CSS pixels for DPI.
  // Limit variation to preserve pointer targets on highly scaled laptops.
  const scale = panelScaleForHeight(safeBottom + safeTop);
  const w = Math.min(availW, Math.round(428 * scale), Math.max(296, availW - 16));
  const h = Math.min(availH, Math.round(312 * scale), Math.max(256, availH - 16));

  const spaceRight = safeRight - originRect.x;
  const spaceLeft = originRect.x + originRect.w - safeLeft;
  const spaceDown = safeBottom - originRect.y;
  const spaceUp = originRect.y + originRect.h - safeTop;

  let growRight = true;
  let x = originRect.x;
  if (spaceRight >= w) {
    growRight = true;
    x = originRect.x;
  } else if (spaceLeft >= w) {
    growRight = false;
    x = originRect.x + originRect.w - w;
  } else {
    growRight = spaceRight >= spaceLeft;
    x = growRight ? originRect.x : originRect.x + originRect.w - w;
  }
  x = Math.min(Math.max(safeLeft, x), Math.max(safeLeft, safeRight - w));

  let growDown = true;
  let y = originRect.y;
  if (spaceDown >= h) {
    growDown = true;
    y = originRect.y;
  } else if (spaceUp >= h) {
    growDown = false;
    y = originRect.y + originRect.h - h;
  } else {
    growDown = spaceDown >= spaceUp;
    y = growDown ? originRect.y : originRect.y + originRect.h - h;
  }
  y = Math.min(Math.max(safeTop, y), Math.max(safeTop, safeBottom - h));

  let corner: AnchorCorner = 'tl';
  let label = '左上锚点 ↘';
  if (growRight && growDown) {
    corner = 'tl';
    label = '左上锚点 ↘';
  } else if (!growRight && growDown) {
    corner = 'tr';
    label = '右上锚点 ↙';
  } else if (growRight && !growDown) {
    corner = 'bl';
    label = '左下锚点 ↗';
  } else {
    corner = 'br';
    label = '右下锚点 ↖';
  }

  return { x, y, w, h, r: targetRadius, corner, label, growRight, growDown };
}
