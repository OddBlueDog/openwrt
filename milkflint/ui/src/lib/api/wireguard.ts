import { LocalizedError, msg, tx } from '@/i18n';
// WireGuard for the VPN pages: keys and live state from the router
// (milkflint.vpn, source/feed/milkflint-ui/files/features/vpn/), and the
// .conf format (wg-quick's) that the phone apps and VPN providers use.
import { z } from 'zod';
import { type Awg, awgFields, awgLines, validAwg } from './amneziawg';
import { call, UbusError, UbusStatus } from '@/lib/ubus';

const peerSchema = z.object({
  public_key: z.string(),
  endpoint: z.string().nullable(),
  allowed_ips: z.array(z.string()),
  /** epoch seconds; 0: never */
  latest_handshake: z.number(),
  rx_bytes: z.number(),
  tx_bytes: z.number(),
  keepalive: z.number().nullable(),
});
export type WgPeer = z.output<typeof peerSchema>;

const ifaceSchema = z.object({
  amneziawg: z.boolean().optional(),
  name: z.string(),
  public_key: z.string(),
  listen_port: z.number().nullable(),
  fwmark: z.string().nullable(),
  peers: z.array(peerSchema),
});
export type WgInterface = z.output<typeof ifaceSchema>;

const tunnelSchema = z.object({
  up: z.boolean(),
  /** epoch seconds */
  since: z.number(),
  reason: z.enum(['interface', 'no-answer', 'no-handshake']).nullable().catch(null),
  dns_ok: z.boolean().nullable(),
});
/** The VPN watcher's verdict on the tunnel (/var/run/milkflint/vpn-tunnel.json). */
export type Tunnel = z.output<typeof tunnelSchema>;

const statusSchema = z.object({
  /** Both the optional driver package and its netifd protocol are installed. */
  amneziawg: z.boolean().optional(),
  installed: z.boolean(),
  now: z.number(),
  interfaces: z.array(ifaceSchema),
  /** null: no watcher state (VPN off, or an older image) */
  tunnel: tunnelSchema.nullable().default(null),
  /** dnsmasq can fill nftables sets (dnsmasq-full), as the VPN's sites that go direct need; missing on an older image */
  nftset: z.boolean().optional(),
  /** every client tunnel the router knows, by interface: its watcher's verdict among the rest (none on an older image) */
  tunnels: z
    .record(
      z.string(),
      z.object({
        amneziawg: z.boolean().optional(),
        kind: z.enum(['wireguard', 'openvpn']).catch('wireguard'),
        slot: z.number(),
        on: z.boolean().default(false),
        wanted: z.boolean().default(false),
        killswitch: z.boolean().default(false),
        state: tunnelSchema.nullable().default(null),
        forwarder: z.boolean().default(false),
      }),
    )
    .default({}),
});
export type WgStatus = z.output<typeof statusSchema>;

/** Every WireGuard interface that's up and its peers; installed is false without WireGuard (or the plugin). */
export async function getWgStatus(): Promise<WgStatus> {
  try {
    return await call('milkflint.vpn', 'status', {}, statusSchema);
  } catch (err) {
    // an image without the VPN pages' plugin
    if (err instanceof UbusError && err.code === UbusStatus.notFound)
      return { installed: false, now: Date.now() / 1000, interfaces: [], tunnel: null, tunnels: {} };
    throw err;
  }
}

export interface Keys {
  privateKey: string;
  publicKey: string;
  presharedKey: string;
}

/** A new key pair and a preshared key, made on the router. */
export async function newKeys(): Promise<Keys> {
  const res = await call(
    'milkflint.vpn',
    'keys',
    {},
    z.object({
      private_key: z.string().optional(),
      public_key: z.string().optional(),
      preshared_key: z.string().optional(),
      error: z.string().optional(),
    }),
  );
  if (res.private_key === undefined || res.public_key === undefined || res.preshared_key === undefined) {
    throw new LocalizedError(
      res.error === undefined ? msg('api', 'wireguard.keys.noAnswer') : msg('api', 'wireguard.keys.failed', { error: res.error }),
    );
  }
  return { privateKey: res.private_key, publicKey: res.public_key, presharedKey: res.preshared_key };
}

/** The public key that goes with a private one; undefined for one that isn't a key. */
export async function publicKeyOf(privateKey: string): Promise<string | undefined> {
  if (!isKey(privateKey)) return undefined;
  const res = await call('milkflint.vpn', 'pubkey', { private_key: privateKey }, z.object({ public_key: z.string().nullable() }));
  return res.public_key ?? undefined;
}

/** A WireGuard key: 32 bytes in base64. */
export function isKey(s: string): boolean {
  return /^[A-Za-z0-9+/]{42}[AEIMQUYcgkosw048]=$/.test(s.trim());
}

/**
 * Connected: a handshake in the last 3 minutes. WireGuard renews it every
 * 2 minutes while there's traffic, so an older one means the device went
 * quiet or away.
 */
export function isConnected(peer: WgPeer | undefined, now: number): boolean {
  return peer !== undefined && peer.latest_handshake > 0 && now - peer.latest_handshake < 180;
}

// ---- wg-quick's .conf ----

export interface WgConf {
  awg?: Awg | undefined;
  privateKey: string;
  addresses: string[];
  dns: string[];
  mtu: string;
  peer: {
    publicKey: string;
    presharedKey: string;
    endpointHost: string;
    endpointPort: string;
    allowedIps: string[];
    keepalive: string;
  };
}

const splitList = (v: string): string[] =>
  v
    .split(',')
    .map((x) => x.trim())
    .filter((x) => x !== '');

/** "host:port", "[v6]:port" or "v6" alone -> host and port. */
export function splitEndpoint(endpoint: string): { host: string; port: string } {
  const e = endpoint.trim();
  const v6 = /^\[([^\]]+)\](?::(\d+))?$/.exec(e);
  if (v6 !== null) return { host: v6[1] ?? '', port: v6[2] ?? '' };
  const colons = e.split(':').length - 1;
  if (colons === 1) {
    const [host = '', port = ''] = e.split(':');
    return { host, port };
  }
  return { host: e, port: '' };
}

/** "host:port", with an IPv6 address in brackets. */
export function joinEndpoint(host: string, port: string): string {
  return `${host.includes(':') ? `[${host}]` : host}:${port}`;
}

/**
 * A .conf as VPN providers hand them out: one [Interface] and its first
 * [Peer]. Keys are checked; a reason in plain words when it isn't usable.
 */
export function parseConf(text: string): WgConf | { error: string } {
  const conf: WgConf = {
    privateKey: '',
    addresses: [],
    dns: [],
    mtu: '',
    peer: { publicKey: '', presharedKey: '', endpointHost: '', endpointPort: '', allowedIps: [], keepalive: '' },
  };
  let section: 'interface' | 'peer' | 'other' | undefined;
  let peers = 0;
  const invalidAwg = (): { error: string } => ({ error: tx('vpn', 'awg.invalid') });
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.replace(/[#;].*$/, '').trim();
    if (line === '') continue;
    const head = /^\[(\w+)\]$/.exec(line);
    if (head !== null) {
      const name = (head[1] ?? '').toLowerCase();
      if (name === 'peer') peers++;
      section = name === 'interface' ? 'interface' : name === 'peer' && peers === 1 ? 'peer' : 'other';
      continue;
    }
    const eq = line.indexOf('=');
    if (eq < 0) continue;
    const key = line.slice(0, eq).trim().toLowerCase();
    const value = line.slice(eq + 1).trim();
    const field = awgFields.find((k) => k.toLowerCase() === key);
    if (field !== undefined) {
      if (section !== 'interface' || conf.awg?.[field] !== undefined) return invalidAwg();
      conf.awg ??= {};
      // Amnezia's own profiles can list the optional packets they don't use
      if (value !== '' || !/^I\d$/.test(field)) conf.awg[field] = value;
      continue;
    }
    // Never silently import a newer obfuscated profile as standard WireGuard.
    if (
      /^(?:[shi]\d+|jc\d*|jmin\d*|jmax\d*|advancedsecurity|headerprotectionkey|contentpaddingaddition|rekeyaftertime|rekeytimeout|rejectaftertime|keepalivetimeout|maxhandshakeattempts|randomtrailers|disablecookies)$/.test(
        key,
      )
    )
      return invalidAwg();
    if (section === 'interface') {
      if (key === 'privatekey') conf.privateKey = value;
      else if (key === 'address') conf.addresses.push(...splitList(value));
      else if (key === 'dns') conf.dns.push(...splitList(value));
      else if (key === 'mtu') conf.mtu = value;
    } else if (section === 'peer') {
      if (key === 'publickey') conf.peer.publicKey = value;
      else if (key === 'presharedkey') conf.peer.presharedKey = value;
      else if (key === 'endpoint') {
        const { host, port } = splitEndpoint(value);
        conf.peer.endpointHost = host;
        conf.peer.endpointPort = port;
      } else if (key === 'allowedips') conf.peer.allowedIps.push(...splitList(value));
      else if (key === 'persistentkeepalive') conf.peer.keepalive = value;
    }
  }
  // Junk packets alone go to any WireGuard server: a file with none of the headers means WireGuard's own
  const { Jc, H1, H2, H3, H4 } = conf.awg ?? {};
  if (Jc !== undefined && [H1, H2, H3, H4].every((h) => h === undefined))
    conf.awg = { ...conf.awg, H1: '1', H2: '2', H3: '3', H4: '4' };
  if (conf.awg !== undefined && !validAwg(conf.awg)) return invalidAwg();
  if (!isKey(conf.privateKey)) return { error: tx('api', 'wireguard.conf.noPrivateKey') };
  if (peers === 0 || !isKey(conf.peer.publicKey)) return { error: tx('api', 'wireguard.conf.noPublicKey') };
  if (conf.peer.endpointHost === '') return { error: tx('api', 'wireguard.conf.noEndpoint') };
  if (conf.addresses.length === 0) return { error: tx('api', 'wireguard.conf.noAddress') };
  if (conf.peer.presharedKey !== '' && !isKey(conf.peer.presharedKey))
    return { error: tx('api', 'wireguard.conf.badPresharedKey') };
  return conf;
}

/** A config for a phone or laptop's WireGuard app. */
export function formatConf(c: {
  awg?: Awg | undefined;
  privateKey: string;
  address: string;
  dns: string[];
  peerPublicKey: string;
  presharedKey: string;
  endpoint: string;
  allowedIps: string[];
  keepalive: number;
}): string {
  return [
    '[Interface]',
    `PrivateKey = ${c.privateKey}`,
    `Address = ${c.address}`,
    ...awgLines(c.awg),
    ...(c.dns.length > 0 ? [`DNS = ${c.dns.join(', ')}`] : []),
    '',
    '[Peer]',
    `PublicKey = ${c.peerPublicKey}`,
    ...(c.presharedKey !== '' ? [`PresharedKey = ${c.presharedKey}`] : []),
    `AllowedIPs = ${c.allowedIps.join(', ')}`,
    `Endpoint = ${c.endpoint}`,
    `PersistentKeepalive = ${String(c.keepalive)}`,
    '',
  ].join('\n');
}
