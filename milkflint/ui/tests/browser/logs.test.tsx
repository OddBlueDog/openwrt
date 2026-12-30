import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { LogsPage } from '@/features/logs/page';
import { section } from '../uci-fixture';
import { renderWithProviders } from './render';
import { settingsRouter } from './settings-router';

afterEach(async () => {
  await cleanup();
  vi.restoreAllMocks();
});

test('filter follows new lines, distinguishes an empty log and downloads the full selected debug log', async ({
  onTestFinished,
}) => {
  const lines: Record<string, string[]> = { system: ['WAN up', 'DHCP lease'], debug: ['WAN snapshot', 'CAKE stats'] };
  const router = settingsRouter({ milkflint: [section('logs', 'logs')], dhcp: [], nlbwmon: [] }, (method, params) => {
    if (method === 'milkflint.logs.status')
      return [
        0,
        { persist: false, wifi: true, counters: true, recording: true, dir: '/tmp', system_bytes: null, wifi_bytes: null },
      ];
    if (method === 'milkflint.logs.read') return [0, { lines: lines[String(params['kind'])] ?? [] }];
    return undefined;
  });
  onTestFinished(router.restore);
  const screen = await renderWithProviders(
    <TooltipProvider>
      <LogsPage />
    </TooltipProvider>,
    { path: '/logs' },
  );
  const filter = screen.getByRole('textbox', { name: 'Filter lines' });
  await expect.element(screen.getByText('DHCP lease')).toBeVisible();
  await filter.fill(' wan ');
  await expect.element(screen.getByText('DHCP lease')).not.toBeInTheDocument();
  await expect.element(screen.getByText('WAN up')).toBeVisible();
  await screen.getByRole('button', { name: 'Pause' }).click();
  await screen.getByRole('button', { name: 'Follow' }).click();
  lines['system'] = ['WAN down', 'DHCP lease'];
  await screen.client.invalidateQueries({ queryKey: ['logs', 'log'] });
  await expect.element(screen.getByText('WAN down')).toBeVisible();
  await filter.fill('absent');
  await expect.element(screen.getByText('No lines match the filter.')).toBeVisible();
  await screen.getByRole('tab', { name: 'Kernel' }).click();
  await expect.element(screen.getByText('Nothing logged yet.')).toBeVisible();

  await screen.getByRole('tab', { name: 'Debug' }).click();
  await filter.fill('cake');
  await expect.element(screen.getByText('CAKE stats')).toBeVisible();
  const urls = vi.spyOn(URL, 'createObjectURL');
  const revoked = vi.spyOn(URL, 'revokeObjectURL');
  let file = '';
  vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) {
    file = this.download;
  });
  await screen.getByRole('button', { name: 'Download' }).click();
  expect(file).toMatch(/^debug-log-.*\.txt$/);
  const blob = urls.mock.calls[0]?.[0];
  expect(blob instanceof Blob && (await blob.text())).toBe('WAN snapshot\nCAKE stats\n');
  expect(revoked).toHaveBeenCalledWith(urls.mock.results[0]?.value);
});
