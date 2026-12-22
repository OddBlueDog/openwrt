// A page's save, as the page makes it: its own loader reads the router, its
// own model checks the form and works out the changes, and `apply` puts them
// on the router. With tests/fake-router.ts that's a config in memory
// (tests/household.test.ts); on a router it's the save the pages make over
// ubus. So both run what a person's clicks would, not a copy of it.
import assert from 'node:assert/strict';
import { personChanges, type PersonForm } from '../src/features/device-control/model.ts';
import { loadDns } from '../src/features/dns/api.ts';
import { toChanges as dnsChanges } from '../src/features/dns/model.ts';
import { loadFirewall } from '../src/features/firewall/api.ts';
import { formOf, forwardChanges, forwardFormSchema } from '../src/features/port-forwards/forward-form.ts';
import type { ExtraId } from '../src/features/networks.ts';
import { loadServer } from '../src/features/remote-access/api.ts';
import {
  newPeerSection,
  nextPeerIp,
  type PeerForm,
  serverErrors,
  type ServerData,
  type ServerForm,
  toChanges as remoteChanges,
} from '../src/features/remote-access/model.ts';
import { loadTailscale } from '../src/features/tailscale/api.ts';
import { type TailscaleData, toChanges as tailscaleChanges } from '../src/features/tailscale/build.ts';
import { formSchema as tailscaleSchema, type TailscaleForm } from '../src/features/tailscale/model.ts';
import { loadVlans } from '../src/features/vlans/api.ts';
import { netKey } from '../src/features/vlans/bridge.ts';
import {
  rangesBesides,
  saveChanges,
  toForm,
  type VlanData,
  type VlanForm,
  vlanFor,
  vlanFormSchema,
  withoutNetwork,
  withTagged,
} from '../src/features/vlans/model.ts';
import { withPortView } from '../src/features/vlans/ports.ts';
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
import type { Change } from '../src/lib/api/uci.ts';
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

/** What a tunnel's provider gives: the router's key and address in it, the server's key and where it is, its DNS. */
export interface Provider {
  privateKey: string;
  address: string;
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
  addTunnel: (provider: Provider, who: Partial<TunnelForm>) => Promise<string>;
  addOvpnTunnel: (server: string, who: Partial<TunnelForm>) => Promise<string>;
  tunnelOn: (name: string, on: boolean) => Promise<void>;
  removeTunnel: (name: string) => Promise<void>;
  remoteAccess: (edit: (f: ServerForm, d: ServerData) => ServerForm) => Promise<void>;
  tailscale: (edit: (f: TailscaleForm, d: TailscaleData) => TailscaleForm) => Promise<void>;
  dnsIntercept: (on: boolean) => Promise<void>;
  person: (id: string, form: PersonForm | undefined) => Promise<void>;
  portForward: (name: string, port: string, ip: string) => Promise<void>;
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

  /** A WireGuard tunnel as its provider's file fills it in, for `who`; its name. */
  async function addTunnel(provider: Provider, who: Partial<TunnelForm>): Promise<string> {
    const d = await loadClient();
    const name = newTunnelName('wireguard', new Set(presentTunnels(d.present.network)));
    const t: TunnelForm = {
      ...blankTunnel('wireguard', name, freeSlot(d.tunnels.map((x) => x.slot)), d),
      privateKey: provider.privateKey,
      addresses: [provider.address],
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

  /** A port forward from the internet to a device, as the Port forwards page adds one. */
  async function portForward(name: string, port: string, ip: string): Promise<void> {
    const data = await loadFirewall();
    const f = { ...formOf(undefined, data), name, extPort: port, ip, manual: true, reserve: false };
    assert.deepEqual(formErrors(forwardFormSchema(undefined, data), f), {});
    await apply(forwardChanges(f, undefined, data));
  }

  return {
    subnets,
    addSubnet,
    editSubnet,
    removeSubnet,
    addTunnel,
    addOvpnTunnel,
    tunnelOn,
    removeTunnel,
    remoteAccess,
    tailscale,
    dnsIntercept,
    person,
    portForward,
  };
}
