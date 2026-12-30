// The IPv6 page's settings as saved: wan6, the LAN's DHCP server and the
// ULA prefix.
import { bool, getConfig, missingConfig, str } from '@/lib/api/uci';
import { dhcpv6Mode } from '@/lib/dhcpv6';
import { wanZone } from '../multi-wan/sections';
import type { Ipv6Data, Mode } from './model';

export async function loadIpv6(): Promise<Ipv6Data> {
  const [network, dhcp, firewall] = await Promise.all([
    getConfig('network'),
    getConfig('dhcp'),
    getConfig('firewall').catch(missingConfig),
  ]);
  const wan6 = network.find((s) => s['.name'] === 'wan6');
  const globals = network.find((s) => s['.type'] === 'globals');
  const pool = (id: string) => dhcp.find((s) => s['.type'] === 'dhcp' && (str(s, 'interface') ?? s['.name']) === id);
  const lan = pool('lan');
  const mode: Mode = wan6 === undefined || bool(wan6, 'disabled') ? 'off' : str(lan, 'ra') === 'relay' ? 'relay' : 'native';
  const slaac = bool(lan, 'ra_slaac', true);
  const dhcpv6 = dhcpv6Mode(str(lan, 'dhcpv6')) === 'server';
  return {
    form: {
      mode,
      addressing: slaac && dhcpv6 ? 'both' : slaac ? 'slaac' : 'dhcpv6',
      ula: str(globals, 'ula_prefix') ?? '',
    },
    wan: network.find((s) => s['.name'] === 'wan'),
    wan6,
    globals,
    lan,
    relay: pool('wan6'),
    wanZone: wanZone(firewall ?? []),
    lanNetwork: network.find((s) => s['.name'] === 'lan'),
  };
}
