import { tx } from '@/i18n/core';
// Performance tuning's model: the form, what it reads from the router's
// configuration, what a save writes, and the labels the page and its
// summary share.
import { z } from 'zod';
import { bool, type Change, type Section, sectionChanges, str } from '@/lib/api/uci';
import type { NetworkLive } from '@/hooks/use-network-live';
import { formatNumber } from '@/lib/format';
import { cpuText } from '@/lib/network-text';
import { type Priority, priorityOf, priorityValue } from '@/lib/steering-priority';
import { cakeTargetMs, GSO, takesWhole, type Whole, wholeOf, wholeValue, withOpts, words } from '../sqm/gso';
import { multiQueueOf, multiQueueValue, usesMultiQueue } from '../sqm/multi-queue';
import { isVpnShaper } from '../vpn-client/sections';
import { isSubnetShaper } from '../wifi-guest/guest';
import type { GroPort } from './api';
import {
  AQL_OWN_TOTAL,
  type AqlTotal,
  aqlAutoTotal,
  aqlTotalError,
  aqlTotalOf,
  aqlTotalValue,
  knobDefaults,
  knobFields,
  knobOptions,
  knobSectionsChanged,
  readKnobs,
} from './knobs';
import { type WedConfig, wedOffChanges, wedOn, wedOnChanges } from './wed';

// The settings (router side: features/tuning/init puts them into effect):
// - milkflint.wifi.aql_be: the Wi-Fi queue's best-effort limits, "<low>
//   <high>" in µs or "off" (mac80211's own); unset is 2500/5000;
// - milkflint.wifi.aql_threshold: the radio's total that holds devices to
//   their low limit; unset follows the high limit (knobs.ts);
// - milkflint.steering.layout: "openwrt" for OpenWrt's packet steering
//   instead of MilkFlint's; milkflint.steering.rss "0" for MilkFlint's RPS
//   layout, "1" for RSS whatever the line, unset Automatic: RSS, but the
//   RPS layout when an interface is PPPoE, which RSS can't spread
//   (packet-steering.sh); network.globals.packet_steering "0" turns
//   steering off (LuCI's Packet Steering option);
// - milkflint.steering.priority "ethernet": the Wi-Fi driver's threads keep
//   off CPU 0; unset lets them use every CPU (@/lib/steering-priority). What
//   Smart Queue does by itself at a speed goes with it, so a save that changes
//   it also writes sqm's iqdisc_opts and use_mq, where those are Automatic;
// - milkflint.gro.mode ("fraglist", "plain", "off"), .udp_fwd ("1", "0"),
//   .max_size (bytes): the internet port's GRO, read by
//   /usr/libexec/milkflint/gro; unset is its automatic choice;
// - milkflint.gro.whole ("1", "0"): whether Smart Queue's download CAKE takes
//   GRO packets whole; unset goes with the speed (../sqm/gso.ts). The page
//   writes sqm's iqdisc_opts to match, as the Smart Queue page does.
//   Automatic is fraglist GRO: up to 16 KB when the download CAKE takes GRO
//   packets whole, up to 64 KB otherwise;
// - the latency settings in ./knobs.ts: milkflint.steering.rx_delay, the
//   experimental .pdma_stag, .rx_dim_per_ring and .qdma_tx_dim,
//   milkflint.cake.ecn_drop and .l4s, milkflint.wifi.retries;
// - firewall's defaults flow_offloading: software flow offloading, as the
//   Firewall page sets it ("1" in the image). Turning it off turns hardware
//   offloading (flow_offloading_hw) off too, as that needs it;
// - milkflint.wifi.wed "1": hardware offloading with Wireless Ethernet
//   Dispatch (./wed.ts). Turning it on turns Smart Queue off and the
//   firewall's flow offloading on, software and hardware, remembering what
//   they were in milkflint.wed, and turning it off puts them back. The page
//   says what a save will change before it's made, and the Wi-Fi driver takes
//   the setting when the router restarts, which the save offers.
// The five live forwarding switches are set to "1" on first boot. Restoring
// them writes "1" explicitly since removing the option releases the override.
// A change of layout can also switch Smart Queue's multi-queue CAKE (sqm's
// use_mq), which only spreads over CPUs where each CPU feeds its own
// sub-queue: with RSS, and in the RPS layout too (sqm-scripts gives the ifb
// of pppoe-wan, and of a port RPS spreads, a sub-queue per CPU: its patches
// 109 and 110). To such a layout it goes back to following the download
// speed (milkflint.cake.multi_queue unset, ../sqm/multi-queue.ts, whose
// threshold goes with the line: PPPoE or not), away from it off ("0").

export type Aql = 'default' | 'off' | 'custom';
export type Steering = 'auto' | 'rss' | 'rps' | 'openwrt' | 'off';
/** A layout as it runs: Automatic resolves to one of these */
export type SteeringInUse = Exclude<Steering, 'auto'>;
export type Gro = 'auto' | 'fraglist' | 'plain' | 'off';
export type UdpFwd = 'auto' | 'on' | 'off';

export const forwardingSettings = [
  {
    id: 'deferUdp',
    section: 'steering',
    option: 'defer_udp',
    get label(): string {
      return tx('tuning', 'model.keepUDPPacketsGrouped');
    },
    get hint(): string {
      return tx('tuning', 'model.letsTheBridgePassAGroupOf');
    },
  },
  {
    id: 'wifiFdb',
    section: 'steering',
    option: 'wifi_fdb',
    get label(): string {
      return tx('tuning', 'model.cacheWiFiDestinations');
    },
    get hint(): string {
      return tx('tuning', 'model.speedsUpRepeatedBridgeLookupsForThe');
    },
  },
  {
    id: 'cachedXmit',
    section: 'steering',
    option: 'cached_xmit',
    get label(): string {
      return tx('tuning', 'model.reuseEthernetHeaders');
    },
    get hint(): string {
      return tx('tuning', 'model.reusesTheSavedEthernetHeaderWhenForwarding');
    },
  },
  {
    id: 'uploadHash',
    section: 'steering',
    option: 'upload_hash',
    get label(): string {
      return tx('tuning', 'model.reuseTCPUploadHashes');
    },
    get hint(): string {
      return tx('tuning', 'model.letsSoftwareFlowOffloadingReuseTheValue');
    },
  },
  {
    id: 'txSegments',
    section: 'wifi',
    option: 'tx_segments',
    get label(): string {
      return tx('tuning', 'model.queueWiFiPacketsTogether');
    },
    get hint(): string {
      return tx('tuning', 'model.passesPacketsFromTheSameGroupTo');
    },
  },
] as const;

const tuningFields = knobFields.extend({
  deferUdp: z.boolean(),
  wifiFdb: z.boolean(),
  cachedXmit: z.boolean(),
  uploadHash: z.boolean(),
  txSegments: z.boolean(),
  aql: z.custom<Aql>(),
  /** the custom AQL limits, µs */
  aqlLow: z.string(),
  aqlHigh: z.string(),
  /** the radio's total that holds devices to their low limit, and the custom one in µs */
  aqlTotal: z.custom<AqlTotal>(),
  aqlTotalCustom: z.string(),
  steering: z.custom<Steering>(),
  /** which comes first where Ethernet and Wi-Fi want the same CPUs */
  priority: z.custom<Priority>(),
  /** switch Smart Queue's multi-queue CAKE with the steering */
  followQueue: z.boolean(),
  gro: z.custom<Gro>(),
  udpFwd: z.custom<UdpFwd>(),
  /** the largest GRO packet or fraglist group in bytes, "" for the kernel's 64 KB */
  groMax: z.string(),
  whole: z.custom<Whole>(),
  /** software flow offloading */
  offload: z.boolean(),
  /** hardware offloading with Wireless Ethernet Dispatch */
  wed: z.boolean(),
});

export type TuningForm = z.infer<typeof tuningFields>;

/** Every field of the form, by name. */
export const tuningFieldNames = tuningFields.keyof().options;

export interface TuningData {
  form: TuningForm;
  milkflint: Section[];
  /** network's globals section, and its packet_steering */
  globals: string | undefined;
  packetSteering: string | undefined;
  /** the firewall's defaults section, and whether hardware flow offloading is on */
  firewall: { section: string; hardware: boolean } | undefined;
  /** Smart Queue's WAN queue section */
  sqm:
    | {
        section: string;
        /** use_mq, and whether that's Automatic's choice for its speed (../sqm/multi-queue.ts) */
        multiQueue: boolean;
        multiQueueAuto: boolean;
        /** the priority as saved, which that choice went by */
        priority: Priority;
        /** kbit/s */
        download: number;
        /** CAKE's download options, and the delay it aims for */
        iqdiscOpts: string | undefined;
        targetMs: number | null;
      }
    | undefined;
  /** what hardware offloading with WED reads and changes: every milkflint, sqm and firewall section */
  wed: WedConfig;
  /** the router is an access point (the Operating Mode page), which forwards nothing WED could take over */
  accessPoint: boolean;
  /** a Wi-Fi name has extra passwords by subnet (../ppsk), which WED hasn't been tried with */
  extraPasswords: boolean;
  /** an interface is PPPoE: Automatic steering is then the RPS layout */
  pppoe: boolean;
}

export const defaults: TuningForm = {
  ...knobDefaults,
  deferUdp: true,
  wifiFdb: true,
  cachedXmit: true,
  uploadHash: true,
  txSegments: true,
  aql: 'default',
  aqlLow: '2500',
  aqlHigh: '5000',
  aqlTotal: 'auto',
  aqlTotalCustom: '',
  steering: 'auto',
  priority: 'wifi',
  followQueue: true,
  gro: 'auto',
  udpFwd: 'auto',
  groMax: '',
  whole: 'auto',
  offload: true,
  wed: false,
};

export const groLabels: Record<Gro, string> = {
  get auto(): string {
    return tx('tuning', 'steering.option.auto.label');
  },
  get fraglist(): string {
    return tx('tuning', 'groLabel.fraglist');
  },
  get plain(): string {
    return tx('tuning', 'groLabel.plain');
  },
  get off(): string {
    return tx('tuning', 'now.offload.off');
  },
};
// the largest GRO packet or fraglist group: automatic, the kernel's 64 KB and three smaller ones
export const groSizes = ['', '65536', '32768', '16384', '8192'];

export function sizeLabel(bytes: string | number): string {
  const n = Number(bytes === '' ? 65536 : bytes);
  return n % 1024 === 0 ? `${String(n / 1024)} KB` : tx('tuning', 'model.byteCount', { count: n });
}

export const steeringIds = ['auto', 'rss', 'rps', 'openwrt', 'off'] as const;
export const steeringOptions: Record<Steering, { label: string; description: string }> = {
  auto: {
    get label(): string {
      return tx('tuning', 'steering.option.auto.label');
    },
    get description(): string {
      return tx('tuning', 'steering.option.auto.description');
    },
  },
  rss: {
    get label(): string {
      return tx('tuning', 'steering.option.rss.label');
    },
    get description(): string {
      return tx('tuning', 'model.theEthernetHardwareSpreadsDownloadsOverThree');
    },
  },
  rps: {
    get label(): string {
      return tx('tuning', 'steering.option.rps.label');
    },
    get description(): string {
      return tx('tuning', 'steering.option.rps.description');
    },
  },
  openwrt: {
    get label(): string {
      return tx('tuning', 'steering.option.openwrt.label');
    },
    get description(): string {
      return tx('tuning', 'steering.option.openwrt.description');
    },
  },
  off: {
    get label(): string {
      return tx('tuning', 'now.offload.off');
    },
    get description(): string {
      return tx('tuning', 'steering.option.off.description');
    },
  },
};

/** Ethernet or Wi-Fi, as Priority names them */
export function priorityLabel(priority: Priority): string {
  return priority === 'wifi' ? tx('tuning', 'steering.priority.wifi') : tx('tuning', 'steering.priority.ethernet');
}

/** The choice from its settings: network.globals.packet_steering, milkflint.steering.layout and .rss */
export function readSteering(packetSteering: string | undefined, layout: string | undefined, rss: string | undefined): Steering {
  if (packetSteering === '0') return 'off';
  if (layout === 'openwrt') return 'openwrt';
  return rss === '0' ? 'rps' : rss === '1' ? 'rss' : 'auto';
}

/** milkflint.steering's layout and rss for a choice (off is network.globals.packet_steering) */
export function steeringValues(s: Steering): { layout: string | undefined; rss: string | undefined } {
  return { layout: s === 'openwrt' ? 'openwrt' : undefined, rss: s === 'rps' ? '0' : s === 'rss' ? '1' : undefined };
}

/** An interface is PPPoE, as packet-steering.sh counts it: proto pppoe, with a device */
export function hasPppoe(network: Section[]): boolean {
  return network.some((s) => s['.type'] === 'interface' && str(s, 'proto') === 'pppoe' && (str(s, 'device') ?? '') !== '');
}

/** The layout a choice runs: Automatic is RSS, but RPS on a PPPoE line; RSS without the rings is RPS too */
export function steeringInUse(s: Steering, line: { pppoe: boolean; rssMissing: boolean }): SteeringInUse {
  if (s === 'auto') return line.pppoe || line.rssMissing ? 'rps' : 'rss';
  return s === 'rss' && line.rssMissing ? 'rps' : s;
}

/**
 * Whether multi-queue CAKE's download spreads over the CPUs in a layout: each
 * CPU feeding its own sub-queue. RSS's rings do it; in the RPS layout, the
 * per-CPU queues sqm-scripts gives the ifb of a PPP device or an RPS-spread
 * port. OpenWrt's layout may steer to one CPU; off moves the threads around.
 */
function multiQueueSpreads(s: SteeringInUse): boolean {
  return s === 'rss' || s === 'rps';
}

/** The page's settings, from milkflint, network, sqm and the firewall as uci has them. */
export function tuningData({
  milkflint,
  network,
  sqm,
  firewall,
  wireless = [],
}: {
  wireless?: Section[];
  milkflint: Section[];
  network: Section[];
  sqm: Section[];
  firewall: Section[];
}): TuningData {
  const fwDefaults = firewall.find((s) => s['.type'] === 'defaults');
  const section = (name: string): Section | undefined => milkflint.find((s) => s['.name'] === name);
  const aqlBe = str(section('wifi'), 'aql_be');
  // as /usr/libexec/milkflint/wifi-aql reads it: anything else is the default
  const custom = /^(\d{1,6}) (\d{1,6})$/.exec(aqlBe ?? '');
  const globals = network.find((s) => s['.type'] === 'globals');
  const packetSteering = str(globals, 'packet_steering');
  const steering = section('steering');
  const priority = priorityOf(str(steering, 'priority'));
  const pppoe = hasPppoe(network);
  const gro = section('gro');
  const groMode = str(gro, 'mode');
  const udpFwd = str(gro, 'udp_fwd');
  const groMax = str(gro, 'max_size') ?? '';
  // the internet port's queue: Guest Wi-Fi's speed limit is one too
  const queue = sqm.find(
    (s) => s['.type'] === 'queue' && !isSubnetShaper(str(s, 'interface')) && !isVpnShaper(str(s, 'interface')),
  );
  const download = Number(str(queue, 'download') ?? '0');
  return {
    form: {
      aql: aqlBe === 'off' ? 'off' : custom === null ? 'default' : 'custom',
      aqlLow: custom?.[1] ?? defaults.aqlLow,
      aqlHigh: custom?.[2] ?? defaults.aqlHigh,
      ...aqlTotalOf(str(section('wifi'), 'aql_threshold')),
      steering: readSteering(packetSteering, str(steering, 'layout'), str(steering, 'rss')),
      priority,
      followQueue: true,
      gro: groMode === 'fraglist' || groMode === 'plain' || groMode === 'off' ? groMode : 'auto',
      udpFwd: udpFwd === '1' ? 'on' : udpFwd === '0' ? 'off' : 'auto',
      groMax: /^\d{4,5}$/.test(groMax) ? groMax : '',
      // what the queue does, when LuCI changed it (../sqm/gso.ts)
      whole: wholeOf(str(gro, 'whole'), queue === undefined ? null : str(queue, 'iqdisc_opts'), download, priority),
      offload: bool(fwDefaults, 'flow_offloading'),
      wed: wedOn(milkflint),
      ...readKnobs((name, option) => str(section(name), option)),
      // the first start writes them; without one the kernel's own is used, which is off
      deferUdp: str(steering, 'defer_udp') === '1',
      wifiFdb: str(steering, 'wifi_fdb') === '1',
      cachedXmit: str(steering, 'cached_xmit') === '1',
      uploadHash: str(steering, 'upload_hash') === '1',
      txSegments: str(section('wifi'), 'tx_segments') === '1',
    },
    milkflint,
    globals: globals?.['.name'],
    packetSteering,
    wed: { milkflint, sqm, firewall },
    accessPoint: str(section('mode'), 'mode') === 'ap',
    extraPasswords: wireless.some((s) => s['.type'] === 'wifi-vlan'),
    pppoe,
    firewall:
      fwDefaults === undefined ? undefined : { section: fwDefaults['.name'], hardware: bool(fwDefaults, 'flow_offloading_hw') },
    sqm:
      queue === undefined
        ? undefined
        : {
            section: queue['.name'],
            multiQueue: bool(queue, 'use_mq'),
            multiQueueAuto:
              multiQueueOf(str(section('cake'), 'multi_queue'), bool(queue, 'use_mq'), download, pppoe, priority) === 'auto',
            priority,
            download,
            iqdiscOpts: str(queue, 'iqdisc_opts'),
            // a single figure only if both directions aim for the same
            targetMs:
              cakeTargetMs(str(queue, 'iqdisc_opts')) === cakeTargetMs(str(queue, 'eqdisc_opts'))
                ? cakeTargetMs(str(queue, 'iqdisc_opts'))
                : null,
          },
  };
}

/** Any GRO setting other than automatic */
export function groChanged(f: TuningForm): boolean {
  return f.gro !== defaults.gro || f.udpFwd !== defaults.udpFwd || f.groMax !== defaults.groMax || f.whole !== defaults.whole;
}

/** milkflint.wifi.aql_be for the form; undefined: unset, the default */
export function aqlValue(f: TuningForm): string | undefined {
  switch (f.aql) {
    case 'default':
      return undefined;
    case 'off':
      return 'off';
    case 'custom':
      return `${Number(f.aqlLow)} ${Number(f.aqlHigh)}`;
  }
}

/**
 * Whether Automatic uses multi-queue CAKE at the queue's speed with the form's
 * priority. Not where CAKE estimates the line's speed (autorate-ingress, on
 * Smart Queue's Advanced sheet): the kernel refuses the two together, and
 * downloads would go unshaped.
 */
function autoQueues(f: TuningForm, q: NonNullable<TuningData['sqm']>, pppoe: boolean): boolean {
  return usesMultiQueue(q.download, 'auto', pppoe, f.priority) && !words(q.iqdiscOpts).includes('autorate-ingress');
}

/** Smart Queue's multi-queue with the form's priority, whatever the layout: Automatic's threshold goes with it */
function queueAtPriority(f: TuningForm, q: NonNullable<TuningData['sqm']>, pppoe: boolean): boolean {
  return q.multiQueueAuto && f.priority !== q.priority ? autoQueues(f, q, pppoe) : q.multiQueue;
}

/**
 * Smart Queue's multi-queue setting the new steering asks for, when it should
 * change: on where the layout gives each CPU its own sub-queue and the
 * download speed asks for it (../sqm/multi-queue.ts), off where it doesn't.
 */
export function queueSwitch(f: TuningForm, data: TuningData): boolean | undefined {
  if (data.sqm === undefined || f.steering === data.form.steering) return undefined;
  const now = queueAtPriority(f, data.sqm, data.pppoe);
  const spreads = multiQueueSpreads(steeringInUse(f.steering, { pppoe: data.pppoe, rssMissing: false }));
  const want = spreads && (now || autoQueues(f, data.sqm, data.pppoe));
  return want === now ? undefined : want;
}

/** What the form asks the router to do: forms that mean the same compare equal. */
export function meaning(f: TuningForm, data: TuningData | undefined): string {
  const queue = data === undefined ? undefined : queueSwitch(f, data);
  return JSON.stringify([
    f.aql === 'custom' ? `${f.aqlLow} ${f.aqlHigh}` : f.aql,
    f.aqlTotal === 'custom' ? f.aqlTotalCustom : f.aqlTotal,
    f.steering,
    f.priority,
    queue === undefined ? null : f.followQueue,
    f.gro,
    f.udpFwd,
    f.groMax,
    f.whole,
    data?.firewall === undefined ? null : f.offload,
    f.wed,
    f.pdmaStag,
    f.rxDimPerRing,
    f.qdmaTxDim,
    f.rxDelay,
    f.ecnDrop,
    f.l4s,
    f.retries,
    f.voAggr,
    f.indexedTokens,
    ...forwardingSettings.map(({ id }) => f[id]),
  ]);
}

export type Errors = Partial<Record<'aqlLow' | 'aqlHigh' | 'aqlTotal', string>>;

/** The high limit the form asks for, µs: NaN while a custom one is being typed */
export function aqlHighOf(f: TuningForm): number {
  return f.aql === 'off' ? 12_000 : f.aql === 'custom' ? Number(f.aqlHigh) : Number(defaults.aqlHigh);
}

/** The form and its checks: the AQL limits and the total. */
export const tuningFormSchema: z.ZodType<TuningForm, TuningForm> = tuningFields.superRefine((f, ctx) => {
  const e: Errors = {};
  const totalError = aqlTotalError(f.aqlTotal, f.aqlTotalCustom, aqlHighOf(f));
  if (totalError !== undefined) e.aqlTotal = totalError;
  if (f.aql === 'custom') {
    const ok = (v: string): boolean => /^\d{1,6}$/.test(v) && Number(v) >= 500 && Number(v) <= 50_000;
    if (!ok(f.aqlLow)) e.aqlLow = tx('tuning', 'error.aqlRange');
    if (!ok(f.aqlHigh)) e.aqlHigh = tx('tuning', 'error.aqlRange');
    else if (e.aqlLow === undefined && Number(f.aqlHigh) < Number(f.aqlLow)) e.aqlHigh = tx('tuning', 'error.aqlAtLeastLow');
  }
  for (const [path, message] of Object.entries(e)) ctx.addIssue({ code: 'custom', path: [path], message });
});

// Only what changed is written, so Restore defaults leaves alone what's
// already the default (a LuCI Packet Steering "Enabled" stays as it is).
export function toChanges(f: TuningForm, data: TuningData): Change[] {
  const was = data.form;
  const changes: Change[] = [];
  const knobs = knobOptions(f);
  const knobsChanged = knobSectionsChanged(f, was);
  // Preserve absent overrides and unrelated options in the same UCI section.
  const updates: Record<'steering' | 'wifi', Record<string, string | undefined>> = { steering: {}, wifi: {} };
  for (const { id, section, option } of forwardingSettings) {
    if (f[id] === was[id]) continue;
    updates[section][option] = f[id] ? '1' : '0';
  }
  const total = aqlTotalValue(f.aqlTotal, f.aqlTotalCustom);
  if (aqlValue(f) !== aqlValue(was) || total !== aqlTotalValue(was.aqlTotal, was.aqlTotalCustom) || knobsChanged.has('wifi')) {
    // Preserve legacy explicit enables when editing unrelated Wi-Fi settings.
    const { indexed_tokens, ...wifi } = knobs.wifi;
    Object.assign(updates.wifi, {
      aql_be: aqlValue(f),
      aql_threshold: total,
      ...wifi,
      ...(f.indexedTokens === was.indexedTokens ? {} : { indexed_tokens }),
    });
  }
  // WED shares the wifi section. Combine the edits so a single save
  // cannot create it twice or delete the other options along with WED.
  if (f.wed === was.wed) changes.push(...sectionChanges('milkflint', data.milkflint, 'wifi', updates.wifi));
  if (f.steering !== was.steering || knobsChanged.has('steering')) {
    Object.assign(updates.steering, { ...steeringValues(f.steering), ...knobs.steering });
  }
  if (f.priority !== was.priority) updates.steering['priority'] = priorityValue(f.priority);
  changes.push(...sectionChanges('milkflint', data.milkflint, 'steering', updates.steering));
  // Smart Queue's multi-queue CAKE goes with the steering: back to following
  // the speed with RSS, off without it (the Smart Queue page's setting)
  const queue = queueSwitch(f, data);
  const follow = queue !== undefined && f.followQueue && data.sqm !== undefined;
  if (knobsChanged.has('cake') || follow) {
    changes.push(
      ...sectionChanges('milkflint', data.milkflint, 'cake', {
        ...(knobsChanged.has('cake') ? knobs.cake : {}),
        ...(follow ? { multi_queue: multiQueueValue(queue ? 'auto' : 'off') } : {}),
      }),
    );
  }
  if (f.steering !== was.steering) {
    // on or off is OpenWrt's own option: "0" is off, unset (its default) on
    if (f.steering === 'off') {
      changes.push(
        data.globals === undefined
          ? { op: 'add', config: 'network', type: 'globals', name: 'globals', values: { packet_steering: '0' } }
          : { op: 'set', config: 'network', section: data.globals, values: { packet_steering: '0' } },
      );
    } else if (data.packetSteering === '0' && data.globals !== undefined) {
      changes.push({ op: 'unset', config: 'network', section: data.globals, options: ['packet_steering'] });
    }
  }
  if (data.sqm !== undefined) {
    const useMq = follow ? queue : queueAtPriority(f, data.sqm, data.pppoe);
    if (useMq !== data.sqm.multiQueue)
      changes.push({ op: 'set', config: 'sqm', section: data.sqm.section, values: { use_mq: useMq ? '1' : '0' } });
  }
  if (f.gro !== was.gro || f.udpFwd !== was.udpFwd || f.groMax !== was.groMax || f.whole !== was.whole) {
    changes.push(
      ...sectionChanges('milkflint', data.milkflint, 'gro', {
        mode: f.gro === 'auto' ? undefined : f.gro,
        udp_fwd: f.udpFwd === 'auto' ? undefined : f.udpFwd === 'on' ? '1' : '0',
        max_size: f.groMax === '' ? undefined : f.groMax,
        whole: wholeValue(f.whole),
      }),
    );
  }
  // WED first: a change of software offloading made with it comes after and stands
  if (f.wed !== was.wed) {
    const options = { wifi: updates.wifi };
    changes.push(...(f.wed ? wedOnChanges(data.wed, options) : wedOffChanges(data.wed, options)));
  }
  // turning WED off puts the firewall's offloading back as it was before it; software offloading is this
  // page's own switch, which WED had on, so it ends as the switch shows
  if (!f.wed && was.wed && f.offload && data.firewall !== undefined) {
    changes.push({ op: 'set', config: 'firewall', section: data.firewall.section, values: { flow_offloading: '1' } });
  }
  if (f.offload !== was.offload && data.firewall !== undefined) {
    const values: Record<string, string> = { flow_offloading: f.offload ? '1' : '0' };
    if (!f.offload && data.firewall.hardware) values['flow_offloading_hw'] = '0';
    changes.push({ op: 'set', config: 'firewall', section: data.firewall.section, values });
  }
  // CAKE's own option, as the Smart Queue page writes it: when the setting (or
  // the priority Automatic goes with) changed and CAKE doesn't already do what
  // it asks
  const q = data.sqm;
  const whole = q !== undefined && takesWhole(q.download, f.whole, f.priority);
  if (
    q !== undefined &&
    (f.whole !== was.whole || f.priority !== was.priority) &&
    whole !== words(q.iqdiscOpts).includes('no-split-gso')
  ) {
    const opts = withOpts(q.iqdiscOpts, GSO, whole ? ['no-split-gso'] : []);
    if (opts !== '') {
      // LuCI shows the option only in its advanced mode
      const values = { iqdisc_opts: opts, qdisc_advanced: '1', qdisc_really_really_advanced: '1' };
      changes.push({ op: 'set', config: 'sqm', section: q.section, values });
    } else if (q.iqdiscOpts !== undefined) {
      changes.push({ op: 'unset', config: 'sqm', section: q.section, options: ['iqdisc_opts'] });
    }
  }
  return changes;
}

export function aqlLabel(f: TuningForm): string {
  switch (f.aql) {
    case 'default':
      return '2,500 / 5,000 µs';
    case 'off':
      return tx('tuning', 'expert.500012000SMac80211sOwn');
    case 'custom':
      return `${formatNumber(Number(f.aqlLow))} / ${formatNumber(Number(f.aqlHigh))} µs`;
  }
}

/** The radio's total for the form: "Automatic: 6,000 µs" */
export function aqlTotalLabel(f: TuningForm): string {
  switch (f.aqlTotal) {
    case 'auto': {
      const high = aqlHighOf(f);
      return Number.isNaN(high)
        ? tx('tuning', 'aqlTotalLabel.autoFactor')
        : tx('tuning', 'model.automaticS', { value: formatNumber(aqlAutoTotal(high, f.aql === 'off')) });
    }
    case 'own':
      return tx('tuning', 'expert.sMac80211sOwn', { value: formatNumber(AQL_OWN_TOTAL) });
    case 'custom':
      return `${formatNumber(Number(f.aqlTotalCustom))} µs`;
  }
}

/** "0.66 ms": how long a 64 KB GRO packet holds a queue shaped to kbit/s */
export function holdMs(bytes: number, kbit: number): string {
  const ms = (bytes * 8) / kbit;
  return `${ms < 1 ? ms.toFixed(2) : ms.toFixed(1)} ms`;
}

export function automaticGroHint(port: GroPort | undefined, max: string): string {
  if (max !== '') return tx('tuning', 'model.fraglistGROUsesTheGroupLimitYou', { value: sizeLabel(max) });
  if (port === undefined) return tx('tuning', 'model.fraglistGROGroupsUpTo16KB');
  return port.whole ? tx('tuning', 'model.fraglistGROGroupsUpTo16KB2') : tx('tuning', 'model.fraglistGROGroupsUpTo64KB');
}

export function groNow(port: GroPort): string {
  const { gro, list, udp, max } = port.now;
  if (gro === false) return tx('tuning', 'groNow.off');
  const kind = list === null ? 'GRO' : list ? tx('tuning', 'model.fraglistGRO') : tx('tuning', 'groLabel.plain');
  const parts = [kind];
  if (udp !== null) parts.push(tx('tuning', 'model.uDPForwarding', { value: udp ? tx('common', 'on') : tx('common', 'off') }));
  // plain or fraglist: no group is bigger (source/patches/0141)
  if (max !== null) parts.push(tx('tuning', 'model.upTo', { value: sizeLabel(max) }));
  return parts.join(', ');
}

/** Where a setting sits on the page: the essentials, or the expert options. */
export type Tier = 'essentials' | 'expert';

/**
 * The settings that differ from what MilkFlint ships with, in the page's
 * order, each with its tier: for the summary at the top and the folded
 * expert options, so nothing changed hides behind the fold.
 */
export function changedSettings(f: TuningForm, data: Pick<TuningData, 'firewall'>): { tier: Tier; label: string }[] {
  const all: [Tier, string, boolean][] = [
    ['essentials', tx('tuning', 'now.steering'), f.steering !== defaults.steering],
    ['essentials', tx('tuning', 'steering.priority.label'), f.priority !== defaults.priority],
    ['essentials', tx('tuning', 'offload.software.label'), data.firewall !== undefined && f.offload !== defaults.offload],
    ['essentials', tx('tuning', 'offload.wed.label'), f.wed !== defaults.wed],
    ['expert', tx('tuning', 'dialogs.letRSSSpreadWhatTheLANPorts'), f.pdmaStag !== defaults.pdmaStag],
    ['expert', tx('tuning', 'now.rxDelay'), f.rxDelay !== defaults.rxDelay],
    ['expert', tx('tuning', 'dialogs.eachReceiveRingPicksItsOwnInterrupt'), f.rxDimPerRing !== defaults.rxDimPerRing],
    ['expert', tx('tuning', 'dialogs.sendCompleteInterruptsFollowSendingsOwnModeration'), f.qdmaTxDim !== defaults.qdmaTxDim],
    ['expert', 'GRO', f.gro !== defaults.gro],
    ['expert', tx('tuning', 'gro.udpFwd.label'), f.udpFwd !== defaults.udpFwd],
    ['expert', tx('tuning', 'dialogs.smartQueueKeepsGroupedPacketsWhole'), f.whole !== defaults.whole],
    ['expert', tx('tuning', 'gro.max.label'), f.groMax !== defaults.groMax],
    ['expert', tx('tuning', 'changed.ecnDrop'), f.ecnDrop !== defaults.ecnDrop],
    ['expert', tx('tuning', 'changed.l4s'), f.l4s !== defaults.l4s],
    ['expert', tx('tuning', 'now.aql'), aqlValue(f) !== undefined],
    ['expert', tx('tuning', 'restore.aqlTotal'), aqlTotalValue(f.aqlTotal, f.aqlTotalCustom) !== undefined],
    ['expert', tx('tuning', 'aql.retries.label'), f.retries !== defaults.retries],
    ['expert', tx('tuning', 'aql.voAggr.label'), f.voAggr !== defaults.voAggr],
    ['expert', tx('tuning', 'dialogs.indexedWiFiTXTokens'), f.indexedTokens !== defaults.indexedTokens],
    ...forwardingSettings.map(({ id, label }): [Tier, string, boolean] => ['expert', label, f[id] !== defaults[id]]),
  ];
  return all.filter(([, , changed]) => changed).map(([tier, label]) => ({ tier, label }));
}

/** A radio's AQL limits as they are now, with the total on an image that says */
export function aqlInUse(r: { low: number; high: number; threshold: number | null }): string {
  return `${formatNumber(r.low)} / ${formatNumber(r.high)} µs${r.threshold === null ? '' : tx('tuning', 'model.sInAll', { value: formatNumber(r.threshold) })}`;
}

/** A short name for how received packets are spread right now. */
export function spreadBadge(live: NetworkLive): { text: string; variant: 'success' | 'secondary' } {
  if (live.rss?.spreading === true) {
    const rings = live.rings.filter((r) => r.share > 0).map((r) => r.ring);
    return {
      text: tx('tuning', 'model.rSSRing', { count: rings.length, rings: rings.join(', ') }),
      variant: 'success',
    };
  }
  if (live.rps.length > 0) return { text: tx('tuning', 'model.rPS', { value: cpuText(live.rps) }), variant: 'secondary' };
  return { text: tx('tuning', 'spread.none'), variant: 'secondary' };
}
