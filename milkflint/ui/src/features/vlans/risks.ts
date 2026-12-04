// What a save on Subnets & VLANs could break, said before it does. Two kinds:
// ways to lose this page (lockouts: the save asks "Save anyway?") and ways
// to leave devices with no address, no router or no working DNS (warnings).
// Nothing here stops a save: each is a combination someone may want on
// purpose (a port given to an IPTV feed, a camera subnet with fixed
// addresses). `here` is the router address this page was opened at, when
// it's one: it says which network the browser is on.
// Plain functions, so the tests check them.
import { evaluate } from '@tanstack/react-form';
import { inSubnet, ipToInt } from '@/lib/api/network';
import { listText } from '@/lib/format';
import { isPrivateIpv4 } from '@/lib/schemas';
import type { PortLink } from './api';
import { mainVlan, type VlanEntry } from './bridge';
import { saveWarnings, type VlanData, type VlanForm } from './model';
import { portView } from './ports';
import type { Creds, Radio } from '../wifi-guest/model';
import { dnsList, type VnetForm } from './vnet';

export interface Risks {
  /** this page may be lost: the save asks first */
  lockouts: string[];
  /** devices may be left without an address, the router or DNS */
  warnings: string[];
}

export interface RiskEnv {
  /** the router address this page was opened at, if it's an IPv4 address */
  here?: string | undefined;
  /** each port's link now: a port cut off with something plugged in is said */
  links?: Readonly<Record<string, PortLink>> | undefined;
}

/** The address this page was opened at, when it's an IPv4 address (not a name like router.lan). */
export function pageHost(): string | undefined {
  if (typeof location === 'undefined') return undefined;
  return ipToInt(location.hostname) === undefined ? undefined : location.hostname;
}

/** A VLAN the router has no network on: frames only pass between its ports, nothing hands out addresses there. */
function routerless(v: VlanEntry): boolean {
  return v.owner.kind === 'none' || !v.local;
}

/** "eth0", "LAN 1 and LAN 2" */
function portsOf(d: VlanData, devices: readonly string[]): string {
  return listText(devices.map((p) => d.l2.ports.find((x) => x.device === p)?.label ?? p));
}

/** The networks' names: the main network's and each subnet's, by its range, for DNS servers that sit in one. */
function rangeName(
  ip: string,
  d: VlanData,
  nets: readonly VnetForm[],
): { kind: 'main' } | { kind: 'net'; f: VnetForm } | undefined {
  if (d.main.ipaddr !== undefined && d.main.prefix !== undefined && inSubnet(ip, d.main.ipaddr, d.main.prefix))
    return { kind: 'main' };
  const f = nets.find((n) => inSubnet(ip, n.ipaddr, Number(n.prefix)));
  return f === undefined ? undefined : { kind: 'net', f };
}

function labelOf(f: VnetForm): string {
  return f.label.trim() === '' ? f.id : f.label.trim();
}

/** Each band a subnet's Wi-Fi is on, with what it broadcasts there. */
function bandsOf(f: VnetForm, radios: readonly Radio[]): Map<string, Creds> {
  const on = f.wifi.enabled ? radios.filter((r) => f.wifi.bands[r.name] === true) : [];
  return new Map(on.map((r) => [r.name, f.wifi.same ? f.wifi.creds : (f.wifi.own[r.name] ?? f.wifi.creds)]));
}

/**
 * What a save does to the devices on a subnet's Wi-Fi that's on the air now:
 * it goes off, they join again with a new name or password, or it restarts.
 */
export function wifiChange(f: VnetForm, before: VnetForm | undefined, radios: readonly Radio[]): string | undefined {
  // a new subnet, or one whose Wi-Fi is off, has no devices on it to drop
  if (before?.wifi.enabled !== true) return undefined;
  const label = labelOf(f);
  if (!f.wifi.enabled) return `${label}’s Wi-Fi goes off the air: its devices lose it.`;
  const was = bandsOf(before, radios);
  const now = bandsOf(f, radios);
  const kept = [...now].filter(([r]) => was.has(r));
  const renamed = kept.some(([r, c]) => c.ssid !== was.get(r)?.ssid);
  const rekeyed = kept.some(([r, c]) => c.encryption !== 'none' && c.key !== was.get(r)?.key);
  if (renamed || rekeyed) {
    const what = renamed && rekeyed ? 'name and password' : renamed ? 'name' : 'password';
    return `Devices on ${label} have to join again with its new ${what}.`;
  }
  const restarted =
    now.size !== was.size ||
    [...now.keys()].some((r) => !was.has(r)) ||
    kept.some(([r, c]) => c.encryption !== was.get(r)?.encryption) ||
    f.wifi.isolate !== before.wifi.isolate;
  return restarted ? `${label}’s Wi-Fi restarts where it changes: its devices reconnect within a few seconds.` : undefined;
}

/** Everything a save of `form` (from `saved`) could break, beside what saveWarnings says it does. */
export function saveRisks(form: VlanForm, saved: VlanForm, d: VlanData, env: RiskEnv = {}): Risks {
  const lockouts: string[] = [];
  const warnings: string[] = [...saveWarnings(form, saved, d)];
  const order = d.l2.ports.map((p) => p.device);
  const main = mainVlan(form.vlans);
  const wasMain = mainVlan(saved.vlans);

  if (d.l2.bridge !== undefined && main !== undefined) {
    // 1. the main network on no Ethernet port: a computer on a cable loses the router
    const mainPorts = order.filter((p) => main.members[p]?.tagged === false && main.members[p].pvid);
    const hadPorts = order.some((p) => wasMain?.members[p]?.tagged === false && wasMain.members[p].pvid);
    if (mainPorts.length === 0 && hadPorts)
      lockouts.push(
        d.main.ssids.length > 0
          ? 'No Ethernet port is on your main network any more: a computer on a cable loses the router and this page, and only its Wi-Fi reaches it.'
          : 'No Ethernet port is on your main network any more: a computer on a cable loses the router and this page.',
      );

    // 2. the router off its own main network's VLAN (LuCI's Local, in the table)
    if (!main.local && wasMain?.local !== false)
      lockouts.push(
        `The router leaves its own main network (VLAN ${main.vid} isn’t local): every device on it, wired or Wi-Fi, loses the router and this page.`,
      );

    // 3. ports untagged on a VLAN the router isn't on: no address, no router there
    for (const v of form.vlans) {
      if (!routerless(v)) continue;
      const before = saved.vlans.find((x) => x.key === v.key);
      const fresh = order.filter(
        (p) =>
          v.members[p]?.tagged === false &&
          v.members[p].pvid &&
          !(before?.members[p]?.tagged === false && before.members[p].pvid),
      );
      if (fresh.length === 0) continue;
      const fromMain = fresh.filter((p) => wasMain?.members[p]?.tagged === false && wasMain.members[p].pvid);
      const others = fresh.filter((p) => !fromMain.includes(p));
      const what = v.owner.kind === 'none' && v.label.trim() !== '' ? `${v.label.trim()} (VLAN ${v.vid})` : `VLAN ${v.vid}`;
      if (fromMain.length > 0)
        lockouts.push(
          `${portsOf(d, fromMain)} ${fromMain.length === 1 ? 'goes' : 'go'} onto ${what}, which the router isn’t on: anything plugged in there gets no address from it and loses this page.`,
        );
      if (others.length > 0)
        warnings.push(
          `Devices plugged into ${portsOf(d, others)} get no address from the router: ${what} only passes frames between ports.`,
        );
    }

    // 4. a subnet's own VLAN no longer local: its ports reach none of its addresses
    for (const v of form.vlans) {
      if (v.owner.kind !== 'extra' || v.local || Object.keys(v.members).length === 0) continue;
      if (saved.vlans.find((x) => x.key === v.key)?.local === false) continue;
      warnings.push(`VLAN ${v.vid} isn’t local: devices on its ports get no address or router from ${d.labels[v.owner.id]}.`);
    }

    // 5. ports that lose what they had untagged: a plain device there is cut off
    for (const p of order) {
      const was = portView(p, saved.vlans);
      const now = portView(p, form.vlans);
      if (evaluate(was, now)) continue;
      const hadNative = was.mode === 'access' || (was.mode === 'trunk' && was.native !== undefined);
      const plugged = env.links?.[p]?.up === true;
      if (now.mode === 'off' && hadNative && plugged)
        warnings.push(`${portsOf(d, [p])} carries no network now: what’s plugged in there is cut off.`);
      else if (now.mode === 'trunk' && now.native === undefined && hadNative)
        warnings.push(
          `${portsOf(d, [p])} carries tagged VLANs only now: a plain device plugged in there, not a switch or access point, is cut off.`,
        );
    }
  }

  // 6. the subnets: their Wi-Fi going off or changing, no DHCP, DNS servers they can't reach, the network this page is on
  for (const f of form.nets) {
    const before = saved.nets.find((s) => s.id === f.id);
    const label = labelOf(f);
    const wifi = wifiChange(f, before, d.ctx.radios);
    if (wifi !== undefined) warnings.push(wifi);
    if (!f.dhcp && before?.dhcp !== false)
      warnings.push(`${label} hands out no addresses: each of its devices needs one set by hand.`);
    const reachChanged =
      before?.dns !== f.dns || before.toLan !== f.toLan || before.internet !== f.internet || !evaluate(before.others, f.others);
    if (reachChanged) {
      for (const server of dnsList(f.dns)) {
        const ip = ipToInt(server);
        if (ip === undefined || server === f.ipaddr) continue;
        const inRange = rangeName(server, d, form.nets);
        if (inRange?.kind === 'main' && !f.toLan)
          warnings.push(
            `${label}’s DNS server ${server} is on your main network, which ${label} can’t reach: its lookups fail. Turn on “It can reach your devices”, or leave DNS to the router.`,
          );
        else if (inRange?.kind === 'net' && inRange.f.id !== f.id && !f.others.includes(inRange.f.id))
          warnings.push(
            `${label}’s DNS server ${server} is on ${labelOf(inRange.f)}, which ${label} can’t reach: its lookups fail.`,
          );
        else if (inRange === undefined && !isPrivateIpv4(ip) && f.internet === 'none')
          warnings.push(`${label} has no internet, so its DNS server ${server} can’t be reached: leave DNS to the router.`);
      }
    }
    // this page was opened on it
    if (env.here !== undefined && env.here === before?.ipaddr) {
      if (f.ipaddr !== before.ipaddr)
        lockouts.push(`You’re on ${label} now: its new address takes this page away; open it again at ${f.ipaddr}.`);
      else if (!f.router && before.router)
        lockouts.push(`You’re on ${label} now: without the router’s pages its devices, this one too, lose this page.`);
    }
  }
  if (env.here !== undefined) {
    const gone = saved.nets.find((s) => s.ipaddr === env.here && !form.nets.some((f) => f.id === s.id));
    if (gone !== undefined) lockouts.push(`You’re on ${labelOf(gone)} now: removing it takes this page away.`);
  }

  // a port's move off the main network is said once: by the lockout that covers it
  const said = lockouts.length > 0 ? warnings.filter((w) => !/ leaves? the main network: /.test(w)) : warnings;
  return { lockouts, warnings: said };
}
