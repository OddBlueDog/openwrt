import type { Readings } from '@/features/dashboard/readings';
import { OVPN } from '@/features/remote-access/sections';
import { getDevices, getInterfaces } from '@/lib/api/network';
import { getOpenvpnConfig } from '@/lib/api/openvpn';
import { getStats } from '@/lib/api/stats';
import { bool } from '@/lib/api/uci';
import { loadUplinkSources, resolveUplinks, type UplinkSources } from '@/lib/api/uplinks';
import { getWirelessStatus } from '@/lib/api/wireless';
import { connections, type Connections, wifiState } from './model';

/** Since when each radio has no carrier (wifiState). */
const quiet = new Map<string, number>();

// Reuse Home's current observation. Away from Home, skip leases, neighbours,
// names, station dumps, per-device accounting and queue statistics.
export async function readLinks(ap: boolean, home?: Readings): Promise<Connections> {
  const [interfaces, wireless, devices, stats, sources] =
    home === undefined
      ? await Promise.all([
          getInterfaces(),
          getWirelessStatus().catch(() => undefined),
          getDevices().catch(() => undefined),
          getStats().catch(() => undefined),
          ap ? undefined : loadUplinkSources(),
        ])
      : [
          home.interfaces,
          home.wireless,
          home.devices,
          home.stats,
          {
            network: home.network ?? [],
            firewall: home.firewall ?? [],
            mwan3: home.mwan3 ?? [],
            health: home.mwan3Health ?? null,
          } satisfies UplinkSources,
        ];
  return connections(
    interfaces,
    ap ? undefined : resolveUplinks(interfaces, sources, sources?.health),
    wireless && devices ? wifiState(wireless, devices, quiet) : undefined,
    stats?.temperatures,
    sources?.network,
  );
}

/** Whether the OpenVPN server is turned off in its own config, its interface left as it was. */
export async function openVpnOff(): Promise<boolean> {
  const server = (await getOpenvpnConfig())?.find((s) => s['.type'] === 'openvpn' && s['.name'] === OVPN);
  return server !== undefined && !bool(server, 'enabled') && !bool(server, 'enable');
}
