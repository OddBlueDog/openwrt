// OpenVPN for the VPN pages: OpenWrt's own OpenVPN (/etc/config/openvpn and
// its init, which runs one instance per enabled section), with what OpenWrt
// has nowhere for from the router (milkflint.openvpn, the feature in
// source/feed/milkflint-ui/files/features/openvpn/): live state, the remote
// access server's certificates, and a VPN provider's .ovpn file checked and
// stored for a client tunnel. Also the .ovpn a device imports to connect home.
import { z } from 'zod';
import { call, UbusError, UbusStatus } from '@/lib/ubus';
import { getConfig, type Section } from './uci';

// ---- live state ----

const clientSchema = z.object({
  /** its certificate's name: the device's section */
  name: z.string(),
  /** where it connects from (address:port) */
  real: z.string(),
  virtual4: z.string().nullable().default(null),
  virtual6: z.string().nullable().default(null),
  rx: z.number(),
  tx: z.number(),
  /** epoch seconds */
  since: z.number(),
});
export type OvpnClient = z.output<typeof clientSchema>;

export const PROBLEMS = ['auth', 'tls', 'resolve', 'cert', 'cipher', 'connect', 'other'] as const;
export type OvpnProblem = (typeof PROBLEMS)[number];

const instanceSchema = z.object({
  /** procd runs it */
  running: z.boolean(),
  /** the kernel carries its traffic (data channel offload); null while it has no device */
  dco: z.boolean().nullable().default(null),
  device_up: z.boolean().default(false),
  server: z
    .object({ clients: z.array(clientSchema), updated: z.number().nullable().default(null) })
    .nullable()
    .default(null),
  client: z
    .object({
      up: z.boolean(),
      since: z.number().nullable().default(null),
      ipv4: z.string().nullable().default(null),
      ipv6: z.string().nullable().default(null),
      dns: z.array(z.string()).default([]),
      remote: z.string().nullable().default(null),
    })
    .nullable()
    .default(null),
  rx: z.number().nullable().default(null),
  tx: z.number().nullable().default(null),
  /** its device's MTU; null while it has no device */
  mtu: z.number().nullable().default(null),
  /** the latest thing that went wrong since it last connected */
  problem: z
    .object({ code: z.enum(PROBLEMS).catch('other'), line: z.string(), at: z.number() })
    .nullable()
    .default(null),
});
export type OvpnInstance = z.output<typeof instanceSchema>;

const statusSchema = z.object({
  installed: z.boolean(),
  /** the kernel's OpenVPN module is there */
  dco_available: z.boolean().default(false),
  now: z.number(),
  instances: z.record(z.string(), instanceSchema).default({}),
});
export type OvpnStatus = z.output<typeof statusSchema>;

export const NO_OVPN: OvpnStatus = { installed: false, dco_available: false, now: 0, instances: {} };

/** Every OpenVPN instance's state; installed is false on an image without OpenVPN. */
export async function getOvpnStatus(): Promise<OvpnStatus> {
  try {
    return await call('milkflint.openvpn', 'status', {}, statusSchema);
  } catch (err) {
    if (err instanceof UbusError && err.code === UbusStatus.notFound) return { ...NO_OVPN, now: Date.now() / 1000 };
    throw err;
  }
}

/**
 * /etc/config/openvpn's sections; undefined when there's no such file (no
 * OpenVPN in the image). Any other failure throws (the UI's ACL grants it
 * everywhere): a page that took it for "no OpenVPN" would delete OpenVPN's
 * other parts on its next save.
 */
export async function getOpenvpnConfig(): Promise<Section[] | undefined> {
  try {
    return await getConfig('openvpn');
  } catch (err) {
    if (err instanceof UbusError && err.code === UbusStatus.notFound) return undefined;
    throw err;
  }
}

/** What went wrong, in words, for a tunnel's or the server's line. */
export function problemText(code: OvpnProblem): string {
  switch (code) {
    case 'auth':
      return 'The server turned down the username or password.';
    case 'tls':
      return 'The secure connection to the server didn’t complete.';
    case 'resolve':
      return 'The server’s name couldn’t be looked up.';
    case 'cert':
      return 'The server’s certificate didn’t match the one in the config.';
    case 'cipher':
      return 'The router and the server have no encryption in common.';
    case 'connect':
      return 'The server didn’t answer.';
    case 'other':
      return 'OpenVPN stopped with an error.';
  }
}

// ---- the router's calls ----

const failed = z.object({ error: z.string().optional() });

function need<T>(v: T | undefined, what: string, error: string | undefined): T {
  if (v === undefined) throw new Error(`The router couldn’t ${what} (${error ?? 'no answer'}).`);
  return v;
}

/** The remote access server's certificates, made once; the name its certificate carries. */
export async function serverSetup(server: string): Promise<string> {
  const res = await call('milkflint.openvpn', 'server_setup', { server }, failed.extend({ server_cn: z.string().optional() }));
  return need(res.server_cn, 'set up the OpenVPN server’s certificates', res.error);
}

/** A device's certificate, key and tls-crypt-v2 key, signed by the server's own authority. */
export async function deviceNew(server: string, device: string): Promise<void> {
  const res = await call('milkflint.openvpn', 'device_new', { server, device }, failed.extend({ ok: z.boolean().optional() }));
  need(res.ok, 'make the device’s certificate', res.error);
}

export interface DeviceFiles {
  ca: string;
  cert: string;
  key: string;
  tlsCryptV2: string;
  serverCn: string;
}

/** What a device's .ovpn carries inline; undefined when the router has no files for it (made elsewhere, or removed). */
export async function deviceFiles(server: string, device: string): Promise<DeviceFiles | undefined> {
  const res = await call(
    'milkflint.openvpn',
    'device_files',
    { server, device },
    failed.extend({
      ca: z.string().optional(),
      cert: z.string().optional(),
      key: z.string().optional(),
      tls_crypt_v2: z.string().optional(),
      server_cn: z.string().optional(),
    }),
  );
  if (
    res.ca === undefined ||
    res.cert === undefined ||
    res.key === undefined ||
    res.tls_crypt_v2 === undefined ||
    res.server_cn === undefined
  ) {
    if (res.error === 'missing') return undefined;
    throw new Error(`The router couldn’t read the device’s certificate (${res.error ?? 'no answer'}).`);
  }
  return { ca: res.ca, cert: res.cert, key: res.key, tlsCryptV2: res.tls_crypt_v2, serverCn: res.server_cn };
}

const remoteSchema = z.object({ host: z.string(), port: z.string().or(z.number()).transform(String), proto: z.string() });

const importSchema = failed.extend({
  /** where a refusal is: the config's line, a companion file's name */
  line: z.number().optional(),
  file: z.string().optional(),
  path: z.string().optional(),
  remotes: z.array(remoteSchema).default([]),
  /** the server asks for a username and password */
  auth: z.boolean().default(false),
  username: z.string().optional(),
  password: z.string().optional(),
  /** its private key is encrypted: it needs its password */
  key_password: z.boolean().default(false),
  /** directives left out because they'd run programs or change the router */
  dropped: z.array(z.string()).default([]),
  notes: z.array(z.string()).default([]),
  /** it asks for compression (comp-lzo, compress): kept, but it's weaker and slower */
  compress: z.boolean().default(false),
});

export interface Imported {
  path: string;
  remotes: { host: string; port: string; proto: string }[];
  auth: boolean;
  username: string | undefined;
  password: string | undefined;
  keyPassword: boolean;
  dropped: string[];
  notes: string[];
  compress: boolean;
}

/** Why the router refused a provider's file, in words: what to do about it, and where. */
export function importErrorText(code: string, line?: number, file?: string): string {
  const at = line === undefined ? '' : ` (line ${String(line)})`;
  switch (code) {
    case 'too-big':
      return 'That file is too big for an OpenVPN config.';
    case 'not-text':
      return 'That isn’t a text file: choose the provider’s .ovpn or .conf.';
    case 'no-remote':
      return 'It names no server to connect to (no “remote” line).';
    case 'bad-remote':
      return `One of its servers isn’t a hostname or address with a port${at}.`;
    case 'too-many-remotes':
      return 'It lists more servers than OpenVPN takes (64). Use one of the provider’s smaller files.';
    case 'connection':
      return `Each <connection> block needs exactly one server${at}.`;
    case 'proto':
      return `It asks for a protocol a client can’t use${at}: OpenVPN clients take udp or tcp-client.`;
    case 'port':
      return `Its port isn’t a number from 1 to 65535${at}.`;
    case 'static-key':
      return 'It uses a static key (“secret”), which OpenVPN no longer supports. Ask your provider for a current config.';
    case 'tap':
      return 'It’s for a “tap” (bridged) VPN; the router sends devices through “tun” tunnels only.';
    case 'missing-file':
      return file === undefined
        ? 'It refers to a file that wasn’t chosen with it (a certificate or key). Choose the .ovpn and its files together.'
        : `It needs ${file}, which wasn’t chosen with it. Choose the .ovpn and its files together.`;
    case 'too-many-files':
      return 'That’s more files than one config uses (16 at most).';
    case 'bad-file':
      return file === undefined
        ? `Part of it isn’t a certificate or key the router can keep${at}.`
        : `${file} isn’t a certificate or key the router can keep.`;
    case 'bad-block':
      return `One of its inline blocks (<ca>, <cert>…) isn’t closed${at}.`;
    case 'proxy-auth':
      return `It reads proxy credentials from a file${at}: put them inline in <http-proxy-user-pass> instead.`;
    case 'quote':
    case 'backslash':
    case 'too-many-args':
    case 'long-line':
      return `OpenVPN couldn’t read one of its lines${at}: a quote isn’t closed, or the line is too long.`;
    default:
      return `The router couldn’t read it (${code}).`;
  }
}

/**
 * A VPN provider's .ovpn, checked and kept on the router for client tunnel
 * `tunnel`: anything that would run programs or change the router is left
 * out, and files it refers to are put inline from `files` (by name).
 */
export async function clientImport(tunnel: string, config: string, files: Record<string, string> = {}): Promise<Imported> {
  const res = await call('milkflint.openvpn', 'client_import', { tunnel, config, files }, importSchema);
  if (res.path === undefined) throw new Error(importErrorText(res.error ?? 'no answer', res.line, res.file));
  return {
    path: res.path,
    remotes: res.remotes,
    auth: res.auth,
    username: res.username,
    password: res.password,
    keyPassword: res.key_password,
    dropped: res.dropped,
    notes: res.notes,
    compress: res.compress,
  };
}

// ---- a device's .ovpn (remote access) ----

export interface DeviceConfigInput {
  files: DeviceFiles;
  /** what it connects to: a hostname or address */
  host: string;
  port: string;
  tcp: boolean;
  /** everything through home, or only the networks the server sends it routes for */
  everything: boolean;
  /** the name the app shows */
  name: string;
}

const block = (tag: string, pem: string): string => `<${tag}>\n${pem.trim()}\n</${tag}>`;

/**
 * The .ovpn the OpenVPN apps (OpenVPN Connect, Tunnelblick, OpenVPN for
 * Android, the openvpn command) import: one file with everything inline.
 */
export function deviceConfig(c: DeviceConfigInput): string {
  // OpenVPN takes an IPv6 address as it is, without brackets
  const host = c.host.replace(/^\[(.*)\]$/, '$1');
  // the name on one line: a line break in it would start an option of its own
  const name = c.name.replace(/\p{Cc}+/gu, ' ');
  const lines = [
    `# ${name}: remote access to this router`,
    'client',
    'dev tun',
    `proto ${c.tcp ? 'tcp-client' : 'udp'}`,
    `remote ${host} ${c.port}`,
    'resolv-retry infinite',
    'nobind',
    'persist-key',
    'persist-tun',
    'remote-cert-tls server',
    `verify-x509-name ${c.files.serverCn} name`,
    'tls-version-min 1.2',
    ...(c.tcp ? [] : ['explicit-exit-notify']),
    `setenv FRIENDLY_NAME "${name.replace(/["\\]/g, '')}"`,
    ...(c.everything
      ? [
          // everything through home; IPv6, which the tunnel doesn't carry, blocked rather than going round it
          'redirect-gateway def1 ipv6',
          'ignore-unknown-option block-ipv6',
          'block-ipv6',
        ]
      : []),
    'verb 3',
    block('ca', c.files.ca),
    block('cert', c.files.cert),
    block('key', c.files.key),
    block('tls-crypt-v2', c.files.tlsCryptV2),
  ];
  return `${lines.join('\n')}\n`;
}

/** A file name for a device's .ovpn: its name, as the apps show it. */
export function ovpnFileName(name: string): string {
  const base = name
    .replace(/[^A-Za-z0-9_=+.-]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 40);
  return `${base === '' ? 'home' : base}.ovpn`;
}

/** 8 random hex digits: a new device's section (and certificate) name, never used before. */
export function randomId(): string {
  const b = new Uint8Array(4);
  crypto.getRandomValues(b);
  return Array.from(b, (x) => x.toString(16).padStart(2, '0')).join('');
}
