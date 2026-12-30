import { list, type Section } from '@/lib/api/uci';
import { activeZone } from '@/lib/api/zones';

// Shared with the routing patch in source/feed/overrides/mwan3.
export const wanName = (port: string): string => 'mfwan_' + port;
export const isWanPort = (name: string): boolean => /^mfwan_lan\d+$/.test(name);
export const wanTable = (id: number, links: number): boolean => id > 30000 && id <= 30000 + links;

// Follow the same zone as the primary uplink, including a renamed WAN.
export function wanZone(firewall: readonly Section[]): Section | undefined {
  const matches = firewall.filter((s) => activeZone(s) && list(s, 'network').includes('wan'));
  const zone = matches[0];
  return matches.length === 1 && !list(zone, 'network').includes('lan') ? zone : undefined;
}
