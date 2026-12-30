import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createHitRegionWriter } from '../hitRegionSync';

describe('native hit region synchronization', () => {
  beforeEach(() => { vi.useFakeTimers(); });
  afterEach(() => { vi.useRealTimers(); });

  it('coalesces queued geometry without leaving the desktop in full mode', async () => {
    let complete!: () => void;
    const send = vi.fn().mockImplementationOnce(() => new Promise<void>(r => { complete = r; }))
      .mockResolvedValue(undefined);
    const writer = createHitRegionWriter(send);
    writer.update('full', [], true);
    writer.update('pass-old', [], false);
    const pods = [{x: 10, y: 12, width: 80, height: 80, radius: 18}];
    writer.update('pass', pods, false);
    expect(send).toHaveBeenCalledTimes(1);
    complete();
    await vi.advanceTimersByTimeAsync(0);
    writer.update('pass', pods, false);
    expect(send).toHaveBeenCalledTimes(2);
    expect(send).toHaveBeenLastCalledWith(pods, false);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('retries failures even with no further React renders', async () => {
    const send = vi.fn().mockRejectedValueOnce(new Error('IPC failure')).mockResolvedValue(undefined);
    const writer = createHitRegionWriter(send);
    writer.update('pass', [], false);
    await vi.advanceTimersByTimeAsync(100);
    expect(send).toHaveBeenCalledTimes(2);
    expect(send).toHaveBeenLastCalledWith([], false);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('never resurrects a failed full-screen write after a new region or unmount', async () => {
    const send = vi.fn().mockRejectedValue(new Error('IPC failure'));
    const writer = createHitRegionWriter(send);
    writer.update('full', [], true);
    await vi.advanceTimersByTimeAsync(10);
    writer.update('pass', [], false);
    await vi.advanceTimersByTimeAsync(200);
    expect(send.mock.calls.map(c => c[1])).toEqual([true, false, false]);
    writer.dispose();
    await vi.advanceTimersByTimeAsync(6000);
    expect(send).toHaveBeenCalledTimes(3);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('repairs late acknowledgements and republishes after resume', async () => {
    let late!: () => void;
    const send = vi.fn().mockImplementationOnce(() => new Promise<void>(r => { late = r; }))
      .mockResolvedValue(undefined);
    const writer = createHitRegionWriter(send);
    writer.update('full', [], true);
    writer.update('pass', [], false);
    await vi.advanceTimersByTimeAsync(2100);
    expect(send).toHaveBeenLastCalledWith([], false);
    late();
    await vi.advanceTimersByTimeAsync(0);
    writer.update('resume-pass', [], false);
    await vi.advanceTimersByTimeAsync(0);
    expect(send.mock.calls.map(c => c[1])).toEqual([true, false, false, false]);
    expect(vi.getTimerCount()).toBe(0);
  });
});
