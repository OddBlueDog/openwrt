// The Operating Mode page's access point settings: the address MilkFlint
// takes on the main router's network (from its DHCP server, or fixed), what
// the router checks before it switches (the form's schema), and the request
// it gets. Plain functions without the app's imports, so ui/tests can run
// them.
import { z } from 'zod';
import { ipToInt, netmaskOf } from '@/lib/api/network';
import { listText } from '@/lib/format';
import { addressListError, ipv4Error, isIpv4 } from '@/lib/schemas';
import { isGuestNetwork } from '../wifi-guest/guest';

/** An interface's address with its prefix, as netifd has it ("192.168.0.2/24"); none: undefined. */
export function addressText(
  a: { ipaddr?: string | null | undefined; prefix?: number | null | undefined } | null | undefined,
): string | undefined {
  if (a?.ipaddr === undefined || a.ipaddr === null) return undefined;
  return a.prefix === undefined || a.prefix === null ? a.ipaddr : `${a.ipaddr}/${String(a.prefix)}`;
}

export const modeName = (m: 'router' | 'ap'): string => (m === 'ap' ? 'access point' : 'router');

const apFields = z.object({
  proto: z.enum(['dhcp', 'static']),
  ipaddr: z.string(),
  /** prefix length, as text: what the network size list holds */
  prefix: z.string(),
  gateway: z.string(),
  /** up to three, space or comma separated; empty: the gateway */
  dns: z.string(),
  bridgeOffload: z.boolean(),
});

export type ApForm = z.infer<typeof apFields>;

/** What the router side (milkflint.mode switch) takes for access point mode. */
export interface ApRequest {
  mode: 'ap';
  proto: 'dhcp' | 'static';
  ipaddr?: string;
  netmask?: string;
  gateway?: string;
  dns?: string[];
  bridge_offload: boolean;
}

/** The main router's network as router mode's WAN port has it, if it has an address. */
export interface Uplink {
  ipaddr?: string | null | undefined;
  prefix?: number | null | undefined;
  gateway?: string | null | undefined;
}

export const prefixes = Array.from({ length: 23 }, (_, i) => String(30 - i));

export { netmaskOf };

export function dnsList(text: string): string[] {
  return text.split(/[\s,]+/).filter((s) => s !== '');
}

/** The form to start from: automatic, and a fixed address prefilled from the main router's network. */
export function initialForm(uplink: Uplink | null | undefined, bridgeOffload: boolean): ApForm {
  const prefix = uplink?.prefix;
  return {
    proto: 'dhcp',
    ipaddr: '',
    prefix: prefix !== null && prefix !== undefined && prefix >= 8 && prefix <= 30 ? String(prefix) : '24',
    gateway: uplink?.gateway ?? '',
    dns: '',
    bridgeOffload,
  };
}

/** What's wrong with a fixed address, field by field (the router checks the same). */
export const apFormSchema = apFields.superRefine((f, ctx) => {
  const e: Partial<Record<'ipaddr' | 'gateway' | 'dns', string>> = {};
  if (f.proto === 'static') {
    const ipError = ipv4Error(f.ipaddr.trim(), 'Enter an IPv4 address on your main router’s network, e.g. 192.168.0.2.');
    const gwError = ipv4Error(f.gateway.trim(), 'Enter your main router’s address, e.g. 192.168.0.1.');
    const ip = ipError === undefined ? ipToInt(f.ipaddr.trim()) : undefined;
    const gw = gwError === undefined ? ipToInt(f.gateway.trim()) : undefined;
    const prefix = Number(f.prefix);
    const size = 2 ** (32 - prefix);
    const network = (n: number): number => Math.floor(n / size);
    if (ipError !== undefined) e.ipaddr = ipError;
    else if (ip !== undefined && (ip % size === 0 || ip % size === size - 1))
      e.ipaddr = 'That’s the network’s own or broadcast address.';
    if (gwError !== undefined) e.gateway = gwError;
    else if (gw !== undefined && ip !== undefined && network(gw) !== network(ip))
      e.gateway = 'Your main router has to be on the same network as this address.';
    else if (gw !== undefined && (gw % size === 0 || gw % size === size - 1))
      e.gateway = 'Choose a usable address for your main router.';
    else if (gw !== undefined && gw === ip) e.gateway = 'That’s the address you picked for MilkFlint.';
    const dns = dnsList(f.dns);
    const dnsError = addressListError(dns, isIpv4, 'IPv4 addresses, separated by spaces.');
    if (dns.length > 3) e.dns = 'Up to three.';
    else if (dnsError !== undefined) e.dns = dnsError;
  }
  for (const [path, message] of Object.entries(e)) ctx.addIssue({ code: 'custom', path: [path], message });
});

export function toRequest(f: ApForm): ApRequest {
  if (f.proto === 'dhcp') return { mode: 'ap', proto: 'dhcp', bridge_offload: f.bridgeOffload };
  const dns = dnsList(f.dns);
  return {
    mode: 'ap',
    proto: 'static',
    ipaddr: f.ipaddr.trim(),
    netmask: netmaskOf(Number(f.prefix)),
    gateway: f.gateway.trim(),
    dns: dns.length > 0 ? dns : [f.gateway.trim()],
    bridge_offload: f.bridgeOffload,
  };
}

/** Where to open MilkFlint once it has switched to access point mode: its fixed address, if it has one. */
export function apAddress(f: ApForm): string | undefined {
  return f.proto === 'static' ? f.ipaddr.trim() : undefined;
}

/**
 * What to do first: remove the VLAN networks, take a guest network off its
 * ports (it keeps its Wi-Fi), and remove a network LuCI put on one of the
 * LAN bridge's VLANs there, as Subnets & VLANs can't.
 */
export function firstSteps(networks: readonly { id: string; name: string }[]): string {
  const names = (keep: (id: string) => boolean): string[] => networks.filter((n) => keep(n.id)).map((n) => n.name);
  const guests = names(isGuestNetwork);
  const vnets = names((id) => /^net[1-8]$/.test(id));
  const luci = names((id) => !isGuestNetwork(id) && !/^net[1-8]$/.test(id));
  const steps = [
    ...(vnets.length > 0 ? [`remove ${listText(vnets)}`] : []),
    ...(guests.length > 0 ? [`take ${listText(guests)} off ${guests.length === 1 ? 'its' : 'their'} ports`] : []),
  ];
  return [
    ...(steps.length > 0 ? [`On Subnets & VLANs, ${steps.join(' and ')} first.`] : []),
    ...(luci.length > 0 ? [`In LuCI, remove ${listText(luci)} (Network → Interfaces) first.`] : []),
  ].join(' ');
}
