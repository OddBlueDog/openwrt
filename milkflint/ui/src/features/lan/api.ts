// LAN & DHCP's settings as saved: the router's address and network size
// (network.lan) and the DHCP pool on the LAN (dhcp).
import { getInterfaces, liveRanges, type NamedRange, prefixLength } from '@/lib/api/network';
import { getOpenvpnConfig } from '@/lib/api/openvpn';
import { bool, getConfig, list, missingConfig, str } from '@/lib/api/uci';
import { localPool } from '../clients/reservations';
import { extraLabels, isExtraNetwork } from '../networks';
import { type EndpointContext, endpointContext } from '../priorities/priority-context';
import { OVPN } from '../remote-access/sections';
import { subnetTargets } from '../subnet-targets';
import type { LanForm } from './model';

/** Every other network's range as it is now, a guest network or subnet by what its page calls it: the LAN's address stays clear of them. */
export async function loadLanNetworks(): Promise<{ taken: NamedRange[]; endpoints: EndpointContext }> {
  const [interfaces, milkflint] = await Promise.all([getInterfaces().catch(() => []), getConfig('milkflint').catch(() => [])]);
  const labels = extraLabels(milkflint);
  const taken = liveRanges(interfaces, (name) => name === 'lan' || name === 'loopback').map((r) => ({
    ...r,
    name: isExtraNetwork(r.name) ? labels[r.name] : r.name,
  }));
  // Without the firewall's zones this page can't tell every network the
  // priority rules cover (one made by hand in an inside zone is covered too),
  // so the covered networks are left open here: the finder, which has the
  // zones, checks the address again before a rule is drafted.
  return { taken, endpoints: { ...endpointContext(interfaces, isExtraNetwork), sourceNetworks: [] } };
}

export async function loadTaken(): Promise<NamedRange[]> {
  return (await loadLanNetworks()).taken;
}

export async function loadLan(): Promise<LanForm> {
  const [network, dhcp, openvpn, firewall] = await Promise.all([
    getConfig('network'),
    getConfig('dhcp'),
    getOpenvpnConfig(),
    getConfig('firewall').catch(missingConfig),
  ]);
  const ovpnIn = openvpn?.find((s) => s['.type'] === 'openvpn' && s['.name'] === OVPN);
  const ovpnPush = ovpnIn === undefined ? undefined : list(ovpnIn, 'push');
  const lan = network.find((s) => s['.name'] === 'lan');
  const pools = dhcp.filter((s) => s['.type'] === 'dhcp' && (str(s, 'interface') ?? s['.name']) === 'lan');
  const pool = pools[0];
  const automatic = str(lan, 'proto') === 'dhcp';
  const live = automatic ? (await getInterfaces()).find((i) => i.interface === 'lan')?.['ipv4-address']?.[0] : undefined;
  const ips = list(lan, 'ipaddr');
  const raw = automatic ? (live ? `${live.address}/${String(live.mask)}` : '') : (ips[0] ?? '');
  const relay = dhcp.find((s) => s['.name'] === 'mf_lan_relay');
  const local = raw.split('/')[0];
  const [ip, cidr] = raw.split('/');
  return {
    ipaddr: ip ?? '192.168.1.1',
    prefix: String(cidr !== undefined ? Number(cidr) : prefixLength(str(lan, 'netmask'))),
    dhcp: localPool(pool),
    relay: relay?.['.type'] === 'relay',
    target: str(relay, 'server_addr') ?? '',
    customRelay:
      pools.length > 1 ||
      (!pool && dhcp.some((s) => s['.name'] === 'lan')) ||
      (relay !== undefined && relay['.type'] !== 'relay') ||
      dhcp.some((s) => s['.type'] === 'relay' && s !== relay && str(s, 'local_addr') === local),
    automatic,
    targets: subnetTargets('lan', network, firewall ?? []),
    gateway: str(lan, 'gateway') ?? '',
    pool: pool?.['.name'] ?? '',
    dhcpOptions: list(pool, 'dhcp_option'),
    apServer: bool(pool, 'mf_ap_server'),
    addedOptions: list(pool, 'mf_ap_options'),
    otherIps: ips.slice(1),
    // Editing a CIDR address leaves the separate netmask alone. Without
    // one, netifd gives an address with no prefix a host mask.
    aliasMask: cidr === undefined ? undefined : (str(lan, 'netmask') ?? '32'),
    v4: str(pool, 'dhcpv4') ?? '',
    start: str(pool, 'start') ?? '100',
    limit: str(pool, 'limit') ?? '150',
    leasetime: str(pool, 'leasetime') ?? '12h',
    cidrStyle: cidr !== undefined,
    ...(ovpnPush === undefined ? {} : { ovpnPush }),
  };
}
