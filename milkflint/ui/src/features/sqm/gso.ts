// Whether Smart Queue's download CAKE takes GRO packets whole (CAKE's
// no-split-gso in sqm's iqdisc_opts) or splits each one back into packets
// (split-gso, CAKE's default). The Smart Queue page writes it with the speed,
// the Performance Tuning page when its setting changes; both decide it here.
//
// Taking them whole saves CPU, the most for downloads to Wi-Fi. Split up, a
// drop costs a connection one packet rather than the group, and no other
// packet waits for a whole group to go. So Automatic goes with the priority
// (@/lib/steering-priority): from 500 Mbit/s with Wi-Fi first, the default
// and so first boot's too (uci-defaults.sh), and from 1 Gbit/s with Ethernet
// first. milkflint.gro.whole "1" or "0" overrides it.
import type { Priority } from '@/lib/steering-priority';

/** The download speed (kbit/s) from which Automatic takes GRO packets whole */
export const NO_SPLIT_GSO_KBIT: Readonly<Record<Priority, number>> = { ethernet: 1_000_000, wifi: 500_000 };

/** CAKE's two keywords for it, managed together in iqdisc_opts */
export const GSO = ['split-gso', 'no-split-gso'];

export type Whole = 'auto' | 'on' | 'off';

/** milkflint.gro.whole as a choice: anything but "1" or "0" is automatic */
export function wholeSetting(value: string | undefined): Whole {
  return value === '1' ? 'on' : value === '0' ? 'off' : 'auto';
}

/** milkflint.gro.whole for a choice; undefined: unset */
export function wholeValue(whole: Whole): string | undefined {
  return whole === 'on' ? '1' : whole === 'off' ? '0' : undefined;
}

/** Whether CAKE takes GRO packets whole at this download speed (kbit/s). */
export function takesWhole(downloadKbit: number, whole: Whole, priority: Priority): boolean {
  return whole === 'auto' ? downloadKbit >= NO_SPLIT_GSO_KBIT[priority] : whole === 'on';
}

/**
 * The choice to show for a queue: the setting, unless the download's opts
 * don't do what it gives at this speed (no-split-gso added or taken out in
 * LuCI, say), which then shows as it is, as multi-queue does. A speed change
 * leaves such a queue as it is. iqdiscOpts null: no queue.
 */
export function wholeOf(
  setting: string | undefined,
  iqdiscOpts: string | undefined | null,
  downloadKbit: number,
  priority: Priority,
): Whole {
  const choice = wholeSetting(setting);
  if (iqdiscOpts === null) return choice;
  const whole = words(iqdiscOpts).includes('no-split-gso');
  if (takesWhole(downloadKbit, choice, priority) === whole) return choice;
  return whole ? 'on' : 'off';
}

export const words = (opts: string | undefined): string[] => (opts ?? '').split(/\s+/).filter((w) => w !== '');

/** CAKE keywords followed by a value (rtt 50ms): a managed one goes with its value */
const TAKES_VALUE = ['rtt', 'memlimit', 'mpu', 'overhead', 'fwmark'];

/** the value after a CAKE keyword in opts, e.g. "50ms" for rtt */
export function optValue(opts: string | undefined, keyword: string): string | undefined {
  const w = words(opts);
  const i = w.indexOf(keyword);
  return i < 0 ? undefined : (w[i + 1] ?? '');
}

/** CAKE's named rtt presets, in ms */
const RTT_PRESETS: Record<string, number> = {
  datacentre: 0.1,
  lan: 1,
  metro: 10,
  regional: 30,
  internet: 100,
  oceanic: 300,
  satellite: 1000,
  interplanetary: 3_600_000,
};

/** CAKE's rtt at these options, in ms (default 100 ms); null if it can't be told */
export function cakeRttMs(opts: string | undefined): number | null {
  const value = optValue(opts, 'rtt');
  if (value === undefined) {
    const preset = words(opts).find((w) => w in RTT_PRESETS);
    return preset === undefined ? 100 : (RTT_PRESETS[preset] ?? 100);
  }
  const m = /^(\d+(?:\.\d+)?)(us|ms|s)$/.exec(value);
  if (m === null) return null;
  return Number(m[1]) * { us: 0.001, ms: 1, s: 1000 }[m[2] as 'us' | 'ms' | 's'];
}

/** The queue delay CAKE aims for at these options, in ms: a twentieth of its rtt (default 100 ms); null if it can't be told */
export function cakeTargetMs(opts: string | undefined): number | null {
  const rtt = cakeRttMs(opts);
  return rtt === null ? null : rtt / 20;
}

/** opts with the managed keywords replaced by the wanted ones; others (set in LuCI) are kept */
export function withOpts(current: string | undefined, managed: string[], wanted: string[]): string {
  const kept: string[] = [];
  const w = words(current);
  for (let i = 0; i < w.length; i++) {
    const word = w[i] ?? '';
    if (!managed.includes(word)) kept.push(word);
    else if (TAKES_VALUE.includes(word)) i++;
  }
  return [...kept, ...wanted].join(' ');
}
