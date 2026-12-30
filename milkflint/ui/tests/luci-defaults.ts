// On an already configured router LuCI fills in some implicit defaults
// and turns scalars into lists. Only accept these exact, equivalent edits.
import { list, type Section } from '../src/lib/api/uci.ts';

export type Delta = [string, string, string?, (string | string[])?];

const defaults: Record<string, string> = {
  'network.multipath': 'off',
  'dhcp.ra_preference': 'medium',
  'dhcp.leasetime': '12h',
  'dhcp.start': '100',
  'dhcp.limit': '150',
  'firewall.enabled': '1',
  'wireless.ocv': '0',
  'sqm.debug_logging': '0',
  'sqm.verbosity': '5',
  'sqm.squash_dscp': '1',
  'sqm.squash_ingress': '1',
  'sqm.ingress_ecn': 'ECN',
  'sqm.egress_ecn': 'NOECN',
};

const implicit: Record<string, string> = {
  'network.disabled': '0',
  'dhcp.noresolv': '0',
  'wireless.isolate': '0',
  'wireless.bridge_isolate': '0',
  'firewall.family': 'any',
};

export function equivalent(
  config: string,
  saved: Record<string, Section>,
  changes: Delta[],
  [op, id, option, value]: Delta,
): boolean {
  const section = saved[id];
  if (section === undefined || option === undefined) return false;
  const key = config + '.' + option;
  if (op === 'set') return section[option] === undefined && value !== undefined && defaults[key] === value;
  if (op === 'remove' && section[option] !== undefined && implicit[key] === section[option]) return true;
  // netifd turns on bridge filtering implicitly when it has bridge VLANs.
  if (op === 'remove' && key === 'network.vlan_filtering' && section[option] === '1')
    return (
      section['type'] === 'bridge' &&
      Object.values(saved).some((s) => s['.type'] === 'bridge-vlan' && s['device'] === section['name'])
    );
  if (!['firewall.proto', 'firewall.icmp_type', 'network.ip6addr'].includes(key)) return false;
  const same = changes.filter(([, name, field]) => name === id && field === option);
  const before = list(section, option);
  return (
    before.length > 0 &&
    same[0]?.[0] === 'remove' &&
    same.length === before.length + 1 &&
    same.slice(1).every(([action, , , v], i) => action === 'list-add' && v === before[i])
  );
}
