import React, { useEffect, useRef, useState } from 'react';

const SWATCH_COLORS = [
  '#2563eb',
  '#0891b2',
  '#059669',
  '#7c3aed',
  '#db2777',
  '#ea580c',
  '#334155',
  '#4f46e5',
];

interface CreateModalProps {
  mode: 'folder' | 'app' | 'rename' | 'renameItem' | null;
  initialName?: string;
  onCancel: () => void;
  onConfirm: (name: string, color: string) => void;
}

export const CreateModal: React.FC<CreateModalProps> = ({
  mode,
  initialName,
  onCancel,
  onConfirm,
}) => {
  const [name, setName] = useState('');
  const [color, setColor] = useState(SWATCH_COLORS[0]);
  const modalRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const initialNameRef = useRef(initialName);
  initialNameRef.current = initialName;

  useEffect(() => {
    if (!mode) return;
    const initVal = mode === 'rename' || mode === 'renameItem' ? initialNameRef.current ?? '' : '';
    setName(initVal);
    const timer = window.setTimeout(() => {
      const el = inputRef.current;
      if (!el) return;
      el.focus();
      if (mode === 'rename') {
        el.select();
      } else if (mode === 'renameItem') {
        const dotIdx = initVal.lastIndexOf('.');
        if (dotIdx > 0) {
          el.setSelectionRange(0, dotIdx);
        } else {
          el.select();
        }
      }
    }, 40);
    return () => window.clearTimeout(timer);
  }, [mode]);

  if (!mode) return null;

  const submit = () => {
    const trimmed = name.trim();
    if (!trimmed) {
      inputRef.current?.focus();
      return;
    }
    onConfirm(trimmed, color);
  };

  return (
    <div
      className="modal-mask is-open"
      onPointerDown={(e) => e.stopPropagation()}
      onClick={(e) => {
        if (e.target === e.currentTarget) onCancel();
      }}
    >
      <div
        ref={modalRef}
        className="glass-modal"
        role="dialog"
        aria-modal="true"
        onKeyDown={(e) => {
          if (e.key !== 'Tab' || !modalRef.current) return;
          const focusables = Array.from(
            modalRef.current.querySelectorAll<HTMLElement>(
              'input:not([disabled]), button:not([disabled])'
            )
          );
          if (focusables.length === 0) return;
          const first = focusables[0];
          const last = focusables[focusables.length - 1];
          const active = document.activeElement as HTMLElement | null;
          if (e.shiftKey) {
            if (!active || active === first || !modalRef.current.contains(active)) {
              e.preventDefault();
              last.focus();
            }
          } else if (!active || active === last || !modalRef.current.contains(active)) {
            e.preventDefault();
            first.focus();
          }
        }}
      >
        <h3 style={{ fontSize: 16, fontWeight: 600 }}>
          {mode === 'folder'
            ? '新建 1×1 桌面半透明收纳盒'
            : mode === 'rename'
            ? '重命名收纳盒'
            : mode === 'renameItem'
            ? '重命名项目'
            : '向当前收纳盒添加图标'}
        </h3>
        <input
          ref={inputRef}
          type="text"
          className="modal-input"
          value={name}
          maxLength={mode === 'renameItem' ? 200 : 18}
          placeholder={
            mode === 'folder' || mode === 'rename'
              ? '输入文件夹名称（如：AI 工具集）'
              : mode === 'renameItem'
              ? '输入新的文件或快捷方式名称'
              : '输入图标名称（如：Notion / PyCharm）'
          }
          onChange={(e) => setName(e.target.value)}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing || e.keyCode === 229) return;
            if (e.key === 'Enter') {
              e.preventDefault();
              submit();
            }
            if (e.key === 'Escape') {
              e.preventDefault();
              e.stopPropagation();
              onCancel();
            }
          }}
        />
        {mode === 'app' && (
          <div>
            <div style={{ fontSize: 12, color: 'var(--text-secondary)', marginBottom: 7 }}>
              选择图标主题色
            </div>
            <div className="color-swatches">
              {SWATCH_COLORS.map((c) => (
                <button
                  key={c}
                  type="button"
                  className={`swatch-dot ${c === color ? 'is-picked' : ''}`}
                  style={{ background: c }}
                  onClick={() => setColor(c)}
                  aria-label={`颜色 ${c}`}
                />
              ))}
            </div>
          </div>
        )}
        <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8, marginTop: 4 }}>
          <button type="button" className="pill-action-btn" onClick={onCancel}>
            取消
          </button>
          <button type="button" className="pill-action-btn is-active" onClick={submit}>
            {mode === 'rename' || mode === 'renameItem' ? '确认修改' : '确认创建'}
          </button>
        </div>
      </div>
    </div>
  );
};
