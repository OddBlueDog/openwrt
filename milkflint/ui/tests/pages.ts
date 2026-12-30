// A page's save, as the page makes it: its own loader reads the router, its
// own model checks the form and works out the changes, and `apply` puts them
// on the router. With tests/fake-router.ts that's a config in memory
// (tests/household.test.ts); on a router it's the save the pages make over
// ubus. So both run what a person's clicks would, not a copy of it.
import assert from 'node:assert/strict';
import { loadDdns } from '../src/features/ddns/api.ts';
import {
  type DdnsForm,
  ddnsFormSchema,
  emptyForm as emptyDdnsForm,
  formOf as ddnsFormOf,
  newSectionName as newDdnsSectionName,
  toDeleteChanges as ddnsDeleteChanges,
  toSaveChanges as ddnsSaveChanges,
} from '../src/features/ddns/model.ts';
import { personChanges, type PersonForm } from '../src/features/device-control/model.ts';
import { loadDns } from '../src/features/dns/api.ts';
import { toChanges as dnsChanges } from '../src/features/dns/model.ts';
import { loadFirewall } from '../src/features/firewall/api.ts';
import { loadInternetData } from '../src/features/internet/api.ts';
import { type InternetForm, internetFormSchema, toChanges as internetChanges } from '../src/features/internet/model.ts';
import { editSection, moveTo } from '../src/features/firewall/model.ts';
import { natChanges, type NatForm, natFormOf, natFormSchema } from '../src/features/firewall/nat-form.ts';
import {
  formOf as ruleFormOf,
  ruleFormSchema,
  type SheetForm,
  valuesOf as ruleValuesOf,
} from '../src/features/firewall/rule-form.ts';
import { zoneChanges, type ZoneForm, zoneForm, zoneFormSchema } from '../src/features/firewall/zone-form.ts';
import { loadConfig as loadMultiWan } from '../src/features/multi-wan/api.ts';
import {
  changes as multiWanChanges,
  type Config as MultiWanConfig,
  type Plan as MultiWanPlan,
  planError,
  readPlan,
  schema as multiWanSchema,
} from '../src/features/multi-wan/model.ts';
import { type ForwardForm, formOf, forwardChanges, forwardFormSchema } from '../src/features/port-forwards/forward-form.ts';
import type { ExtraId } from '../src/features/networks.ts';
import { loadServer } from '../src/features/remote-access/api.ts';
import {
  newOvpnSection,
  newPeerSection,
  nextOvpnIp,
  nextPeerIp,
  type OvpnDeviceForm,
  type PeerForm,
  serverErrors,
  type ServerData,
  type ServerForm,
  toChanges as remoteChanges,
} from '../src/features/remote-access/model.ts';
import { loadSqm } from '../src/features/sqm/api.ts';
import { type SqmData, type SqmForm, sqmFormSchema, toChanges as sqmChanges } from '../src/features/sqm/model.ts';
import {
  deleteChanges as routeDeleteChanges,
  type Family as RouteFamily,
  routeChanges,
  type RouteForm,
  routeForm,
  routeFormSchema,
  routesOf,
} from '../src/features/static-routes/model.ts';
import { loadTailscale } from '../src/features/tailscale/api.ts';
import { type TailscaleData, toChanges as tailscaleChanges } from '../src/features/tailscale/build.ts';
import { formSchema as tailscaleSchema, type TailscaleForm } from '../src/features/tailscale/model.ts';
import { loadVlans } from '../src/features/vlans/api.ts';
import { MAIN_KEY, netKey, vlanOf } from '../src/features/vlans/bridge.ts';
import {
  rangesBesides,
  saveChanges,
  toForm,
  type VlanData,
  type VlanForm,
  vlanFor,
  vlanFormSchema,
  withoutNetwork,
  withoutVlan,
  withTagged,
} from '../src/features/vlans/model.ts';
import { type Members, type PortView, withPortView } from '../src/features/vlans/ports.ts';
import { freeAddress, type Kind, newVnet, type VnetForm } from '../src/features/vlans/vnet.ts';
import { loadClient } from '../src/features/vpn-client/api.ts';
import {
  blankTunnel,
  presentTunnels,
  toChanges as vpnChanges,
  tunnelErrors,
  type TunnelForm,
} from '../src/features/vpn-client/model.ts';
import { freeSlot, newTunnelName } from '../src/features/vpn-client/sections.ts';
import { type Change, getConfig } from '../src/lib/api/uci.ts';
import { formErrors } from '../src/lib/form/errors.ts';

/** Puts a page's changes on the router. */
export type Apply = (changes: readonly Change[]) => unknown;

/** A device Remote access lets in: its name and public key (its address is the next free one). */
export type Phone = Pick<PeerForm, 'name' | 'publicKey'>;

/**
 * WireGuard's server on (with `key`, its private key, when it has none yet),
 * reaching home and `networks`, its devices `phones`: those there by name
 * are kept, the others go.
 */
export const serverOn =
  (networks: ExtraId[], phones: Phone[], key: string) =>
  (f: ServerForm, d: ServerData): ServerForm => {
    let on: ServerForm = { ...f, enabled: true, privateKey: f.privateKey === '' ? key : f.privateKey, networks, peers: [] };
    for (const phone of phones) {
      const peer: PeerForm = f.peers.find((p) => p.name === phone.name) ?? {
        section: newPeerSection(on, d),
        ip: nextPeerIp(on) ?? '',
        otherIps: [],
        enabled: true,
        privateKey: '',
        presharedKey: '',
        ...phone,
      };
      on = { ...on, peers: [...on.peers, peer] };
    }
    return on;
  };

/** A device OpenVPN Remote access lets in: its section name (optional) and label. */
export interface OvpnPhone {
  name: string;
  section?: string;
  enabled?: boolean;
}

/**
 * OpenVPN's server on, reaching home and `networks`, with `devices` (kept by
 * section or name, others removed). Leaves WireGuard's settings untouched.
 */
export const ovpnServerOn =
  (networks: ExtraId[], devices: OvpnPhone[], opts: { tcp?: boolean; port?: string; internet?: boolean } = {}) =>
  (f: ServerForm, d: ServerData): ServerForm => {
    let on: ServerForm = {
      ...f,
      ovpnEnabled: true,
      ...(opts.tcp === undefined ? {} : { ovpnTcp: opts.tcp }),
      ...(opts.port === undefined ? {} : { ovpnPort: opts.port }),
      ...(opts.internet === undefined ? {} : { internet: opts.internet }),
      networks,
      ovpnDevices: [],
    };
    for (const dev of devices) {
      const existing = f.ovpnDevices.find((p) => (dev.section !== undefined && p.section === dev.section) || p.name === dev.name);
      const entry: OvpnDeviceForm =
        existing !== undefined
          ? { ...existing, name: dev.name, enabled: dev.enabled ?? existing.enabled }
          : {
              section: dev.section ?? newOvpnSection(on, d),
              name: dev.name,
              ip: nextOvpnIp(on) ?? '',
              enabled: dev.enabled ?? true,
            };
      on = { ...on, ovpnDevices: [...on.ovpnDevices, entry] };
    }
    return on;
  };

/** What a tunnel's provider gives: the router's key and address(es) in it, the server's key and where it is, its DNS. */
export interface Provider {
  privateKey: string;
  address: string | string[];
  publicKey: string;
  endpoint: string;
  port?: string;
  dns: string[];
}

/** Each page's saves. */
export interface Pages {
  subnets: () => Promise<{ d: VlanData; saved: VlanForm }>;
  addSubnet: (kind: Kind, vid: string, ports?: string[], patch?: Partial<VnetForm>, tagged?: string[]) => Promise<ExtraId>;
  editSubnet: (id: ExtraId, patch: Partial<VnetForm>) => Promise<void>;
  removeSubnet: (id: ExtraId) => Promise<void>;
  setPort: (port: string, view: PortView) => Promise<void>;
  addPassthroughVlan: (vid: string, label: string, members: Members) => Promise<void>;
  removeVlan: (vid: string) => Promise<void>;
  addTunnel: (provider: Provider, who: Partial<TunnelForm>) => Promise<string>;
  addOvpnTunnel: (server: string, who: Partial<TunnelForm>) => Promise<string>;
  editTunnel: (name: string, patch: Partial<TunnelForm>) => Promise<void>;
  setDirectSites: (sites: string[]) => Promise<void>;
  tunnelOn: (name: string, on: boolean) => Promise<void>;
  removeTunnel: (name: string) => Promise<void>;
  remoteAccess: (edit: (f: ServerForm, d: ServerData) => ServerForm) => Promise<void>;
  tailscale: (edit: (f: TailscaleForm, d: TailscaleData) => TailscaleForm) => Promise<void>;
  sqm: (edit: (f: SqmForm, d: SqmData) => SqmForm) => Promise<void>;
  dnsIntercept: (on: boolean) => Promise<void>;
  person: (id: string, form: PersonForm | undefined) => Promise<void>;
  portForward: (name: string, port: string, ip: string, patch?: Partial<ForwardForm>) => Promise<string>;
  deletePortForward: (section: string) => Promise<void>;
  addRule: (patch: Partial<SheetForm>) => Promise<string>;
  moveRule: (section: string, toSection: string) => Promise<void>;
  deleteRule: (section: string) => Promise<void>;
  addNat: (patch: Partial<NatForm>) => Promise<string>;
  deleteNat: (section: string) => Promise<void>;
  editZone: (name: string, patch: Partial<ZoneForm>) => Promise<void>;
  editInternet: (iface: string, patch: Partial<InternetForm>) => Promise<void>;
  multiWan: (edit: (plan: MultiWanPlan, cfg: MultiWanConfig) => MultiWanPlan) => Promise<void>;
  addDdns: (patch: Partial<DdnsForm>) => Promise<string>;
  editDdns: (section: string, patch: Partial<DdnsForm>) => Promise<void>;
  removeDdns: (section: string) => Promise<void>;
  addStaticRoute: (family: RouteFamily, patch: Partial<RouteForm>) => Promise<string>;
  deleteStaticRoute: (section: string) => Promise<void>;
}

export function pages(apply: Apply): Pages {
  async function subnets(): Promise<{ d: VlanData; saved: VlanForm }> {
    const d = await loadVlans();
    return { d, saved: toForm(d) };
  }

  /**
   * A new subnet of `kind` on VLAN `vid`: `ports` its own (devices plug in),
   * `tagged` the ports that carry it tagged beside what they have (a switch
   * or access point there). Its id.
   */
  async function addSubnet(
    kind: Kind,
    vid: string,
    ports: string[] = [],
    patch: Partial<VnetForm> = {},
    tagged: string[] = [],
  ): Promise<ExtraId> {
    const { d, saved } = await subnets();
    const id = kind === 'visitors' ? d.freeGuestIds[0] : d.freeIds[0];
    assert.ok(id !== undefined, 'no id left for another subnet');
    const taken = { labels: saved.nets.map((n) => n.label), ssids: [] };
    const f = { ...newVnet(id, kind, freeAddress(Number(vid), rangesBesides(d, saved.nets, undefined)), d.ctx, taken), ...patch };
    let vlans = [...saved.vlans, { ...vlanFor(id, saved.vlans), vid }];
    for (const p of ports) vlans = withPortView(vlans, p, { mode: 'access', vlan: netKey(id) });
    for (const p of tagged) vlans = withTagged(vlans, netKey(id), p, true);
    const form = { vlans, nets: [...saved.nets, f] };
    assert.deepEqual(formErrors(vlanFormSchema(d), form), {});
    await apply(saveChanges(form, saved, d));
    return id;
  }

  async function editSubnet(id: ExtraId, patch: Partial<VnetForm>): Promise<void> {
    const { d, saved } = await subnets();
    assert.ok(
      saved.nets.some((n) => n.id === id),
      `no subnet ${id}`,
    );
    const form = { ...saved, nets: saved.nets.map((n) => (n.id === id ? { ...n, ...patch } : n)) };
    assert.deepEqual(formErrors(vlanFormSchema(d), form), {});
    await apply(saveChanges(form, saved, d));
  }

  async function removeSubnet(id: ExtraId): Promise<void> {
    const { d, saved } = await subnets();
    await apply(saveChanges(withoutNetwork(saved, id), saved, d));
  }

  /** Resolve `MAIN_KEY` or `net:<id>` to the VLAN entry's live `.key` (its UCI section name once saved). */
  function resolveVlanKey(vlans: VlanForm['vlans'], key: string): string {
    if (key === MAIN_KEY) return vlans.find((v) => v.owner.kind === 'lan')?.key ?? key;
    if (key.startsWith('net:')) {
      const id = key.slice(4) as ExtraId;
      return vlanOf(vlans, id)?.key ?? key;
    }
    return key;
  }

  async function setPort(port: string, view: PortView): Promise<void> {
    const { d, saved } = await subnets();
    const resolved: PortView =
      view.mode === 'access'
        ? { mode: 'access', vlan: resolveVlanKey(saved.vlans, view.vlan) }
        : view.mode === 'trunk'
          ? {
              mode: 'trunk',
              native: view.native === undefined ? undefined : resolveVlanKey(saved.vlans, view.native),
              tagged: view.tagged.map((k) => resolveVlanKey(saved.vlans, k)),
            }
          : view;
    const form = { ...saved, vlans: withPortView(saved.vlans, port, resolved) };
    assert.deepEqual(formErrors(vlanFormSchema(d), form), {});
    await apply(saveChanges(form, saved, d));
  }

  async function addPassthroughVlan(vid: string, label: string, members: Members): Promise<void> {
    const { d, saved } = await subnets();
    const key = `pass:${vid}`;
    let vlans: VlanForm['vlans'] = [
      ...saved.vlans,
      { key, vid, owner: { kind: 'none' as const }, local: false, label, members: {} },
    ];
    for (const [port, m] of Object.entries(members)) {
      if (!m.tagged && m.pvid) {
        vlans = withPortView(vlans, port, { mode: 'access', vlan: key });
      } else {
        vlans = vlans.map((v) => (v.key === key ? { ...v, members: { ...v.members, [port]: m } } : v));
      }
    }
    const form = { ...saved, vlans };
    assert.deepEqual(formErrors(vlanFormSchema(d), form), {});
    await apply(saveChanges(form, saved, d));
  }

  async function removeVlan(vid: string): Promise<void> {
    const { d, saved } = await subnets();
    const target = saved.vlans.find((v) => v.vid === vid);
    assert.ok(target !== undefined, `no VLAN ${vid}`);
    const form = withoutVlan(saved, target.key);
    assert.deepEqual(formErrors(vlanFormSchema(d), form), {});
    await apply(saveChanges(form, saved, d));
  }

  /** A WireGuard tunnel as its provider's file fills it in, for `who`; its name. */
  async function addTunnel(provider: Provider, who: Partial<TunnelForm>): Promise<string> {
    const d = await loadClient();
    const name = newTunnelName('wireguard', new Set(presentTunnels(d.present.network)));
    const t: TunnelForm = {
      ...blankTunnel('wireguard', name, freeSlot(d.tunnels.map((x) => x.slot)), d),
      privateKey: provider.privateKey,
      addresses: Array.isArray(provider.address) ? provider.address : [provider.address],
      publicKey: provider.publicKey,
      endpointHost: provider.endpoint,
      ...(provider.port === undefined ? {} : { endpointPort: provider.port }),
      dns: provider.dns,
      shaper: false,
      ...who,
    };
    assert.deepEqual(tunnelErrors(t, d, d.tunnels), {});
    await apply(vpnChanges([...d.tunnels, t], d.direct, d));
    return name;
  }

  /** An OpenVPN tunnel to `server`, its provider's .ovpn imported, for `who`; its name. */
  async function addOvpnTunnel(server: string, who: Partial<TunnelForm>): Promise<string> {
    const d = await loadClient();
    const name = newTunnelName('openvpn', new Set(presentTunnels(d.present.network)));
    const t: TunnelForm = {
      ...blankTunnel('openvpn', name, freeSlot(d.tunnels.map((x) => x.slot)), d),
      ovpnConfig: `/etc/openvpn/milkflint/${name}.ovpn`,
      ovpnServer: server,
      shaper: false,
      ...who,
    };
    assert.deepEqual(tunnelErrors(t, d, d.tunnels), {});
    await apply(vpnChanges([...d.tunnels, t], d.direct, d));
    return name;
  }

  async function editTunnel(name: string, patch: Partial<TunnelForm>): Promise<void> {
    const d = await loadClient();
    const cur = d.tunnels.find((t) => t.name === name);
    assert.ok(cur !== undefined, `no tunnel ${name}`);
    const next: TunnelForm = { ...cur, ...patch };
    assert.deepEqual(
      tunnelErrors(
        next,
        d,
        d.tunnels.filter((t) => t.name !== name),
      ),
      {},
    );
    await apply(
      vpnChanges(
        d.tunnels.map((t) => (t.name === name ? next : t)),
        d.direct,
        d,
      ),
    );
  }

  async function setDirectSites(sites: string[]): Promise<void> {
    const d = await loadClient();
    await apply(vpnChanges(d.tunnels, sites, d));
  }

  /** A tunnel's switch on Send through a VPN. */
  async function tunnelOn(name: string, on: boolean): Promise<void> {
    const d = await loadClient();
    assert.ok(
      d.tunnels.some((t) => t.name === name),
      `no tunnel ${name}`,
    );
    await apply(
      vpnChanges(
        d.tunnels.map((t) => (t.name === name ? { ...t, enabled: on } : t)),
        d.direct,
        d,
      ),
    );
  }

  async function removeTunnel(name: string): Promise<void> {
    const d = await loadClient();
    const rest = d.tunnels.filter((t) => t.name !== name);
    await apply(vpnChanges(rest, d.direct, d));
  }

  /** Remote access saved as `edit` leaves its form. */
  async function remoteAccess(edit: (f: ServerForm, d: ServerData) => ServerForm): Promise<void> {
    const d = await loadServer();
    const f = edit(d.form, d);
    assert.deepEqual(serverErrors(f, d), {});
    await apply(remoteChanges(f, d));
  }

  /** The Tailscale page saved as `edit` leaves its form. */
  async function tailscale(edit: (f: TailscaleForm, d: TailscaleData) => TailscaleForm): Promise<void> {
    const d = await loadTailscale();
    const f = edit(d.form, d);
    assert.deepEqual(formErrors(tailscaleSchema(d), f), {});
    await apply(tailscaleChanges(f, d));
  }

  /** The Smart Queue page saved as `edit` leaves its form. */
  async function sqm(edit: (f: SqmForm, d: SqmData) => SqmForm): Promise<void> {
    const d = await loadSqm();
    const f = edit(d.form, d);
    assert.deepEqual(formErrors(sqmFormSchema(d), f), {});
    await apply(sqmChanges(f, d));
  }

  /** The DNS page's "catch devices with their own DNS". */
  async function dnsIntercept(on: boolean): Promise<void> {
    const d = await loadDns();
    await apply(dnsChanges({ ...d.form, intercept: on }, d));
  }

  /** Device control: person `id` as `form` has them, or removed. */
  async function person(id: string, form: PersonForm | undefined): Promise<void> {
    const fw = await loadFirewall();
    await apply(
      personChanges(id, form, { cfg: fw.cfg, firewall: fw.sections, milkflint: fw.milkflint, deviceName: () => undefined }),
    );
  }

  /** A port forward from the internet to a device, as the Port forwards page adds one; returns its section name. */
  async function portForward(name: string, port: string, ip: string, patch: Partial<ForwardForm> = {}): Promise<string> {
    const data = await loadFirewall();
    const before = new Set(data.sections.map((s) => s['.name']));
    const f: ForwardForm = { ...formOf(undefined, data), name, extPort: port, ip, manual: true, reserve: false, ...patch };
    assert.deepEqual(formErrors(forwardFormSchema(undefined, data), f), {});
    await apply(forwardChanges(f, undefined, data));
    const after = await getConfig('firewall');
    const added = after.find((s) => s['.type'] === 'redirect' && !before.has(s['.name']));
    assert.ok(added !== undefined, 'new port forward section not found');
    return added['.name'];
  }

  async function deletePortForward(section: string): Promise<void> {
    await apply([{ op: 'delete', config: 'firewall', section }]);
  }

  /** A custom traffic rule on the Firewall page; returns its section name. */
  async function addRule(patch: Partial<SheetForm>): Promise<string> {
    const data = await loadFirewall();
    const before = new Set(data.sections.map((s) => s['.name']));
    const f: SheetForm = { ...ruleFormOf(undefined, undefined, undefined), ...patch };
    assert.deepEqual(formErrors(ruleFormSchema(data.cfg), f), {});
    await apply(editSection('rule', undefined, ruleValuesOf(f, undefined)));
    const after = await getConfig('firewall');
    const added = after.find((s) => s['.type'] === 'rule' && !before.has(s['.name']));
    assert.ok(added !== undefined, 'new firewall rule section not found');
    return added['.name'];
  }

  async function moveRule(section: string, toSection: string): Promise<void> {
    const data = await loadFirewall();
    const order = data.sections.map((s) => s['.name']);
    await apply([moveTo(order, section, toSection)]);
  }

  async function deleteRule(section: string): Promise<void> {
    await apply([{ op: 'delete', config: 'firewall', section }]);
  }

  /** A custom NAT rule on the Firewall page; returns its section name. */
  async function addNat(patch: Partial<NatForm>): Promise<string> {
    const data = await loadFirewall();
    const before = new Set(data.sections.map((s) => s['.name']));
    const f: NatForm = { ...natFormOf(undefined, data.cfg), ...patch };
    assert.deepEqual(formErrors(natFormSchema, f), {});
    await apply(natChanges(f, undefined));
    const after = await getConfig('firewall');
    const added = after.find((s) => s['.type'] === 'nat' && !before.has(s['.name']));
    assert.ok(added !== undefined, 'new firewall nat section not found');
    return added['.name'];
  }

  async function deleteNat(section: string): Promise<void> {
    await apply([{ op: 'delete', config: 'firewall', section }]);
  }

  async function editZone(name: string, patch: Partial<ZoneForm>): Promise<void> {
    const data = await loadFirewall();
    const zone = data.cfg.zones.find((z) => z.name === name);
    assert.ok(zone !== undefined, `no zone ${name}`);
    const f: ZoneForm = { ...zoneForm(zone, data), ...patch };
    assert.deepEqual(formErrors(zoneFormSchema(zone, data.cfg), f), {});
    await apply(zoneChanges(f, zone, data));
  }

  /** Internet page save for `iface` (`wan`, `mfwan_lan1`, `mfwan_lan3`, `wan2`, ...). */
  async function editInternet(iface: string, patch: Partial<InternetForm>): Promise<void> {
    const data = await loadInternetData();
    const conn = data.connections.find((c) => c.iface === iface);
    assert.ok(conn !== undefined, `no internet connection ${iface}`);
    const next: InternetForm = { ...conn.form, ...patch };
    assert.deepEqual(formErrors(internetFormSchema, next), {});
    await apply(internetChanges(next, conn.form));
  }

  /** Multi-WAN plan saved as `edit` leaves it. */
  async function multiWan(edit: (plan: MultiWanPlan, cfg: MultiWanConfig) => MultiWanPlan): Promise<void> {
    const cfg = await loadMultiWan();
    assert.ok(cfg !== null, 'mwan3 config missing');
    const next = edit(readPlan(cfg), cfg);
    assert.deepEqual(formErrors(multiWanSchema(cfg), next), {});
    assert.equal(planError(next, cfg), undefined);
    await apply(multiWanChanges(next, cfg));
  }

  /** A DDNS entry saved on the Dynamic DNS page; returns its section name. */
  async function addDdns(patch: Partial<DdnsForm>): Promise<string> {
    const data = await loadDdns();
    const f: DdnsForm = { ...emptyDdnsForm(patch.provider ?? 'desec', data.connections), ...patch };
    assert.deepEqual(formErrors(ddnsFormSchema, f), {});
    const name = newDdnsSectionName(f, data.sections);
    await apply(ddnsSaveChanges(f, undefined, data.sections));
    return name;
  }

  async function editDdns(section: string, patch: Partial<DdnsForm>): Promise<void> {
    const data = await loadDdns();
    const existing = data.entries.find((e) => e.section === section);
    assert.ok(existing !== undefined, `no ddns entry ${section}`);
    const f: DdnsForm = { ...ddnsFormOf(existing, data.connections), ...patch };
    assert.deepEqual(formErrors(ddnsFormSchema, f), {});
    await apply(ddnsSaveChanges(f, existing, data.sections));
  }

  async function removeDdns(section: string): Promise<void> {
    const data = await loadDdns();
    const existing = data.entries.find((e) => e.section === section);
    assert.ok(existing !== undefined, `no ddns entry ${section}`);
    await apply(ddnsDeleteChanges(existing));
  }

  /** A static route saved on the Static routes page; returns its section name. */
  async function addStaticRoute(family: RouteFamily, patch: Partial<RouteForm>): Promise<string> {
    const net = await getConfig('network');
    const before = new Set(net.map((s) => s['.name']));
    const ifaces = net.filter((s) => s['.type'] === 'interface' && s['.name'] !== 'loopback').map((s) => s['.name']);
    const f: RouteForm = { ...routeForm(undefined, family, patch.interface ?? ifaces[0] ?? 'lan'), ...patch };
    assert.deepEqual(formErrors(routeFormSchema(ifaces, net), f), {});
    await apply(routeChanges(f, undefined, net));
    const after = await getConfig('network');
    const added = after.find((s) => (s['.type'] === 'route' || s['.type'] === 'route6') && !before.has(s['.name']));
    assert.ok(added !== undefined, 'new static route section not found');
    return added['.name'];
  }

  async function deleteStaticRoute(section: string): Promise<void> {
    const net = await getConfig('network');
    const route = routesOf(net).find((r) => r.section === section);
    assert.ok(route !== undefined, `no static route ${section}`);
    await apply(routeDeleteChanges(route));
  }

  return {
    subnets,
    addSubnet,
    editSubnet,
    removeSubnet,
    setPort,
    addPassthroughVlan,
    removeVlan,
    addTunnel,
    addOvpnTunnel,
    editTunnel,
    setDirectSites,
    tunnelOn,
    removeTunnel,
    remoteAccess,
    tailscale,
    sqm,
    dnsIntercept,
    person,
    portForward,
    deletePortForward,
    addRule,
    moveRule,
    deleteRule,
    addNat,
    deleteNat,
    editZone,
    editInternet,
    multiWan,
    addDdns,
    editDdns,
    removeDdns,
    addStaticRoute,
    deleteStaticRoute,
  };
}
