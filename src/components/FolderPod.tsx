import React from 'react';
import { normalizeFolderSlots } from '../engine/gridEngine';
import type { FolderCapsule, PodGridMode } from '../types';
import { IconVisual } from './IconGlyph';

interface FolderPodProps {
  folder: FolderCapsule;
  stackCount: number;
  left: number;
  top: number;
  podGridMode: PodGridMode;
  miniLimit: number;
  miniGlyphSize: number;
  isDragging: boolean;
  isHiddenForMorph: boolean;
  isDropTarget: boolean;
  isSwapTarget: boolean;
  glassStyle?: React.CSSProperties;
  podTone?: 'dark' | 'light';
  onPointerDown: (e: React.PointerEvent) => void;
  onActivate?: () => void;
  onContextMenu: (e: React.MouseEvent) => void;
  onCycleStack: () => void;
}

export const FolderPod: React.FC<FolderPodProps> = ({
  folder,
  stackCount,
  left,
  top,
  podGridMode,
  miniLimit,
  miniGlyphSize,
  isDragging,
  isHiddenForMorph,
  isDropTarget,
  isSwapTarget,
  glassStyle,
  podTone,
  onPointerDown,
  onActivate,
  onContextMenu,
  onCycleStack,
}) => (
  <div
    role="button"
    tabIndex={0}
    aria-label={folder.title}
    className={`folder-pod ${isDragging ? 'is-dragging' : ''} ${
      isHiddenForMorph ? 'is-morph-hidden' : ''
    } ${isDropTarget ? 'is-drop-target' : ''} ${isSwapTarget ? 'is-swap-target' : ''}`}
    style={{ left, top }}
    onPointerDown={onPointerDown}
    onKeyDown={(e) => {
      if ((e.key === 'Enter' || e.key === ' ') && e.target === e.currentTarget) {
        e.preventDefault();
        e.stopPropagation();
        onActivate?.();
      }
    }}
    onContextMenu={onContextMenu}
  >
    <div className="slot-visual-wrap">
      <div
        className={`pod-box ${podGridMode === '3x3' ? 'grid-3x3' : ''} ${
          glassStyle ? 'has-glass-refract' : ''
        }`}
        data-pod-tone={podTone}
      >
        {glassStyle && (
          <div className="glass-refract-layer" style={glassStyle} aria-hidden="true" />
        )}
        <span aria-hidden="true" className="pod-probe" />
        {[...normalizeFolderSlots(folder.apps)]
          .sort((a, b) => (a.slot ?? 0) - (b.slot ?? 0))
          .slice(0, miniLimit)
          .map((app) => (
            <div
              key={app.id}
              className={`pod-mini-icon ${app.iconDataUrl ? 'has-real-icon' : ''}`}
              style={{ background: app.iconDataUrl ? 'transparent' : app.color }}
            >
              <IconVisual app={app} size={miniGlyphSize} fill={Boolean(app.iconDataUrl)} />
            </div>
          ))}
      </div>
    </div>
    <span className="item-label">{folder.title}</span>
    {stackCount > 1 && (
      <button
        type="button"
        className="pod-stack-badge"
        title="切换同一位置的收纳盒"
        onPointerDown={(e) => e.stopPropagation()}
        onClick={(e) => {
          e.stopPropagation();
          onCycleStack();
        }}
      >
        切换 {stackCount}
      </button>
    )}
  </div>
);
