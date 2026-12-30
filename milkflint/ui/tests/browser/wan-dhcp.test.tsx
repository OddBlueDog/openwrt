import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { LanPage } from '@/features/lan/page';
import { MultiWanPage } from '@/features/multi-wan/page';
import * as multiWan from '@/features/multi-wan/api';
import { REFRESH_WAIT_MS } from '@/hooks/use-apply';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

const state = vi.hoisted(() => ({ mode: 'router', action: vi.fn() }));
vi.mock('@/features/multi-wan/api', async (importOriginal) => ({
  ...(await importOriginal<typeof multiWan>()),
  applyPlan: vi.fn(() => Promise.resolve()),
}));
vi.mock('@/lib/router-mode', () => ({ useRouterMode: () => state.mode, refreshRouterMode: () => Promise.resolve() }));
vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: async (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      const { answer } = await import('./router');
      let raw = answer('busy', object, method, params);
      const ap = state.mode === 'ap';
      if (object === 'uci' && method === 'get') {
        if (params['config'] === 'ddns') throw new real.UbusError(object, method, real.UbusStatus.notFound);
        if (params['config'] === 'mwan3') raw = { values: { globals: { '.type': 'globals', '.name': 'globals', enabled: '0' } } };
        if (params['config'] === 'network')
          raw = {
            values: {
              lan: {
                '.name': 'lan',
                '.type': 'interface',
                proto: 'static',
                device: 'br-lan',
                ipaddr: ['192.168.1.2/24'],
                ...(ap ? { gateway: '192.168.1.1' } : {}),
              },
              bridge: { '.name': 'bridge', '.type': 'device', name: 'br-lan', type: 'bridge', ports: ['lan1', 'lan2'] },
              wan: { '.name': 'wan', '.type': 'interface', proto: 'dhcp', device: 'eth1' },
            },
          };
        if (params['config'] === 'dhcp' && ap)
          raw = { values: { lan: { '.name': 'lan', '.type': 'dhcp', interface: 'lan', ignore: '1' } } };
      }
      if (object === 'milkflint.mode' && method === 'status')
        raw = {
          now: 1800000000,
          mode: state.mode,
          switching: false,
          lan: { proto: 'static', ipaddr: '192.168.1.2', gateway: '192.168.1.1', netmask: '255.255.255.0', dns: ['192.168.1.1'] },
          bridge_offload: false,
          bridge_offload_available: true,
        };
      if (method === 'getBuiltinEthernetPorts') raw = { result: ['lan1', 'lan2'].map((device) => ({ role: 'lan', device })) };
      if (method === 'switch') {
        state.action(params);
        raw = { started: true, at: 1800000000, seconds: 120 };
      }
      if (raw === undefined) throw new real.UbusError(object, method, real.UbusStatus.methodNotFound);
      return schema.parse(raw);
    },
  };
});
afterEach(async () => {
  state.mode = 'router';
  state.action.mockReset();
  vi.mocked(multiWan.applyPlan).mockClear();
  await cleanup();
  await page.viewport(1400, 1000);
});

test('access point edits the current address without switching back to router mode', async () => {
  state.mode = 'ap';
  const screen = await renderWithProviders(
    <TooltipProvider>
      <LanPage />
    </TooltipProvider>,
    { path: '/lan' },
  );
  const ip = screen.getByRole('textbox', { name: 'IP address' });
  await expect.element(ip).toHaveValue('192.168.1.2');
  await ip.fill('192.168.1.4');
  await screen.getByRole('button', { name: 'Change address' }).click();
  const dialog = screen.getByRole('dialog');
  await expect.element(dialog.getByText(/192.168.1.4/)).toBeVisible();
  await dialog.getByRole('button', { name: 'Change address' }).click();
  await vi.waitFor(() => {
    expect(state.action).toHaveBeenCalledWith(
      expect.objectContaining({ mode: 'address', ipaddr: '192.168.1.4', gateway: '192.168.1.1' }),
    );
  });
});
test('access point relay needs a separate server, shows a confirmation, and keeps the connection list hidden', async () => {
  state.mode = 'ap';
  const screen = await renderWithProviders(
    <TooltipProvider>
      <LanPage />
    </TooltipProvider>,
    { path: '/lan' },
  );
  await screen.getByRole('radio', { name: 'Relay' }).click();
  const server = screen.getByRole('textbox', { name: 'Upstream DHCP server' });
  await server.fill('192.168.1.2');
  await expect.element(screen.getByText(/different DHCP server/)).toBeVisible();
  await server.fill('10.0.0.2');
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await expect.element(screen.getByRole('button', { name: 'Start relay' })).toBeVisible();
  expect(screen.getByRole('tab', { name: 'Connections' }).elements()).toHaveLength(0);
});
test('a new hardware link needs a deliberate confirmation and can be discarded on a phone', async () => {
  await page.viewport(360, 800);
  const screen = await renderWithProviders(
    <TooltipProvider>
      <MultiWanPage />
    </TooltipProvider>,
    { path: '/multi-wan' },
  );
  await screen.getByRole('switch', { name: 'Enable Multi-WAN' }).click();
  await expect.element(screen.getByRole('button', { name: 'Save & apply' })).toBeDisabled();
  await screen.getByRole('button', { name: 'Add link' }).click();
  await screen.getByRole('button', { name: 'Done' }).click();
  await screen.getByRole('radio', { name: 'Balance' }).click();
  await screen.getByRole('textbox', { name: 'WAN Weight' }).fill('3');
  await expect.element(screen.getByText(/75% of group/)).toBeVisible();
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await expect.element(screen.getByRole('dialog').getByText(/LAN 1/)).toBeVisible();
  await screen.getByRole('button', { name: 'Cancel' }).click();
  await screen.getByRole('button', { name: 'Discard' }).click();
  expect(multiWan.applyPlan).not.toHaveBeenCalled();
  await expect.element(screen.getByRole('switch', { name: 'Enable Multi-WAN' })).toHaveAttribute('aria-checked', 'false');
  expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(360);
});
test('a confirmed Multi-WAN save releases the other pages even if a refresh hangs', async () => {
  const screen = await renderWithProviders(
    <TooltipProvider>
      <MultiWanPage />
    </TooltipProvider>,
    { path: '/multi-wan' },
  );
  await screen.getByRole('switch', { name: 'Enable Multi-WAN' }).click();
  await screen.getByRole('button', { name: 'Add link' }).click();
  await screen.getByRole('button', { name: 'Done' }).click();
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  const refresh = Promise.withResolvers<undefined>();
  const read = vi.spyOn(screen.client, 'invalidateQueries').mockReturnValue(refresh.promise);
  try {
    await screen.getByRole('button', { name: 'Apply changes' }).click();
    await expect.poll(() => read.mock.calls.length).toBe(1);
    expect(multiWan.applyPlan).toHaveBeenCalledTimes(1);
    await expect.poll(() => screen.client.isMutating(), { timeout: REFRESH_WAIT_MS + 2000 }).toBe(0);
    const saved = screen.getByText('Saved and applied');
    await expect.element(saved).toBeVisible();
    await screen.getByRole('button', { name: 'Dismiss' }).click();
    await expect.element(saved).not.toBeInTheDocument();
    // Starting another edit redraws the page, as do the live status reads.
    const toggle = screen.getByRole('switch', { name: 'Enable Multi-WAN' });
    await toggle.click();
    await expect.element(toggle).toHaveAttribute('aria-checked', 'false');
    expect(saved.elements()).toHaveLength(0);
  } finally {
    refresh.resolve(undefined);
    read.mockRestore();
  }
});
test('preview separates conflicting rows and never writes before import', async () => {
  const screen = await renderWithProviders(
    <TooltipProvider>
      <LanPage />
    </TooltipProvider>,
    { path: '/lan/addresses' },
  );
  await screen.getByRole('button', { name: 'Import reservations' }).click();
  await screen
    .getByRole('textbox', { name: 'Or paste reservations' })
    .fill('02:11:22:33:44:55,192.168.1.53,printer\n02:11:22:33:44:56,192.168.1.53,conflict');
  await expect.element(screen.getByText('1 ready · 1 skipped')).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Import 1' })).toBeEnabled();
  await screen.getByRole('button', { name: 'Cancel' }).click();
  await expect.element(screen.getByRole('button', { name: /^Reserve 192/ }).first()).toBeVisible();
});
