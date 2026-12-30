// What milkflint-autorate's status means: which of its lines a CAKE belongs
// to, its state in words, and how it went.
import { tx } from '@/i18n/core';
import type { AutorateLine } from './api';
import { delayMs, ifbOf } from './cake';
import type { VaryingReading } from './use-varying';

/** The varying line whose CAKE is on `dev`: the uploads' on its own device, the downloads' on its ifb. */
export function varyingLine(lines: readonly AutorateLine[], dev: string, download: boolean): AutorateLine | undefined {
  return lines.find((l) => (download ? ifbOf(l.device) : l.device) === dev);
}

/** A direction's shaped speed (kbit/s) and added delay (ms) at each reading; a gap where there was none. */
export function varyingTrail(
  readings: readonly VaryingReading[],
  dev: string,
  download: boolean,
): { shaped: number | undefined; delay: number | undefined }[] {
  return readings.map(({ lines }) => {
    const line = varyingLine(lines, dev, download);
    return { shaped: (download ? line?.download : line?.upload)?.shaped, delay: line?.delay_ms ?? undefined };
  });
}

/** Whether the daemon is moving `line`'s limits: not while it waits for its queue, or can't change it. */
export const isMoving = (line: AutorateLine): boolean => line.state !== 'waiting' && line.state !== 'unsupported';

export function varyingState(line: AutorateLine): string {
  switch (line.state) {
    case 'waiting':
      return tx('sqm', 'varying.state.waiting');
    case 'unsupported':
      return tx('sqm', 'varying.state.unsupported');
    case 'measuring':
      return line.delay_ms === null
        ? tx('sqm', 'varying.state.measuring')
        : tx('sqm', 'varying.state.delay', { value: delayMs(line.delay_ms * 1000) });
    case 'idle':
      return tx('sqm', 'varying.state.idle');
    case 'no_reply':
      return tx('sqm', 'varying.state.noReply');
  }
}
