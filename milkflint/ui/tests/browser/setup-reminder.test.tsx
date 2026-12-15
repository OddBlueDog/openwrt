// First setup follows the session and the saved system config. The password
// and time zone can be set in either order, including choosing UTC explicitly.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import type { ReactElement } from 'react';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { SetupReminder } from '@/components/layout/setup-reminder';
import { SaveBar } from '@/components/save-bar';
import { timeQueries } from '@/features/time/queries';
import { useRoute } from '@/lib/router';
import { login, logout, setAdminPassword } from '@/lib/session';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

const router = vi.hoisted(() => ({ zone: 'GMT0', offline: false }));
vi.mock('@/lib/ubus', async (importOriginal) => ({
  ...(await importOriginal<typeof Ubus>()),
  callAnonymous: () => Promise.resolve({ ubus_rpc_session: 'a'.repeat(32) }),
  call: (object: string) => {
    if (object === 'milkflint.adminpassword') return Promise.resolve({ set: false });
    if (router.offline) return Promise.reject(new Error('No reply'));
    return Promise.resolve({
      values: { s: { '.type': 'system', '.name': 's', zonename: 'UTC', timezone: router.zone } },
    });
  },
  exec: () => Promise.resolve(),
}));

beforeEach(async () => {
  router.zone = 'GMT0';
  router.offline = false;
  await login('root', '');
});

afterEach(async () => {
  await cleanup();
  vi.spyOn(window, 'fetch').mockResolvedValue(Response.json({}));
  await logout();
  vi.restoreAllMocks();
  window.location.hash = '';
  await page.viewport(1400, 1000);
});

function Reminder(): ReactElement {
  return <SetupReminder route={useRoute()} />;
}

test('Home explains both steps and each link takes you to its field, leaving just the other action', async () => {
  const screen = await renderWithProviders(<Reminder />, { path: '/' });
  const home = screen.getByRole('region', { name: 'Finish setting up your router' });
  await expect.element(home.getByText(/Anyone on your network/)).toBeVisible();
  await expect.element(home.getByText(/Schedules and logs use UTC/)).toBeVisible();
  const password = screen.getByRole('link', { name: 'Set admin password' });
  const zone = screen.getByRole('link', { name: 'Set time zone' });
  await password.click();
  await expect.element(password).not.toBeInTheDocument();
  expect(window.location.hash).toBe('#/admin-password/password');
  await zone.click();
  await expect.element(zone).not.toBeInTheDocument();
  expect(window.location.hash).toBe('#/time/zone');
  await expect.element(password).toBeVisible();
  setAdminPassword('set');
  await expect.element(screen.getByRole('region')).not.toBeInTheDocument();
});

test('the old default still needs changing, including on the SSH tab, and explicit UTC finishes setup', async () => {
  setAdminPassword('old-default');
  const screen = await renderWithProviders(<Reminder />, { path: '/admin-password/ssh' });
  const bar = screen.getByRole('region', { name: 'Router setup' });
  await expect.element(bar.getByRole('link', { name: 'Set time zone' })).toBeVisible();
  await expect.element(bar.getByRole('link', { name: 'Change admin password' })).toBeVisible();
  setAdminPassword('set');
  await expect.element(bar.getByText('Time zone not set')).toBeVisible();
  router.zone = 'UTC0';
  await screen.client.invalidateQueries();
  await expect.element(bar).not.toBeInTheDocument();
  expect(document.documentElement.style.getPropertyValue('--mf-sticky-bottom')).toBe('');
});

test('an unavailable time zone is not treated as unset and does not hide the password warning', async () => {
  router.offline = true;
  const screen = await renderWithProviders(<Reminder />, { path: '/' });
  await expect.poll(() => screen.client.getQueryState(timeQueries.zoneChosen().queryKey)?.status).toBe('error');
  await expect.element(screen.getByText('No admin password')).toBeVisible();
  expect(screen.getByRole('link', { name: 'Set time zone' }).query()).toBeNull();
});

test('the bottom bar stays below Save on a phone and on desktop, even when the actions wrap', async () => {
  setAdminPassword('old-default');
  const screen = await renderWithProviders(
    <main>
      <div className="h-dvh" />
      <SaveBar visible busy={false} invalid={false} onSave={vi.fn()} onRevert={vi.fn()} />
      <Reminder />
    </main>,
    { path: '/dns' },
  );
  const bar = screen.getByRole('region', { name: 'Router setup' });
  const save = screen.getByRole('region', { name: 'Unsaved changes' });
  await expect.element(bar.getByRole('link', { name: 'Set time zone' })).toBeVisible();
  for (const width of [320, 390, 1280]) {
    await page.viewport(width, 700);
    await vi.waitFor(() => {
      const rect = bar.element().getBoundingClientRect();
      expect(rect.bottom).toBe(window.innerHeight);
      expect(save.element().getBoundingClientRect().bottom).toBeLessThan(rect.top);
      expect(bar.element().scrollWidth).toBeLessThanOrEqual(width);
    });
  }
});
