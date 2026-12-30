import React from 'react';
import type { AppEntry } from '../types';
import { IconVisual } from './IconGlyph';

interface DesktopShortcutProps {
  app: AppEntry;
  left: number;
  top: number;
  isDragging: boolean;
  isSwapTarget: boolean;
  onPointerDown: (e: React.PointerEvent) => void;
  onActivate?: () => void;
  onContextMenu: (e: React.MouseEvent) => void;
}

export const DesktopShortcut: React.FC<DesktopShortcutProps> = ({
  app,
  left,
  top,
  isDragging,
  isSwapTarget,
  onPointerDown,
  onActivate,
  onContextMenu,
}) => (
  <div
    role="button"
    tabIndex={0}
    aria-label={app.name}
    className={`desktop-shortcut ${isDragging ? 'is-dragging' : ''} ${
      isSwapTarget ? 'is-swap-target' : ''
    }`}
    style={{ left, top }}
    onPointerDown={onPointerDown}
    onKeyDown={(e) => {
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        e.stopPropagation();
        onActivate?.();
      }
    }}
    onContextMenu={onContextMenu}
  >
    <div className="slot-visual-wrap">
      <div
        className={`shortcut-badge ${app.iconDataUrl ? 'has-real-icon' : ''}`}
        style={{ background: app.iconDataUrl ? 'transparent' : app.color }}
      >
        <IconVisual app={app} size={app.iconDataUrl ? 48 : 25} />
      </div>
    </div>
    <span className="item-label">{app.name}</span>
  </div>
);
