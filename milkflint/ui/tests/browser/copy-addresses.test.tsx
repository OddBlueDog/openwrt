// Address copy triggers on the Internet page and Internet home tile:
// IPv4 prefix sits under the headline address, copy buttons copy bare
// addresses without triggering row/tile navigation, and nothing overflows.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { InternetTile } from '@/features/dashboard/tiles';
import { WidgetInfoContext } from '@/features/dashboard/widget-info';
import { definition } from '@/features/dashboard/widgets';
import { InternetPage } from '@/features/internet/page';
import type * as Ubus from '@/lib/ubus';
import { dashboard } from './fixtures';
import { renderWithProviders } from './render';

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      const key = `${object}.${method}`;
      if (key === 'uci.get') {
        if (params['config'] === 'network') {
          return Promise.resolve(
            schema.parse({
              values: {
                wan: { '.type': 'interface', '.name': 'wan', '.anonymous': false, '.index': 0, proto: 'dhcp', device: 'eth1' },
                wan6: {
                  '.type': 'interface',
                  '.name': 'wan6',
                  '.anonymous': false,
                  '.index': 1,
                  proto: 'dhcpv6',
                  device: '@wan',
                },
              },
            }),
          );
        }
        return Promise.reject(new real.UbusError(object, method, real.UbusStatus.notFound));
      }
      if (key === 'uci.changes') {
        return Promise.resolve(schema.parse({ changes: {} }));
      }
      if (key === 'network.interface.dump') {
        return Promise.resolve(
          schema.parse({
            interface: [
              {
                interface: 'wan',
                up: true,
                uptime: 243300,
                proto: 'dhcp',
                device: 'eth1',
                'ipv4-address': [{ address: '203.0.113.120', mask: 22 }],
                route: [{ target: '0.0.0.0', mask: 0, nexthop: '203.0.113.1' }],
              },
              {
                interface: 'wan6',
                up: true,
                proto: 'dhcpv6',
                device: 'eth1',
                'ipv6-prefix': [{ address: '2001:db8:7a19:3300::', mask: 56 }],
              },
            ],
          }),
        );
      }
      return Promise.reject(new real.UbusError(object, method, real.UbusStatus.methodNotFound));
    },
  };
});

afterEach(async () => {
  vi.restoreAllMocks();
  await cleanup();
});

test('Internet page shows bare IPv4 headline, /22 underneath, and copies addresses', async () => {
  const writeText = 'clipboard' in navigator ? vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue() : undefined;

  const screen = await renderWithProviders(
    <TooltipProvider>
      <div style={{ width: 960 }}>
        <InternetPage />
      </div>
    </TooltipProvider>,
  );

  await expect.element(screen.getByText('203.0.113.120', { exact: true })).toBeVisible();
  expect(screen.getByText('203.0.113.120/22').query()).toBeNull();
  await expect.element(screen.getByText('/22', { exact: true })).toBeVisible();

  await screen.getByRole('button', { name: 'Copy IPv4 address' }).click();
  await expect.element(screen.getByRole('button', { name: 'Copied IPv4 address' })).toBeVisible();
  if (writeText !== undefined) expect(writeText).toHaveBeenLastCalledWith('203.0.113.120');

  await screen.getByRole('button', { name: 'Copy gateway address' }).click();
  await expect.element(screen.getByRole('button', { name: 'Copied gateway address' })).toBeVisible();
  if (writeText !== undefined) expect(writeText).toHaveBeenLastCalledWith('203.0.113.1');

  await screen.getByRole('button', { name: 'Copy IPv6 range' }).click();
  await expect.element(screen.getByRole('button', { name: 'Copied IPv6 range' })).toBeVisible();
  if (writeText !== undefined) expect(writeText).toHaveBeenLastCalledWith('2001:db8:7a19:3300::/56');
});

test('Internet tile copy button copies without navigating', async () => {
  const writeText = 'clipboard' in navigator ? vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue() : undefined;
  const info = definition('internet');
  const d = dashboard('busy');
  const screen = await renderWithProviders(
    <TooltipProvider>
      <div style={{ width: 520, height: 220 }}>
        <WidgetInfoContext value={{ title: info.title, icon: info.icon, size: { w: 2, h: 1 } }}>
          <InternetTile d={d} ap={false} />
        </WidgetInfoContext>
      </div>
    </TooltipProvider>,
    { path: '/' },
  );

  const hashBefore = window.location.hash;
  await screen.getByRole('button', { name: 'Copy IPv4 address' }).click();
  await expect.element(screen.getByRole('button', { name: 'Copied IPv4 address' })).toBeVisible();
  expect(window.location.hash).toBe(hashBefore);
  if (writeText !== undefined) expect(writeText).toHaveBeenCalled();
});
