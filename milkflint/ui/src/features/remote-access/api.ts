// What the Remote access page reads: OpenWrt's config for the WireGuard
// interface and its peers, OpenVPN's server and its devices
// (/etc/config/openvpn), both servers' firewall sections, MilkFlint's for the
// address devices use, and from the router itself the WireGuard server's
// public key, the internet port's addresses, the UDP ports in use and
// whether OpenVPN is in the image.
import { readAwg } from '@/lib/api/amneziawg';
import { getInterfaces, ipToInt, liveRanges, type NetworkInterface, prefixLength } from '@/lib/api/network';
import { getOpenvpnConfig, getOvpnStatus, NO_OVPN } from '@/lib/api/openvpn';
import { bool, emptyIfMissing, getConfig, list, type Section, str } from '@/lib/api/uci';
import { loadUplinkSources, resolveUplinks } from '@/lib/api/uplinks';
import { portsInUse } from '@/lib/api/ports';
import { getWgStatus, publicKeyOf, type WgStatus } from '@/lib/api/wireguard';
import { entriesFrom } from '../ddns/model';
import { interceptOn } from '../dns/intercept';
import { lanZone, parseFirewall, wanZone } from '../firewall/model';
import { extraLabels, extraZones, isExtraNetwork } from '../networks';
import { vpnsOn } from '../vpn-running';
import {
  DEFAULT_PORT,
  freeAddress,
  isOvpnDevice,
  isTcpProto,
  managedPush,
  OVPN_DEFAULT_PORT,
  type OvpnDeviceForm,
  parseServer,
  type PeerForm,
  PREFIX,
  pushList,
  type Range,
  rangeOf,
  type ServerData,
  subnetOf,
  USUAL_TCP_PORTS,
} from './model';
import { extraForward, OVPN, PEER_TYPE, SERVER, SERVER_META, type ServerId } from './sections';

function inSubnet(ip: string, subnet: string): boolean {
  const [base = '', bits = '32'] = subnet.split('/');
  const a = ipToInt(ip);
  const b = ipToInt(base);
  if (a === undefined || b === undefined) return false;
  const size = 2 ** (32 - Number(bits));
  return Math.floor(a / size) === Math.floor(b / size);
}

function peerOf(s: Section, subnet: string): PeerForm {
  const ips = list(s, 'allowed_ips');
  // its own address: the first allowed IP in the tunnel's network (a /32)
  const own = ips.find((x) => inSubnet(x.split('/')[0] ?? '', subnet) && (x.split('/')[1] ?? '32') === '32');
  return {
    section: s['.name'],
    name: str(s, 'description') ?? '',
    ip: own?.split('/')[0] ?? '',
    otherIps: ips.filter((x) => x !== own),
    enabled: !bool(s, 'disabled'),
    publicKey: str(s, 'public_key') ?? '',
    privateKey: str(s, 'private_key') ?? '',
    presharedKey: str(s, 'preshared_key') ?? '',
  };
}

function ovpnDeviceOf(s: Section): OvpnDeviceForm {
  return { section: s['.name'], name: str(s, 'name') ?? '', ip: str(s, 'ip') ?? '', enabled: bool(s, 'enabled', true) };
}

export async function loadServer(): Promise<ServerData> {
  const noStatus: WgStatus = { installed: false, now: Date.now() / 1000, interfaces: [], tunnel: null, tunnels: {} };
  const [network, firewall, milkflint, openvpnConfig, interfaces, status, ovpnStatus, udpPorts, tcpPorts, ddnsSections] =
    await Promise.all([
      getConfig('network'),
      getConfig('firewall'),
      getConfig('milkflint').catch(emptyIfMissing),
      // undefined: no /etc/config/openvpn (no OpenVPN in the image)
      getOpenvpnConfig(),
      getInterfaces().catch((): NetworkInterface[] => []),
      getWgStatus().catch(() => noStatus),
      getOvpnStatus().catch(() => NO_OVPN),
      portsInUse('udp').catch((): number[] => []),
      // unknown: the ports the router usually has, so none of those is opened for OpenVPN by mistake
      portsInUse('tcp').catch((): number[] => USUAL_TCP_PORTS),
      getConfig('ddns').catch(emptyIfMissing),
    ]);
  const uplinkSources = await loadUplinkSources({ network, firewall });
  const uplinks = resolveUplinks(interfaces, uplinkSources, uplinkSources.health);
  const openvpn = openvpnConfig ?? [];
  const cfg = parseFirewall(firewall);
  const iface = network.find((s) => s['.type'] === 'interface' && s['.name'] === SERVER);
  const ovpn = openvpn.find((s) => s['.type'] === 'openvpn' && s['.name'] === OVPN);
  const ovpnIface = network.find((s) => s['.type'] === 'interface' && s['.name'] === OVPN);
  const meta = milkflint.find((s) => s['.name'] === SERVER_META);
  const on = iface !== undefined && !bool(iface, 'disabled');
  const ovpnOn = ovpn !== undefined && (bool(ovpn, 'enabled') || bool(ovpn, 'enable')) && !bool(ovpnIface, 'disabled');
  // the shared switches as the WireGuard server's sections have them, or OpenVPN's when it's the only one
  const base: ServerId | undefined = iface !== undefined ? SERVER : ovpn !== undefined ? OVPN : undefined;
  const baseOn = base === SERVER ? on : ovpnOn;
  // while it's on, a part turned off elsewhere counts as not there; while it's off, the page turned them all off
  const has = (name: string): boolean => {
    const s = firewall.find((x) => x['.name'] === name);
    return s !== undefined && (!baseOn || bool(s, 'enabled', true));
  };
  const zone = firewall.find((s) => s['.type'] === 'zone' && s['.name'] === (base ?? SERVER));
  const running = status.interfaces.find((i) => i.name === SERVER);

  const lanSection = network.find((s) => s['.type'] === 'interface' && s['.name'] === 'lan');
  const [lanIp = '', lanCidr] = (list(lanSection, 'ipaddr')[0] ?? '').split('/');
  const lanInt = ipToInt(lanIp);
  const lan: Range | undefined =
    lanInt === undefined
      ? undefined
      : { ip: lanInt, prefix: lanCidr !== undefined ? Number(lanCidr) : prefixLength(str(lanSection, 'netmask')) };
  // every other network's live addresses: the internet port's, the guest networks', another VPN's…
  const taken = liveRanges(interfaces, (name) => ['lan', 'loopback', SERVER, OVPN].includes(name));
  const labels = extraLabels(milkflint);
  const extras = extraZones(firewall).map((id) => ({
    id,
    label: labels[id],
    range: rangeOf(network.find((s) => s['.type'] === 'interface' && s['.name'] === id)),
  }));
  const wanName = wanZone(cfg)?.name ?? 'wan';
  const ddns = entriesFrom(ddnsSections)
    .filter((e) => e.hostname.trim() !== '')
    .map((e) => ({
      section: e.section,
      hostname: e.hostname.trim(),
      enabled: e.enabled,
      ipVersion: e.ipVersion,
      ipSource: e.ipSource,
      interfaceName: e.interfaceName,
    }));

  const port = str(iface, 'listen_port') ?? DEFAULT_PORT;
  const privateKey = str(iface, 'private_key') ?? '';
  // its IPv4 address; the rest (an IPv6 one, a second) are kept as they are
  const addresses = list(iface, 'addresses');
  const v4 = addresses.find((a) => ipToInt(a.split('/')[0] ?? '') !== undefined);
  const [address = '', bits] = (v4 ?? '').split('/');
  const ovpnNet = parseServer(str(ovpn, 'server'));
  const ovpnTcp = isTcpProto(str(ovpn, 'proto'));
  const ovpnPort = str(ovpn, 'port') ?? OVPN_DEFAULT_PORT;
  const ovpnUp = ovpnStatus.instances[OVPN]?.running === true;
  const data: ServerData = {
    installed: status.installed,
    amneziawg: status.amneziawg,
    exists: iface !== undefined,
    // its config is there even before MilkFlint's part of it answers
    ovpnInstalled: ovpnStatus.installed || openvpnConfig !== undefined,
    ovpnExists: ovpn !== undefined,
    form: {
      enabled: on,
      awg: readAwg(iface),
      address,
      prefix: bits !== undefined && /^\d+$/.test(bits) ? Number(bits) : PREFIX,
      extraAddresses: addresses.filter((a) => a !== v4),
      port,
      privateKey,
      peers: [],
      endpoint: str(meta, 'endpoint') ?? '',
      // a new server starts with both ways out
      internet: base === undefined || has(`${base}_wan`),
      lan: base === undefined || has(`${base}_lan`),
      // and no way into the guest and VLAN networks
      networks: base === undefined ? [] : extras.filter((x) => has(extraForward(base, x.id))).map((x) => x.id),
      admin: str(zone, 'input') === 'ACCEPT',
      between: str(zone, 'forward') === 'ACCEPT',
      ovpnEnabled: ovpnOn,
      ovpnPort,
      ovpnTcp,
      ovpnAddress: ovpnNet?.address ?? '',
      ovpnPrefix: ovpnNet?.prefix ?? PREFIX,
      ovpnExtraPush: pushList(ovpn).filter((p) => !managedPush(p)),
      ovpnDevices: openvpn.filter(isOvpnDevice).map(ovpnDeviceOf),
    },
    publicKey: running?.public_key ?? (privateKey === '' ? undefined : await publicKeyOf(privateKey).catch(() => undefined)),
    present: { network, firewall, milkflint, openvpn },
    wanZone: wanName,
    lanZone: lanZone(cfg)?.name ?? 'lan',
    lan,
    extras,
    taken,
    wan: {
      ipv4: uplinks.primaryV4?.ipv4,
      ipv6: uplinks.primaryV6?.ipv6 ?? uplinks.primaryV4?.ipv6,
      gateway: uplinks.primaryV4?.gateway,
      // 'static' when the provider gives a fixed address; DHCP and PPPoE addresses can change
      proto: uplinks.primaryV4?.proto,
    },
    wanIface: uplinks.primaryV4?.name,
    multiWan: uplinks.multiWan
      ? {
          enabled: true,
          strategy: uplinks.strategy ?? 'backup',
          ipv4Shared: uplinks.ipv4Shared,
          ipv4Links: uplinks.ipv4.map((u) => u.name),
          ipv6Links: uplinks.ipv6.map((u) => u.name),
        }
      : undefined,
    ddns,
    uplinks,
    dnsIntercept: interceptOn(firewall),
    // the servers' own sockets aren't in the way
    portsInUse: {
      udp: udpPorts.filter((p) => p !== running?.listen_port && !(ovpnUp && !ovpnTcp && String(p) === ovpnPort)),
      tcp: tcpPorts.filter((p) => !(ovpnUp && ovpnTcp && String(p) === ovpnPort)),
    },
    forwards: firewall
      .filter(
        (s) =>
          s['.type'] === 'redirect' && str(s, 'src') === wanName && bool(s, 'enabled', true) && str(s, 'src_dport') !== undefined,
      )
      .map((s) => ({ name: str(s, 'name') ?? s['.name'], port: str(s, 'src_dport') ?? '', proto: list(s, 'proto') })),
    tunnels: vpnsOn(network, openvpn, milkflint).filter((v) => v.id !== SERVER && v.id !== OVPN),
  };
  // a tunnel that isn't set up yet gets a network nothing uses, nor the other tunnel
  const wgRange = (): Range | undefined => {
    const ip = ipToInt(data.form.address);
    return ip === undefined ? undefined : { ip, prefix: data.form.prefix };
  };
  const ovpnRange = (): Range | undefined => {
    const ip = ipToInt(data.form.ovpnAddress);
    return ip === undefined ? undefined : { ip, prefix: data.form.ovpnPrefix };
  };
  if (data.form.address === '') data.form.address = freeAddress(data, ovpnRange());
  if (data.form.ovpnAddress === '') data.form.ovpnAddress = freeAddress(data, wgRange());
  const subnet = subnetOf(data.form.address, data.form.prefix);
  data.form.peers = network.filter((s) => s['.type'] === PEER_TYPE).map((s) => peerOf(s, subnet));
  // forwardings into networks that no longer have a zone aren't read as wanted: the next save takes them out
  data.form.networks = data.form.networks.filter(isExtraNetwork);
  return data;
}
