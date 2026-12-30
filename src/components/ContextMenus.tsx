import React, { useEffect, useLayoutEffect, useRef, useState } from 'react';
import type { AppEntry, FolderCapsule, ShellCommandItem } from '../types';
import { IconVisual } from './IconGlyph';

export interface CapsuleMenuState {
  folderId: string;
  x: number;
  y: number;
}

export interface DesktopMenuState {
  x: number;
  y: number;
  col: number;
  row: number;
}

export interface ItemMenuState {
  app: AppEntry;
  folderId: string | null;
  x: number;
  y: number;
  screenX: number;
  screenY: number;
}

const ContextBackdrop: React.FC<{ onClose: () => void }> = ({ onClose }) => {
  useEffect(() => {
    window.addEventListener('blur', onClose);
    return () => window.removeEventListener('blur', onClose);
  }, [onClose]);

  return (
    <div
      className="capsule-ctx-backdrop"
      onPointerDown={(e) => {
        e.preventDefault();
        e.stopPropagation();
      }}
      onClick={(e) => {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }}
      onContextMenu={(e) => {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }}
    />
  );
};

interface CapsuleContextMenuProps {
  menu: CapsuleMenuState;
  folder: FolderCapsule;
  isOpen: boolean;
  podGridMode: '2x2' | '3x3';
  onClose: () => void;
  onToggleOpen: (folderId: string) => void;
  onRename: (folderId: string) => void;
  onToggleGridMode: () => void;
  onNewCapsuleNear: (col: number, row: number) => void;
  onDissolve: (folder: FolderCapsule) => void;
}

function moveMenuFocus(container: HTMLElement | null, delta: 1 | -1) {
  if (!container) return;
  const items = Array.from(
    container.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')
  );
  if (items.length === 0) return;
  const active = document.activeElement as HTMLButtonElement | null;
  const idx = active ? items.indexOf(active) : -1;
  const nextIdx =
    idx === -1
      ? delta > 0
        ? 0
        : items.length - 1
      : (idx + delta + items.length) % items.length;
  items[nextIdx]?.focus();
}

function useClampedMenuPosition(
  ref: React.RefObject<HTMLDivElement>,
  x: number,
  y: number
) {
  const [pos, setPos] = useState({ left: x, top: y });
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const pad = 8;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const left = Math.max(pad, Math.min(x, vw - rect.width - pad));
    const top = Math.max(pad, Math.min(y, vh - rect.height - pad));
    setPos((prev) =>
      Math.abs(prev.left - left) < 0.5 && Math.abs(prev.top - top) < 0.5
        ? prev
        : { left, top }
    );
  }, [ref, x, y]);
  return pos;
}

export const CapsuleContextMenu: React.FC<CapsuleContextMenuProps> = ({
  menu,
  folder,
  isOpen,
  podGridMode,
  onClose,
  onToggleOpen,
  onRename,
  onToggleGridMode,
  onNewCapsuleNear,
  onDissolve,
}) => {
  const menuRef = useRef<HTMLDivElement>(null);
  const pos = useClampedMenuPosition(menuRef, menu.x, menu.y);

  useEffect(() => {
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === 'ArrowDown') {
        ev.preventDefault();
        moveMenuFocus(menuRef.current, 1);
      } else if (ev.key === 'ArrowUp') {
        ev.preventDefault();
        moveMenuFocus(menuRef.current, -1);
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, []);

  return (
    <>
      <ContextBackdrop onClose={onClose} />
      <div
        ref={menuRef}
        className="capsule-ctx-menu"
        role="menu"
        style={{ left: pos.left, top: pos.top }}
        onPointerDown={(e) => e.stopPropagation()}
        onClick={(e) => e.stopPropagation()}
      >
        <button
          type="button"
          role="menuitem"
          className="capsule-ctx-item"
          onClick={() => {
            onClose();
            onToggleOpen(folder.id);
          }}
        >
          {isOpen ? '收起收纳盒' : '展开收纳盒'}
        </button>
        <button
          type="button"
          role="menuitem"
          className="capsule-ctx-item"
          onClick={() => {
            onClose();
            onRename(folder.id);
          }}
        >
          重命名收纳盒
        </button>
        <button
          type="button"
          role="menuitem"
          className="capsule-ctx-item"
          onClick={() => {
            onClose();
            onToggleGridMode();
          }}
        >
          切换为 {podGridMode === '2x2' ? '3×3' : '2×2'} 缩略预览
        </button>
        <div className="capsule-ctx-sep" />
        <button
          type="button"
          role="menuitem"
          className="capsule-ctx-item"
          onClick={() => {
            onClose();
            onNewCapsuleNear(folder.col, folder.row);
          }}
        >
          + 新建收纳盒
        </button>
        <button
          type="button"
          role="menuitem"
          className="capsule-ctx-item is-danger"
          onClick={() => {
            onClose();
            onDissolve(folder);
          }}
        >
          解散收纳盒
        </button>
      </div>
    </>
  );
};

interface DesktopContextMenuProps {
  menu: DesktopMenuState;
  onClose: () => void;
  onNewCapsuleAt: (col: number, row: number) => void;
}

export const DesktopContextMenu: React.FC<DesktopContextMenuProps> = ({
  menu,
  onClose,
  onNewCapsuleAt,
}) => {
  const menuRef = useRef<HTMLDivElement>(null);
  const pos = useClampedMenuPosition(menuRef, menu.x, menu.y);

  useEffect(() => {
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
        ev.preventDefault();
        moveMenuFocus(menuRef.current, ev.key === 'ArrowDown' ? 1 : -1);
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, []);

  return (
    <>
      <ContextBackdrop onClose={onClose} />
      <div
        ref={menuRef}
        className="capsule-ctx-menu"
        role="menu"
        style={{ left: pos.left, top: pos.top }}
        onPointerDown={(e) => e.stopPropagation()}
        onClick={(e) => e.stopPropagation()}
      >
        <button
          type="button"
          role="menuitem"
          className="capsule-ctx-item"
          onClick={() => {
            onClose();
            onNewCapsuleAt(menu.col, menu.row);
          }}
        >
          + 新建收纳盒
        </button>
      </div>
    </>
  );
};

/* Windows 11 Fluent 2-tone crisp 18px vector icons matching native Explorer */
const FluentCutIcon = () => (
  <svg viewBox="0 0 20 20" width="18" height="18" fill="none" aria-hidden="true">
    <circle cx="6.25" cy="14.25" r="2.25" stroke="currentColor" strokeWidth="1.35" />
    <circle cx="13.75" cy="14.25" r="2.25" stroke="currentColor" strokeWidth="1.35" />
    <path d="M7.7 12.4L14.2 3.5" stroke="var(--win11-accent)" strokeWidth="1.4" strokeLinecap="round" />
    <path d="M12.3 12.4L5.8 3.5" stroke="currentColor" strokeWidth="1.35" strokeLinecap="round" />
  </svg>
);

const FluentCopyIcon = () => (
  <svg viewBox="0 0 20 20" width="18" height="18" fill="none" aria-hidden="true">
    <rect x="4" y="6.2" width="8.5" height="10.3" rx="1.6" stroke="currentColor" strokeWidth="1.3" />
    <path
      d="M7.5 6.2V4.8C7.5 3.92 8.22 3.2 9.1 3.2H14.4C15.28 3.2 16 3.92 16 4.8V12.2C16 13.08 15.28 13.8 14.4 13.8H12.5"
      stroke="var(--win11-accent)"
      strokeWidth="1.35"
      strokeLinecap="round"
    />
  </svg>
);

const FluentRenameIcon = () => (
  <svg viewBox="0 0 20 20" width="18" height="18" fill="none" aria-hidden="true">
    <path d="M11.6 3.4H14.8M11.6 16.6H14.8M13.2 3.4V16.6" stroke="var(--win11-accent)" strokeWidth="1.4" strokeLinecap="round" />
    <path
      d="M10.8 6H4.6C3.72 6 3 6.72 3 7.6V12.4C3 13.28 3.72 14 4.6 14H10.8"
      stroke="currentColor"
      strokeWidth="1.3"
      strokeLinecap="round"
    />
    <path
      d="M15.4 6H16.2C16.92 6 17.5 6.58 17.5 7.3V12.7C17.5 13.42 16.92 14 16.2 14H15.4"
      stroke="currentColor"
      strokeWidth="1.3"
      strokeLinecap="round"
    />
    <path d="M6.2 12.1L7.85 7.9L9.5 12.1M6.7 10.9H9" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" strokeLinejoin="round" />
  </svg>
);

const FluentShareIcon = () => (
  <svg viewBox="0 0 20 20" width="18" height="18" fill="none" aria-hidden="true">
    <path
      d="M14.5 11.4V14.4C14.5 15.28 13.78 16 12.9 16H5.1C4.22 16 3.5 15.28 3.5 14.4V6.6C3.5 5.72 4.22 5 5.1 5H8.2"
      stroke="currentColor"
      strokeWidth="1.3"
      strokeLinecap="round"
    />
    <path
      d="M12.8 3.5L16.5 7L12.8 10.5M16.2 7H11.5C9.4 7 8 8.3 8 10.6"
      stroke="var(--win11-accent)"
      strokeWidth="1.4"
      strokeLinecap="round"
      strokeLinejoin="round"
    />
  </svg>
);

const FluentDeleteIcon = () => (
  <svg viewBox="0 0 20 20" width="18" height="18" fill="none" aria-hidden="true">
    <path d="M4 5.5H16" stroke="currentColor" strokeWidth="1.35" strokeLinecap="round" />
    <path d="M7.6 5.5V4.2C7.6 3.54 8.14 3 8.8 3H11.2C11.86 3 12.4 3.54 12.4 4.2V5.5" stroke="currentColor" strokeWidth="1.3" />
    <path d="M5.4 5.5L6.2 15.4C6.27 16.3 7.02 17 7.92 17H12.08C12.98 17 13.73 16.3 13.8 15.4L14.6 5.5" stroke="currentColor" strokeWidth="1.3" strokeLinejoin="round" />
    <path d="M8.4 8.6V13.8M11.6 8.6V13.8" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" />
  </svg>
);

const FluentShieldIcon = () => (
  <svg viewBox="0 0 18 18" width="16" height="16" fill="none" aria-hidden="true">
    <rect x="2.2" y="2.8" width="12.6" height="10.4" rx="2" stroke="currentColor" strokeWidth="1.25" />
    <path d="M2.5 5.8H14.5" stroke="currentColor" strokeWidth="1.1" />
    <path
      d="M12.5 7.4L16 8.8V12.1C16 14.1 14.5 15.6 12.5 16.3C10.5 15.6 9 14.1 9 12.1V8.8L12.5 7.4Z"
      fill="#0067c0"
    />
    <path d="M12.5 8.1V15.5C14 14.9 15.2 13.7 15.2 12.1V9.3L12.5 8.1Z" fill="#4cc2ff" />
  </svg>
);

const FluentFolderIcon = () => (
  <svg viewBox="0 0 18 18" width="16" height="16" fill="none" aria-hidden="true">
    <path
      d="M2.2 4.6C2.2 3.83 2.83 3.2 3.6 3.2H7L8.6 4.9H14.4C15.17 4.9 15.8 5.53 15.8 6.3V13.4C15.8 14.17 15.17 14.8 14.4 14.8H3.6C2.83 14.8 2.2 14.17 2.2 13.4V4.6Z"
      stroke="currentColor"
      strokeWidth="1.25"
      strokeLinejoin="round"
    />
  </svg>
);

const FluentCopyPathIcon = () => (
  <svg viewBox="0 0 18 18" width="16" height="16" fill="none" aria-hidden="true">
    <rect x="2.2" y="3.8" width="13.6" height="10.4" rx="2" stroke="currentColor" strokeWidth="1.25" />
    <path d="M5.4 6.7V11.2M7.6 6.7L9.3 11.2M10.7 10.6H11.5M12.8 10.6H13.6" stroke="var(--win11-accent)" strokeWidth="1.3" strokeLinecap="round" />
  </svg>
);

const FluentPropertiesIcon = () => (
  <svg viewBox="0 0 18 18" width="16" height="16" fill="none" aria-hidden="true">
    <path
      d="M11.7 3.2C10.3 3.4 9.2 4.6 9.2 6.1C9.2 6.5 9.3 6.9 9.5 7.3L3.5 13.3C3 13.8 3 14.6 3.5 15.1C4 15.6 4.8 15.6 5.3 15.1L11.3 9.1C11.7 9.3 12.1 9.4 12.5 9.4C14.1 9.4 15.4 8.1 15.4 6.5C15.4 6.1 15.3 5.7 15.1 5.3L13.1 7.3L11.2 5.4L13.2 3.4C12.7 3.2 12.2 3.1 11.7 3.2Z"
      stroke="currentColor"
      strokeWidth="1.25"
      strokeLinejoin="round"
    />
  </svg>
);

const FluentMoreOptionsIcon = () => (
  <svg viewBox="0 0 18 18" width="16" height="16" fill="none" aria-hidden="true">
    <path
      d="M14.5 10.3V13.6C14.5 14.37 13.87 15 13.1 15H4.9C4.13 15 3.5 14.37 3.5 13.6V5.4C3.5 4.63 4.13 4 4.9 4H8.2"
      stroke="currentColor"
      strokeWidth="1.25"
      strokeLinecap="round"
    />
    <path
      d="M10.4 3.5H15V8.1M14.8 3.7L9.3 9.2"
      stroke="var(--win11-accent)"
      strokeWidth="1.35"
      strokeLinecap="round"
      strokeLinejoin="round"
    />
  </svg>
);

const FluentExtFallbackIcon = () => (
  <svg viewBox="0 0 18 18" width="16" height="16" fill="none" aria-hidden="true">
    <rect x="3" y="3" width="12" height="12" rx="3" stroke="currentColor" strokeWidth="1.25" opacity="0.72" />
    <circle cx="9" cy="9" r="2" fill="var(--win11-accent)" />
  </svg>
);

const FluentChevronRight = () => (
  <svg viewBox="0 0 12 12" width="12" height="12" fill="none" aria-hidden="true" className="win11-ctx-chevron">
    <path d="M4.5 2.5L8 6L4.5 9.5" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round" />
  </svg>
);

interface ItemContextMenuProps {
  menu: ItemMenuState;
  isTauri: boolean;
  viewport: { width: number; height: number };
  extensions: ShellCommandItem[];
  onClose: () => void;
  onCut: (app: AppEntry) => void;
  onCopy: (app: AppEntry) => void;
  onRenameItem: (app: AppEntry, folderId: string | null) => void;
  onShare: (app: AppEntry) => void;
  onOpen: (app: AppEntry, isRealItem: boolean) => void;
  onRunAsAdmin: (app: AppEntry) => void;
  onOpenLocation: (app: AppEntry) => void;
  onCopyPath: (app: AppEntry) => void;
  onShowProperties: (app: AppEntry) => void;
  onInvokeExtension: (app: AppEntry, clsid: string, subIndex?: number | null) => void;
  onOpenNativeShellMenu: (app: AppEntry, screenX: number, screenY: number) => void;
  onDeleteOrRemove: (app: AppEntry, folderId: string | null, isRealItem: boolean) => void;
}

export const ItemContextMenu: React.FC<ItemContextMenuProps> = ({
  menu,
  isTauri,
  viewport,
  extensions,
  onClose,
  onCut,
  onCopy,
  onRenameItem,
  onShare,
  onOpen,
  onRunAsAdmin,
  onOpenLocation,
  onCopyPath,
  onShowProperties,
  onInvokeExtension,
  onOpenNativeShellMenu,
  onDeleteOrRemove,
}) => {
  const { app, folderId, x, y, screenX, screenY } = menu;
  const lowerPath = (app.path || '').toLowerCase();
  const isRealItem = isTauri && Boolean(app.path) && !app.path.startsWith('demo://');
  const canRunAdmin =
    isRealItem &&
    !app.isSystem &&
    (lowerPath.endsWith('.lnk') ||
      lowerPath.endsWith('.exe') ||
      lowerPath.endsWith('.bat') ||
      lowerPath.endsWith('.cmd'));
  const canRename = !app.isSystem && (!isTauri || Boolean(app.vaulted));
  const canDelete = !app.isSystem && (Boolean(app.vaulted) || folderId !== null);
  const canClipboard = isRealItem && !app.isSystem;
  const canShare = isRealItem && !app.isSystem;

  const menuRef = useRef<HTMLDivElement>(null);
  const submenuRef = useRef<HTMLDivElement>(null);
  const closeSubTimerRef = useRef<number | null>(null);
  const [pos, setPos] = useState({ left: x, top: y });
  const [activeSub, setActiveSub] = useState<{
    cmd: ShellCommandItem;
    anchorTop: number;
    anchorRight: number;
    anchorLeft: number;
  } | null>(null);
  const [subPos, setSubPos] = useState<{ left: number; top: number } | null>(null);

  // Re-clamp menu inside viewport whenever extensions finish loading and change height
  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const pad = 8;
    const nextLeft = Math.max(pad, Math.min(x, viewport.width - rect.width - pad));
    const nextTop = Math.max(pad, Math.min(y, viewport.height - rect.height - pad));
    setPos((prev) =>
      Math.abs(prev.left - nextLeft) < 0.5 && Math.abs(prev.top - nextTop) < 0.5
        ? prev
        : { left: nextLeft, top: nextTop }
    );
  }, [x, y, viewport.width, viewport.height, extensions.length]);

  useLayoutEffect(() => {
    if (!activeSub) {
      setSubPos(null);
      return;
    }
    const el = submenuRef.current;
    const subW = el ? el.getBoundingClientRect().width : 236;
    const subH = el ? el.getBoundingClientRect().height : activeSub.cmd.subcommands.length * 32 + 12;
    const pad = 8;
    const fitsRight = activeSub.anchorRight + subW + pad <= viewport.width;
    const left = fitsRight
      ? activeSub.anchorRight - 2
      : Math.max(pad, activeSub.anchorLeft - subW + 2);
    const top = Math.max(pad, Math.min(activeSub.anchorTop - 4, viewport.height - subH - pad));
    setSubPos({ left, top });
  }, [activeSub, viewport.width, viewport.height]);

  useEffect(() => {
    return () => {
      if (closeSubTimerRef.current !== null) {
        window.clearTimeout(closeSubTimerRef.current);
      }
    };
  }, []);

  // Native Windows 11 keyboard shortcuts & ArrowUp/ArrowDown focus navigation
  useEffect(() => {
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.isComposing || ev.keyCode === 229) return;
      if (ev.key === 'ArrowDown') {
        ev.preventDefault();
        ev.stopPropagation();
        moveMenuFocus(submenuRef.current ?? menuRef.current, 1);
        return;
      }
      if (ev.key === 'ArrowUp') {
        ev.preventDefault();
        ev.stopPropagation();
        moveMenuFocus(submenuRef.current ?? menuRef.current, -1);
        return;
      }
      if (ev.key === 'Escape') {
        ev.preventDefault();
        ev.stopPropagation();
        onClose();
      } else if (ev.key === 'Enter' && ev.altKey && isRealItem && !app.isSystem) {
        ev.preventDefault();
        ev.stopPropagation();
        onClose();
        onShowProperties(app);
      } else if (ev.key === 'Enter' && !ev.ctrlKey && !ev.metaKey && !ev.altKey) {
        // Respect keyboard navigation: if a specific button/menuitem inside the menu is
        // focused via Tab, let native button activation fire instead of forcing "Open".
        const active = document.activeElement as HTMLElement | null;
        if (active && active.closest('.win11-ctx-menu, .win11-ctx-submenu') && active.tagName === 'BUTTON') {
          return;
        }
        ev.preventDefault();
        ev.stopPropagation();
        onClose();
        onOpen(app, isRealItem);
      } else if (ev.key === 'F2' && canRename) {
        ev.preventDefault();
        ev.stopPropagation();
        onClose();
        onRenameItem(app, folderId);
      } else if (ev.key === 'Delete' && canDelete) {
        ev.preventDefault();
        ev.stopPropagation();
        onClose();
        onDeleteOrRemove(app, folderId, isRealItem);
      } else if ((ev.ctrlKey || ev.metaKey) && ev.shiftKey && ev.key.toLowerCase() === 'c' && isRealItem) {
        ev.preventDefault();
        ev.stopPropagation();
        onClose();
        onCopyPath(app);
      } else if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && ev.key.toLowerCase() === 'c' && canClipboard) {
        ev.preventDefault();
        ev.stopPropagation();
        onClose();
        onCopy(app);
      } else if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && ev.key.toLowerCase() === 'x' && canClipboard) {
        ev.preventDefault();
        ev.stopPropagation();
        onClose();
        onCut(app);
      } else if (ev.shiftKey && ev.key === 'F10' && isRealItem) {
        ev.preventDefault();
        ev.stopPropagation();
        onClose();
        onOpenNativeShellMenu(app, screenX, screenY);
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [
    app,
    canClipboard,
    canDelete,
    canRename,
    folderId,
    isRealItem,
    onClose,
    onCopy,
    onCopyPath,
    onCut,
    onDeleteOrRemove,
    onOpen,
    onOpenNativeShellMenu,
    onRenameItem,
    onShowProperties,
    screenX,
    screenY,
  ]);

  const cancelSubClose = () => {
    if (closeSubTimerRef.current !== null) {
      window.clearTimeout(closeSubTimerRef.current);
      closeSubTimerRef.current = null;
    }
  };

  const scheduleSubClose = () => {
    cancelSubClose();
    closeSubTimerRef.current = window.setTimeout(() => {
      setActiveSub(null);
    }, 140);
  };

  const openSubmenuForRow = (cmd: ShellCommandItem, rowEl: HTMLElement) => {
    cancelSubClose();
    if (!cmd.hasSubcommands || cmd.subcommands.length === 0) {
      setActiveSub(null);
      return;
    }
    const rowRect = rowEl.getBoundingClientRect();
    const menuRect = menuRef.current?.getBoundingClientRect();
    setActiveSub({
      cmd,
      anchorTop: rowRect.top,
      anchorRight: menuRect ? menuRect.right : rowRect.right,
      anchorLeft: menuRect ? menuRect.left : rowRect.left,
    });
  };

  return (
    <>
      <ContextBackdrop onClose={onClose} />
      <div
        ref={menuRef}
        className="win11-ctx-menu"
        role="menu"
        style={{ left: pos.left, top: pos.top }}
        onPointerDown={(e) => e.stopPropagation()}
        onClick={(e) => e.stopPropagation()}
        onScroll={() => setActiveSub(null)}
        onContextMenu={(e) => {
          e.preventDefault();
          e.stopPropagation();
        }}
      >
        {/* Windows 11 顶部五键快捷栏：剪切 / 复制 / 重命名 / 共享 / 删除 */}
        <div className="win11-ctx-toolbar" onMouseEnter={() => setActiveSub(null)}>
          <button
            type="button"
            className="win11-tool-btn"
            disabled={!canClipboard}
            title="剪切 (Ctrl+X)"
            onClick={() => {
              onClose();
              onCut(app);
            }}
          >
            <FluentCutIcon />
            <span>剪切</span>
          </button>
          <button
            type="button"
            className="win11-tool-btn"
            disabled={!canClipboard}
            title="复制 (Ctrl+C)"
            onClick={() => {
              onClose();
              onCopy(app);
            }}
          >
            <FluentCopyIcon />
            <span>复制</span>
          </button>
          <button
            type="button"
            className="win11-tool-btn"
            disabled={!canRename}
            title="重命名 (F2)"
            onClick={() => {
              onClose();
              onRenameItem(app, folderId);
            }}
          >
            <FluentRenameIcon />
            <span>重命名</span>
          </button>
          <button
            type="button"
            className="win11-tool-btn"
            disabled={!canShare}
            title="共享"
            onClick={() => {
              onClose();
              onShare(app);
            }}
          >
            <FluentShareIcon />
            <span>共享</span>
          </button>
          <button
            type="button"
            className="win11-tool-btn is-danger"
            disabled={!canDelete}
            title={app.vaulted ? '删除到回收站 (Delete)' : '从收纳盒移除 (Delete)'}
            onClick={() => {
              onClose();
              onDeleteOrRemove(app, folderId, isRealItem);
            }}
          >
            <FluentDeleteIcon />
            <span>删除</span>
          </button>
        </div>

        <div className="win11-ctx-divider" />

        {/* 核心文件动作区 */}
        <div className="win11-ctx-section" onMouseEnter={() => setActiveSub(null)}>
          <button
            type="button"
            role="menuitem"
            className="win11-ctx-row"
            onClick={() => {
              onClose();
              onOpen(app, isRealItem);
            }}
          >
            <span className="win11-ctx-icon">
              {app.iconDataUrl ? (
                <IconVisual app={app} size={16} fill />
              ) : (
                <span className="win11-ctx-app-badge" style={{ background: app.color }}>
                  <IconVisual app={app} size={11} />
                </span>
              )}
            </span>
            <span className="win11-ctx-label">打开</span>
            <span className="win11-ctx-shortcut">Enter</span>
          </button>

          {canRunAdmin && (
            <button
              type="button"
              role="menuitem"
              className="win11-ctx-row"
              onClick={() => {
                onClose();
                onRunAsAdmin(app);
              }}
            >
              <span className="win11-ctx-icon">
                <FluentShieldIcon />
              </span>
              <span className="win11-ctx-label">以管理员身份运行</span>
            </button>
          )}

          {isRealItem && !app.isSystem && (
            <button
              type="button"
              role="menuitem"
              className="win11-ctx-row"
              onClick={() => {
                onClose();
                onOpenLocation(app);
              }}
            >
              <span className="win11-ctx-icon">
                <FluentFolderIcon />
              </span>
              <span className="win11-ctx-label">打开文件所在的位置</span>
            </button>
          )}

          {isRealItem && (
            <button
              type="button"
              role="menuitem"
              className="win11-ctx-row"
              onClick={() => {
                onClose();
                onCopyPath(app);
              }}
            >
              <span className="win11-ctx-icon">
                <FluentCopyPathIcon />
              </span>
              <span className="win11-ctx-label">复制文件地址</span>
              <span className="win11-ctx-shortcut">Ctrl+Shift+C</span>
            </button>
          )}

          {isRealItem && !app.isSystem && (
            <button
              type="button"
              role="menuitem"
              className="win11-ctx-row"
              onClick={() => {
                onClose();
                onShowProperties(app);
              }}
            >
              <span className="win11-ctx-icon">
                <FluentPropertiesIcon />
              </span>
              <span className="win11-ctx-label">属性</span>
              <span className="win11-ctx-shortcut">Alt+Enter</span>
            </button>
          )}
        </div>

        {/* 动态加载本机已安装的 Windows 11 现代 IExplorerCommand 扩展（如 VS Code、WinRAR、QQ、记事本、强力卸载等） */}
        {extensions.length > 0 && (
          <>
            <div className="win11-ctx-divider" />
            <div className="win11-ctx-section">
              {extensions.map((cmd) => {
                const isSubOpen = activeSub?.cmd.clsid === cmd.clsid;
                return (
                  <button
                    key={cmd.clsid}
                    type="button"
                    role="menuitem"
                    disabled={cmd.disabled}
                    className={`win11-ctx-row ${isSubOpen ? 'is-sub-active' : ''}`}
                    onMouseEnter={(e) => openSubmenuForRow(cmd, e.currentTarget)}
                    onMouseLeave={() => {
                      if (cmd.hasSubcommands) scheduleSubClose();
                    }}
                    onClick={(e) => {
                      if (cmd.hasSubcommands && cmd.subcommands.length > 0) {
                        openSubmenuForRow(cmd, e.currentTarget);
                        return;
                      }
                      onClose();
                      onInvokeExtension(app, cmd.clsid, null);
                    }}
                  >
                    <span className="win11-ctx-icon">
                      {cmd.iconUrl ? (
                        <img
                          src={cmd.iconUrl}
                          alt=""
                          className="win11-ext-icon-img"
                          draggable={false}
                        />
                      ) : (
                        <FluentExtFallbackIcon />
                      )}
                    </span>
                    <span className="win11-ctx-label">{cmd.title}</span>
                    {cmd.hasSubcommands && cmd.subcommands.length > 0 && <FluentChevronRight />}
                  </button>
                );
              })}
            </div>
          </>
        )}

        {/* 底部“显示更多选项”（按需调用经典完整 IContextMenu） */}
        {isRealItem && (
          <>
            <div className="win11-ctx-divider" />
            <div className="win11-ctx-section" onMouseEnter={() => setActiveSub(null)}>
              <button
                type="button"
                role="menuitem"
                className="win11-ctx-row"
                title="打开经典系统完整右键菜单（Shift+F10）"
                onClick={() => {
                  onClose();
                  onOpenNativeShellMenu(app, screenX, screenY);
                }}
              >
                <span className="win11-ctx-icon">
                  <FluentMoreOptionsIcon />
                </span>
                <span className="win11-ctx-label">显示更多选项</span>
              </button>
            </div>
          </>
        )}
      </div>

      {/* Windows 11 级联子菜单（如 WinRAR > / 通过QQ发送到 >） */}
      {activeSub && activeSub.cmd.subcommands.length > 0 && (
        <div
          ref={submenuRef}
          className="win11-ctx-menu win11-ctx-submenu"
          role="menu"
          style={{
            left: subPos ? subPos.left : activeSub.anchorRight - 2,
            top: subPos ? subPos.top : activeSub.anchorTop - 4,
            visibility: subPos ? 'visible' : 'hidden',
          }}
          onPointerDown={(e) => e.stopPropagation()}
          onClick={(e) => e.stopPropagation()}
          onMouseEnter={cancelSubClose}
          onMouseLeave={scheduleSubClose}
        >
          <div className="win11-ctx-section">
            {activeSub.cmd.subcommands.map((sub) => (
              <button
                key={`${activeSub.cmd.clsid}_${sub.index}`}
                type="button"
                role="menuitem"
                disabled={sub.disabled}
                className="win11-ctx-row"
                onClick={() => {
                  const clsid = activeSub.cmd.clsid;
                  const idx = sub.index;
                  onClose();
                  onInvokeExtension(app, clsid, idx);
                }}
              >
                <span className="win11-ctx-icon">
                  {sub.iconUrl ? (
                    <img
                      src={sub.iconUrl}
                      alt=""
                      className="win11-ext-icon-img"
                      draggable={false}
                    />
                  ) : (
                    <FluentExtFallbackIcon />
                  )}
                </span>
                <span className="win11-ctx-label">{sub.title}</span>
              </button>
            ))}
          </div>
        </div>
      )}
    </>
  );
};
