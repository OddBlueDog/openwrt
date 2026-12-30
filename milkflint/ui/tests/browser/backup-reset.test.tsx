import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import type * as BackupApi from '@/features/backup-reset/api';
import type * as Ubus from '@/lib/ubus';
import { BackupResetPage } from '@/features/backup-reset/page';
import { UbusError, UbusStatus, UnreachableError } from '@/lib/ubus';
import { renderWithProviders } from './render';

const state = vi.hoisted(() => ({ exec: vi.fn(), wait: vi.fn(() => new Promise<never>(() => undefined)) }));
vi.mock('@/lib/ubus', async (importOriginal) => ({ ...(await importOriginal<typeof Ubus>()), exec: state.exec }));
vi.mock('@/features/backup-reset/api', async (importOriginal) => ({
  ...(await importOriginal<typeof BackupApi>()),
  waitForRouterAndReload: state.wait,
}));
afterEach(async () => {
  await cleanup();
  vi.restoreAllMocks();
  state.exec.mockReset();
  state.wait.mockClear();
});

test('the backup can be retried after a CGI error and restore opens the LuCI flash page', async () => {
  const fetch = vi
    .spyOn(globalThis, 'fetch')
    .mockResolvedValueOnce(new Response(null, { status: 503 }))
    .mockResolvedValueOnce(new Response('<html>Sign in</html>'))
    .mockResolvedValueOnce(new Response(new Uint8Array([31, 139, 8])));
  const clicked: string[] = [];
  vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) {
    clicked.push(this.download);
  });
  const revoked = vi.spyOn(URL, 'revokeObjectURL');
  const screen = await renderWithProviders(<BackupResetPage />);
  await expect
    .element(screen.getByRole('link', { name: 'Restore in LuCI' }))
    .toHaveAttribute('href', '/cgi-bin/luci/admin/system/flash');
  const download = screen.getByRole('button', { name: 'Download backup' });
  await download.click();
  await expect.element(screen.getByRole('alert').getByText(/503/)).toBeVisible();
  expect(clicked).toEqual([]);
  await download.click();
  await expect.element(screen.getByRole('alert').getByText(/backup archive/)).toBeVisible();
  expect(clicked).toEqual([]);
  await download.click();
  await expect.poll(() => clicked).toEqual([expect.stringMatching(/^router-backup-\d{4}-\d{2}-\d{2}\.tar\.gz$/)]);
  expect(fetch).toHaveBeenCalledWith('/cgi-bin/cgi-backup', expect.objectContaining({ method: 'POST' }));
  expect(revoked).toHaveBeenCalledOnce();
  await expect.element(screen.getByRole('alert')).not.toBeInTheDocument();
});

test('closing reset clears the confirmation, a refusal leaves controls available, and retry waits for a restart', async () => {
  state.exec
    .mockRejectedValueOnce(new UbusError('milkflint.maintenance', 'factory_reset', UbusStatus.permissionDenied))
    .mockResolvedValueOnce(undefined);
  const screen = await renderWithProviders(<BackupResetPage />);
  const open = screen.getByRole('button', { name: 'Reset to factory settings' });
  const confirm = screen.getByRole('button', { name: 'Erase and restart' });
  const word = screen.getByRole('textbox', { name: 'Type reset to confirm' });
  await open.click();
  await word.fill('rest');
  await expect.element(confirm).toBeDisabled();
  await word.fill('reset');
  await screen.getByRole('button', { name: 'Cancel' }).click();
  await open.click();
  await expect.element(word).toHaveValue('');
  expect(state.exec).not.toHaveBeenCalled();
  await word.fill(' RESET ');
  await confirm.click();
  await expect.element(screen.getByRole('alert').getByText(/permissionDenied/)).toBeVisible();
  expect(state.wait).not.toHaveBeenCalled();
  await open.click();
  await word.fill('reset');
  await confirm.click();
  await expect.poll(() => state.wait.mock.calls.length).toBe(1);
  expect(state.exec).toHaveBeenCalledTimes(2);
  expect(state.exec).toHaveBeenLastCalledWith('milkflint.maintenance', 'factory_reset');
  await expect.element(screen.getByRole('button', { name: 'Restart router' })).toBeDisabled();
});

test('a dropped reboot reply still waits for the router, without erasing settings', async () => {
  state.exec.mockRejectedValueOnce(new UnreachableError(new TypeError('offline')));
  const screen = await renderWithProviders(<BackupResetPage />);
  await screen.getByRole('button', { name: 'Restart router' }).click();
  await screen.getByRole('button', { name: 'Restart', exact: true }).click();
  await expect.poll(() => state.wait.mock.calls.length).toBe(1);
  expect(state.exec).toHaveBeenCalledWith('system', 'reboot');
  await expect.element(screen.getByText('Restarting…', { exact: true })).toBeVisible();
});
