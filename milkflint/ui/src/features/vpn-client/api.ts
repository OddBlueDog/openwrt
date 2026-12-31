// What the VPN client page reads: OpenWrt's config for every tunnel (its
// interface, a WireGuard tunnel's peer, an OpenVPN tunnel's instance, their
// routing rules, firewall sections and Smart Queues) and the sites that go
// direct; the guest and VLAN networks there are; and the devices the router
// knows, to pick from. A site taken off the list needs nothing more from
// here: the router flushes the sets itself (features/vpn's vpn-direct),
// however the list changed.
import { readAwg } from '@/lib/api/amneziawg';
import {
  getHostHints,
  getInterfaces,
  getLeases,
  ipToInt,
  liveRanges,
  type NetworkInterface,
  prefixLength,
} from '@/lib/api/network';
import { bool, emptyIfMissing, getConfig, list, missingConfig, type Section, str } from '@/lib/api/uci';
import { getOpenvpnConfig, getOvpnStatus, NO_OVPN } from '@/lib/api/openvpn';
import { getWgStatus, type WgStatus } from '@/lib/api/wireguard';
import { lanZone, parseFirewall, wanZone } from '../firewall/model';
import { EXTRA_IDS, type ExtraId, extraLabels } from '../networks';
import { isSubnetShaper } from '../wifi-guest/guest';
import { type AdGuardStatus, getAdGuardStatus } from '../adguardhome/api';
import { homeDhcp, readDeviceDns, splitAddresses } from '../dns/device-dns';
import { sectionToProfile } from './profiles';
import {
  blankTunnel,
  type ClientData,
  DEFAULT_PORT,
  homeDevices,
  labelOf,
  MAX_LABEL,
  presentTunnels,
  type TunnelForm,
  type Who,
} from './model';
import {
  DIRECT_DNS,
  freeSlot,
  isVpnShaper,
  kindOfName,
  LEGACY_META,
  LEGACY_SKIP,
  markSection,
  ORDER_SECTION,
  peerType,
  pointerOption,
  PROFILE_TYPE,
  PROFILES_POINTER,
  queueSection,
  slotOfMark,
  TUNNEL_META_TYPE,
} from './sections';

/** Which way a tunnel's devices' lookups go with AdGuard Home on (its monitor sends one tunnel's through it when the DNS page has servers of its own). */
function aghPath(agh: AdGuardStatus | undefined, milkflint: readonly Section[]): ClientData['adguard'] {
  if (agh?.installed !== true || agh.enabled !== true || agh.mode === 'ap') return undefined;
  const mode = str(
    milkflint.find((s) => s['.name'] === 'dns'),
    'mode',
  );
  return mode === 'static' || mode === 'encrypted' ? 'tunnel' : 'automatic';
}

/** The sites that go direct as the router has them: dhcp.wg_out_direct's domain list, LuCI's additions included. */
export function directOf(dhcp: readonly Section[]): string[] {
  return list(
    dhcp.find((s) => s['.name'] === DIRECT_DNS),
    'domain',
  );
}

const WHO: readonly Who[] = ['all', 'only', 'except', 'none'];

/** The tunnels in the order milkflint.vpn_tunnels gives, then the rest by slot. */
function inOrder(names: readonly string[], order: readonly string[], slots: ReadonlyMap<string, number>): string[] {
  const rank = (n: string): number => {
    const i = order.indexOf(n);
    return i === -1 ? order.length + (slots.get(n) ?? 99) : i;
  };
  return [...names].sort((a, b) => rank(a) - rank(b));
}

export async function loadClient(): Promise<ClientData> {
  const noWg: WgStatus = { installed: false, now: 0, interfaces: [], tunnel: null, nftset: false, tunnels: {} };
  const [network, firewall, sqm, milkflint, interfaces, status, ovpn, openvpn, leases, hints, agh, dhcp] = await Promise.all([
    getConfig('network'),
    getConfig('firewall'),
    getConfig('sqm').catch(missingConfig),
    getConfig('milkflint').catch(emptyIfMissing),
    getInterfaces().catch((): NetworkInterface[] => []),
    getWgStatus().catch(() => noWg),
    getOvpnStatus().catch(() => NO_OVPN),
    // undefined: no /etc/config/openvpn (no OpenVPN in the image)
    getOpenvpnConfig(),
    getLeases().catch(() => []),
    getHostHints().catch(() => ({})),
    getAdGuardStatus().catch(() => undefined),
    getConfig('dhcp').catch(emptyIfMissing),
  ]);
  const cfg = parseFirewall(firewall);
  const names = presentTunnels(network);

  // the internet port's queue, for a tunnel's rates
  const wanQueue = sqm?.find(
    (s) => s['.type'] === 'queue' && !isSubnetShaper(str(s, 'interface')) && !isVpnShaper(str(s, 'interface')),
  );
  const mbit = (s: Section | undefined, option: string): number => Number(str(s, option) ?? '0') / 1000;
  const wanRates =
    wanQueue !== undefined && bool(wanQueue, 'enabled') && mbit(wanQueue, 'download') > 0 && mbit(wanQueue, 'upload') > 0
      ? { down: mbit(wanQueue, 'download'), up: mbit(wanQueue, 'upload') }
      : undefined;

  const labels = extraLabels(milkflint);
  const wanName = wanZone(cfg)?.name ?? 'wan';
  const guestZones = EXTRA_IDS.filter((id) => cfg.zones.some((z) => z.name === id)).map((id) => ({
    id,
    label: labels[id],
    noInternet: !cfg.forwardings.some((f) => f.enabled && f.src === id && f.dest === wanName),
  }));

  const lanSection = network.find((s) => s['.type'] === 'interface' && s['.name'] === 'lan');
  const [lanIp = '', lanCidr] = (list(lanSection, 'ipaddr')[0] ?? '').split('/');
  const lanInt = ipToInt(lanIp);
  // every other network's live addresses: a tunnel's own is told apart by its name
  const taken = liveRanges(interfaces, (name) => name === 'lan' || name === 'loopback');
  const lan =
    lanInt === undefined
      ? undefined
      : { ip: lanInt, prefix: lanCidr !== undefined ? Number(lanCidr) : prefixLength(str(lanSection, 'netmask')) };
  // every address the router has, to leave its own bridges and internet port out of the devices
  const own = [
    ...(lanInt === undefined ? [] : [lanInt]),
    ...interfaces.flatMap((i) => (i['ipv4-address'] ?? []).flatMap((a) => ipToInt(a.address) ?? [])),
  ];
  const base = { wanRates, sqm: sqm !== undefined };

  // each tunnel's slot from its rules' mark; one without (made in LuCI, say) takes the lowest free
  const slots = new Map<string, number>();
  for (const n of names) {
    const via = network.find((s) => s['.name'] === `${n}_via`);
    const slot = slotOfMark(str(via, 'mark'));
    if (slot !== undefined && ![...slots.values()].includes(slot)) slots.set(n, slot);
  }
  for (const n of names) if (!slots.has(n)) slots.set(n, freeSlot(slots.values()));

  const order = list(
    milkflint.find((s) => s['.name'] === ORDER_SECTION),
    'order',
  );
  const peerSections: Record<string, string> = {};
  const tunnels = inOrder(names, order, slots).map((name): TunnelForm => {
    const kind = kindOfName(name);
    const iface = network.find((s) => s['.type'] === 'interface' && s['.name'] === name);
    const ovpnSection = openvpn?.find((s) => s['.type'] === 'openvpn' && s['.name'] === name);
    const on =
      iface !== undefined &&
      !bool(iface, 'disabled') &&
      (kind === 'wireguard' || bool(ovpnSection, 'enabled') || bool(ovpnSection, 'enable'));
    // while it's on, a part turned off elsewhere counts as not there; while it's off, the page turned them all off
    const hasFw = (sname: string): boolean => {
      const s = firewall.find((x) => x['.name'] === sname);
      return s !== undefined && (!on || bool(s, 'enabled', true));
    };
    const hasRule = (sname: string): boolean => {
      const s = network.find((x) => x['.name'] === sname);
      return s !== undefined && (!on || !bool(s, 'disabled'));
    };
    const meta =
      milkflint.find((s) => s['.type'] === TUNNEL_META_TYPE && s['.name'] === name) ??
      // wg_out's DNS from before there were several tunnels
      (name === 'wg_out' ? milkflint.find((s) => s['.name'] === LEGACY_META) : undefined);
    const peer = network.find((s) => s['.type'] === peerType(name));
    if (peer !== undefined) peerSections[name] = peer['.name'];
    const queue = sqm?.find((s) => s['.type'] === 'queue' && s['.name'] === queueSection(name));
    // The page turns the queue off with the tunnel, and the tunnel's zone too.
    // With the zone still on, the tunnel was turned off elsewhere, and a queue
    // that's off was turned off by hand. A save takes such a queue away: left
    // there, it would pass for one that went off with its tunnel. Without the
    // zone nobody can tell, and it counts as the page's (its rates are kept).
    const zone = firewall.find((s) => s['.type'] === 'zone' && s['.name'] === name);
    const offHere = !on && (zone === undefined || !bool(zone, 'enabled', true));
    const t = blankTunnel(kind, name, slots.get(name) ?? 1, base);

    // who it names: as the page wrote it (milkflint.<tunnel>), else as the rules say (an older save, LuCI)
    const metaWho = str(meta, 'who');
    let who: Who;
    let macs: string[];
    let guests: ExtraId[];
    if (meta?.['.type'] === TUNNEL_META_TYPE && WHO.includes(metaWho as Who)) {
      who = metaWho as Who;
      macs = who === 'only' || who === 'except' ? list(meta, 'macs').map((m) => m.toLowerCase()) : [];
      guests = list(meta, 'guests').filter((g): g is ExtraId => guestZones.some((z) => z.id === g));
    } else {
      const markLan = firewall.find((s) => s['.name'] === markSection(name, 'lan'));
      const lanMacs = list(markLan, 'src_mac').map((m) => m.toLowerCase());
      const negated = lanMacs.filter((m) => m.startsWith('!')).map((m) => m.slice(1));
      const skip = name === 'wg_out' ? firewall.find((s) => s['.name'] === LEGACY_SKIP) : undefined;
      const skipped = hasFw(LEGACY_SKIP) && skip !== undefined ? list(skip, 'src_mac').map((m) => m.toLowerCase()) : [];
      if (!hasFw(markSection(name, 'lan'))) {
        who = 'none';
        macs = [];
      } else if (negated.length > 0 || skipped.length > 0) {
        who = 'except';
        macs = [...new Set([...negated, ...skipped])];
      } else if (lanMacs.length > 0) {
        who = 'only';
        macs = lanMacs;
      } else {
        who = 'all';
        macs = [];
      }
      guests = guestZones.map((g) => g.id).filter((id) => hasFw(markSection(name, id)));
    }

    const read: TunnelForm = {
      ...t,
      label: meta?.['.type'] === TUNNEL_META_TYPE ? (str(meta, 'label') ?? '') : '',
      enabled: on,
      awg: readAwg(iface),
      privateKey: str(iface, 'private_key') ?? '',
      addresses: kind === 'wireguard' ? list(iface, 'addresses') : [],
      // OpenVPN's: the page's own, which ovpn-event sets the device to (else what fits on the line)
      mtu:
        kind === 'wireguard' ? (str(iface, 'mtu') ?? '') : meta?.['.type'] === TUNNEL_META_TYPE ? (str(meta, 'mtu') ?? '') : '',
      publicKey: str(peer, 'public_key') ?? '',
      presharedKey: str(peer, 'preshared_key') ?? '',
      endpointHost: str(peer, 'endpoint_host') ?? '',
      endpointPort: str(peer, 'endpoint_port') ?? DEFAULT_PORT,
      // unset is none, as saved when the field is emptied (new tunnels get 25 written)
      keepalive: str(peer, 'persistent_keepalive') ?? '',
      ovpnConfig: str(ovpnSection, 'config') ?? '',
      ovpnServer: str(meta, 'server') ?? '',
      ovpnAuth: str(ovpnSection, 'username') !== undefined,
      username: str(ovpnSection, 'username') ?? '',
      password: str(ovpnSection, 'password') ?? '',
      ovpnKeyPassword: str(ovpnSection, 'cert_password') !== undefined,
      keyPassword: str(ovpnSection, 'cert_password') ?? '',
      who,
      macs,
      guests,
      killSwitch: hasRule(`${name}_kill`),
      // an existing tunnel made before this setting existed has no section for it yet
      useVpnDns: meta !== undefined && bool(meta, 'use_vpn_dns', true),
      dns: list(meta, 'dns'),
      shaper: queue !== undefined && (offHere || bool(queue, 'enabled')),
      downMbit: queue === undefined ? t.downMbit : String(mbit(queue, 'download')),
      upMbit: queue === undefined ? t.upMbit : String(mbit(queue, 'upload')),
    };
    // one set up before tunnels had settings of their own (or in LuCI) takes
    // the name the page shows it by, which its next save keeps: a long
    // server name cut to fit, so the sheet saves without a rename
    if (meta?.['.type'] === TUNNEL_META_TYPE) return read;
    const label = labelOf(read);
    return { ...read, label: label.length > MAX_LABEL ? `${label.slice(0, MAX_LABEL - 1)}…` : label };
  });

  const profiles = milkflint.filter((s) => s['.type'] === PROFILE_TYPE).map((s) => sectionToProfile(s, { guestZones, ...base }));
  const pointer = milkflint.find((s) => s['.name'] === PROFILES_POINTER);
  // each WireGuard tunnel's profile, when its pointer names one that's there
  const actives = Object.fromEntries(
    tunnels.map((t) => {
      const id = str(pointer, pointerOption(t.name));
      return [t.name, t.kind === 'wireguard' ? profiles.find((p) => p.id === id)?.id : undefined];
    }),
  );

  return {
    installed: status.installed,
    amneziawg: status.amneziawg,
    openvpn: ovpn.installed && openvpn !== undefined,
    tunnels,
    direct: directOf(dhcp),
    peerSections,
    present: { network, firewall, sqm, milkflint, dhcp, openvpn },
    wanZone: wanName,
    lanZone: lanZone(cfg)?.name ?? 'lan',
    guestZones,
    devices: homeDevices(leases, hints, lan, own),
    sqm: sqm !== undefined,
    wanRates,
    lan,
    taken,
    adguard: aghPath(agh, milkflint),
    deviceDns: splitAddresses(readDeviceDns(homeDhcp(dhcp)).ipv4),
    profiles,
    actives,
    nftset: status.nftset === true,
  };
}
