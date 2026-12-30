import React, { useCallback, useEffect, useRef, useState } from 'react';
import { createHitRegionWriter } from '../engine/hitRegionSync';
import {
  emergencyRestoreNativeDesktop,
  finishExit,
  isTauriEnvironment,
  openAppDataDir,
  subscribeTauriEvent,
  syncHitRegions,
} from '../services/tauriBridge';

interface RecoveryModalProps {
  title: string;
  description: string;
  /** Subscribe to `prepare-exit` only when <App /> is unmounted (e.g. ErrorBoundary). */
  listenExitEvent?: boolean;
}

export const RecoveryModal: React.FC<RecoveryModalProps> = ({
  title,
  description,
  listenExitEvent = false,
}) => {
  const [statusMsg, setStatusMsg] = useState<string | null>(null);
  const seqRef = useRef(0);
  const writerRef = useRef<ReturnType<typeof createHitRegionWriter> | null>(null);

  const assertFullHitRegion = useCallback(() => {
    seqRef.current += 1;
    writerRef.current?.update(`RECOVERY@${seqRef.current}@FULL`, [], true);
  }, []);

  // Keep RecoveryModal clickable at all times: emergency restore sets an empty 0x0 HRGN
  // on the backend, so re-assert FULL hit region immediately after restore or tray toggle.
  useEffect(() => {
    if (!isTauriEnvironment()) return;
    const writer = createHitRegionWriter(syncHitRegions);
    writerRef.current = writer;
    assertFullHitRegion();

    let disposed = false;
    let unsubNative: (() => void) | null = null;
    void subscribeTauriEvent<boolean>('native-icons-toggled', () => {
      if (!disposed) assertFullHitRegion();
    })
      .then((fn) => {
        if (disposed) fn();
        else unsubNative = fn;
      })
      .catch(() => {});

    return () => {
      disposed = true;
      unsubNative?.();
      writer.dispose();
      writerRef.current = null;
    };
  }, [assertFullHitRegion]);

  // Keep tray "安全退出" functional when AppErrorBoundary has unmounted <App />
  useEffect(() => {
    if (!listenExitEvent) return;
    let disposed = false;
    let unsub: (() => void) | null = null;
    void subscribeTauriEvent<boolean>('prepare-exit', (restore) => {
      if (disposed) return;
      if (restore) {
        setStatusMsg('恢复模式下已暂停自动放回操作，请点击「安全退出」或「打开日志与数据目录」排查');
        return;
      }
      void finishExit(false).catch((err) => {
        if (!disposed) setStatusMsg(`安全退出失败：${String(err)}`);
      });
    })
      .then((fn) => {
        if (disposed) fn();
        else unsub = fn;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unsub?.();
    };
  }, [listenExitEvent]);

  return (
    <div className="modal-mask is-open">
      <div className="glass-modal" role="alertdialog" aria-modal="true">
        <h3 style={{ fontSize: 16, fontWeight: 600 }}>{title}</h3>
        <div style={{ fontSize: 12.5, color: 'var(--text-secondary)', lineHeight: 1.55 }}>
          {description}
        </div>
        {statusMsg && (
          <div
            role="status"
            style={{ fontSize: 12, color: 'var(--accent)', lineHeight: 1.45 }}
          >
            {statusMsg}
          </div>
        )}
        <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', justifyContent: 'flex-end' }}>
          <button
            type="button"
            className="pill-action-btn"
            onClick={() =>
              void openAppDataDir().catch((err) =>
                setStatusMsg(`打开数据目录失败：${String(err)}`)
              )
            }
          >
            打开日志与数据目录
          </button>
          <button
            type="button"
            className="pill-action-btn"
            onClick={() =>
              void emergencyRestoreNativeDesktop()
                .then(() => setStatusMsg('已恢复 Windows 原生桌面图标显示'))
                .catch((err) => setStatusMsg(`恢复桌面图标失败：${String(err)}`))
                .finally(() => assertFullHitRegion())
            }
          >
            恢复原生桌面图标
          </button>
          <button
            type="button"
            className="pill-action-btn"
            onClick={() =>
              void finishExit(false).catch((err) => setStatusMsg(`安全退出失败：${String(err)}`))
            }
          >
            安全退出
          </button>
          <button
            type="button"
            className="pill-action-btn is-active"
            onClick={() => window.location.reload()}
          >
            重新加载
          </button>
        </div>
      </div>
    </div>
  );
};
