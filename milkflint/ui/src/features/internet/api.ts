// The Internet page's settings as saved: wan (plus any secondary WANs such as
// Multi-WAN port uplinks or LuCI-created wan2), their VLANs, IPv6 companions,
// Smart Queue's queues, and what Multi-WAN has of them.
import { getConfig, missingConfig, emptyIfMissing } from '@/lib/api/uci';
import { getBuiltinPorts } from '@/lib/api/network';
import { internetConnectionsFrom, type InternetData, type InternetForm } from './model';

/** The router's own internet port, for a USB connection made in LuCI, which kept no note of it. */
async function boardWanPort(): Promise<string> {
  const ports = await getBuiltinPorts().catch(() => []);
  return ports.find((p) => p.role === 'wan')?.device ?? 'wan';
}

export async function loadInternetData(): Promise<InternetData> {
  const [network, firewall, sqm, mwan3, wanPortName] = await Promise.all([
    getConfig('network'),
    getConfig('firewall').catch(emptyIfMissing),
    getConfig('sqm').catch(missingConfig),
    // there only with Multi-WAN installed
    getConfig('mwan3').catch(emptyIfMissing),
    boardWanPort(),
  ]);
  return internetConnectionsFrom({ network, firewall, mwan3, sqm, boardWanPort: wanPortName });
}

/** Backwards-compatible loader for the primary `wan` interface form (used by USB Internet tests & VM checks). */
export async function loadInternet(): Promise<InternetForm> {
  const data = await loadInternetData();
  const wan = data.connections.find((c) => c.iface === 'wan') ?? data.connections[0];
  if (wan === undefined) throw new Error('wan interface missing');
  return wan.form;
}
