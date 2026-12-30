import React, { useEffect, useRef } from 'react';
import type { AppEntry, FolderCapsule } from '../types';
import { IconVisual } from './IconGlyph';

interface ExpandedCapsulePanelProps {
  panelScale: number;
  openFolderId: string | null;
  activeFolder: FolderCapsule | null;
  nativeDropTargetId: string | null;
  filteredApps: AppEntry[];
  totalPages: number;
  safePage: number;
  pageSize: number;
  colsPerPage: number;
  panelDragState: {
    id: string;
    px: number;
    py: number;
    insidePanel?: boolean;
    hoverPanelSlot?: number | null;
  } | null;
  morphPanelRef: React.RefObject<HTMLDivElement>;
  panelGlassRef: React.RefObject<HTMLDivElement>;
  panelInnerRef: React.RefObject<HTMLDivElement>;
  pagesViewportRef: React.RefObject<HTMLDivElement>;
  pagesTrackRef: React.RefObject<HTMLDivElement>;
  panelFooterRef: React.RefObject<HTMLDivElement>;
  hasGlassRefract: boolean;
  panelTone: 'dark' | 'light';
  slotTones: ('dark' | 'light')[];
  footerTone: 'dark' | 'light';
  onBackdropClick: (e: React.MouseEvent) => void;
  onPageChange: (nextPage: number) => void;
  onStartPanelItemDrag: (e: React.PointerEvent, app: AppEntry) => void;
  onItemContextMenu: (e: React.MouseEvent, app: AppEntry, folderId: string | null) => void;
  onItemClick: (e: React.MouseEvent, app: AppEntry) => void;
}

export const ExpandedCapsulePanel: React.FC<ExpandedCapsulePanelProps> = ({
  panelScale,
  openFolderId,
  activeFolder,
  nativeDropTargetId,
  filteredApps,
  totalPages,
  safePage,
  pageSize,
  colsPerPage,
  panelDragState,
  morphPanelRef,
  panelGlassRef,
  panelInnerRef,
  pagesViewportRef,
  pagesTrackRef,
  panelFooterRef,
  hasGlassRefract,
  panelTone,
  slotTones,
  footerTone,
  onBackdropClick,
  onPageChange,
  onStartPanelItemDrag,
  onItemContextMenu,
  onItemClick,
}) => {
  const draggingApp = panelDragState
    ? activeFolder?.apps.find((a) => a.id === panelDragState.id) ?? null
    : null;
  const lastWheelTurnRef = useRef(0);

  // Use a non-passive wheel listener with a 180ms cooldown so preventDefault never throws
  // passive-listener warnings in Chromium and trackpad flicks advance one page cleanly.
  useEffect(() => {
    const el = pagesViewportRef.current;
    if (!el || !activeFolder || totalPages <= 1) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const now = performance.now();
      if (now - lastWheelTurnRef.current < 180) return;
      const primary = Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.deltaY;
      if (primary > 12) {
        const next = Math.min(totalPages - 1, safePage + 1);
        if (next !== safePage) {
          lastWheelTurnRef.current = now;
          onPageChange(next);
        }
      } else if (primary < -12) {
        const next = Math.max(0, safePage - 1);
        if (next !== safePage) {
          lastWheelTurnRef.current = now;
          onPageChange(next);
        }
      }
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }, [activeFolder, onPageChange, pagesViewportRef, safePage, totalPages]);

  return (
    <>
      {/* 面板内图标拖出浮动镜像 */}
      {panelDragState && draggingApp && (
        <div
          className="panel-drag-ghost"
          style={{ left: panelDragState.px, top: panelDragState.py }}
        >
          <div
            className={`panel-drag-ghost-icon ${draggingApp.iconDataUrl ? 'has-real-icon' : ''}`}
            style={{
              background: draggingApp.iconDataUrl ? 'transparent' : draggingApp.color,
              width: Math.round(48 * panelScale),
              height: Math.round(48 * panelScale),
            }}
          >
            <IconVisual
              app={draggingApp}
              size={Math.round((draggingApp.iconDataUrl ? 44 : 22) * panelScale)}
            />
          </div>
          <span className="panel-drag-ghost-name">{draggingApp.name}</span>
        </div>
      )}

      {/* Z-index 33: 当前同体原地延伸展开的半透明胶囊实体 */}
      <div
        ref={morphPanelRef}
        className={`morph-folder-panel ${openFolderId ? 'is-mounted' : ''} ${
          openFolderId && nativeDropTargetId === openFolderId ? 'is-drop-target' : ''
        } ${hasGlassRefract ? 'has-glass-refract' : ''}`}
        data-panel-tone={panelTone}
        onPointerDown={(e) => e.stopPropagation()}
        onClick={onBackdropClick}
      >
        <div ref={panelGlassRef} className="glass-refract-layer" aria-hidden="true" />
        <div ref={panelInnerRef} className="panel-inner">
          <div
            ref={pagesViewportRef}
            className="pages-viewport"
            style={{ '--panel-cols': colsPerPage } as React.CSSProperties}
          >
            <div
              ref={pagesTrackRef}
              className="pages-track"
              style={{ transform: `translateX(-${safePage * 100}%)` }}
            >
              {filteredApps.length === 0 ? (
                <div className="folder-page">
                  <div className="empty-hint">
                    <span>将桌面图标、文档或文件夹拖入收纳盒</span>
                  </div>
                </div>
              ) : (
                Array.from({ length: totalPages }).map((_, pageIdx) => {
                  const slotMap = new Map<number, AppEntry>();
                  filteredApps.forEach((a, i) => {
                    const s = typeof a.slot === 'number' ? a.slot : i;
                    slotMap.set(s, a);
                  });

                  return (
                    <div key={pageIdx} className="folder-page">
                      {Array.from({ length: pageSize }).map((__, cellIdx) => {
                        const globalSlot = pageIdx * pageSize + cellIdx;
                        const app = slotMap.get(globalSlot);
                        const isSlotTarget =
                          Boolean(panelDragState?.insidePanel) &&
                          panelDragState?.hoverPanelSlot === globalSlot;

                        return (
                          <div
                            key={globalSlot}
                            className={`folder-slot-cell ${isSlotTarget ? 'is-slot-target' : ''}`}
                          >
                            {app && (
                              <div
                                role="button"
                                tabIndex={0}
                                title={app.name}
                                data-tile-tone={slotTones[cellIdx] ?? panelTone}
                                className={`app-tile ${
                                  panelDragState?.id === app.id ? 'is-dragging-out' : ''
                                }`}
                                onPointerDown={(e) => onStartPanelItemDrag(e, app)}
                                onContextMenu={(e) =>
                                  onItemContextMenu(e, app, activeFolder?.id ?? null)
                                }
                                onClick={(e) => onItemClick(e, app)}
                                onKeyDown={(e) => {
                                  if (e.key === 'Enter' || e.key === ' ') {
                                    e.preventDefault();
                                    e.stopPropagation();
                                    onItemClick(
                                      e as unknown as React.MouseEvent,
                                      app
                                    );
                                  }
                                }}
                              >
                                <div
                                  className={`app-tile-icon ${app.iconDataUrl ? 'has-real-icon' : ''}`}
                                  style={{ background: app.iconDataUrl ? 'transparent' : app.color,
                                    width: Math.round(48 * panelScale), height: Math.round(48 * panelScale) }}
                                >
                                  <IconVisual app={app} size={Math.round((app.iconDataUrl ? 46 : 24) * panelScale)} />
                                </div>
                                <span className="app-tile-name">{app.name}</span>
                              </div>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  );
                })
              )}
            </div>
          </div>

          {totalPages > 1 && (
            <div ref={panelFooterRef} className="panel-footer" data-footer-tone={footerTone}>
              <div className="dots-nav">
                {Array.from({ length: totalPages }).map((_, idx) => (
                  <button
                    key={idx}
                    type="button"
                    className={`page-dot ${idx === safePage ? 'is-active' : ''}`}
                    aria-label={`第 ${idx + 1} 页`}
                    onClick={() => onPageChange(idx)}
                  />
                ))}
              </div>
            </div>
          )}
        </div>
      </div>
    </>
  );
};
