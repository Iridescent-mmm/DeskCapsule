import type { MorphRect, MorphVelocity } from '../types';

export const ZERO_VEL: MorphVelocity = { x: 0, y: 0, w: 0, h: 0, r: 0, alpha: 0 };

const RECT_KEYS: (keyof MorphRect)[] = ['x', 'y', 'w', 'h', 'r', 'alpha'];

/**
 * Exact analytical damped harmonic oscillator step for x'' + c*x' + k*x = 0.
 * Unconditionally stable at any frame delta `dt` and `timeScale` (eliminates
 * numerical overshoot/oscillation that forward Euler suffers when c*dt >= 1).
 */
function integrateAnalyticalSpring(
  x0: number,
  v0: number,
  stiffness: number,
  damping: number,
  dt: number
): [number, number] {
  const w0 = Math.sqrt(Math.max(1, stiffness));
  const zeta = damping / (2 * w0);

  if (zeta < 0.9999) {
    const wd = w0 * Math.sqrt(1 - zeta * zeta);
    const decay = Math.exp(-zeta * w0 * dt);
    const cos = Math.cos(wd * dt);
    const sin = Math.sin(wd * dt);
    const a = x0;
    const b = (v0 + zeta * w0 * x0) / wd;
    const x = decay * (a * cos + b * sin);
    const v = decay * ((b * wd - a * zeta * w0) * cos - (a * wd + b * zeta * w0) * sin);
    return [x, v];
  }

  if (zeta <= 1.0001) {
    const decay = Math.exp(-w0 * dt);
    const c2 = v0 + w0 * x0;
    const x = (x0 + c2 * dt) * decay;
    const v = (v0 - c2 * w0 * dt) * decay;
    return [x, v];
  }

  const root = Math.sqrt(zeta * zeta - 1);
  const r1 = -w0 * (zeta - root);
  const r2 = -w0 * (zeta + root);
  const c1 = (v0 - r2 * x0) / (r1 - r2);
  const c2 = x0 - c1;
  const e1 = Math.exp(r1 * dt);
  const e2 = Math.exp(r2 * dt);
  const x = c1 * e1 + c2 * e2;
  const v = c1 * r1 * e1 + c2 * r2 * e2;
  return [x, v];
}

export function stepSpringMorph(
  curr: MorphRect,
  vel: MorphVelocity,
  target: MorphRect,
  stiffness: number,
  damping: number,
  dt: number,
  options?: { isClosing?: boolean }
): boolean {
  const isClosing = Boolean(options?.isClosing);
  const w0 = Math.sqrt(Math.max(1, stiffness));
  // Critically/slightly over-damped floor on both open and close -> silky glide with zero rebound
  const effDamping = Math.max(damping, 2.05 * w0);
  let allRest = true;

  for (const key of RECT_KEYS) {
    const disp0 = curr[key] - target[key];
    const [nextDisp, nextVel] = integrateAnalyticalSpring(
      disp0,
      vel[key],
      stiffness,
      effDamping,
      dt
    );
    curr[key] = target[key] + nextDisp;
    vel[key] = nextVel;

    if (isClosing) {
      if (key === 'alpha') {
        curr[key] = Math.max(0, Math.min(1, curr[key]));
      } else if (key === 'w' || key === 'h') {
        curr[key] = Math.max(target[key], curr[key]);
      }
      const tol = key === 'alpha' ? 0.025 : 1.0;
      if (Math.abs(curr[key] - target[key]) > tol || Math.abs(vel[key]) > tol * 12) {
        allRest = false;
      }
    } else {
      if (key === 'alpha') {
        curr[key] = Math.max(0, Math.min(1, curr[key]));
      }
      const tol = key === 'alpha' ? 0.012 : 0.7;
      if (Math.abs(curr[key] - target[key]) > tol || Math.abs(vel[key]) > tol * 8) {
        allRest = false;
      }
    }
  }

  return allRest;
}

export function stepBezierMorph(
  startSnap: MorphRect,
  target: MorphRect,
  curr: MorphRect,
  progress: number
): void {
  const t = Math.min(1, Math.max(0, progress));
  const eased = 1 - Math.pow(1 - t, 3.3);
  for (const key of RECT_KEYS) {
    curr[key] = startSnap[key] + (target[key] - startSnap[key]) * eased;
  }
}

export function getMiniSlotRect(
  idx: number,
  gridMode: '2x2' | '3x3',
  hasRealIcon = false
): {
  x: number;
  y: number;
  size: number;
} {
  if (gridMode === '3x3') {
    const col = idx % 3;
    const row = Math.floor(idx / 3);
    const cell = 13.67;
    const gap = 2.5;
    const cx = 5 + col * (cell + gap) + cell / 2;
    const cy = 5 + row * (cell + gap) + cell / 2;
    const size = hasRealIcon ? 12 : 11;
    return { x: cx - size / 2, y: cy - size / 2, size };
  }
  const col = idx % 2;
  const row = Math.floor(idx / 2);
  const cell = 20;
  const gap = 4;
  const cx = 6 + col * (cell + gap) + cell / 2;
  const cy = 6 + row * (cell + gap) + cell / 2;
  const size = hasRealIcon ? 19 : 17;
  return { x: cx - size / 2, y: cy - size / 2, size };
}
