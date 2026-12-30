// 802.11s Mesh page against a pretend router: starts off by default, restricts
// backhaul bands to actual radios (no 6 GHz on dual-band Flint 2), saves role +
// Mesh ID + Gate AP password and syncs mesh11sd, updates the peer first-boot
// script live, renders live peers, and warns when mesh11sd or full wpad is absent.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import type { MeshPeer } from '@/features/mesh/model';
import { MeshPage } from '@/features/mesh/page';
import type * as Ubus from '@/lib/ubus';
import { milkflintSchemas } from '@/lib/ubus-schema.generated';
import { renderWithProviders } from './render';

interface MockSection {
  '.type': string;
  '.name': string;
  '.anonymous': boolean;
  '.index': number;
  [k: string]: unknown;
}

const router = vi.hoisted(() => ({
  installed: true,
  wpadMesh: true,
  peers: [] as MeshPeer[],
  configs: new Map<string, Map<string, MockSection>>(),
  staged: new Map<string, Map<string, MockSection>>(),
  syncCount: 0,
  syncFails: false,
  liveBand: undefined as string | undefined,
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
    call: (object: string, method: string, params: Record<string, unknown> = {}, schema?: { parse: (v: unknown) => unknown }) => {
      const key = `${object}.${method}`;
      const parse = (v: unknown): unknown => (schema !== undefined && 'parse' in schema ? schema.parse(v) : v);
      if (key === 'uci.get') {
        const cfg = paramStr(params, 'config');
        if (cfg === 'mesh11sd' && !router.installed) {
          return Promise.reject(new real.UbusError(object, method, real.UbusStatus.notFound));
        }
        const secs = router.configs.get(cfg);
        if (secs === undefined) return Promise.reject(new real.UbusError(object, method, real.UbusStatus.notFound));
        return Promise.resolve(parse({ values: Object.fromEntries(secs.entries()) }));
      }
      if (key === 'uci.changes') {
        return Promise.resolve(parse({ changes: {} }));
      }
      if (key === 'milkflint.mesh.status') {
        const setup = router.configs.get('mesh11sd')?.get('setup');
        const running = router.installed && setup?.['enabled'] === '1' && !router.syncFails;
        return Promise.resolve(
          milkflintSchemas['milkflint.mesh'].status.reply.parse({
            installed: router.installed,
            running,
            wpad_mesh: router.wpadMesh,
            local: {
              version: running ? '7.3.1' : null,
              node_type: running ? 'portal' : null,
              portal_detect: typeof setup?.['portal_detect'] === 'string' ? setup['portal_detect'] : '1',
              auto_config: typeof setup?.['auto_config'] === 'string' ? setup['auto_config'] : '0',
              mesh_id: typeof setup?.['auto_mesh_id'] === 'string' ? setup['auto_mesh_id'] : null,
              band: router.liveBand ?? (typeof setup?.['auto_mesh_band'] === 'string' ? setup['auto_mesh_band'] : null),
              iface: running ? 'phy1-mesh0' : null,
              channel: running ? (router.liveBand === '2g' ? '6' : '36') : null,
              active_portal: null,
            },
            peers: router.peers,
          }),
        );
      }
      if (key === 'milkflint.mesh.sync') {
        router.syncCount++;
        const setup = router.configs.get('mesh11sd')?.get('setup');
        return Promise.resolve(
          milkflintSchemas['milkflint.mesh'].sync.reply.parse({ synced: !router.syncFails, enabled: setup?.['enabled'] === '1' }),
        );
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
  router.installed = true;
  router.wpadMesh = true;
  router.peers = [];
  router.syncCount = 0;
  router.syncFails = false;
  router.liveBand = undefined;
  router.configs = new Map([
    [
      'mesh11sd',
      new Map<string, MockSection>([
        [
          'setup',
          {
            '.type': 'mesh11sd',
            '.name': 'setup',
            '.anonymous': false,
            '.index': 0,
            enabled: '0',
            auto_config: '0',
            portal_detect: '1',
            auto_mesh_band: '5g',
          },
        ],
      ]),
    ],
    [
      'wireless',
      new Map<string, MockSection>([
        ['radio0', { '.type': 'wifi-device', '.name': 'radio0', '.anonymous': false, '.index': 0, band: '2g' }],
        ['radio1', { '.type': 'wifi-device', '.name': 'radio1', '.anonymous': false, '.index': 1, band: '5g' }],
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
      <MeshPage />
    </TooltipProvider>,
  );
}

test('starts off by default with nothing running', async () => {
  const screen = await openPage();
  await expect.element(screen.getByText('Off — nothing runs in the background.')).toBeVisible();
  await expect.element(screen.getByText('Mesh is off.')).toBeVisible();
});

test('enables mesh, hides 6 GHz on dual-band router, saves role and gate password, and updates first-boot script', async () => {
  const screen = await openPage();

  await screen.getByRole('switch', { name: 'Enable 802.11s mesh' }).click();

  // Dual-band Flint 2 offers 5 GHz and 2.4 GHz, not 6 GHz.
  await expect.element(screen.getByRole('radio', { name: '5 GHz' })).toBeVisible();
  await expect.element(screen.getByRole('radio', { name: '2.4 GHz' })).toBeVisible();
  expect(screen.getByRole('radio', { name: '6 GHz' }).query()).toBeNull();

  // Choosing Access point warns to keep WAN unplugged.
  await screen.getByRole('radio', { name: /Access point/ }).click();
  await expect.element(screen.getByText(/Keep the WAN port unplugged on an access point peer/)).toBeVisible();

  await screen.getByRole('textbox', { name: 'Mesh ID' }).fill('StudioMesh');
  // Gate AP section opens automatically because gateKey is required when mesh is enabled.
  await screen.getByLabelText('Gate password').fill('super-secret-wifi');

  // First-boot script reflects the edited Mesh ID and enables mesh11sd.
  await expect.element(screen.getByText(/auto_mesh_id='StudioMesh'/)).toBeVisible();
  await expect.element(screen.getByText(/\/etc\/init\.d\/mesh11sd enable/)).toBeVisible();

  // a mesh that's on needs a key of its own
  await expect.element(screen.getByRole('button', { name: 'Save & apply' })).toBeDisabled();
  await screen.getByLabelText('Mesh key').fill('short');
  await expect.element(screen.getByText('Use at least 8 characters.')).toBeVisible();
  await screen.getByLabelText('Mesh key').fill('');
  await expect.element(screen.getByText('Enter a mesh key (8 or more characters), the same on every node.')).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Save & apply' })).toBeDisabled();
  await screen.getByLabelText('Mesh key').fill('studio-backhaul');

  await screen.getByRole('button', { name: 'Save & apply' }).click();

  await vi.waitFor(() => {
    expect(router.syncCount).toBe(1);
  });

  const setup = router.configs.get('mesh11sd')?.get('setup');
  expect(setup?.['enabled']).toBe('1');
  expect(setup?.['portal_detect']).toBe('1');
  expect(setup?.['auto_mesh_id']).toBe('StudioMesh');
  expect(setup?.['auto_mesh_key']).toBe('studio-backhaul');
  expect(setup?.['mesh_gate_key']).toBe('super-secret-wifi');
  expect(setup?.['mesh_gate_enable']).toBe('1');
  expect(router.configs.get('milkflint')?.get('mesh')?.['role']).toBe('peer');
});

test('auto-config warns that it takes over the router’s Wi-Fi', async () => {
  const screen = await openPage();
  await screen.getByRole('switch', { name: 'Enable 802.11s mesh' }).click();
  expect(screen.getByText('Auto-config takes over this router’s Wi-Fi').query()).toBeNull();
  await screen.getByRole('switch', { name: 'Auto-configure mesh interfaces' }).click();
  await expect.element(screen.getByText('Auto-config takes over this router’s Wi-Fi')).toBeVisible();
  await expect.element(screen.getByText(/guest networks too, the gate’s name, encryption and password/)).toBeVisible();
});

test('renders live mesh peers and warns when full wpad is absent', async () => {
  router.wpadMesh = false;
  router.liveBand = '2g';
  router.configs.get('mesh11sd')?.set('setup', {
    '.type': 'mesh11sd',
    '.name': 'setup',
    '.anonymous': false,
    '.index': 0,
    enabled: '1',
    auto_config: '1',
    portal_detect: '1',
    auto_mesh_band: '5g',
    auto_mesh_id: 'HomeMesh',
    mesh_gate_key: 'super-secret-wifi',
  });
  router.peers = [
    {
      mac: '02:aa:bb:cc:dd:ee',
      iface: 'phy1-mesh0',
      next_hop: '02:aa:bb:cc:dd:ee',
      hop_count: 1,
      metric: 42,
      signal: -58,
    },
  ];
  const screen = await openPage();
  await expect.element(screen.getByText('2.4 GHz backhaul · channel 6')).toBeVisible();
  await expect.element(screen.getByText('Full wpad required for 802.11s mesh')).toBeVisible();
  await expect.element(screen.getByRole('cell', { name: '02:aa:bb:cc:dd:ee' }).first()).toBeVisible();
  await expect.element(screen.getByRole('cell', { name: '-58 dBm' })).toBeVisible();
  await expect.element(screen.getByRole('cell', { name: '42' })).toBeVisible();
});

test('shows Not in this firmware when mesh11sd is absent', async () => {
  router.installed = false;
  const screen = await openPage();
  await expect.element(screen.getByText('Not in this firmware')).toBeVisible();
});

test('the service can retry the saved settings without another configuration write', async () => {
  router.syncFails = true;
  const screen = await openPage();
  await screen.getByRole('switch', { name: 'Enable 802.11s mesh' }).click();
  await screen.getByLabelText('Mesh key').fill('studio-backhaul');
  await screen.getByLabelText('Gate password').fill('super-secret-wifi');
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  const retry = screen.getByRole('button', { name: 'Try again' });
  await expect.element(retry).toBeVisible();
  await expect.element(screen.getByText('Stopped', { exact: true })).toBeVisible();
  expect(router.syncCount).toBe(1);
  const saved = router.configs;
  router.syncFails = false;
  await retry.click();
  await expect.element(screen.getByText('Running', { exact: true })).toBeVisible();
  expect(router.syncCount).toBe(2);
  expect(router.configs).toBe(saved);
  expect(retry.query()).toBeNull();
});
