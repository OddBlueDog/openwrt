// Operating mode, router picked to become an access point: automatic needs
// nothing more; a fixed address checks what's typed and keeps the switch off
// until it's right; the switch asks first.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import type { LastSwitch } from '@/features/mode/api';
import { modeQueries } from '@/features/mode/queries';
import { ModePage } from '@/features/mode/page';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

const router = vi.hoisted(() => ({
  vlanNetworks: [] as { id: string; name: string }[],
  mode: 'router',
  last: undefined as LastSwitch | undefined,
  available: true,
  refusal: '',
  requests: [] as Record<string, unknown>[],
}));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      if (`${object}.${method}` === 'milkflint.mode.switch') {
        router.requests.push(params);
        return Promise.resolve(
          schema.parse(router.refusal !== '' ? { error: router.refusal } : { started: true, at: 1_800_000_000, seconds: 90 }),
        );
      }
      if (`${object}.${method}` !== 'milkflint.mode.status') return Promise.reject(new real.UbusError(object, method, 3));
      return Promise.resolve(
        schema.parse({
          now: 1_800_000_000,
          mode: router.mode,
          last: router.last,
          switching: router.last?.state === 'switching',
          wan_port: 'eth1',
          lan: { proto: 'static', ipaddr: '192.168.1.1', netmask: '255.255.255.0', dns: [] },
          uplink: { up: true, ipaddr: '192.168.0.23', prefix: 24, gateway: '192.168.0.1' },
          bridge_offload: !router.available, // stale after installing a build without the module
          bridge_offload_available: router.available,
          vlan_networks: router.vlanNetworks,
        }),
      );
    },
  };
});

afterEach(async () => {
  router.vlanNetworks = [];
  router.last = undefined;
  router.mode = 'router';
  router.available = true;
  router.refusal = '';
  router.requests = [];
  await cleanup();
});

async function openPage(): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  return renderWithProviders(
    <TooltipProvider>
      <ModePage />
    </TooltipProvider>,
  );
}

test('a fixed address: checked as it’s typed, the switch off until it’s right, then asks first', async () => {
  const screen = await openPage();
  await screen.getByRole('radio', { name: /Access point/ }).click();
  const go = screen.getByRole('button', { name: 'Switch to access point mode' });
  await expect.element(go).toBeEnabled();

  await screen.getByRole('radio', { name: /A fixed address/ }).click();
  await expect.element(screen.getByRole('textbox', { name: 'Main router' })).toHaveValue('192.168.0.1');
  await expect.element(screen.getByText('Enter an IPv4 address on your main router’s network, e.g. 192.168.0.2.')).toBeVisible();
  await expect.element(go).toBeDisabled();

  await screen.getByRole('textbox', { name: 'IP address' }).fill('192.168.0.1');
  await expect.element(screen.getByText('That’s the address you picked for MilkFlint.')).toBeVisible();
  // leading zeros: the router wouldn't take it, so it says how to write it
  await screen.getByRole('textbox', { name: 'IP address' }).fill('192.168.0.02');
  await expect.element(screen.getByText('Write it without leading zeros: 192.168.0.2.')).toBeVisible();
  await expect.element(go).toBeDisabled();
  await screen.getByRole('textbox', { name: 'IP address' }).fill('192.168.0.2');
  await expect.element(go).toBeEnabled();
  await go.click();
  await expect.element(screen.getByRole('heading', { name: 'Switch to access point mode?' })).toBeVisible();
  await expect.element(screen.getByText(/answers at http:\/\/192\.168\.0\.2/)).toBeVisible();
});

test('subnets first: which to take away, and no switch until they’re gone', async () => {
  router.vlanNetworks = [
    { id: 'net1', name: 'Cameras' },
    { id: 'guest', name: 'Guests' },
  ];
  const screen = await openPage();
  await screen.getByRole('radio', { name: /Access point/ }).click();
  await expect.element(screen.getByRole('heading', { name: 'Subnets are for router mode' })).toBeVisible();
  await expect.element(screen.getByText('On Subnets & VLANs, remove Cameras and take Guests off its ports first.')).toBeVisible();
  await expect
    .element(screen.getByRole('link', { name: 'Open Subnets & VLANs' }))
    .toHaveAttribute('href', expect.stringMatching(/#\/subnets$/));
  expect(screen.getByRole('button', { name: 'Switch to access point mode' }).query()).toBeNull();
});

test('a reload follows a switch already in progress and shows its rollback without starting another', async () => {
  router.last = { state: 'switching', target: 'ap', from: 'router', started: 1_799_999_990 };
  const screen = await openPage();
  await expect.element(screen.getByText('Switching to access point mode…')).toBeVisible();
  const ap = screen.getByRole('radio', { name: /Access point/ });
  await expect.element(ap).toBeDisabled();
  router.last = { ...router.last, state: 'failed', mode: null, finished: 1_800_000_000, error: 'No DHCP reply' };
  await screen.client.invalidateQueries({ queryKey: modeQueries.following(true).queryKey });
  await expect.element(screen.getByText('Still in router mode')).toBeVisible();
  await expect.element(screen.getByText(/No DHCP reply/)).toBeVisible();
  await expect.element(ap).toBeEnabled();
  expect(router.requests).toEqual([]);
});

test('cancel sends nothing, then a refused switch explains the blocker and leaves the form usable', async () => {
  router.available = false;
  router.refusal = 'Turn off Multi-WAN before switching to access point mode.';
  const screen = await openPage();
  await screen.getByRole('radio', { name: /Access point/ }).click();
  await screen.getByRole('button', { name: /More settings/ }).click();
  await expect.element(screen.getByRole('switch', { name: /Faster bridging/ })).toBeDisabled();
  await expect.element(screen.getByText('This image has no bridge fast path.')).toBeVisible();
  const go = screen.getByRole('button', { name: 'Switch to access point mode' });
  await go.click();
  await screen.getByRole('button', { name: 'Cancel' }).click();
  expect(router.requests).toEqual([]);
  await go.click();
  await screen.getByRole('button', { name: 'Switch', exact: true }).click();
  await expect.element(screen.getByText(/Turn off Multi-WAN/)).toBeVisible();
  await expect.element(go).toBeEnabled();
  expect(router.requests).toEqual([{ mode: 'ap', proto: 'dhcp', bridge_offload: false }]);
});

test('returning to router mode ignores an earlier outcome until the current switch finishes', async () => {
  router.mode = 'ap';
  router.last = {
    state: 'failed',
    started: 1_799_999_950,
    finished: 1_799_999_980,
    mode: 'ap',
    target: 'router',
    error: 'Earlier failure',
  };
  const screen = await openPage();
  await screen.getByRole('radio', { name: /Router/ }).click();
  await screen.getByRole('button', { name: 'Switch to router mode' }).click();
  await screen.getByRole('button', { name: 'Switch', exact: true }).click();
  await expect.element(screen.getByText('Switching to router mode…')).toBeVisible();
  expect(screen.getByText(/Earlier failure/).query()).toBeNull();
  router.mode = 'router';
  router.last = { state: 'done', started: 1_800_000_000, finished: 1_800_000_000, mode: 'router', target: 'router' };
  await screen.client.invalidateQueries({ queryKey: modeQueries.following(true).queryKey });
  await expect.element(screen.getByRole('radio', { name: /Access point/ })).toBeEnabled();
  expect(router.requests).toEqual([{ mode: 'router' }]);
});
