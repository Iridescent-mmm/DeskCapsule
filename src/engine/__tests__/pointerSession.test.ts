import { afterEach, describe, expect, it, vi } from 'vitest';
import { startPointerSession } from '../pointerSession';

function setup() {
  const host = new EventTarget();
  const doc = Object.assign(new EventTarget(), { defaultView: host, hidden: false });
  let notifyRemoval = () => {};
  const disconnect = vi.fn();
  vi.stubGlobal('MutationObserver', class {
    constructor(callback: () => void) { notifyRemoval = callback; }
    observe() {}
    disconnect = disconnect;
  });
  const active = { current: null as (() => void) | null };
  const send = (type: string, pointerId = 7, buttons = 0, button = 0) => {
    host.dispatchEvent(Object.assign(new Event(type), { pointerId, buttons, button }));
  };
  let captured = false;
  const target = {
    ownerDocument: doc,
    isConnected: true,
    setPointerCapture: vi.fn(() => { captured = true; }),
    hasPointerCapture: () => captured,
    releasePointerCapture: vi.fn(() => {
      captured = false;
      send('lostpointercapture');
    }),
  };
  const onMove = vi.fn();
  const onEnd = vi.fn();
  const onUp = vi.fn(() => {
    expect(active.current).toBeNull();
    expect(captured).toBe(false);
    expect(onEnd).toHaveBeenCalled();
  });
  const start = (captureImmediately = true) => startPointerSession({
    target: target as unknown as HTMLElement, pointerId: 7, active,
    onMove, onUp, onEnd, captureImmediately,
  });
  return { start, send, active, target, doc, onMove, onEnd, onUp, disconnect,
    detach() { target.isConnected = false; notifyRemoval(); } };
}

afterEach(() => { vi.unstubAllGlobals(); });

describe('desktop pointer sessions', () => {
  it('commits one release and ignores unrelated pointers', () => {
    const s = setup();
    s.start();
    for (const name of ['pointermove', 'pointercancel', 'lostpointercapture', 'pointerup']) {
      s.send(name, 8);
    }
    expect(s.onEnd).not.toHaveBeenCalled();
    expect(s.onMove).not.toHaveBeenCalled();
    s.send('pointermove', 7, 1);
    s.send('pointerup');
    s.send('pointerup');
    expect(s.onMove).toHaveBeenCalledTimes(1);
    expect(s.onUp).toHaveBeenCalledTimes(1);
    expect(s.target.releasePointerCapture).toHaveBeenCalledTimes(1);
    expect(s.onEnd).toHaveBeenCalledTimes(1);
  });

  it.each(['lostpointercapture', 'pointercancel', 'blur', 'pointerdown', 'pagehide',
    'pointermove', 'hidden', 'detach', 'escape', 'non-left up'])(
    'cancels on %s without committing, and lets the next click through', (reason) => {
      const s = setup();
      s.start();
      s.send('pointermove', 7, 1);
      if (reason === 'lostpointercapture') s.target.releasePointerCapture();
      else if (reason === 'hidden') {
        s.doc.hidden = true;
        s.doc.dispatchEvent(new Event('visibilitychange'));
        s.doc.hidden = false;
      } else if (reason === 'detach') {
        s.detach();
        s.target.isConnected = true;
      } else if (reason === 'escape') s.active.current?.();
      else if (reason === 'non-left up') s.send('pointerup', 7, 0, 2);
      else s.send(reason);
      expect(s.active.current).toBeNull();
      expect(s.disconnect).toHaveBeenCalledTimes(1);
      s.send('pointerup');
      expect(s.onEnd).toHaveBeenCalledTimes(1);
      expect(s.onUp).not.toHaveBeenCalled();
      s.start();
      s.send('pointerup');
      expect(s.onUp).toHaveBeenCalledTimes(1);
    }
  );

  it('replaces a stale session and allows deferred panel capture', () => {
    const s = setup();
    s.start(false);
    const old = s.active.current;
    s.start(false);
    old?.();
    expect(s.onEnd).toHaveBeenCalledTimes(1);
    expect(s.target.setPointerCapture).not.toHaveBeenCalled();
    s.target.setPointerCapture();
    s.send('pointerup');
    expect(s.onEnd).toHaveBeenCalledTimes(2);
    expect(s.onUp).toHaveBeenCalledTimes(1);
    expect(s.target.releasePointerCapture).toHaveBeenCalledTimes(1);
  });

  it('ignores child lostpointercapture under deferred capture before drag starts', () => {
    const s = setup();
    s.start(false);
    // Simulate a child element losing implicit touch capture before target calls setPointerCapture
    const childEv = Object.assign(new Event('lostpointercapture'), { pointerId: 7 });
    s.doc.defaultView.dispatchEvent(childEv);
    expect(s.active.current).not.toBeNull();
    expect(s.onEnd).not.toHaveBeenCalled();
    s.send('pointerup');
    expect(s.onUp).toHaveBeenCalledTimes(1);
  });
});
