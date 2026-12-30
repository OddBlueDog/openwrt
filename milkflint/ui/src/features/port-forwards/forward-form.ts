import { tx } from '@/i18n/core';
// A port forward's form (fw4 redirect, DNAT from the internet zone): its
// schema, which needs the firewall's data (the device's network, the
// forwards it would clash with), the form as a forward holds it, and the
// UCI changes it saves. The sheet that edits it is forward-sheet.tsx.
import { z } from 'zod';
import type { Change } from '@/lib/api/uci';
import { keepAddressChanges } from '../clients/reservations';
import { type FirewallData, forwardTargets, homeNetworksOf, reservedOther, unreservedDevice, zoneForIp } from '../firewall/api';
import { splitList } from '../firewall/forms';
import {
  changedValues,
  editSection,
  isAddress,
  isDmz,
  isIpv4,
  isLocalName,
  isShortName,
  lanZone,
  portError,
  portsOverlap,
  protosOverlap,
  type Redirect,
  type Values,
  wanZone,
} from '../firewall/model';

/** The value of the device field that means the router itself. */
export const ROUTER = '@router';

export const protos = ['tcp udp', 'tcp', 'udp'] as const;
export type Proto = (typeof protos)[number];
export const protoLabels: Record<Proto, string> = {
  get 'tcp udp'(): string {
    return tx('port-forwards', 'sheet.proto.both');
  },
  tcp: 'TCP',
  udp: 'UDP',
};

/** Well-known services: they fill in the name, protocol and port. */
export const presets: readonly { label: string; name: string; proto: Proto; port: string }[] = [
  { label: 'Minecraft', name: 'Minecraft', proto: 'tcp', port: '25565' },
  { label: 'Minecraft Bedrock', name: 'Minecraft Bedrock', proto: 'udp', port: '19132' },
  { label: 'Plex', name: 'Plex', proto: 'tcp', port: '32400' },
  {
    get label(): string {
      return tx('port-forwards', 'sheet.preset.webServer');
    },
    name: 'Web server',
    proto: 'tcp',
    port: '443',
  },
  { label: 'WireGuard', name: 'WireGuard', proto: 'udp', port: '51820' },
  { label: 'Home Assistant', name: 'Home Assistant', proto: 'tcp', port: '8123' },
];

/** The router's own services: a forward to the router on these ports opens them, its login among them. */
const routerServices: readonly { port: string; label: string }[] = [
  { port: '22', label: 'SSH' },
  { port: '53', label: 'DNS' },
  {
    port: '80',
    get label(): string {
      return tx('port-forwards', 'sheet.service.web');
    },
  },
  {
    port: '443',
    get label(): string {
      return tx('port-forwards', 'sheet.service.web');
    },
  },
];

/** Which of the router's services a forward reaches: none for a device, or while its port isn't valid yet. */
export function servicesReached(f: ForwardForm): string[] {
  const port = f.intPort === '' ? f.extPort : f.intPort;
  if (f.ip !== ROUTER || f.dmz || portError(port) !== undefined) return [];
  return [...new Set(routerServices.filter((s) => portsOverlap(s.port, port)).map((s) => s.label))];
}

const forwardFields = z.object({
  name: z.string(),
  proto: z.enum(protos),
  extPort: z.string(),
  /** a device's IPv4 address, or ROUTER */
  ip: z.string(),
  /** typing an address instead of picking a device */
  manual: z.boolean(),
  intPort: z.string(),
  srcIp: z.string(),
  reflection: z.boolean(),
  dmz: z.boolean(),
  dmzConfirmed: z.boolean(),
  /** ticked: forward to the router's own services anyway (servicesReached) */
  routerConfirmed: z.boolean(),
  src: z.string(),
  /** reserve the device's address (when it has none) */
  reserve: z.boolean(),
});

export type ForwardForm = z.infer<typeof forwardFields>;

/** The form's checks for this forward (`original`, undefined for a new one) against the firewall as loaded. */
export function forwardFormSchema(original: Redirect | undefined, data: FirewallData): z.ZodType<ForwardForm, ForwardForm> {
  return forwardFields.superRefine((f, ctx) => {
    const e: Partial<Record<keyof ForwardForm, string>> = {};
    if (!isShortName(f.name)) e.name = tx('port-forwards', 'sheet.error.name');
    if (f.ip === '') e.ip = tx('port-forwards', 'sheet.error.noDevice');
    else if (f.ip !== ROUTER && (!isIpv4(f.ip) || zoneForIp(data, f.ip) === undefined))
      e.ip = tx('port-forwards', 'sheet.error.address');
    else if (f.ip === data.routerIp || data.networks.some((n) => n.ipv4?.address === f.ip))
      e.ip = tx('port-forwards', 'sheet.error.isRouter');
    // every port to the router: its login, DNS and the rest, accepted from wherever the forward comes from
    if (f.dmz && f.ip === ROUTER) e.dmz = tx('port-forwards', 'sheet.error.routerDmz');
    if (servicesReached(f).length > 0 && !f.routerConfirmed) e.routerConfirmed = tx('port-forwards', 'sheet.error.confirm');
    if (!f.dmz) {
      const ext = portError(f.extPort);
      if (ext !== undefined) e.extPort = ext;
      const int = f.intPort === '' ? undefined : portError(f.intPort);
      if (int !== undefined) e.intPort = int;
      if (ext === undefined) {
        const clash = data.cfg.redirects.find(
          (o) =>
            o.section !== original?.section &&
            o.enabled &&
            o.src === f.src &&
            o.target === 'DNAT' &&
            (isDmz(o)
              ? false
              : o.srcDport !== undefined && portsOverlap(o.srcDport, f.extPort) && protosOverlap(o.proto, f.proto.split(' '))),
        );
        if (clash !== undefined)
          e.extPort = tx('port-forwards', 'forwardForm.alreadyForwardedBy', { value: clash.name ?? clash.label });
      }
    } else if (!f.dmzConfirmed) {
      e.dmzConfirmed = tx('port-forwards', 'sheet.error.confirm');
    }
    const from = splitList(f.srcIp);
    if (from.length > 1) e.srcIp = tx('port-forwards', 'sheet.error.severalFrom');
    else if (from[0] !== undefined && !isAddress(from[0]))
      e.srcIp = tx('port-forwards', 'sheet.error.badFrom', { value: from[0] });
    for (const [path, message] of Object.entries(e)) ctx.addIssue({ code: 'custom', path: [path], message });
  });
}

export function toProto(p: readonly string[]): Proto {
  if (p.length === 1 && (p[0] === 'tcp' || p[0] === 'udp')) return p[0];
  return 'tcp udp';
}

export function formOf(r: Redirect | undefined, data: FirewallData): ForwardForm {
  const src = wanZone(data.cfg)?.name ?? 'wan';
  if (r === undefined) {
    return {
      name: '',
      proto: 'tcp udp',
      extPort: '',
      ip: '',
      manual: false,
      intPort: '',
      srcIp: '',
      reflection: true,
      dmz: false,
      dmzConfirmed: false,
      routerConfirmed: false,
      src,
      reserve: true,
    };
  }
  const ip = r.destIp ?? ROUTER;
  return {
    name: r.name ?? '',
    proto: toProto(r.proto),
    extPort: r.srcDport ?? '',
    ip,
    manual: ip !== ROUTER && !forwardTargets(data).some((d) => d.ip === ip),
    intPort: r.destPort ?? r.srcDport ?? '',
    srcIp: r.srcIp.join(' '),
    reflection: r.reflection,
    dmz: isDmz(r),
    dmzConfirmed: isDmz(r),
    routerConfirmed: false,
    src: r.src ?? src,
    // offered: the forward is there, and works, without it
    reserve: false,
  };
}

/** The zone a forward to `ip` leads to; undefined: the router itself. */
function destOf(ip: string, data: FirewallData): string | undefined {
  return ip === ROUTER ? undefined : (zoneForIp(data, ip) ?? lanZone(data.cfg)?.name ?? 'lan');
}

/**
 * fw4 reflects only into `dest` by default: the LAN too when it may reach
 * the VLAN a forward leads to.
 */
function reflectionZones(f: ForwardForm, data: FirewallData): string[] | undefined {
  const dest = destOf(f.ip, data);
  const lan = lanZone(data.cfg);
  if (!f.reflection || dest === undefined || lan?.enabled !== true || dest === lan.name) return undefined;
  const reached =
    data.cfg.defaults.forward === 'ACCEPT' ||
    data.cfg.forwardings.some((fw) => fw.enabled && fw.src === lan.name && fw.dest === dest);
  return reached ? [dest, lan.name] : undefined;
}

function valuesOf(f: ForwardForm, data: FirewallData): Values {
  return {
    name: f.name.trim(),
    src: f.src,
    dest: destOf(f.ip, data),
    target: 'DNAT',
    proto: f.dmz ? 'all' : f.proto,
    src_dport: f.dmz ? undefined : f.extPort,
    dest_ip: f.ip === ROUTER ? undefined : f.ip,
    dest_port: f.dmz ? undefined : f.intPort === '' ? f.extPort : f.intPort,
    // one address or network: fw4 takes no list here, unlike in rules
    src_ip: f.srcIp.trim() === '' ? undefined : f.srcIp.trim(),
    reflection: f.reflection ? undefined : '0',
  };
}

/** What an edit of a forward that's there changed, and what fw4 takes from those options when it isn't set. */
function editedValues(f: ForwardForm, original: Redirect, data: FirewallData): Values {
  const was = formOf(original, data);
  const values = valuesOf(f, data);
  const changed = changedValues(values, valuesOf(was, data));
  // without a dest_port, the device's port is the internet port
  if ('src_dport' in changed) changed['dest_port'] = values['dest_port'];
  // without a dest, the zone is the address's
  const moved = f.ip !== was.ip && values['dest'] !== (original.dest ?? destOf(was.ip, data));
  if (f.ip !== was.ip) changed['dest'] = values['dest'];
  // a reflection_zone of LuCI's stays until this makes it another forward
  if (moved || f.reflection !== was.reflection) changed['reflection_zone'] = reflectionZones(f, data);
  return changed;
}

export function forwardChanges(f: ForwardForm, original: Redirect | undefined, data: FirewallData): Change[] {
  const toRouter = f.ip === ROUTER;
  const section = original === undefined ? undefined : data.sections.find((s) => s['.name'] === original.section);
  // gone since the editor opened (see Opened)
  if (original !== undefined && section === undefined) return [];
  const changes = editSection(
    'redirect',
    section,
    original === undefined
      ? { ...valuesOf(f, data), reflection_zone: reflectionZones(f, data) }
      : editedValues(f, original, data),
  );
  const device = toRouter ? undefined : unreservedDevice(data, f.ip);
  // never a second section with an address something else has reserved: dnsmasq wouldn't start
  if (f.reserve && device !== undefined && reservedOther(data, f.ip, device.mac) === undefined) {
    // as All devices fixes an address: its fixed address on that network, or a new one there
    const name = device.name === undefined || !isLocalName(device.name) ? undefined : device.name;
    changes.push(...keepAddressChanges(device.mac, device.hosts, f.ip, homeNetworksOf(data), name));
  }
  return changes;
}
