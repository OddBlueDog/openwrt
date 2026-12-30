import { tx } from '@/i18n/core';
// The Tailscale page's settings: what /etc/config/milkflint keeps, read
// into a form and written back. What each setting needs from OpenWrt's
// firewall, routing and DNS is its block's (bricks/), put together in
// build.ts. No calls here, so all of it is tested without a router.
import { z } from 'zod';
import { parseNet } from '@/lib/ip-prefix';
import { bool, list, type Section, str } from '@/lib/api/uci';
import type { Values } from '@/lib/api/owned';
import { isPortOrRange, leadingZerosError } from '@/lib/schemas';
import type { MilkflintReply } from '@/lib/ubus-schema.generated';
import { DEFAULT_PORT } from './sections';

export type TailscaleStatus = MilkflintReply<'milkflint.tailscale', 'status'>;
export type Peer = TailscaleStatus['peers'][number];
export type ExitNode = MilkflintReply<'milkflint.tailscale', 'exit_nodes'>['nodes'][number];
export type CheckReply = MilkflintReply<'milkflint.tailscale', 'check'>;
export type PingReply = MilkflintReply<'milkflint.tailscale', 'ping'>;

/** One of the router's own networks: the home network, a guest network or a subnet. */
export interface HomeNetwork {
  /** its interface: lan, guest, net1 */
  id: string;
  /** what the pages call it */
  label: string;
  /** its firewall zone */
  zone: string;
  /** 192.168.1.0/24; undefined when it has no address set */
  range: string | undefined;
}

/** Tailscale's pick of the nearest exit node, in place of an address. */
export const AUTO = 'auto';

const fields = z.object({
  enabled: z.boolean(),
  /** a control server of one's own (Headscale); '' for Tailscale's */
  loginServer: z.string(),
  /** the router's name in the tailnet; '' for its own */
  hostname: z.string(),
  /** the UDP port devices connect to directly */
  port: z.string(),
  /** that port is open to the internet, so fewer connections need a relay */
  direct: z.boolean(),

  // ---- Let my tailnet in ----
  share: z.boolean(),
  /** networks by name, so one moved to another address is shared where it is now */
  shareNets: z.array(z.string()),
  /** more ranges the router reaches */
  shareRanges: z.array(z.string()),
  /** devices at home see the router's address, not the tailnet device's */
  snat: z.boolean(),
  offerExit: z.boolean(),
  serveDns: z.boolean(),
  admin: z.boolean(),
  ssh: z.boolean(),

  // ---- Let my home out ----
  reach: z.boolean(),
  reachNets: z.array(z.string()),
  names: z.boolean(),
  acceptRoutes: z.boolean(),
  /** other sites see devices' own addresses, not the router's */
  keepAddresses: z.boolean(),
  useExit: z.boolean(),
  /** a tailnet address, or AUTO */
  exitNode: z.string(),
  /** its name when it was chosen, for when the tailnet doesn't have it now */
  exitName: z.string(),
  exitNets: z.array(z.string()),
  /** what the router itself sends goes through it too */
  exitRouter: z.boolean(),
  killSwitch: z.boolean(),
});
export type TailscaleForm = z.infer<typeof fields>;

/** What a first set-up starts with: home devices reach the tailnet, nothing comes in. */
export const DEFAULTS: TailscaleForm = {
  enabled: false,
  loginServer: '',
  hostname: '',
  port: DEFAULT_PORT,
  direct: true,
  share: false,
  shareNets: ['lan'],
  shareRanges: [],
  snat: true,
  offerExit: false,
  serveDns: false,
  admin: false,
  ssh: false,
  reach: true,
  reachNets: ['lan'],
  names: true,
  acceptRoutes: false,
  keepAddresses: false,
  useExit: false,
  exitNode: '',
  exitName: '',
  exitNets: ['lan'],
  exitRouter: false,
  killSwitch: true,
};

/** The UCI option each setting is kept in. */
const OPTIONS = {
  enabled: 'enabled',
  loginServer: 'login_server',
  hostname: 'hostname',
  direct: 'direct',
  share: 'share',
  shareNets: 'share_net',
  shareRanges: 'share_range',
  snat: 'snat',
  offerExit: 'offer_exit',
  serveDns: 'serve_dns',
  admin: 'admin',
  ssh: 'ssh',
  reach: 'reach',
  reachNets: 'reach_net',
  names: 'names',
  acceptRoutes: 'accept_routes',
  keepAddresses: 'keep_addresses',
  useExit: 'use_exit',
  exitNode: 'exit_node',
  exitName: 'exit_name',
  exitNets: 'exit_net',
  exitRouter: 'exit_router',
  killSwitch: 'kill_switch',
} as const satisfies Partial<Record<keyof TailscaleForm, string>>;

/** The option a setting is kept in, as a tinkerer would type it. */
export function uciOption(key: keyof typeof OPTIONS): string {
  return `milkflint.tailscale.${OPTIONS[key]}`;
}

/**
 * The settings as saved. Networks that aren't there any more are left out
 * (`networks` are the ones there are). With only `enabled` in the section
 * nothing was ever set up here, so the rest is the defaults.
 */
export function toForm(
  milkflint: Section | undefined,
  settings: Section | undefined,
  networks: readonly HomeNetwork[],
): TailscaleForm {
  const port = str(settings, 'port') ?? DEFAULT_PORT;
  if (!isSetUp(milkflint)) return { ...DEFAULTS, enabled: bool(milkflint, 'enabled'), port };
  const on = (key: keyof typeof OPTIONS, fallback = false): boolean => bool(milkflint, OPTIONS[key], fallback);
  const text = (key: keyof typeof OPTIONS): string => str(milkflint, OPTIONS[key])?.trim() ?? '';
  const nets = (key: keyof typeof OPTIONS): string[] => {
    const saved = list(milkflint, OPTIONS[key]);
    return networks.filter((n) => saved.includes(n.id)).map((n) => n.id);
  };
  return {
    enabled: on('enabled'),
    loginServer: text('loginServer'),
    hostname: text('hostname'),
    port,
    direct: on('direct', true),
    share: on('share'),
    shareNets: nets('shareNets'),
    shareRanges: list(milkflint, OPTIONS.shareRanges),
    snat: on('snat', true),
    offerExit: on('offerExit'),
    serveDns: on('serveDns'),
    admin: on('admin'),
    ssh: on('ssh'),
    reach: on('reach'),
    reachNets: nets('reachNets'),
    names: on('names'),
    acceptRoutes: on('acceptRoutes'),
    keepAddresses: on('keepAddresses'),
    useExit: on('useExit'),
    exitNode: text('exitNode'),
    exitName: text('exitName'),
    exitNets: nets('exitNets'),
    exitRouter: on('exitRouter'),
    killSwitch: on('killSwitch', true),
  };
}

/** The page has been saved before: more is there than `enabled`, which says nothing of the blocks. */
export function isSetUp(milkflint: Section | undefined): boolean {
  return Object.keys(milkflint ?? {}).some((k) => !k.startsWith('.') && k !== 'enabled');
}

/** The settings as milkflint.tailscale keeps them. Every switch is written, so what's saved never hangs on a default. */
export function settingsValues(form: TailscaleForm): Values {
  return Object.fromEntries(
    Object.entries(OPTIONS).map(([key, option]) => {
      const value = form[key as keyof typeof OPTIONS];
      return [option, typeof value === 'boolean' ? (value ? '1' : '0') : value];
    }),
  );
}

/** Tailscale's own control server, rather than one of the user's. */
export const isTailscaleCom = (form: Pick<TailscaleForm, 'loginServer'>): boolean => form.loginServer.trim() === '';

// ---- checks ----

const HOST = /^(?!-)[a-z0-9-]{1,63}(?<!-)$/i;

/** `http(s)://host[:port][/path]`, 255 characters at most, as the router's own check has it. */
function isServerUrl(v: string): boolean {
  if (v.length > 255 || !/^https?:\/\/[\x21-\x7e]+$/.test(v)) return false;
  try {
    return new URL(v).hostname !== '';
  } catch {
    return false;
  }
}

/** Why a typed range can't be shared; undefined when it can. */
export function rangeError(v: string): string | undefined {
  const zeros = leadingZerosError(v);
  if (zeros !== undefined) return zeros;
  const net = parseNet(v);
  if (net === null) return tx('tailscale', 'model.isntAnAddressOrARangeLike', { v });
  if (net.bits === 0) return tx('tailscale', 'model.forTheWholeInternetUseTheExit');
  return undefined;
}

/** What the page checks a form against. */
export interface Limits {
  networks: readonly HomeNetwork[];
  /** UDP ports the router's other services have, and whose they are */
  ports: ReadonlyMap<string, string>;
}

/** The form's rules, those between blocks included. */
export function formSchema({ ports }: Limits): z.ZodType<TailscaleForm, TailscaleForm> {
  return fields.superRefine((f, ctx) => {
    const wrong = (key: keyof TailscaleForm, message: string): void => {
      ctx.addIssue({ code: 'custom', path: [key], message });
    };
    if (f.hostname !== '' && !HOST.test(f.hostname)) wrong('hostname', tx('tailscale', 'model.lettersDigitsAndHyphens63AtMost'));
    if (f.loginServer !== '' && !isServerUrl(f.loginServer))
      wrong('loginServer', tx('tailscale', 'model.anAddressLikeHttpsHeadscaleExampleCom'));
    if (!/^\d+$/.test(f.port) || !isPortOrRange(f.port)) wrong('port', tx('tailscale', 'model.aPortFrom1To65535'));
    else if (f.enabled) {
      const owner = ports.get(f.port);
      if (owner !== undefined) wrong('port', tx('tailscale', 'model.usesThisPort', { owner }));
    }
    if (!f.enabled) return;
    if (f.share) {
      const bad = f.shareRanges.map(rangeError).find((e) => e !== undefined);
      if (bad !== undefined) wrong('shareRanges', bad);
      if (f.shareNets.length === 0 && f.shareRanges.length === 0)
        wrong('shareNets', tx('tailscale', 'model.chooseWhatToShareOrTurnThis'));
    }
    if (f.reach && f.reachNets.length === 0) wrong('reachNets', tx('tailscale', 'model.chooseANetworkOrTurnThisOff'));
    if (f.useExit) {
      if (f.exitNode === '') wrong('exitNode', tx('tailscale', 'model.chooseAnExitNode'));
      if (f.exitNets.length === 0 && !f.exitRouter) wrong('exitNets', tx('tailscale', 'model.chooseWhatGoesThroughItOrTurn'));
      if (f.offerExit) wrong('useExit', tx('tailscale', 'model.theRouterCanBeAnExitNode'));
      if (f.acceptRoutes && f.keepAddresses) wrong('keepAddresses', tx('tailscale', 'model.anExitNodeOnlyTakesTheRouters'));
    }
  });
}
