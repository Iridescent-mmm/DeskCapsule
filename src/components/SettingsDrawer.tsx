import React from 'react';
import type { PersistedConfig } from '../types';

interface SettingsDrawerProps {
  open: boolean;
  config: PersistedConfig;
  isDarkWallpaper: boolean;
  isTauri: boolean;
  isSuspended: boolean;
  coveredCount: number;
  interceptedClicks: number;
  glassStyle?: React.CSSProperties;
  onClose: () => void;
  onUpdate: (patch: Partial<PersistedConfig>) => void;
  onToggleNativeIcons: (hide: boolean) => void;
  onToggleAutoSuspend: (enabled: boolean) => void;
  onToggleAutostart: (enabled: boolean) => void;
  onNewCapsule: () => void;
  onArrangeCorners: () => void;
  onResetLayout: () => void;
  onRescanDesktop: () => void;
  onCopyCss: () => void;
}

export const SettingsDrawer: React.FC<SettingsDrawerProps> = ({
  open,
  config,
  isDarkWallpaper,
  isTauri,
  isSuspended,
  coveredCount,
  interceptedClicks,
  glassStyle,
  onClose,
  onUpdate,
  onToggleNativeIcons,
  onToggleAutoSuspend,
  onToggleAutostart,
  onNewCapsule,
  onArrangeCorners,
  onResetLayout,
  onRescanDesktop,
  onCopyCss,
}) => {
  const rgbStr = isDarkWallpaper ? '24, 32, 48' : '250, 253, 255';
  const animDesc =
    config.engine === 'spring'
      ? `spring(stiffness: ${config.stiffness}, damping: ${config.damping})`
      : `cubic-bezier(0.22, 1, 0.36, 1) ${Math.round(280 / config.timeScale)}ms`;

  const cssSnippet = `/* 1×1 单格独占 (60×60) + 并发收放 + 后方原位模糊 */
slot-cell: 104px × 108px (exclusive 1×1);
background: rgba(${rgbStr}, ${config.alpha.toFixed(2)});
backdrop-filter: blur(${config.blur}px) saturate(175%);
border-radius: ${config.radius}px;
transition: ${animDesc};`;

  return (
    <aside
      className={`inspector-drawer ${open ? '' : 'is-collapsed'} ${
        glassStyle ? 'has-glass-refract' : ''
      }`}
      aria-label="DeskCapsule 设置与交互检验面板"
      onPointerDown={(e) => e.stopPropagation()}
      onClick={(e) => e.stopPropagation()}
      onContextMenu={(e) => e.stopPropagation()}
    >
      {glassStyle && (
        <div className="glass-refract-layer" style={glassStyle} aria-hidden="true" />
      )}
      <div className="drawer-header">
        <div className="drawer-title-group">
          <span className="drawer-title">DeskCapsule 设置</span>
          <span className="drawer-sub">
            后方模糊 {coveredCount} 项 · 拦截 {interceptedClicks} 次
            {isSuspended ? ' · 已休眠' : ''}
          </span>
        </div>
        <button type="button" className="pill-action-btn" onClick={onClose}>
          隐藏
        </button>
      </div>

      <div className="drawer-body">
        <div className="ctrl-section">
          <span className="section-tag">1. 桌面操作与系统集成</span>
          <div className="drawer-actions">
            <button type="button" className="pill-action-btn is-active" onClick={onNewCapsule}>
              + 新建收纳盒
            </button>
            {!isTauri && (
              <button type="button" className="pill-action-btn" onClick={onArrangeCorners}>
                四角测试阵型
              </button>
            )}
          </div>
          {isTauri && (
            <button type="button" className="pill-action-btn" onClick={onRescanDesktop}>
              重新扫描桌面文件与系统图标
            </button>
          )}
          <label className="toggle-check-row">
            <span>隐藏 Windows 原生桌面图标</span>
            <input
              type="checkbox"
              checked={config.hideNativeIcons}
              onChange={(e) => onToggleNativeIcons(e.target.checked)}
            />
          </label>
          <label className="toggle-check-row">
            <span>全屏遮挡自动休眠降内存</span>
            <input
              type="checkbox"
              checked={config.autoSuspend}
              onChange={(e) => onToggleAutoSuspend(e.target.checked)}
            />
          </label>
          <label className="toggle-check-row">
            <span>开机自动启动 DeskCapsule</span>
            <input
              type="checkbox"
              checked={config.autostart}
              onChange={(e) => onToggleAutostart(e.target.checked)}
            />
          </label>
        </div>

        <div className="ctrl-section">
          <span className="section-tag">2. 单格独占与防误触选项</span>
          <label className="toggle-check-row">
            <span>点击图标启动后立即收起 (120ms防穿透)</span>
            <input
              type="checkbox"
              checked={config.closeOnLaunch}
              onChange={(e) => onUpdate({ closeOnLaunch: e.target.checked })}
            />
          </label>
          <label className="toggle-check-row">
            <span>常显 104×108 单格辅助网线</span>
            <input
              type="checkbox"
              checked={config.showGridLines}
              onChange={(e) => onUpdate({ showGridLines: e.target.checked })}
            />
          </label>
          <div className="seg-row">
            <button
              type="button"
              className={`seg-btn ${config.podGridMode === '2x2' ? 'is-active' : ''}`}
              onClick={() => onUpdate({ podGridMode: '2x2' })}
            >
              2×2 极简缩略
            </button>
            <button
              type="button"
              className={`seg-btn ${config.podGridMode === '3x3' ? 'is-active' : ''}`}
              onClick={() => onUpdate({ podGridMode: '3x3' })}
            >
              3×3 九宫缩略
            </button>
          </div>
        </div>

        <div className="ctrl-section">
          <span className="section-tag">3. 高通透亚克力视觉参数</span>
          <div className="slider-field">
            <div className="slider-top">
              <label htmlFor="rng-alpha">面板不透明度 (Alpha)</label>
              <span className="slider-val">{config.alpha.toFixed(2)}</span>
            </div>
            <input
              id="rng-alpha"
              type="range"
              className="inspector-range"
              min={0.1}
              max={0.88}
              step={0.02}
              value={config.alpha}
              onChange={(e) => onUpdate({ alpha: parseFloat(e.target.value) })}
            />
          </div>
          <div className="slider-field">
            <div className="slider-top">
              <label htmlFor="rng-blur">高斯背景模糊 (Blur)</label>
              <span className="slider-val">{config.blur}px</span>
            </div>
            <input
              id="rng-blur"
              type="range"
              className="inspector-range"
              min={4}
              max={64}
              step={2}
              value={config.blur}
              onChange={(e) => onUpdate({ blur: parseInt(e.target.value, 10) })}
            />
          </div>
          <div className="slider-field">
            <div className="slider-top">
              <label htmlFor="rng-radius">圆角半径 (Border Radius)</label>
              <span className="slider-val">{config.radius}px</span>
            </div>
            <input
              id="rng-radius"
              type="range"
              className="inspector-range"
              min={14}
              max={44}
              step={2}
              value={config.radius}
              onChange={(e) => onUpdate({ radius: parseInt(e.target.value, 10) })}
            />
          </div>
        </div>

        <div className="ctrl-section">
          <span className="section-tag">4. 二阶弹簧物理引擎</span>
          <div className="seg-row">
            <button
              type="button"
              className={`seg-btn ${config.engine === 'spring' ? 'is-active' : ''}`}
              onClick={() => onUpdate({ engine: 'spring' })}
            >
              弹簧物理 (可打断)
            </button>
            <button
              type="button"
              className={`seg-btn ${config.engine === 'bezier' ? 'is-active' : ''}`}
              onClick={() => onUpdate({ engine: 'bezier' })}
            >
              平滑贝塞尔
            </button>
          </div>
          {config.engine === 'spring' && (
            <>
              <div className="slider-field">
                <div className="slider-top">
                  <label htmlFor="rng-stiff">弹簧刚度 (Stiffness)</label>
                  <span className="slider-val">{config.stiffness}</span>
                </div>
                <input
                  id="rng-stiff"
                  type="range"
                  className="inspector-range"
                  min={120}
                  max={640}
                  step={10}
                  value={config.stiffness}
                  onChange={(e) => onUpdate({ stiffness: parseInt(e.target.value, 10) })}
                />
              </div>
              <div className="slider-field">
                <div className="slider-top">
                  <label htmlFor="rng-damp">弹簧阻尼 (Damping)</label>
                  <span className="slider-val">{config.damping}</span>
                </div>
                <input
                  id="rng-damp"
                  type="range"
                  className="inspector-range"
                  min={14}
                  max={48}
                  step={1}
                  value={config.damping}
                  onChange={(e) => onUpdate({ damping: parseInt(e.target.value, 10) })}
                />
              </div>
            </>
          )}
          <div className="slider-field">
            <div className="slider-top">
              <label htmlFor="rng-timescale">时间流速倍率</label>
              <span className="slider-val">{config.timeScale.toFixed(1)}x</span>
            </div>
            <input
              id="rng-timescale"
              type="range"
              className="inspector-range"
              min={0.2}
              max={2.0}
              step={0.1}
              value={config.timeScale}
              onChange={(e) => onUpdate({ timeScale: parseFloat(e.target.value) })}
            />
          </div>
        </div>

        <div className="ctrl-section">
          <span className="section-tag">5. 实测基准参数输出</span>
          <div className="code-preview-box">{cssSnippet}</div>
          <div className="drawer-actions">
            <button type="button" className="pill-action-btn" onClick={onCopyCss}>
              复制参数
            </button>
            <button type="button" className="pill-action-btn" onClick={onResetLayout}>
              恢复出厂默认
            </button>
          </div>
        </div>
      </div>
    </aside>
  );
};
