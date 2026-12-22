// The blocks put together: every section the settings need, as changes
// against what the router has. Off, only the settings are left.
import { type Owned, reconcile, type Values, type Wanted } from '@/lib/api/owned';
import { bool, type Change, type Section } from '@/lib/api/uci';
import { listText } from '@/lib/format';
import { OVPN_SERVER, type RunningVpn, WG_SERVER } from '../vpn-running';
import { bricks } from './bricks';
import { clearByHand, madeByHand } from './by-hand';
import { chosen, firewall, type Ground, routing } from './bricks/brick';
import { exitLabel } from './bricks/use-exit';
import { type HomeNetwork, settingsValues, type TailscaleForm, type TailscaleStatus } from './model';
import { DEVICE, isTailscaleSection, OWN_MARK, PRIORITY, TABLE, TAILNET4, TAILNET6, TAILSCALE } from './sections';

/** What the page loads: the settings, and the config they're part of. */
export interface TailscaleData extends Ground {
  form: TailscaleForm;
  /** saved before: otherwise it's the first set-up */
  setUp: boolean;
  /** UDP ports the router's other services have, and whose they are */
  ports: ReadonlyMap<string, string>;
  /** the router's name, which it has in the tailnet unless it's given one */
  routerName: string;
  /** the VPN pages' servers and tunnels that are on */
  otherVpns: readonly RunningVpn[];
  present: Record<'milkflint' | 'tailscale' | 'firewall' | 'network' | 'dhcp', Section[]>;
}

/** The networks whose devices send anything into the tailnet: to its devices, or out through an exit node. */
function outgoing(form: TailscaleForm, ground: Ground): HomeNetwork[] {
  return chosen([...(form.reach ? form.reachNets : []), ...(form.useExit ? form.exitNets : [])], ground);
}

/** What every set-up has, whichever blocks are on. */
function base(form: TailscaleForm, ground: Ground, zone: Values): Wanted[] {
  const comesIn = form.share || form.offerExit;
  const nat = (name: string, family: string, src: string, src_ip: string): Wanted =>
    firewall('nat', `${TAILSCALE}_${name}`, {
      name: `Tailscale: ${family}`,
      family,
      src,
      src_ip,
      proto: ['all'],
      target: 'MASQUERADE',
    });
  return [
    firewall('zone', TAILSCALE, {
      name: TAILSCALE,
      device: [DEVICE],
      input: 'REJECT',
      output: 'ACCEPT',
      forward: 'REJECT',
      // tailnet devices know the router's address there, not those of the devices behind it
      masq: '1',
      masq6: '1',
      mtu_fix: '1',
      ...zone,
    }),
    ...outgoing(form, ground).map((n) => firewall('forwarding', `${TAILSCALE}_from_${n.id}`, { src: n.zone, dest: TAILSCALE })),
    // what comes in from the tailnet has the router's address on the networks here
    ...(comesIn && form.snat ? [nat('nat', 'ipv4', '*', TAILNET4), nat('nat6', 'ipv6', '*', TAILNET6)] : []),
    // the internet's zone only does that for IPv4, and tailnet IPv6 addresses mean nothing out there
    ...(form.offerExit && !form.snat ? [nat('nat6', 'ipv6', ground.wanZone, TAILNET6)] : []),
    ...(form.direct
      ? [
          firewall('rule', `${TAILSCALE}_port`, {
            name: 'Tailscale: direct connections',
            src: ground.wanZone,
            proto: ['udp'],
            dest_port: form.port,
            target: 'ACCEPT',
          }),
        ]
      : []),
    ...routing(`${TAILSCALE}_local`, { lookup: 'main', suppress_prefixlength: '0', priority: String(PRIORITY.local) }),
    ...routing(`${TAILSCALE}_tailnet`, {
      mark: OWN_MARK,
      invert: '1',
      lookup: TABLE,
      // never the way out through an exit node: that's its block's to give
      suppress_prefixlength: '0',
      priority: String(PRIORITY.tailnet),
    }),
    // Tailscale's own packets go out as the router's others do, Multi-WAN's choice of line included
    ...routing(`${TAILSCALE}_own`, { mark: OWN_MARK, goto: String(PRIORITY.after), priority: String(PRIORITY.own) }),
    ...routing(`${TAILSCALE}_after`, { lookup: 'main', suppress_prefixlength: '0', priority: String(PRIORITY.after) }),
  ];
}

/** Every section the settings need. */
export function wanted(form: TailscaleForm, ground: Ground): Wanted[] {
  const settings: Wanted[] = [
    { config: 'milkflint', type: TAILSCALE, name: TAILSCALE, values: settingsValues(form) },
    { config: 'tailscale', type: 'settings', name: 'settings', values: { port: form.port } },
  ];
  if (!form.enabled) return settings;
  const on = bricks.filter((b) => form[b.key]);
  const zone = on.reduce<Values>((all, b) => ({ ...all, ...b.zone?.(form) }), {});
  return [...settings, ...base(form, ground, zone), ...on.flatMap((b) => b.sections?.(form, ground) ?? [])];
}

/**
 * The page's own sections there are now: those no longer wanted go. An
 * interface called tailscale is someone else's, and does no harm.
 */
function owned(present: TailscaleData['present']): Owned[] {
  return (['firewall', 'network'] as const).flatMap((config) =>
    present[config]
      .filter((s) => isTailscaleSection(s['.name']) && s['.type'] !== 'interface')
      .map((s) => ({ config, name: s['.name'] })),
  );
}

/**
 * dnsmasq answers the router's own networks only (`localservice`): off while
 * the tailnet may ask it, and OpenWrt's default again once it no longer may.
 */
function dnsChanges(form: TailscaleForm, data: TailscaleData): Change[] {
  const dnsmasq = data.present.dhcp.find((s) => s['.type'] === 'dnsmasq');
  if (dnsmasq === undefined) return [];
  const set = (localservice: string): Change[] => [
    { op: 'set', config: 'dhcp', section: dnsmasq['.name'], values: { localservice } },
  ];
  const own = bool(dnsmasq, 'localservice', true);
  if (form.enabled && form.serveDns) return own ? set('0') : [];
  return !own && data.form.enabled && data.form.serveDns ? set('1') : [];
}

/** The changes that put `form` in place. */
export function toChanges(form: TailscaleForm, data: TailscaleData): Change[] {
  const others = form.enabled ? clearByHand(madeByHand(data.present, !data.setUp)) : [];
  return [...others, ...reconcile(wanted(form, data), owned(data.present), data.present), ...dnsChanges(form, data)];
}

/** What was changed elsewhere (LuCI, another page) since the last save: none on a router never set up. */
export function drift(data: TailscaleData): Change[] {
  return data.setUp ? toChanges(data.form, data) : [];
}

/** What a save leaves for the user to do, for the note once it's applied. */
export function nextStep(form: TailscaleForm, data: TailscaleData): string | undefined {
  const saved = data.form;
  if (!form.enabled) return undefined;
  const added = (now: readonly string[], before: readonly string[]): boolean => now.some((x) => !before.includes(x));
  const steps = [
    form.share &&
      (!saved.share || added(form.shareNets, saved.shareNets) || added(form.shareRanges, saved.shareRanges)) &&
      'the shared networks',
    form.offerExit && !saved.offerExit && 'the exit node',
  ].filter((x) => x !== false);
  return steps.length === 0 ? undefined : `Next, approve ${listText(steps)} in your tailnet.`;
}

/** What a save takes away or may break, a sentence each, for the notice above Save. */
export function consequences(form: TailscaleForm, data: TailscaleData): string[] {
  const saved = data.form;
  const out: string[] = [];
  if (saved.enabled && !form.enabled)
    out.push('Nothing at home reaches your tailnet, or the other way round, until it’s on again.');
  // none chosen yet: the form says so itself
  if (!form.enabled || !form.useExit || form.exitNode === '') return out;
  const before = saved.enabled && saved.useExit;
  const names = listText(chosen(form.exitNets, data).map((n) => n.label));
  if (names !== '' && (!before || form.exitNode !== saved.exitNode || form.exitNets.join() !== saved.exitNets.join()))
    out.push(`${names} will use the internet from ${exitLabel(form)}. Port forwards to devices there stop working.`);
  if (form.exitRouter && data.otherVpns.some((v) => v.id === WG_SERVER || v.id === OVPN_SERVER) && !(before && saved.exitRouter))
    out.push('Remote access stops working while the router’s own traffic uses an exit node.');
  return out;
}

/** The page was opened at the router's tailnet address or name. */
export function overTailnet(host: string, status: TailscaleStatus | undefined): boolean {
  const me = status?.me;
  if (me === null || me === undefined) return false;
  const name = host.replace(/^\[|\]$/g, '').toLowerCase();
  return me.addresses.includes(name) || name === me.dns_name?.toLowerCase() || name === me.name.toLowerCase();
}

/** Whether a save shuts out someone who reached this page through the tailnet. */
export function shutsOut(form: TailscaleForm, saved: TailscaleForm): boolean {
  return saved.enabled && (!form.enabled || (saved.admin && !form.admin));
}

/** milkflint.tailscale, as `uci get` gives it. */
export const settingsOf = (milkflint: readonly Section[]): Section | undefined =>
  milkflint.find((s) => s['.name'] === TAILSCALE && s['.type'] === TAILSCALE);
