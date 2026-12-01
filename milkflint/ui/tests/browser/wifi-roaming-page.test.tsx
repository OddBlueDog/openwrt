// Wi-Fi roaming page against a pretend router: starts off with nothing running,
// turns on 802.11r/k/v + usteer, skips 802.11r on open APs automatically,
// writes usteer.enabled (not legacy disabled), warns on wpad-basic, and renders
// live usteer neighbour APs.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import type { RoamingNeighbor } from '@/features/wifi-roaming/model';
import { WifiRoamingPage } from '@/features/wifi-roaming/page';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

interface MockSection {
  '.type': string;
  '.name': string;
  '.anonymous': boolean;
  '.index': number;
  [k: string]: unknown;
}

const router = vi.hoisted(() => ({
  wpadFull: true,
  usteerInstalled: true,
  neighbors: [] as RoamingNeighbor[],
  configs: new Map<string, Map<string, MockSection>>(),
  staged: new Map<string, Map<string, MockSection>>(),
  syncCount: 0,
}));

function paramStr(params: Record<string, unknown>, key: string, fallback = ''): string {
  const v = params[key];
  return typeof v === 'string' ? v : fallback;
}

function cloneConfigs(src: Map<string, Map<string, MockSection>>): Map<string, Map<string, MockSection>> {
  const out = new Map<string, Map<string, MockSection>>();
  for (const [cfg, secs] of src) {
    const copy = new Map<string, MockSection>();
    for (const [k, v] of secs) copy.set(k, { ...v });
    out.set(cfg, copy);
  }
  return out;
}

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (object: string, method: string, params: Record<string, unknown> = {}, schema: { parse: (v: unknown) => unknown }) => {
      const key = `${object}.${method}`;
      if (key === 'uci.get') {
        const cfg = paramStr(params, 'config');
        const secs = router.configs.get(cfg);
        if (secs === undefined) return Promise.reject(new real.UbusError(object, method, real.UbusStatus.notFound));
        return Promise.resolve(schema.parse({ values: Object.fromEntries(secs.entries()) }));
      }
      if (key === 'uci.changes') {
        return Promise.resolve(schema.parse({ changes: {} }));
      }
      if (key === 'milkflint.roaming.status') {
        const usteerSecs = [...(router.configs.get('usteer')?.values() ?? [])];
        const lastUsteer = usteerSecs.filter((s) => s['.type'] === 'usteer').at(-1);
        const running = lastUsteer?.['enabled'] === '1';
        return Promise.resolve(
          schema.parse({
            wpad_full: router.wpadFull,
            usteer_installed: router.usteerInstalled,
            usteer_running: running,
            ft_ifaces: [],
            local_nodes: running ? 2 : 0,
            neighbors: router.neighbors,
          }),
        );
      }
      if (key === 'milkflint.roaming.sync') {
        router.syncCount++;
        const usteerSecs = [...(router.configs.get('usteer')?.values() ?? [])];
        const lastUsteer = usteerSecs.filter((s) => s['.type'] === 'usteer').at(-1);
        return Promise.resolve(schema.parse({ synced: true, usteer_enabled: lastUsteer?.['enabled'] === '1' }));
      }
      return Promise.reject(new real.UbusError(object, method, real.UbusStatus.methodNotFound));
    },
    exec: (object: string, method: string, params: Record<string, unknown> = {}) => {
      const key = `${object}.${method}`;
      if (key === 'uci.revert') {
        router.staged = cloneConfigs(router.configs);
        return Promise.resolve();
      }
      if (key === 'uci.add') {
        const cfg = paramStr(params, 'config');
        const secs = router.staged.get(cfg) ?? new Map<string, MockSection>();
        const name = paramStr(params, 'name', `sec_${String(secs.size)}`);
        const values = (params['values'] ?? {}) as Record<string, unknown>;
        secs.set(name, {
          '.type': paramStr(params, 'type', 'section'),
          '.name': name,
          '.anonymous': false,
          '.index': secs.size,
          ...values,
        });
        router.staged.set(cfg, secs);
        return Promise.resolve();
      }
      if (key === 'uci.set') {
        const cfg = paramStr(params, 'config');
        const name = paramStr(params, 'section');
        const secs = router.staged.get(cfg);
        const cur = secs?.get(name);
        if (secs !== undefined && cur !== undefined) {
          const values = (params['values'] ?? {}) as Record<string, unknown>;
          secs.set(name, { ...cur, ...values });
        }
        return Promise.resolve();
      }
      if (key === 'uci.delete') {
        const cfg = paramStr(params, 'config');
        const name = paramStr(params, 'section');
        const options = params['options'] as string[] | undefined;
        const secs = router.staged.get(cfg);
        if (secs !== undefined) {
          if (options === undefined) {
            secs.delete(name);
          } else {
            const cur = secs.get(name);
            if (cur !== undefined) {
              const drop = new Set(options);
              secs.set(name, Object.fromEntries(Object.entries(cur).filter(([k]) => !drop.has(k))) as MockSection);
            }
          }
        }
        return Promise.resolve();
      }
      if (key === 'uci.apply') {
        router.configs = cloneConfigs(router.staged);
        return Promise.resolve();
      }
      return Promise.resolve();
    },
  };
});

beforeEach(() => {
  router.wpadFull = true;
  router.usteerInstalled = true;
  router.neighbors = [];
  router.syncCount = 0;
  router.configs = new Map([
    [
      'wireless',
      new Map<string, MockSection>([
        ['radio0', { '.type': 'wifi-device', '.name': 'radio0', '.anonymous': false, '.index': 0, band: '2g' }],
        ['radio1', { '.type': 'wifi-device', '.name': 'radio1', '.anonymous': false, '.index': 1, band: '5g' }],
        [
          'default_radio1',
          {
            '.type': 'wifi-iface',
            '.name': 'default_radio1',
            '.anonymous': false,
            '.index': 2,
            device: 'radio1',
            mode: 'ap',
            network: 'lan',
            ssid: 'Home',
            encryption: 'sae-mixed',
          },
        ],
        [
          'open_iot',
          {
            '.type': 'wifi-iface',
            '.name': 'open_iot',
            '.anonymous': false,
            '.index': 3,
            device: 'radio0',
            mode: 'ap',
            network: 'lan',
            ssid: 'OpenIoT',
            encryption: 'none',
          },
        ],
      ]),
    ],
    [
      'usteer',
      new Map<string, MockSection>([
        ['cfg0', { '.type': 'usteer', '.name': 'cfg0', '.anonymous': true, '.index': 0, network: 'lan', disabled: '1' }],
      ]),
    ],
    ['milkflint', new Map<string, MockSection>()],
  ]);
  router.staged = cloneConfigs(router.configs);
});

afterEach(async () => {
  await cleanup();
});

async function openPage(): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  return renderWithProviders(
    <TooltipProvider>
      <WifiRoamingPage />
    </TooltipProvider>,
  );
}

test('starts off by default with nothing running in the background', async () => {
  const screen = await openPage();
  await expect.element(screen.getByText('Off — nothing runs in the background.')).toBeVisible();
  await expect
    .element(screen.getByText('Steering (usteer) is off. Turn it on when running multiple access points.'))
    .toBeVisible();
});

test('enables 802.11r/k/v and usteer, skips 802.11r on open AP, and syncs daemon', async () => {
  const screen = await openPage();

  await screen.getByRole('switch', { name: 'Fast Transition (802.11r)' }).click();
  await expect.element(screen.getByText(/Open or OWE networks \(OpenIoT\) skip 802\.11r automatically/)).toBeVisible();
  await screen.getByRole('textbox', { name: 'Mobility domain' }).fill('abcd');
  await screen.getByRole('switch', { name: 'Neighbour reports (802.11k)' }).click();
  await screen.getByRole('switch', { name: 'BSS transition (802.11v)' }).click();
  await screen.getByRole('switch', { name: 'Steering helper (usteer)' }).click();

  await screen.getByRole('button', { name: 'Save & apply' }).click();

  await vi.waitFor(() => {
    expect(router.syncCount).toBe(1);
  });

  const wpaAp = router.configs.get('wireless')?.get('default_radio1');
  expect(wpaAp?.['ieee80211r']).toBe('1');
  expect(wpaAp?.['mobility_domain']).toBe('abcd');
  expect(wpaAp?.['ft_over_ds']).toBe('0');
  expect(wpaAp?.['ieee80211k']).toBe('1');
  expect(wpaAp?.['bss_transition']).toBe('1');

  const openAp = router.configs.get('wireless')?.get('open_iot');
  expect(openAp?.['ieee80211r']).toBe('0');
  expect(openAp?.['ieee80211k']).toBe('1');

  const usteer = router.configs.get('usteer')?.get('cfg0');
  expect(usteer?.['enabled']).toBe('1');
  expect(usteer?.['disabled']).toBeUndefined();
});

test('warns on wpad-basic and displays remote usteer neighbour APs', async () => {
  router.wpadFull = false;
  router.configs.get('usteer')?.set('cfg0', {
    '.type': 'usteer',
    '.name': 'cfg0',
    '.anonymous': true,
    '.index': 0,
    enabled: '1',
  });
  router.neighbors = [
    {
      node: '203.0.113.2#hostapd.phy1-ap0',
      bssid: '02:11:22:33:44:55',
      ssid: 'Home',
      freq: 5180,
      n_assoc: 4,
      load: 18,
      noise: -92,
    },
  ];
  const screen = await openPage();
  await expect.element(screen.getByText('Full wpad not installed')).toBeVisible();
  // wpad-basic has no 802.11v: its hostapd would refuse an AP with it
  await expect.element(screen.getByRole('switch', { name: 'BSS transition (802.11v)' })).toBeDisabled();
  await expect.element(screen.getByText('Needs the full wpad.')).toBeVisible();
  await expect.element(screen.getByRole('cell', { name: '02:11:22:33:44:55' })).toBeVisible();
  await expect.element(screen.getByRole('cell', { name: '5 GHz (5180 MHz)' })).toBeVisible();
  await expect.element(screen.getByRole('cell', { name: '18%' })).toBeVisible();
});
