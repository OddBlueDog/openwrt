// The Packages page: what the user added, and installing again what an
// upgrade couldn't bring. Only ever what's ticked, by name.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import type { PackageRow } from '@/features/packages/api';
import { PackagesPage } from '@/features/packages/page';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';
import { reset, router } from './upgrade-router';
import type * as Fake from './upgrade-router';

vi.mock('@/lib/ubus', async (original) => ({
  ...(await original<typeof Ubus>()),
  call: async (...args: Parameters<typeof Fake.call>) => (await import('./upgrade-router')).call(...args),
}));

const row = (name: string, version: string | null, reason: PackageRow['reason'] = null): PackageRow => ({
  name,
  version,
  reason,
});

beforeEach(() => {
  reset();
  router.packages.added = [row('htop', '3.5.0-r1')];
  router.packages.missing = [row('arp-scan', null, 'download'), row('kmod-test', null, 'kernel'), row('speedtest-go', null)];
});
afterEach(cleanup);

const open = () =>
  renderWithProviders(
    <TooltipProvider>
      <PackagesPage />
    </TooltipProvider>,
  );

test('nothing starts picked, and only the ticked names are installed', async () => {
  const screen = await open();
  await expect.element(screen.getByText('3.5.0-r1')).toBeVisible();
  await expect.element(screen.getByText('No build for the new firmware’s kernel.')).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Install', exact: true })).toBeDisabled();
  await expect.element(screen.getByText('0 of 3 selected')).toBeVisible();
  expect(screen.getByRole('checkbox', { name: 'htop' }).query()).toBeNull();
  await screen.getByRole('checkbox', { name: 'Select all' }).click();
  await expect.element(screen.getByText('3 of 3 selected')).toBeVisible();
  await screen.getByRole('checkbox', { name: /kmod-test/ }).click();
  expect(router.asked).toEqual([]);
  await screen.getByRole('button', { name: 'Install 2 packages' }).click();
  await vi.waitFor(() => {
    expect(router.asked).toEqual([['restore_packages', { names: ['arp-scan', 'speedtest-go'] }]]);
  });
});

test('one that installs moves to what’s added', async () => {
  router.packages.missing = [row('arp-scan', null, 'download')];
  router.on.restore_packages = () => {
    router.packages = { ...router.packages, missing: [], added: [row('arp-scan', '1.10-r1'), row('htop', '3.5.0-r1')] };
  };
  const screen = await open();
  await screen.getByRole('checkbox', { name: /arp-scan/ }).click();
  await screen.getByRole('button', { name: 'Install 1 package' }).click();
  await expect.element(screen.getByText('1.10-r1')).toBeVisible();
  expect(screen.getByText('Left behind by an upgrade').query()).toBeNull();
});

test('LuCI’s list, a feed that’s down, and an install under way', async () => {
  router.packages.luci = true;
  router.packages.progress.error = 'feed';
  const screen = await open();
  await expect.element(screen.getByText(/the list LuCI saved/)).toBeVisible();
  await expect.element(screen.getByText(/couldn’t read its package lists/)).toBeVisible();
  router.packages = { ...router.packages, progress: { busy: true, current: 'arp-scan', error: null, failed: [] } };
  await screen.getByRole('button', { name: 'Refresh' }).click();
  await expect.element(screen.getByText('Installing arp-scan…')).toBeVisible();
  await expect.element(screen.getByRole('checkbox', { name: /arp-scan/ })).toBeDisabled();
  expect(router.asked).toEqual([]);
});

test('a refusal is said, and nothing is offered while the upgrade’s own packages go in', async () => {
  router.on.restore_packages = () => ({ started: false, error: 'busy' });
  const screen = await open();
  await screen.getByRole('checkbox', { name: /arp-scan/ }).click();
  await screen.getByRole('button', { name: 'Install 1 package' }).click();
  await expect.element(screen.getByRole('alert').getByText(/Packages are being installed/)).toBeVisible();
  router.packages = { ...router.packages, installing: true };
  await screen.getByRole('button', { name: 'Refresh' }).click();
  await expect.element(screen.getByText('Putting your packages back')).toBeVisible();
  expect(screen.getByRole('checkbox').query()).toBeNull();
});

test('a router that can’t say what was added, or can’t read its packages at all', async () => {
  router.packages = { ...router.packages, known: false, added: [], missing: [] };
  const screen = await open();
  await expect.element(screen.getByText('Can’t tell which packages you added')).toBeVisible();
  router.packages = { ...router.packages, error: 'database' };
  await screen.getByRole('button', { name: 'Refresh' }).click();
  await expect.element(screen.getByText(/The router’s package list didn’t open/)).toBeVisible();
});

test('taken off the list, or not when the router can’t; LuCI’s list isn’t ours to change', async () => {
  const screen = await open();
  await expect.element(screen.getByRole('button', { name: 'Take off the list' })).toBeDisabled();
  await screen.getByRole('checkbox', { name: /kmod-test/ }).click();
  router.on.forget = () => ({ done: false });
  await screen.getByRole('button', { name: 'Take off the list' }).click();
  await expect.element(screen.getByRole('alert')).toBeVisible();
  router.on.forget = () => {
    router.packages = { ...router.packages, missing: router.packages.missing.filter((p) => p.name !== 'kmod-test') };
  };
  await screen.getByRole('button', { name: 'Take off the list' }).click();
  await expect.element(screen.getByText('kmod-test')).not.toBeInTheDocument();
  expect(router.asked.at(-1)).toEqual(['forget', { names: ['kmod-test'] }]);
  expect(screen.getByRole('alert').query()).toBeNull();
  router.packages = { ...router.packages, luci: true };
  await screen.client.invalidateQueries();
  await expect.element(screen.getByText(/list LuCI saved/)).toBeVisible();
  expect(screen.getByRole('button', { name: 'Take off the list' }).query()).toBeNull();
});
