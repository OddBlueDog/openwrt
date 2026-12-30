import { tx } from '@/i18n/core';
// What the Tailscale page reads and asks of the router: OpenWrt's config for
// everything it sets up, and MilkFlint's own object for Tailscale itself
// (rust/crates/milkflint-network/src/tailscale).
import { isWireGuard } from '@/lib/api/amneziawg';
import { ifaceAddress } from '@/lib/api/network';
import { getBoard } from '@/lib/api/system';
import { bool, getConfig, list, type Section, str } from '@/lib/api/uci';
import { call } from '@/lib/ubus';
import { rangeText } from '../clients/reservations';
import { lanZone, parseFirewall, wanZone } from '../firewall/model';
import { extraLabels, extraZones } from '../networks';
import { vpnsOn } from '../vpn-running';
import { settingsOf, type TailscaleData } from './build';
import { type CheckReply, type ExitNode, type HomeNetwork, isSetUp, type PingReply, type TailscaleStatus, toForm } from './model';

/** An interface's IPv4 network as its config has it: 192.168.1.0/24. */
export function rangeOf(iface: Section | undefined): string | undefined {
  const address = ifaceAddress(list(iface, 'ipaddr')[0], str(iface, 'netmask'));
  return address === undefined ? undefined : rangeText(address);
}

/** The home network, then the guest networks and subnets that have a firewall zone. */
function homeNetworks(network: readonly Section[], firewall: readonly Section[], milkflint: readonly Section[]): HomeNetwork[] {
  const labels = extraLabels(milkflint);
  const iface = (name: string): Section | undefined => network.find((s) => s['.type'] === 'interface' && s['.name'] === name);
  return [
    { id: 'lan', label: tx('tailscale', 'api.homeNetwork'), zone: lanZone(parseFirewall([...firewall]))?.name ?? 'lan' },
    ...extraZones(firewall).map((id) => ({ id, label: labels[id], zone: id })),
  ]
    .filter((n) => iface(n.id) !== undefined)
    .map((n) => ({ ...n, range: rangeOf(iface(n.id)) }));
}

/** The UDP ports the VPN pages' servers have, and which. */
function takenPorts(network: readonly Section[], openvpn: readonly Section[]): Map<string, string> {
  const ports = new Map<string, string>([['53', tx('tailscale', 'api.theRoutersDNS')]]);
  for (const s of network) {
    const port = str(s, 'listen_port');
    if (s['.type'] === 'interface' && isWireGuard(str(s, 'proto')) && !bool(s, 'disabled') && port !== undefined)
      ports.set(port, 'WireGuard');
  }
  for (const s of openvpn) {
    const port = str(s, 'port');
    if (s['.type'] === 'openvpn' && bool(s, 'enabled') && !(str(s, 'proto') ?? 'udp').startsWith('tcp') && port !== undefined)
      ports.set(port, 'OpenVPN');
  }
  return ports;
}

export async function loadTailscale(): Promise<TailscaleData> {
  const none = (): Section[] => [];
  const [network, firewall, dhcp, milkflint, tailscale, openvpn, board] = await Promise.all([
    getConfig('network'),
    getConfig('firewall'),
    getConfig('dhcp'),
    getConfig('milkflint').catch(none),
    // not there without Tailscale in the image
    getConfig('tailscale').catch(none),
    getConfig('openvpn').catch(none),
    getBoard().catch(() => undefined),
  ]);
  const networks = homeNetworks(network, firewall, milkflint);
  const settings = settingsOf(milkflint);
  const others = vpnsOn(network, openvpn, milkflint).filter((v) => v.id !== 'tailscale');
  return {
    form: toForm(
      settings,
      tailscale.find((s) => s['.name'] === 'settings'),
      networks,
    ),
    setUp: isSetUp(settings),
    networks,
    wanZone: wanZone(parseFirewall(firewall))?.name ?? 'wan',
    ports: takenPorts(network, openvpn),
    routerName: board?.hostname ?? tx('tailscale', 'api.thisRouter'),
    otherVpns: others,
    present: { milkflint, tailscale, firewall, network, dhcp },
  };
}

export function getStatus(): Promise<TailscaleStatus> {
  return call('milkflint.tailscale', 'status', {});
}

/** The page to sign the router in on, while one is waiting. Only for a login that may change settings. */
export async function getLink(): Promise<string | null> {
  return (await call('milkflint.tailscale', 'link', {})).auth_url;
}

export async function getExitNodes(): Promise<ExitNode[]> {
  return (await call('milkflint.tailscale', 'exit_nodes', {})).nodes;
}

const loginErrors: Record<string, string> = {
  get off(): string {
    return tx('tailscale', 'api.tailscaleIsOffTurnItOnFirst');
  },
  get server(): string {
    return tx('tailscale', 'api.theControlServersAddressCantBeUsed');
  },
  get other_server(): string {
    return tx('tailscale', 'api.tailscaleIsSignedInToAnotherControl');
  },
  get not_running(): string {
    return tx('tailscale', 'api.tailscaleDidntStartItsLogSaysWhy');
  },
  get timeout(): string {
    return tx('tailscale', 'api.tailscaleDidntAnswerInTimeCheckThe');
  },
};

/** What Tailscale said itself; a crash is no refusal, and trying again may do. */
function loginSaid(error: string | null, detail: string | null): string {
  if (error === 'crashed')
    return tx('tailscale', 'api.tailscaleDidntRunTryAgainItsLog', { value: detail ?? tx('tailscale', 'api.itCrashed') });
  return detail === null ? tx('tailscale', 'api.tailscaleRefused') : tx('tailscale', 'api.tailscaleRefused2', { detail });
}

export interface LoginChoice {
  /** a key made in the admin console, instead of opening a page */
  authKey?: string;
  /** sign in again, or make a new link */
  renew?: boolean;
}

/** Starts signing the router in: the page to open, or null when it's in already. */
export async function login({ authKey, renew }: LoginChoice): Promise<string | null> {
  const r = await call('milkflint.tailscale', 'login', {
    ...(authKey === undefined ? {} : { auth_key: authKey }),
    ...(renew === undefined ? {} : { renew }),
  });
  if (!r.ok) {
    throw new Error(loginErrors[r.error ?? ''] ?? loginSaid(r.error, r.detail));
  }
  return r.auth_url;
}

export async function logout(): Promise<void> {
  const r = await call('milkflint.tailscale', 'logout', {});
  if (!r.ok)
    throw new Error(
      r.detail === null
        ? tx('tailscale', 'api.tailscaleCouldntSignOut')
        : tx('tailscale', 'api.tailscaleCouldntSignOut2', { detail: r.detail }),
    );
}

export function ping(address: string): Promise<PingReply> {
  return call('milkflint.tailscale', 'ping', { address });
}

export async function check(): Promise<CheckReply> {
  const r = await call('milkflint.tailscale', 'check', {});
  if (!r.ok) throw new Error(tx('tailscale', 'api.tailscaleCouldntCheckTheConnectionTryAgain'));
  return r;
}
