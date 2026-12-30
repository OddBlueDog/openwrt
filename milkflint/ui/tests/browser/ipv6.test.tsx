import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { Ipv6Page } from '@/features/ipv6/page';
import { section } from '../uci-fixture';
import { renderWithProviders } from './render';
import { settingsRouter } from './settings-router';

afterEach(async () => {
  await cleanup();
});

function draw() {
  return renderWithProviders(
    <TooltipProvider>
      <Ipv6Page />
    </TooltipProvider>,
    { path: '/ipv6' },
  );
}

test('a change to the ULA leaves delegated prefixes and the custom LuCI pool alone', async ({ onTestFinished }) => {
  const router = settingsRouter(
    {
      network: [
        section('globals', 'custom', { ula_prefix: 'fd44::/48' }),
        section('interface', 'wan6', { proto: 'dhcpv6', reqprefix: '56' }),
        section('interface', 'lan', { ip6assign: '60', ip6hint: '5' }),
      ],
      dhcp: [section('dhcp', 'home', { interface: 'lan', dhcpv6: 'server', ra: 'hybrid' })],
      firewall: [],
    },
    (method) =>
      method === 'network.interface.dump'
        ? [
            0,
            {
              interface: [
                {
                  interface: 'wan6',
                  proto: 'dhcpv6',
                  up: true,
                  'ipv6-address': [{ address: '2001:db8::2', mask: 64 }],
                  'ipv6-prefix': [{ address: '2001:db8:30::', mask: 56 }],
                },
                {
                  interface: 'lan',
                  proto: 'static',
                  up: true,
                  'ipv6-prefix-assignment': [{ address: '2001:db8:30:50::', mask: 60 }],
                },
              ],
            },
          ]
        : undefined,
  );
  onTestFinished(router.restore);
  const screen = await draw();
  for (const text of ['2001:db8::2/64', '2001:db8:30::/56', '2001:db8:30:50::/60'])
    await expect.element(screen.getByText(text)).toBeVisible();
  await screen.getByRole('button', { name: /More settings/ }).click();
  const prefix = screen.getByRole('textbox', { name: /Local prefix/ });
  await expect.element(prefix).toHaveValue('fd44::/48');
  await prefix.fill('fd::1234::/48');
  const save = screen.getByRole('button', { name: 'Save & apply' });
  await expect.element(save).toBeDisabled();
  await screen.getByRole('radio', { name: 'Off' }).click();
  await expect.element(prefix).not.toBeInTheDocument();
  await expect.element(save).toBeEnabled();
  await screen.getByRole('radio', { name: 'Native' }).click();
  await screen.getByRole('button', { name: /More settings/ }).click();
  await expect.element(save).toBeDisabled();
  await prefix.fill('fd01:2:3::/48');
  await save.click();
  await expect.poll(() => router.sent.some((c) => c.method === 'uci.apply')).toBe(true);
  expect(router.sent.filter((c) => ['uci.set', 'uci.add', 'uci.delete'].includes(c.method))).toEqual([
    { method: 'uci.set', params: { config: 'network', section: 'custom', values: { ula_prefix: 'fd01:2:3::/48' } } },
  ]);
});

test('the off and pass-through choices hide native addressing and relay both sides', async ({ onTestFinished }) => {
  const router = settingsRouter({
    network: [section('interface', 'wan6', { proto: 'dhcpv6' }), section('interface', 'lan')],
    dhcp: [section('dhcp', 'local', { interface: 'lan', dhcpv6: 'server', ra: 'server' })],
    firewall: [],
  });
  onTestFinished(router.restore);
  const screen = await draw();
  const addresses = screen.getByRole('combobox', { name: /Device addresses/ });
  await expect.element(addresses).toBeVisible();
  await screen.getByRole('radio', { name: 'Off' }).click();
  await expect.element(addresses).not.toBeInTheDocument();
  await screen.getByRole('radio', { name: 'Pass-through' }).click();
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await expect.poll(() => router.sent.some((c) => c.method === 'uci.apply')).toBe(true);
  const relay = { ra: 'relay', dhcpv6: 'relay', ndp: 'relay' };
  expect(router.sent).toContainEqual({ method: 'uci.set', params: { config: 'dhcp', section: 'local', values: relay } });
  expect(router.sent).toContainEqual({
    method: 'uci.add',
    params: { config: 'dhcp', type: 'dhcp', name: 'wan6', values: { ...relay, interface: 'wan6', master: '1', ignore: '1' } },
  });
});
