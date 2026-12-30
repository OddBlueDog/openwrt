import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { StoragePage } from '@/features/storage/page';
import { section } from '../uci-fixture';
import { renderWithProviders } from './render';
import { settingsRouter } from './settings-router';

afterEach(async () => {
  await cleanup();
});

function storageRouter() {
  const drive = {
    device: 'sda1',
    disk: 'sda',
    name: 'Photos',
    label: 'Photos',
    vendor: 'SanDisk',
    model: 'Ultra',
    size: 64e9,
    used: 1e9,
    free: 63e9,
    fs: 'exfat',
    mount: '/mnt/sda1',
    readonly: false,
    reason: null,
  };
  const state = { mounted: true, busy: false };
  const router = settingsRouter(
    {
      milkflint: [section('storage', 'storage', { sharing: '1', media: '0', account: 'share' })],
      samba4: [section('samba', 'server', { interface: 'lan' })],
      minidlna: [],
    },
    (method, params) => {
      switch (method) {
        case 'milkflint.storage.status':
          return [
            0,
            {
              drives: state.mounted ? [drive] : [],
              sharing: { on: true, running: true },
              media: { on: false, running: false },
              account: { name: 'share', password_set: true },
              addresses: { ipv4: '192.168.1.1', hostname: 'milkflint' },
            },
          ];
        case 'milkflint.storage.folders':
          return [0, { path: params['path'], folders: params['path'] === drive.mount ? ['Family'] : [] }];
        case 'milkflint.storage.password':
          return [0, state.busy ? { ok: false, error: 'busy' } : { ok: true }];
        case 'milkflint.storage.eject':
          if (state.busy) return [0, { ok: false, error: 'Drive in use' }];
          state.mounted = false;
          return [0, { ok: true }];
        default:
          return undefined;
      }
    },
  );
  return { ...router, state };
}
const draw = () =>
  renderWithProviders(
    <TooltipProvider>
      <StoragePage />
    </TooltipProvider>,
    { path: '/storage' },
  );

test('share a mounted subfolder read-only over SMB and safely remove the whole disk', async ({ onTestFinished }) => {
  const router = storageRouter();
  onTestFinished(router.restore);
  const screen = await draw();
  await expect.element(screen.getByRole('progressbar', { name: 'Photos: space used' })).toBeVisible();
  const share = screen.getByRole('button', { name: 'Share a folder' });
  await share.click();
  const dialog = screen.getByRole('dialog');
  await dialog.getByRole('textbox', { name: 'Name' }).fill('Albums');
  await dialog.getByRole('button', { name: 'Family' }).click();
  await dialog.getByRole('switch', { name: 'Can change files' }).click();
  await dialog.getByRole('button', { name: 'Share it' }).click();
  await expect.element(dialog).not.toBeInTheDocument();
  expect(router.sent.find((c) => c.method === 'uci.add')?.params).toMatchObject({
    config: 'samba4',
    type: 'sambashare',
    values: { name: 'Albums', path: '/mnt/sda1/Family', users: 'share', read_only: 'yes', guest_ok: 'no' },
  });
  const eject = screen.getByRole('button', { name: 'Safely remove' });
  router.state.busy = true;
  await eject.click();
  await expect.element(screen.getByText('Drive in use')).toBeVisible();
  await expect.element(share).toBeEnabled();
  router.state.busy = false;
  await eject.click();
  await expect.element(screen.getByText('You can unplug Photos now.')).toBeVisible();
  expect(router.sent.find((c) => c.method === 'milkflint.storage.eject')?.params).toEqual({ device: 'sda' });
  await expect.element(screen.getByText('Plug a USB drive into the router’s USB port.')).toBeVisible();
  await expect.element(share).toBeDisabled();
});

test('a rejected sharing password keeps the edits and stops the account rename until retry', async ({ onTestFinished }) => {
  const router = storageRouter();
  onTestFinished(router.restore);
  const screen = await draw();
  await screen.getByRole('button', { name: /More settings/ }).click();
  await screen.getByRole('textbox', { name: 'Account name' }).fill('family');
  const save = screen.getByRole('button', { name: 'Save & apply' });
  await expect.element(save).toBeDisabled();
  const password = 'example-only';
  await screen.getByLabelText('Password', { exact: true }).fill(password);
  router.state.busy = true;
  await save.click();
  await expect.element(screen.getByRole('alert').getByText(/Couldn’t set the password: busy/)).toBeVisible();
  expect(router.sent.some((c) => c.method === 'uci.set' || c.method === 'uci.apply')).toBe(false);
  await screen.getByRole('button', { name: 'Dismiss' }).click();
  router.state.busy = false;
  await save.click();
  await expect.poll(() => router.sent.some((c) => c.method === 'uci.apply')).toBe(true);
  await expect.element(screen.getByRole('alert')).not.toBeInTheDocument();
  expect(router.sent.filter((c) => c.method === 'milkflint.storage.password').map((c) => c.params)).toEqual(
    Array(2).fill({ account: 'family', password }),
  );
  expect(router.sent.find((c) => c.method === 'uci.set')?.params).toMatchObject({
    config: 'milkflint',
    section: 'storage',
    values: { account: 'family' },
  });
  expect(JSON.stringify(router.sent.filter((c) => c.method.startsWith('uci.')))).not.toContain(password);
});

test('changing only the password confirms the save and clears the field without applying unrelated UCI edits', async ({
  onTestFinished,
}) => {
  const router = storageRouter();
  onTestFinished(router.restore);
  const screen = await draw();
  await screen.getByRole('button', { name: /More settings/ }).click();
  const password = screen.getByLabelText('New password', { exact: true });
  await password.fill('password-only');
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await expect.element(screen.getByText('Saved and applied')).toBeVisible();
  await expect.element(password).toHaveValue('');
  expect(router.sent.some((c) => c.method === 'milkflint.storage.password')).toBe(true);
  expect(router.sent.some((c) => c.method === 'uci.apply')).toBe(false);
});
