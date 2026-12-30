import type { HitRegionRect } from '../types';

interface Region {
  key: string;
  rects: HitRegionRect[];
  full: boolean;
}

// A drag, animation and a resume can request different regions in the same
// frame. Serialize writes and always retry the most recent desired region.
export function createHitRegionWriter(
  send: (rects: HitRegionRect[], full: boolean) => Promise<void>
) {
  let desired: Region | null = null;
  let busy = false;
  let retryMs = 80;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let disposed = false;

  function flush() {
    if (busy || disposed || !desired) return;
    clearTimeout(timer);
    busy = true;
    const request = desired;
    let settled = false;
    function finish(ok: boolean) {
      if (disposed) return;
      if (settled) {
        // A timed-out call may finally arrive after a newer region was applied.
        if (ok && request !== desired) flush();
        return;
      }
      settled = true;
      clearTimeout(timer);
      busy = false;
      if (request !== desired) {
        flush();
      } else if (!ok) {
        timer = setTimeout(flush, retryMs);
        retryMs = Math.min(retryMs * 2, 2000);
      }
    }
    timer = setTimeout(() => finish(false), 2000);
    void send(request.rects, request.full).then(() => finish(true), () => finish(false));
  }

  return {
    update(key: string, rects: HitRegionRect[], full: boolean) {
      if (disposed || key === desired?.key) return;
      desired = { key, rects, full };
      retryMs = 80;
      flush();
    },
    dispose() {
      disposed = true;
      clearTimeout(timer);
      desired = null;
    },
  };
}
