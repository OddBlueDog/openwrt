// LAN & DHCP's settings as saved: the router's address and network size
// (network.lan) and the DHCP pool on the LAN (dhcp).
import { getInterfaces, liveRanges, type NamedRange, prefixLength } from '@/lib/api/network';
import { bool, getConfig, str } from '@/lib/api/uci';
import { extraLabels, isExtraNetwork } from '../networks';
import type { LanForm } from './model';

/** Every other network's range as it is now, a guest network or subnet by what its page calls it: the LAN's address stays clear of them. */
export async function loadTaken(): Promise<NamedRange[]> {
  const [interfaces, milkflint] = await Promise.all([getInterfaces().catch(() => []), getConfig('milkflint').catch(() => [])]);
  const labels = extraLabels(milkflint);
  return liveRanges(interfaces, (name) => name === 'lan' || name === 'loopback').map((r) => ({
    ...r,
    name: isExtraNetwork(r.name) ? labels[r.name] : r.name,
  }));
}

export async function loadLan(): Promise<LanForm> {
  const [network, dhcp] = await Promise.all([getConfig('network'), getConfig('dhcp')]);
  const lan = network.find((s) => s['.name'] === 'lan');
  const pool = dhcp.find((s) => s['.type'] === 'dhcp' && str(s, 'interface') === 'lan');
  const raw = str(lan, 'ipaddr') ?? '192.168.1.1';
  const [ip, cidr] = raw.split('/');
  return {
    ipaddr: ip ?? '192.168.1.1',
    prefix: String(cidr !== undefined ? Number(cidr) : prefixLength(str(lan, 'netmask'))),
    dhcp: pool !== undefined && !bool(pool, 'ignore'),
    start: str(pool, 'start') ?? '100',
    limit: str(pool, 'limit') ?? '150',
    leasetime: str(pool, 'leasetime') ?? '12h',
    cidrStyle: cidr !== undefined,
  };
}
