// A pretend router for the tests that run several pages on one config: it
// answers the pages' own reads (uci get; netifd's interfaces, from the
// config's static addresses; the board's ports) from configs held in memory,
// refuses every other call as a router without that part does (the loaders
// have a fallback for each), and takes a page's changes as uci would. So a
// test saves on one page with that page's real loader and model, and the
// next page loads what it left.
import { z } from 'zod';
import type { Change, Section } from '../src/lib/api/uci.ts';
import { ifaceAddress } from '../src/lib/api/network.ts';
import { applied } from './uci-fixture.ts';

export interface FakeRouter {
  /** the configs as they are now, by name */
  configs: Record<string, Section[]>;
  /** a page's save, applied as uci would */
  apply: (changes: readonly Change[]) => void;
  /** the real fetch back */
  restore: () => void;
}

/** One call of a batch: the session, the object, its method and the arguments. */
const request = z.object({
  id: z.number(),
  params: z.tuple([z.string(), z.string(), z.string(), z.record(z.string(), z.unknown())]),
});

const PORTS = ['lan1', 'lan2', 'lan3', 'lan4', 'lan5'];
const OK = 0;
const METHOD_NOT_FOUND = 3;
const NOT_FOUND = 4;

const text = (s: Section, option: string): string | undefined => {
  const v = s[option];
  return typeof v === 'string' ? v : Array.isArray(v) ? v[0] : undefined;
};

export function pppSession(s: Section): string {
  const name = text(s, 'pppname');
  return name !== undefined && name !== '' ? name : `pppoe-${s['.name']}`.slice(0, 15);
}

/** netifd's view: every interface with a static address is up with it, on its device. */
function interfaces(network: readonly Section[]): unknown[] {
  return network
    .filter((s) => s['.type'] === 'interface')
    .map((s) => {
      const a = ifaceAddress(text(s, 'ipaddr'), text(s, 'netmask'));
      const device = text(s, 'device') ?? s['.name'];
      return {
        interface: s['.name'],
        up: true,
        proto: text(s, 'proto') ?? 'none',
        device,
        l3_device: text(s, 'proto') === 'pppoe' ? pppSession(s) : device,
        ...(a === undefined ? {} : { 'ipv4-address': [{ address: a.ip, mask: a.prefix }] }),
      };
    });
}

/** netifd's device list: enough for Smart Queue and Interfaces loaders to see physical, bridge, VLAN and tunnel devices. */
function devices(network: readonly Section[]): Record<string, { up: boolean }> {
  const names = new Set<string>(['lo', 'eth1', 'br-lan', ...PORTS]);
  for (const s of network) {
    if (s['.type'] === 'device') {
      const name = text(s, 'name');
      if (name !== undefined && name !== '') names.add(name);
    } else if (s['.type'] === 'interface') {
      const dev = text(s, 'device');
      if (dev !== undefined && dev !== '' && !dev.startsWith('@')) names.add(dev);
      if (text(s, 'proto') === 'pppoe') names.add(pppSession(s));
      if (['wireguard', 'amneziawg'].includes(text(s, 'proto') ?? '')) names.add(s['.name']);
    }
  }
  return Object.fromEntries([...names].map((n) => [n, { up: true }]));
}

export function fakeRouter(
  configs: Record<string, Section[]>,
  reply?: (method: string, params: Record<string, unknown>) => [number, unknown?] | undefined,
): FakeRouter {
  const real = globalThis.fetch;
  const router: FakeRouter = {
    configs,
    apply(changes) {
      router.configs = applied(router.configs, changes);
    },
    restore() {
      globalThis.fetch = real;
    },
  };
  const answer = (object: string, method: string, params: Record<string, unknown>): [number, unknown?] => {
    const name = `${object}.${method}`;
    const result = reply?.(name, params);
    if (result !== undefined) return result;
    switch (name) {
      case 'uci.get': {
        const sections = router.configs[String(params['config'])];
        if (sections === undefined) return [NOT_FOUND];
        const values: Record<string, unknown> = {};
        sections.forEach((s, i) => {
          values[s['.name']] = { ...s, '.anonymous': false, '.index': i };
        });
        return [OK, { values }];
      }
      case 'network.interface.dump':
        return [OK, { interface: interfaces(router.configs['network'] ?? []) }];
      case 'network.device.status':
        return [OK, devices(router.configs['network'] ?? [])];
      case 'luci.getBuiltinEthernetPorts':
        return [OK, { result: [...PORTS.map((device) => ({ role: 'lan', device })), { role: 'wan', device: 'eth1' }] }];
      default:
        return [METHOD_NOT_FOUND];
    }
  };
  globalThis.fetch = (_input, init) => {
    const body: unknown = JSON.parse(typeof init?.body === 'string' ? init.body : '[]');
    const replies = z
      .array(request)
      .parse(Array.isArray(body) ? body : [body])
      .map(({ id, params: [, object, method, args] }) => ({ jsonrpc: '2.0', id, result: answer(object, method, args) }));
    return Promise.resolve(Response.json(replies));
  };
  return router;
}
