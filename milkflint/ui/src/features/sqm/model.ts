import { tx } from '@/i18n/core';
// The Smart Queue page's settings, read from sqm's queue for the internet
// port, and the UCI changes a save makes. Only what changed is written: a
// setting left as it was keeps what the router has, set in LuCI or not.
import { z } from 'zod';
import type { NetworkInterface } from '@/lib/api/network';
import { bool, type Change, list, type Section, sectionChanges, str } from '@/lib/api/uci';
import { activeZone } from '@/lib/api/zones';
import { type Priority, savedPriority } from '@/lib/steering-priority';
import { isDeviceShaper } from '../speed-limit';
import { isVpnShaper } from '../vpn-client/sections';
import { isSubnetShaper } from '../wifi-guest/guest';
import { ACK_FILTER, type AckFilter, ackFilterOf } from './ack-filter';
import { cakeEffect, RTT_PRESETS } from './advanced';
import { type SqmDscpOption, sqmDscpOptions } from './dscp';
import { cakeRttMs, cakeTargetMs, GSO, optValue, takesWhole, type Whole, wholeOf, withOpts, words } from './gso';
import { type MultiQueue, multiQueueOf, multiQueueValue, usesMultiQueue } from './multi-queue';
import { manageQueue, type Priorities, prioritiesFor, type QueueEdits } from './managed';
import { rttOf, rttOptions, rwndTooHigh } from './rtt';
import { type VaryingErrors, varyingChanges, varyingErrors, varyingFields, varyingOf } from './varying';

// Link-layer presets: how much each packet grows on the wire, so CAKE's
// shaping matches what the line really carries. mpu (sqm's tcMPU) is the
// smallest frame the line sends, as in CAKE's own ethernet and docsis
// keywords; ATM's cells already set ADSL's. VDSL2 adds CAKE's ptm keyword
// (sqm has no option for it) for its 64/65 encoding.
//
// CAKE counts a packet from where its device's payload starts: on the
// internet port that's the IP packet, under PPPoE with the session's 8-byte
// header in front, and on the session's own device (pppoe-wan) the IP packet
// alone. Fibre / Ethernet's and DOCSIS's figures are an Ethernet frame's, so
// on the session's device they add its header (pppoe); VDSL2's (PPPoE and a
// VLAN over PTM) and ADSL's (the most any ATM encapsulation adds) include it.
export interface LinkPresetDef {
  label: string;
  linklayer: string;
  overhead: string;
  /** the overhead on a PPPoE session's own device, where it differs */
  pppoe?: string;
  mpu?: string;
  ptm?: boolean;
}
export const linkPresets = {
  none: {
    get label(): string {
      return tx('sqm', 'link.preset.none');
    },
    linklayer: 'none',
    overhead: '0',
  },
  ethernet: {
    get label(): string {
      return tx('sqm', 'link.preset.ethernet');
    },
    linklayer: 'ethernet',
    overhead: '44',
    pppoe: '52',
    mpu: '84',
  },
  docsis: {
    get label(): string {
      return tx('sqm', 'link.preset.docsis');
    },
    linklayer: 'ethernet',
    overhead: '18',
    pppoe: '26',
    mpu: '64',
  },
  vdsl: {
    get label(): string {
      return tx('sqm', 'link.preset.vdsl');
    },
    linklayer: 'ethernet',
    overhead: '34',
    mpu: '68',
    ptm: true,
  },
  adsl: {
    get label(): string {
      return tx('sqm', 'link.preset.adsl');
    },
    linklayer: 'atm',
    overhead: '44',
  },
} satisfies Record<string, LinkPresetDef>;
export type LinkPreset = keyof typeof linkPresets;

/** netifd's device for a PPPoE interface's session: pppoe-wan for wan */
export function pppoeDevice(iface: string): string {
  // The session and its download shaper (ifb4 + session) must each
  // keep the port number within the kernel's 15-byte limit.
  return `pppoe-${iface.replace(/^mfwan_lan(\d+)$/, 'mf$1')}`;
}

/** A PPPoE session's own device, where CAKE sees the IP packets inside it. */
export function isPppoeDevice(device: string | undefined): boolean {
  return device?.startsWith('pppoe-') === true;
}

/** A preset's overhead for a queue on this device. */
export function presetOverhead(p: LinkPresetDef, device: string): string {
  return isPppoeDevice(device) ? (p.pppoe ?? p.overhead) : p.overhead;
}

// sqm's linklayer_adaptation_mechanism: unset, default and cake are CAKE's
// own compensation (exact per packet, GRO packets too); tc_stab is tc's size
// table, and htb_private gives CAKE none at all.
const CAKE_LLAM = [undefined, 'default', 'cake'];

/**
 * How a queue's link options differ from a preset's, where choosing the
 * preset again puts them right: no mpu or ptm (an older version of this page
 * wrote neither), the overhead for the other kind of device (a PPPoE
 * session's own, or not), or another mechanism than CAKE's own.
 */
export type LinkGap = 'mpu' | 'ptm' | 'overhead' | 'mechanism';

export interface LinkMatch {
  link: LinkPreset | 'custom';
  /**
   * custom, but a preset's except for these; overhead is the queue's own, as
   * saved (the other kind of device's figure, with the 'overhead' gap)
   */
  near: { preset: LinkPreset; gaps: LinkGap[]; overhead: string } | undefined;
}

// CAKE's rtt, the round trip it tunes for: its queues aim for a twentieth
// of it, and it marks or drops sooner when it's shorter. Senders that slow
// down for that keep shorter queues, for some speed; small flows go first
// either way. Other values (LuCI) show as Custom. Set in both directions'
// opts.
export const latencyTargets = {
  standard: {
    get label(): string {
      return tx('sqm', 'latency.target.standard');
    },
    rtt: undefined,
  },
  low: {
    get label(): string {
      return tx('sqm', 'latency.target.low');
    },
    rtt: '50ms',
  },
} as const;
export type LatencyTarget = keyof typeof latencyTargets;
// rtt, and CAKE's named rtt presets
const RTT = ['rtt', 'datacentre', 'lan', 'metro', 'regional', 'internet', 'oceanic', 'satellite', 'interplanetary'];

/** a direction's rtt setting: "50ms" for rtt 50ms, a preset's name, or undefined for CAKE's default */
function rttSetting(opts: string | undefined): string | undefined {
  return optValue(opts, 'rtt') ?? words(opts).find((w) => RTT.includes(w));
}

// The upload queue's memory limit (CAKE's memlimit in eqdisc_opts). CAKE's
// own is four round trips at the upload rate, at least 4 MiB: a fast
// device starting an upload can fill that before CAKE drops anything.
// Low allows one 100 ms round trip of the rate, at least 1 MiB, so the
// burst is cut sooner; the drops land on the flow that overshot.
// 'vpn' is the room Send through a VPN gives the upload while an OpenVPN
// tunnel is on (vpnMemlimit); like Low, it goes with the upload speed.
export type UploadMemory = 'auto' | 'low' | 'vpn';
const LOW_MEMLIMIT_FLOOR = 1 << 20;
const CAKE_MEMLIMIT_FLOOR = 4 << 20;
const VPN_MEMLIMIT_CAP = 32 << 20;

/** Low's memlimit in bytes for an upload speed in kbit/s */
export function lowMemlimit(uploadKbit: number): number {
  return Math.max(Math.round((uploadKbit * 1000) / 8 / 10), LOW_MEMLIMIT_FLOOR);
}

/** CAKE's own memory limit in bytes for an upload speed in kbit/s and its rtt in ms: four round trips, at least 4 MiB */
export function cakeMemlimit(uploadKbit: number, rttMs = 100): number {
  return Math.max(Math.round(((uploadKbit * 1000) / 8) * (rttMs / 1000) * 4), CAKE_MEMLIMIT_FLOOR);
}

/**
 * The room OpenVPN's bursts need at an upload speed in kbit/s, in bytes:
 * 1.6 s of the rate (four times CAKE's own at its usual 100 ms), at most
 * 32 MiB. OpenVPN's kernel offload hands CAKE a TCP burst whole, each
 * packet holding about twice a WireGuard one's memory, so slow start could
 * fill CAKE's own limit; CAKE then took the tunnel for a flood and dropped
 * from it at random for a long while after, with its queue empty.
 */
export function vpnRoom(uploadKbit: number): number {
  return Math.min(Math.round(((uploadKbit * 1000) / 8) * 1.6), VPN_MEMLIMIT_CAP);
}

/** The upload's memory limit while an OpenVPN tunnel is on: its room, or undefined where CAKE's own (at this rtt) is as much */
export function vpnMemlimit(uploadKbit: number, rttMs = 100): number | undefined {
  const room = vpnRoom(uploadKbit);
  return room > cakeMemlimit(uploadKbit, rttMs) ? room : undefined;
}

// CAKE keywords this page manages in SQM's extra options for each direction
// (iqdisc_opts, eqdisc_opts); any others, set in LuCI, are kept. Fair share
// per device on writes its recipe, and off takes the whole of it out again.
// CAKE's ingress mode isn't in the recipe: with it, a connection that probes
// for more speed (BBR) keeps a longer queue. It's the Advanced sheet's to turn
// on, and turning Fair share on leaves it as it is there. But older versions'
// recipe had it, so off takes it out too.
const FAIR_INGRESS = ['nat', 'dual-dsthost'];
const FAIR_INGRESS_OFF = [...FAIR_INGRESS, 'ingress'];
const FAIR_EGRESS = ['nat', 'dual-srchost'];
// Whether CAKE takes GRO packets whole (no-split-gso) goes with the speed,
// unless Performance Tuning sets it (milkflint.gro.whole): ./gso.ts.

const sqmFields = z.object({
  section: z.union([z.string(), z.undefined()]),
  enabled: z.boolean(),
  device: z.string(),
  downloadMbit: z.string(),
  uploadMbit: z.string(),
  prioritise: z.boolean(),
  link: z.custom<LinkPreset | 'custom'>(),
  latency: z.custom<LatencyTarget | 'custom'>(),
  uploadMemory: z.custom<UploadMemory | 'custom'>(),
  ackFilter: z.custom<AckFilter>(),
  perDevice: z.boolean(),
  /** multi-queue CAKE for the download: with the speed, or always, or never (./multi-queue.ts) */
  multiQueue: z.custom<MultiQueue>(),
  /** Downloads get back the DSCP their connection sends with (milkflint.cake.dscp_restore) */
  restoreDscp: z.boolean(),
  offloadOff: z.boolean(),
  /** CAKE measures each TCP connection's round trips (milkflint.cake.rtt_track, ./rtt.ts) */
  rttTrack: z.boolean(),
  /** needs rttTrack: the queue each download may keep, 'auto' or ms; '' off (milkflint.cake.rwnd_clamp) */
  rwndClamp: z.string(),
  ...varyingFields,
});

export type SqmForm = z.infer<typeof sqmFields>;

export interface SqmData {
  form: SqmForm;
  /** Traffic priorities as saved: while it's on, it sets some of the queue's options (./managed.ts) */
  priorities: Priorities;
  /** milkflint's settings couldn't be read, so neither page can tell what a save would undo */
  loadIssue: string | undefined;
  devices: string[];
  /** the internet connection's device: with PPPoE, its session's */
  wanDevice: string | undefined;
  /**
   * the line is PPPoE: the internet connection's session device (pppoe-wan),
   * where the queue goes; or, where wan isn't PPPoE, the queue's own saved
   * PPPoE session device (an interface made by hand under another name).
   * Everything on the page that depends on a PPPoE line reads this.
   */
  pppoe: string | undefined;
  /**
   * the devices the round-trip measurement can work on, as cake-shaper finds
   * them for sch_cake's rtt_wan (rttWan); undefined where the page wasn't
   * given the network to tell
   */
  rttWan: RttWan | undefined;
  /** the queue's link options are custom, but a preset's except for these */
  linkNear: LinkMatch['near'];
  offloading: { section: string; software: boolean; hardware: boolean } | undefined;
  installed: boolean;
  /** the internet port's queue as uci has it: the advanced sheet's */
  queue: Section | undefined;
  /** the queue has an interface (the form shows the WAN port when it hasn't) */
  interfaceSet: boolean;
  iqdiscOpts: string | undefined;
  eqdiscOpts: string | undefined;
  milkflint: Section[];
  /** sqm's options for DSCP on the download, as set */
  squash: Record<SqmDscpOption, string | undefined>;
  /** sqm's tcMPU, unset when a preset doesn't use one */
  mpu: string | undefined;
  /** whether CAKE takes GRO packets whole: Performance Tuning's choice, or what the queue does when LuCI changed it (./gso.ts) */
  whole: Whole;
  /** Performance Tuning's priority: the automatic choices' thresholds go with it (@/lib/steering-priority) */
  priority: Priority;
}

/** The preset a queue on this device has, or the one it's near. */
export function presetOf(queue: Section | undefined, device: string): LinkMatch {
  const custom: LinkMatch = { link: 'custom', near: undefined };
  const linklayer = str(queue, 'linklayer') ?? 'none';
  const overhead = str(queue, 'overhead') ?? '0';
  const mpu = str(queue, 'tcMPU') ?? '0';
  const iq = words(str(queue, 'iqdisc_opts'));
  const eq = words(str(queue, 'eqdisc_opts'));
  const ptm = iq.includes('ptm') && eq.includes('ptm');
  if (ptm !== (iq.includes('ptm') || eq.includes('ptm'))) return custom;
  const cakeOwn = CAKE_LLAM.includes(str(queue, 'linklayer_adaptation_mechanism'));
  let near: LinkMatch['near'];
  for (const [key, p] of Object.entries(linkPresets) as [LinkPreset, LinkPresetDef][]) {
    if (p.linklayer !== linklayer) continue;
    if (p.linklayer === 'none') return ptm ? custom : { link: key, near: undefined };
    const gaps: LinkGap[] = [];
    if (overhead !== presetOverhead(p, device)) {
      if (overhead !== p.overhead && overhead !== p.pppoe) continue;
      gaps.push('overhead');
    }
    if (mpu !== (p.mpu ?? '0')) {
      if (str(queue, 'tcMPU') !== undefined) continue;
      gaps.push('mpu');
    }
    if (ptm !== (p.ptm === true)) {
      if (ptm) continue;
      gaps.push('ptm');
    }
    if (!cakeOwn) gaps.push('mechanism');
    if (gaps.length === 0) return { link: key, near: undefined };
    near ??= { preset: key, gaps, overhead };
  }
  return { ...custom, near };
}

function latencyOf(iqdiscOpts: string | undefined, eqdiscOpts: string | undefined): LatencyTarget | 'custom' {
  const rtt = rttSetting(iqdiscOpts);
  if (rtt !== rttSetting(eqdiscOpts)) return 'custom';
  const found = Object.entries(latencyTargets).find(([, t]) => t.rtt === rtt);
  return found === undefined ? 'custom' : (found[0] as LatencyTarget);
}

/** The upload's memory limit as a choice: CAKE's own, Low, OpenVPN's room, or one entered by hand */
export function uploadMemoryOf(eqdiscOpts: string | undefined, uploadKbit: number): UploadMemory | 'custom' {
  const limit = optValue(eqdiscOpts, 'memlimit');
  if (limit === undefined) return 'auto';
  if (limit === String(lowMemlimit(uploadKbit))) return 'low';
  return limit === String(vpnRoom(uploadKbit)) ? 'vpn' : 'custom';
}

export interface SqmSources {
  /** undefined: sqm-scripts isn't installed */
  sqm: Section[] | undefined;
  firewall: Section[];
  milkflint: Section[] | undefined;
  /** wan's device as netifd has it: its session's while a PPPoE one is up, else its port */
  wanDevice: string | undefined;
  /** wan's protocol */
  wanProto: string | undefined;
  devices: string[];
  /** the network config and netifd's interfaces, for the devices the round-trip measurement works on (rttWan) */
  network?: { config: Section[]; interfaces: readonly NetIf[] } | undefined;
}

/** An interface as netifd reports it (network.interface dump) */
export interface NetIf extends Pick<NetworkInterface, 'ipv4-address' | 'ipv6-address' | 'ipv6-prefix-assignment'> {
  interface: string;
  proto: string;
  up?: boolean;
  device?: string | undefined;
  l3_device?: string | undefined;
}

/** The devices the round-trip measurement works on, and the ports PPPoE sessions run over */
export interface RttWan {
  devices: string[];
  pppoePorts: string[];
}

/**
 * The devices of the firewall's wan zone a queue can be named on in
 * sch_cake's rtt_wan, as cake-shaper finds them (features/tuning/bin): each
 * of the zone's networks' devices (its device option, netifd's device and
 * the one under it; for PPPoE and PPPoA the session's, pppoe-<network>,
 * whether it's connected or not) and the zone's own devices; less the ports
 * PPPoE sessions run over, where CAKE sees the sessions' frames and can't
 * read the connections in them. The internet connection is whatever network
 * of that zone Smart Queue's queue is on, not the one named wan.
 */
export function rttWan(firewall: readonly Section[], network: { config: Section[]; interfaces: readonly NetIf[] }): RttWan {
  const devices = new Set<string>();
  const ports = new Set<string>();
  // a name as the kernel takes one: no alias (@wan), path or list in it
  const add = (set: Set<string>, d: string | undefined): void => {
    if (d !== undefined && /^[^\s/:,@][^\s/:,]{0,14}$/.test(d) && d !== '.' && d !== '..') set.add(d);
  };
  for (const zone of firewall.filter((s) => activeZone(s) && str(s, 'name') === 'wan')) {
    for (const net of list(zone, 'network')) {
      const config = network.config.find((s) => s['.type'] === 'interface' && s['.name'] === net);
      const now = network.interfaces.find((i) => i.interface === net);
      const proto = str(config, 'proto') ?? now?.proto;
      if (proto === 'pppoe' || proto === 'pppoa') {
        add(
          devices,
          [now?.l3_device, str(config, 'pppname')].find((d) => d !== undefined && d !== '') ?? `${proto}-${net}`.slice(0, 15),
        );
        add(ports, str(config, 'device'));
        add(ports, now?.device);
        continue;
      }
      add(devices, str(config, 'device'));
      add(devices, now?.l3_device);
      add(devices, now?.device);
    }
    for (const d of list(zone, 'device')) add(devices, d);
  }
  return { devices: [...devices].filter((d) => !ports.has(d)), pppoePorts: [...ports] };
}

export function isLineQueue(s: Section): boolean {
  const dev = str(s, 'interface');
  return s['.type'] === 'queue' && !isDeviceShaper(dev) && !isSubnetShaper(dev) && !isVpnShaper(dev);
}

/** The internet's queue in sqm's config: Guest Wi-Fi's speed limits and the VPN's queue are queues too. */
export function internetQueue(sqm: readonly Section[] | undefined): Section | undefined {
  return sqm?.find(isLineQueue);
}

/** The page's data from the router's configs. */
export function sqmData(sources: SqmSources): SqmData {
  const { sqm, firewall, milkflint, wanDevice, wanProto, devices, network } = sources;
  const queue = internetQueue(sqm);
  const defaults = firewall.find((s) => s['.type'] === 'defaults');
  const cake = milkflint?.find((s) => s['.name'] === 'cake');
  const priority = savedPriority(milkflint);
  // PPPoE's session device is there only while it's connected
  const wanSession = wanProto !== 'pppoe' ? undefined : isPppoeDevice(wanDevice) ? wanDevice : pppoeDevice('wan');
  const wan = wanSession ?? wanDevice;
  const saved = str(queue, 'interface');
  const device = saved ?? wan ?? 'eth1';
  // wan being PPPoE, or else the queue saved on a session's device: which interface is the internet isn't guessed
  const pppoe = wanSession ?? (isPppoeDevice(saved) ? saved : undefined);
  const link = presetOf(queue, device);

  const form: SqmForm = {
    section: queue?.['.name'],
    enabled: bool(queue, 'enabled'),
    device,
    downloadMbit: String(Number(str(queue, 'download') ?? '0') / 1000),
    uploadMbit: String(Number(str(queue, 'upload') ?? '0') / 1000),
    prioritise: str(queue, 'script') === 'layer_cake.qos',
    // a new queue: Fibre / Ethernet, which counts a little too much on most
    // lines rather than far too little on all of them
    link: queue === undefined ? 'ethernet' : link.link,
    latency: latencyOf(str(queue, 'iqdisc_opts'), str(queue, 'eqdisc_opts')),
    uploadMemory: uploadMemoryOf(str(queue, 'eqdisc_opts'), Number(str(queue, 'upload') ?? '0')),
    // a new queue: fair shares per device and the upload's ACK filter, as
    // first boot gives a queue that isn't in use yet (uci-defaults.sh, sqm_fair)
    ackFilter: queue === undefined ? 'on' : ackFilterOf(words(str(queue, 'eqdisc_opts'))),
    perDevice:
      queue === undefined ||
      (words(str(queue, 'iqdisc_opts')).includes('dual-dsthost') && words(str(queue, 'eqdisc_opts')).includes('dual-srchost')),
    multiQueue: multiQueueOf(
      str(cake, 'multi_queue'),
      queue === undefined ? undefined : bool(queue, 'use_mq'),
      Number(str(queue, 'download') ?? '0'),
      pppoe !== undefined,
      priority,
    ),
    restoreDscp: str(cake, 'dscp_restore') === '1',
    offloadOff: false,
    ...rttOf(str(cake, 'rtt_track'), str(cake, 'rwnd_clamp')),
    ...varyingOf(queue),
  };
  return {
    form,
    priorities: prioritiesFor(sqm, milkflint, sqm?.filter(isLineQueue) ?? []),
    loadIssue: milkflint === undefined ? tx('sqm', 'model.couldntReadTheSavedMilkFlintSettingsReload') : undefined,
    // not the VPN's tunnel nor a guest network's: a queue there is theirs; nor a device's speed limit's ifb
    devices: devices.filter(
      (d) =>
        d !== 'lo' &&
        !d.startsWith('ifb') &&
        !d.startsWith('br-') &&
        !d.startsWith('phy') &&
        !isVpnShaper(d) &&
        !isSubnetShaper(d) &&
        !isDeviceShaper(d),
    ),
    wanDevice: wan,
    pppoe,
    rttWan: network === undefined ? undefined : rttWan(firewall, network),
    linkNear: link.near,
    offloading:
      defaults === undefined
        ? undefined
        : {
            section: defaults['.name'],
            software: bool(defaults, 'flow_offloading'),
            hardware: bool(defaults, 'flow_offloading_hw'),
          },
    installed: sqm !== undefined,
    queue,
    interfaceSet: str(queue, 'interface') !== undefined,
    iqdiscOpts: str(queue, 'iqdisc_opts'),
    eqdiscOpts: str(queue, 'eqdisc_opts'),
    mpu: str(queue, 'tcMPU'),
    whole: wholeOf(
      str(
        milkflint?.find((s) => s['.name'] === 'gro'),
        'whole',
      ),
      queue === undefined ? null : str(queue, 'iqdisc_opts'),
      Number(str(queue, 'download') ?? '0'),
      priority,
    ),
    priority,
    milkflint: milkflint ?? [],
    squash: { squash_dscp: str(queue, 'squash_dscp'), squash_ingress: str(queue, 'squash_ingress') },
  };
}

const kbit = (mbit: string): number => Math.round(Number(mbit) * 1000);

/**
 * The delay the download's CAKE aims for, in ms, with this latency choice:
 * a twentieth of its rtt, from the queue's download options when it's
 * custom (the last rtt there, as CAKE takes it); null if it can't be told.
 */
export function downloadTargetMs(latency: SqmForm['latency'], iqdiscOpts: string | undefined): number | null {
  if (latency !== 'custom') return cakeTargetMs(`rtt ${latencyTargets[latency].rtt ?? '100ms'}`);
  const rtt = cakeEffect(words(iqdiscOpts)).rtt;
  return cakeTargetMs((RTT_PRESETS as readonly string[]).includes(rtt) ? rtt : `rtt ${rtt}`);
}

export type SqmErrors = Partial<Record<'downloadMbit' | 'uploadMbit' | 'multiQueue' | 'rwndClamp', string>> & VaryingErrors;

/** The page's form and its checks, which need the queue as saved (`data`). */
export function sqmFormSchema(data: SqmData): z.ZodType<SqmForm, SqmForm> {
  return sqmFields.superRefine((f, ctx) => {
    const e: SqmErrors = {};
    for (const key of ['downloadMbit', 'uploadMbit'] as const) {
      // with Smart Queue off, a speed is checked when it's written: a new
      // queue's, or one that changed. sqm takes 0 or a word for "don't shape",
      // and the automatic choices go with the speed.
      if (!f.enabled && f.section !== undefined && kbit(f[key]) === kbit(data.form[key])) continue;
      const v = Number(f[key]);
      if (!Number.isFinite(v) || v <= 0) e[key] = tx('sqm', 'speed.error.missing');
      else if (kbit(f[key]) < 1) e[key] = tx('sqm', 'speed.error.tooSlow');
      else if (v > 10_000) e[key] = tx('sqm', 'speed.error.tooFast');
    }
    // the kernel refuses a multi-queue CAKE that estimates the line's speed,
    // and the download then goes unshaped
    if (
      f.enabled &&
      usesMultiQueue(kbit(f.downloadMbit), f.multiQueue, data.pppoe !== undefined, data.priority) &&
      words(data.iqdiscOpts).includes('autorate-ingress')
    ) {
      e.multiQueue = tx('sqm', 'model.multiQueueCAKECantAdaptToThe');
    }
    // an allowance works only below the download's latency target: one chosen
    // now, or a latency target changed under it; one saved so before (by hand)
    // that nothing here changed only gets a note (./rtt-settings.tsx)
    const was = data.form;
    if (f.rttTrack && (f.rwndClamp !== was.rwndClamp || f.latency !== was.latency || f.rttTrack !== was.rttTrack)) {
      const tooHigh = rwndTooHigh(f.rwndClamp, downloadTargetMs(f.latency, data.iqdiscOpts));
      if (tooHigh !== undefined) e.rwndClamp = tooHigh;
    }
    Object.assign(e, varyingErrors(f, was));
    for (const [path, message] of Object.entries(e)) ctx.addIssue({ code: 'custom', path: [path], message });
  });
}

/** CAKE keywords a save replaces in one direction's opts, and what it puts in their place */
interface OptsEdit {
  managed: string[];
  wanted: string[];
}

/**
 * The changes that save the form. Only what changed is written, so keywords,
 * options and choices set in LuCI stay as they are unless their own setting
 * changed. The automatic choices that go with the download speed (multi-queue,
 * CAKE taking GRO packets whole) and Low upload memory, which goes with the
 * upload speed, are written when the speed change changes what they give.
 * A new queue gets everything.
 */
export function toChanges(f: SqmForm, data: SqmData): Change[] {
  const was = data.form;
  const isNew = f.section === undefined;
  const changed = (key: keyof SqmForm): boolean => isNew || f[key] !== was[key];
  const download = kbit(f.downloadMbit);
  const upload = kbit(f.uploadMbit);
  const wasDownload = kbit(was.downloadMbit);
  const wasUpload = kbit(was.uploadMbit);
  const values: Record<string, string> = {};
  const unset: string[] = [];

  if (changed('enabled')) values['enabled'] = f.enabled ? '1' : '0';
  if (changed('device') || !data.interfaceSet) values['interface'] = f.device;
  if (isNew || download !== wasDownload) values['download'] = String(download);
  if (isNew || upload !== wasUpload) values['upload'] = String(upload);
  if (changed('prioritise')) {
    values['qdisc'] = 'cake';
    values['script'] = f.prioritise ? 'layer_cake.qos' : 'piece_of_cake.qos';
  }
  // Automatic's threshold goes with the line: PPPoE or not (./multi-queue.ts)
  const pppoeLine = data.pppoe !== undefined;
  const multiQueue = usesMultiQueue(download, f.multiQueue, pppoeLine, data.priority);
  if (changed('multiQueue') || multiQueue !== usesMultiQueue(wasDownload, f.multiQueue, pppoeLine, data.priority))
    values['use_mq'] = multiQueue ? '1' : '0';
  // the upload stays one CAKE, as the hint says (./multi-queue.ts): first
  // boot set use_mq_egress on the queues it found, and where it's unset
  // the upload follows use_mq
  if (isNew) values['use_mq_egress'] = '0';

  const iq: OptsEdit = { managed: [], wanted: [] };
  const eq: OptsEdit = { managed: [], wanted: [] };
  // the keywords set in both directions' opts
  const both = (managed: string[], wanted: string[]): void => {
    for (const o of [iq, eq]) {
      o.managed.push(...managed);
      o.wanted.push(...wanted);
    }
  };
  const preset: LinkPresetDef | undefined = f.link === 'custom' ? undefined : linkPresets[f.link];
  if (changed('link') && preset !== undefined) {
    values['linklayer'] = preset.linklayer;
    values['overhead'] = presetOverhead(preset, f.device);
    // LuCI keeps tcMPU only in its advanced link-layer mode
    if (preset.mpu !== undefined) Object.assign(values, { tcMPU: preset.mpu, linklayer_advanced: '1' });
    // a preset without an mpu: sqm's default (none)
    else if (data.mpu !== undefined) unset.push('tcMPU');
    // CAKE's own compensation, where LuCI chose tc's size table or HTB's
    if (!CAKE_LLAM.includes(str(data.queue, 'linklayer_adaptation_mechanism'))) unset.push('linklayer_adaptation_mechanism');
    both(['ptm'], preset.ptm === true ? ['ptm'] : []);
  } else if (
    changed('device') &&
    preset !== undefined &&
    presetOverhead(preset, f.device) !== presetOverhead(preset, was.device)
  ) {
    // onto or off a PPPoE session's own device: the preset's figure there
    values['overhead'] = presetOverhead(preset, f.device);
  }
  if (changed('latency') && f.latency !== 'custom') {
    const rtt = latencyTargets[f.latency].rtt;
    both(RTT, rtt === undefined ? [] : ['rtt', rtt]);
  }
  if (changed('perDevice')) {
    iq.managed.push(...(f.perDevice ? FAIR_INGRESS : FAIR_INGRESS_OFF));
    eq.managed.push(...FAIR_EGRESS);
    if (f.perDevice) {
      iq.wanted.push(...FAIR_INGRESS);
      eq.wanted.push(...FAIR_EGRESS);
    }
  }
  // CAKE taking GRO packets whole: when the speed change changes what the
  // choice gives, and the download's opts don't already say so
  const whole = takesWhole(download, data.whole, data.priority);
  if (
    (isNew || whole !== takesWhole(wasDownload, data.whole, data.priority)) &&
    whole !== words(data.iqdiscOpts).includes('no-split-gso')
  ) {
    iq.managed.push(...GSO);
    if (whole) iq.wanted.push('no-split-gso');
  }
  // Low's limit goes with the upload speed; OpenVPN's room with the speed and CAKE's rtt (gone where CAKE's own is as much)
  const newRtt = changed('latency') && f.latency !== 'custom';
  const target = f.latency === 'custom' ? undefined : latencyTargets[f.latency].rtt;
  const rtt = newRtt ? cakeRttMs(`rtt ${target ?? '100ms'}`) : cakeRttMs(data.eqdiscOpts);
  if (
    f.uploadMemory !== 'custom' &&
    (changed('uploadMemory') || (f.uploadMemory !== 'auto' && upload !== wasUpload) || (f.uploadMemory === 'vpn' && newRtt))
  ) {
    eq.managed.push('memlimit');
    const limit =
      f.uploadMemory === 'low'
        ? lowMemlimit(upload)
        : f.uploadMemory === 'vpn'
          ? rtt === null
            ? vpnRoom(upload)
            : vpnMemlimit(upload, rtt)
          : undefined;
    if (limit !== undefined) eq.wanted.push('memlimit', String(limit));
  }
  if (changed('ackFilter') && f.ackFilter !== 'custom') {
    eq.managed.push(...ACK_FILTER);
    if (f.ackFilter === 'on') eq.wanted.push('ack-filter');
  }

  for (const [key, edit, current] of [
    ['iqdisc_opts', iq, data.iqdiscOpts],
    ['eqdisc_opts', eq, data.eqdiscOpts],
  ] as const) {
    if (edit.managed.length === 0) continue;
    const opts = withOpts(current, edit.managed, edit.wanted);
    if (opts === words(current).join(' ')) continue;
    if (opts !== '') {
      values[key] = opts;
      // LuCI shows these options only in its advanced mode
      for (const mode of ['qdisc_advanced', 'qdisc_really_really_advanced'])
        if (str(data.queue, mode) !== '1') values[mode] = '1';
    } else if (current !== undefined) {
      unset.push(key);
    }
  }

  if (changed('restoreDscp') || (f.restoreDscp && changed('prioritise'))) {
    const dscp = sqmDscpOptions(f.restoreDscp, f.prioritise, was.restoreDscp);
    Object.assign(values, dscp.set);
    // LuCI keeps these only in its advanced mode: without it, its next save drops them
    if (Object.keys(dscp.set).length > 0 && str(data.queue, 'qdisc_advanced') !== '1') values['qdisc_advanced'] = '1';
    unset.push(...dscp.unset.filter((key) => data.squash[key] !== undefined));
  }

  // milkflint.cake in one go: each option only when its setting changed
  const cake: Record<string, string | undefined> = {
    ...(changed('restoreDscp') ? { dscp_restore: f.restoreDscp ? '1' : undefined } : {}),
    ...(changed('multiQueue') ? { multi_queue: multiQueueValue(f.multiQueue) } : {}),
    ...rttOptions(f, was, isNew),
  };
  // Traffic priorities on: a queue made or moved here is still the one it sorts. Which of several is the
  // internet's isn't guessed, as on its own page.
  const edits: QueueEdits = { values, unset, cake };
  const managed =
    data.priorities.on && !data.priorities.several
      ? manageQueue(data, edits, { on: true, queue: { name: f.section ?? 'wan', device: f.device, isNew } })
      : {};
  const changes: Change[] = [];
  if (isNew) changes.push({ op: 'add', config: 'sqm', type: 'queue', name: 'wan', values });
  else changes.push(...queueChanges(f.section, edits));
  changes.push(...varyingChanges(f, was, f.section ?? 'wan', isNew));
  changes.push(...sectionChanges('milkflint', data.milkflint, 'priorities', managed));
  changes.push(...sectionChanges('milkflint', data.milkflint, 'cake', cake));
  if (f.offloadOff) changes.push(...hardwareOffloadOff(data));
  return changes;
}

/** The edits to a queue that's there. */
export function queueChanges(name: string | undefined, { values, unset }: QueueEdits): Change[] {
  if (name === undefined) return [];
  const changes: Change[] = [];
  if (Object.keys(values).length > 0) changes.push({ op: 'set', config: 'sqm', section: name, values });
  if (unset.length > 0) changes.push({ op: 'unset', config: 'sqm', section: name, options: unset });
  return changes;
}

/** The queue's own multi-queue, changed on its own by another page. */
export function multiQueueEdits(data: SqmData, { values, cake }: QueueEdits, choice: MultiQueue): void {
  const download = kbit(data.form.downloadMbit);
  values['use_mq'] = usesMultiQueue(download, choice, data.pppoe !== undefined, data.priority) ? '1' : '0';
  cake['multi_queue'] = multiQueueValue(choice);
}

/** Hardware offloading only: CAKE and the priorities still see software-offloaded packets. */
export function hardwareOffloadOff(data: SqmData): Change[] {
  return data.offloading === undefined
    ? []
    : [{ op: 'set', config: 'firewall', section: data.offloading.section, values: { flow_offloading_hw: '0' } }];
}

/**
 * The internet's queue moved to another device, as the Internet page does
 * when the connection goes to or from PPPoE: its interface, and the overhead
 * a link preset has there. Custom link options stay as they are.
 */
export function queueMove(queue: Section, device: string): Record<string, string> {
  const values: Record<string, string> = { interface: device };
  const { link } = presetOf(queue, str(queue, 'interface') ?? device);
  if (link === 'custom') return values;
  const overhead = presetOverhead(linkPresets[link], device);
  if (overhead !== (str(queue, 'overhead') ?? '0')) values['overhead'] = overhead;
  return values;
}
