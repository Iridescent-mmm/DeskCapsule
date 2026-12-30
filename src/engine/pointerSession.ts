interface PointerSession {
  target: HTMLElement;
  pointerId: number;
  active: { current: (() => void) | null };
  onMove: (event: PointerEvent) => void;
  onUp: (event: PointerEvent) => void;
  onEnd: () => void;
  captureImmediately: boolean;
}

/** Only an uninterrupted release of the original pointer may commit a click or drop. */
export function startPointerSession({
  target, pointerId, active, onMove, onUp, onEnd, captureImmediately,
}: PointerSession): void {
  active.current?.();
  const doc = target.ownerDocument;
  const host = doc.defaultView;
  if (!host || !target.isConnected) return;

  const listeners = new AbortController();
  const capture = { capture: true, signal: listeners.signal };
  // A detached capture target may not receive another pointer event.
  const observer = new MutationObserver(() => {
    if (!target.isConnected) cancel();
  });
  function cancel() {
    if (active.current !== cancel) return;
    listeners.abort();
    observer.disconnect();
    active.current = null;
    try {
      if (target.hasPointerCapture(pointerId)) target.releasePointerCapture(pointerId);
    } catch {
      // WebView may already have discarded the pointer.
    }
    onEnd();
  }

  active.current = cancel;
  observer.observe(doc.body ?? doc, { childList: true, subtree: true });
  host.addEventListener('pointerdown', (ev) => {
    if (ev.pointerId === pointerId || ev.isPrimary) cancel();
  }, capture);
  host.addEventListener('pointermove', (ev) => {
    if (ev.pointerId !== pointerId) return;
    if (!target.isConnected || !(ev.buttons & 1)) return cancel();
    onMove(ev);
  }, capture);
  host.addEventListener('pointerup', (ev) => {
    if (ev.pointerId !== pointerId) return;
    const commit = target.isConnected && ev.button === 0 && !(ev.buttons & 1);
    cancel();
    if (commit) onUp(ev);
  }, capture);
  host.addEventListener('pointercancel', (ev) => {
    if (ev.pointerId === pointerId) cancel();
  }, capture);
  host.addEventListener('lostpointercapture', (ev) => {
    if (ev.pointerId !== pointerId) return;
    // Touch/deferred capture may release implicit capture on a child before dragging starts.
    if (ev.target !== target && (!captureImmediately || target.hasPointerCapture(pointerId))) return;
    cancel();
  }, capture);
  host.addEventListener('blur', cancel, { signal: listeners.signal });
  host.addEventListener('pagehide', cancel, capture);
  doc.addEventListener('visibilitychange', () => {
    if (doc.hidden) cancel();
  }, capture);
  if (captureImmediately) {
    try {
      target.setPointerCapture(pointerId);
    } catch {
      // Keep the window listeners as a fallback when capture is unavailable.
    }
  }
}
