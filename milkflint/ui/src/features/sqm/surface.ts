// What the Smart Queue page shows on its surface, from the form and the live
// figures, kept apart from the drawing so it can be tested: what's folded
// under More settings and not at its usual value, whether the connection
// type was ever chosen, when the round-trip settings would do nothing, and
// each direction's live rate against its limit.
import type { CakeQdisc } from '@/lib/api/stats';
import {
  type LinkGap,
  type LinkMatch,
  type LinkPresetDef,
  linkPresets,
  isPppoeDevice,
  presetOverhead,
  type SqmData,
  type SqmForm,
} from './model';
import { usesMultiQueue } from './multi-queue';
import { RWND_AUTO } from './rtt';

/**
 * Whether the page should ask for the connection type instead of showing
 * "No compensation" as chosen: OpenWrt's own queue comes with none, and
 * while Smart Queue has never shaped with it, nobody chose it.
 */
export function linkUnasked(data: SqmData): boolean {
  return data.form.link === 'none' && !data.form.enabled;
}

/** The queue's link options are a preset's but for gaps: what presetOf found (./model.ts) */
type LinkNear = NonNullable<LinkMatch['near']>;

/**
 * One gap in whole sentences, for a queue on this device: what it has, and
 * what this page would set. The mpu gap is only ever an unset tcMPU (a set
 * one that differs makes the options custom, not near), and an overhead gap
 * is the other kind of device's figure for the preset.
 */
function gapSentence(gap: LinkGap, near: LinkNear, device: string): string {
  const preset: LinkPresetDef = linkPresets[near.preset];
  switch (gap) {
    case 'overhead': {
      const wanted = presetOverhead(preset, device);
      return isPppoeDevice(device)
        ? `The overhead is ${near.overhead} bytes; for a PPPoE connection like yours this page would set ${wanted}.`
        : `The overhead is ${near.overhead} bytes, the figure for PPPoE; for this connection this page would set ${wanted}.`;
    }
    case 'mpu':
      return `No smallest packet size is set; this page would set ${preset.mpu ?? '0'} bytes.`;
    case 'ptm':
      return 'PTM isn’t set; this page would set it.';
    case 'mechanism':
      return 'It uses tc’s size table (set in LuCI); this page would use CAKE’s own.';
  }
}

/**
 * What the Connection type says when the queue's link options are custom but
 * close to a preset: what differs and what this page would set, as a note
 * (they may be that way on purpose), and how to take the page's values.
 */
export function linkNearText(near: LinkNear, device: string): string {
  const label = linkPresets[near.preset].label;
  return [
    `Custom settings, close to ${label}.`,
    ...near.gaps.map((g) => gapSentence(g, near, device)),
    `If that’s what you want, leave it. To use this page’s values, choose ${label} again and save.`,
  ].join(' ');
}

/** The Connection type's item for link options that are no preset's */
export function customLinkLabel(near: LinkMatch['near']): string {
  return near === undefined ? 'Custom: see Advanced' : `Custom (close to ${linkPresets[near.preset].label})`;
}

/**
 * What's under More settings that isn't at its usual value, in a few
 * words each; empty when it's all as usual.
 */
export function moreSummary(form: SqmForm, data: SqmData): string[] {
  const out: string[] = [];
  if (form.latency === 'low') out.push('Low latency target');
  else if (form.latency === 'custom') out.push('Custom latency target');
  if (data.wanDevice !== undefined && form.device !== data.wanDevice) out.push(`Shapes ${form.device}`);
  // the round trips: the setting that uses the measurement says it's on
  if (form.rttTrack) {
    if (form.rwndClamp === '') out.push('Round trips measured');
    else out.push(`Downloads held to their share${form.rwndClamp === RWND_AUTO ? '' : ` (${form.rwndClamp} ms)`}`);
  }
  return out;
}

/**
 * Why measuring round trips would do nothing with these settings, in a
 * sentence; undefined when it would work. sch_cake measures only at the CAKEs
 * on the devices cake-shaper names, those of the firewall's wan zone a queue
 * can read the connections on (data.rttWan), and only connections that pass
 * both a download and an upload CAKE there.
 */
export function rttIdle(form: SqmForm, data: SqmData): string | undefined {
  if (!form.enabled) return 'Needs Smart Queue on: it measures at Smart Queue’s queues.';
  const wan = data.rttWan;
  if (wan === undefined || wan.devices.includes(form.device)) return undefined;
  if (wan.pppoePorts.includes(form.device))
    return `Needs Smart Queue on the PPPoE session’s own device${data.pppoe === undefined ? '' : `, ${data.pppoe}`} (Interface, above): on the port under it, CAKE can’t read the connections.`;
  return `Needs Smart Queue on your internet connection (Interface, above): ${form.device} isn’t one of its devices.`;
}

/** cake_mq's sub-queue number, from its parent (1:3 is 3); 0 for a plain CAKE */
export function queueNumber(q: CakeQdisc): number {
  const minor = parseInt(q.parent?.split(':')[1] ?? '0', 16);
  return Number.isNaN(minor) ? 0 : minor;
}

/** A direction's rate: the sum of its queues' that are known; undefined until one is. */
export function totalRate(rates: readonly (number | undefined)[]): number | undefined {
  return rates.every((r) => r === undefined) ? undefined : rates.reduce<number>((n, r) => n + (r ?? 0), 0);
}

/** The share of the shaped speed in use, 0 to 1; undefined without both. */
export function shareOfLimit(rate: number | undefined, limit: number | undefined): number | undefined {
  if (rate === undefined || limit === undefined || limit <= 0) return undefined;
  return Math.min(1, rate / limit);
}

/** A starting limit from a wired speed test, rounded once to sqm's kbit/s. */
export function suggestedLimit(measured: string): string | undefined {
  // 1,000 or 2,500 is a thousands separator (no speed test gives three
  // decimals); 17,5 is a decimal comma
  const trimmed = measured.trim();
  const text = /^[0-9]{1,3}(?:,[0-9]{3})+$/.test(trimmed) ? trimmed.replaceAll(',', '') : trimmed.replace(',', '.');
  if (!/^(?:[0-9]+(?:[.][0-9]*)?|[.][0-9]+)$/.test(text)) return undefined;
  const rate = Number(text);
  if (rate < 0.001 || rate > 10_000) return undefined;
  return String(Math.round(rate * 900) / 1000);
}

/** Downloads follow the main switch. A separate upload override can still
 * matter on hardware with several transmit queues. */
export function backgroundRisk(f: SqmForm, pppoe: boolean, uploadOverride = false): boolean {
  return (
    f.enabled &&
    (uploadOverride || usesMultiQueue(Math.round(Number(f.downloadMbit) * 1000), f.multiQueue, pppoe)) &&
    ((f.automatic && (f.p2p === 'background' || f.downloads === 'background')) ||
      (f.custom && f.rules.some((r) => r.enabled && r.priority === 'background')))
  );
}

/** A quiet class can have the worst wait. Preserve its own reading and
 * the sub-queue responsible for the peak, even if most bytes are elsewhere.
 */
export function classDelays(
  queues: readonly CakeQdisc[],
): { bytes: number; avg: number | undefined; peak: number | undefined; queue: number | undefined }[] {
  const count = Math.max(0, ...queues.map((q) => q.tins?.length ?? 0));
  return Array.from({ length: count }, (_, i) => {
    let bytes = 0;
    let avg: number | undefined;
    let peak: number | undefined;
    let queue: number | undefined;
    for (const q of queues) {
      const tin = q.tins?.[i];
      if (tin === undefined || tin.sent_bytes === 0) continue;
      bytes += tin.sent_bytes ?? 0;
      if (tin.avg_delay_us !== undefined) avg = Math.max(avg ?? 0, tin.avg_delay_us);
      if (tin.peak_delay_us !== undefined && (peak === undefined || tin.peak_delay_us > peak)) {
        peak = tin.peak_delay_us;
        const id = queueNumber(q);
        queue = id === 0 ? undefined : id;
      }
    }
    return { bytes, avg, peak, queue };
  });
}
