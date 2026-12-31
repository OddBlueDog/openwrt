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

test('banIP’s lines are left out of the system and kernel logs on request, where they can be', async ({ onTestFinished }) => {
  const drop = 'kernel: banIP/inbound/drop/x.v4: IN=eth1';
  const reads: Record<string, unknown>[] = [];
  let status: { banip: boolean; persist: boolean; system_bytes: number | null } = {
    banip: true,
    persist: false,
    system_bytes: null,
  };
  const router = settingsRouter({ milkflint: [section('logs', 'logs')], dhcp: [], nlbwmon: [] }, (method, params) => {
    if (method === 'milkflint.logs.status') return [0, { ...status, wifi: true, recording: true, dir: '/tmp', wifi_bytes: null }];
    if (method !== 'milkflint.logs.read') return undefined;
    reads.push(params);
    return [0, { lines: params['hide_banip'] === true ? (params['kind'] === 'system' ? ['WAN up'] : []) : [drop] }];
  });
  onTestFinished(router.restore);
  const screen = await renderWithProviders(
    <TooltipProvider>
      <LogsPage />
    </TooltipProvider>,
    { path: '/logs' },
  );
  const hide = screen.getByRole('button', { name: 'Hide banIP' });
  const show = screen.getByRole('button', { name: 'Show banIP' });
  await expect.element(screen.getByText(drop)).toBeVisible();
  // off until it's pressed, and a router from before it isn't asked for anything it doesn't know
  expect(reads.every((r) => !('hide_banip' in r))).toBe(true);
  await hide.click();
  await expect.element(screen.getByText('WAN up')).toBeVisible();
  await expect.element(screen.getByText(drop)).not.toBeInTheDocument();
  let file = '';
  const urls = vi.spyOn(URL, 'createObjectURL');
  vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) {
    file = this.download;
  });
  await screen.getByRole('button', { name: 'Download' }).click();
  expect(file).toMatch(/^system-log-without-banip-.*\.txt$/);
  const blob = urls.mock.calls[0]?.[0];
  expect(blob instanceof Blob && (await blob.text())).toBe('WAN up\n');

  // still on in the kernel log, where nothing but banIP's lines isn't an empty log
  await screen.getByRole('tab', { name: 'Kernel' }).click();
  await expect.element(screen.getByText('No lines match the filter.')).toBeVisible();
  await expect.element(show).toBeVisible();
  // its own log keeps them
  await screen.getByRole('tab', { name: 'banIP' }).click();
  await expect.element(screen.getByText(drop)).toBeVisible();
  await expect.element(show).not.toBeInTheDocument();
  expect(reads.at(-1)).toEqual({ kind: 'banip', lines: 500 });

  // the saved kernel log has none; with banIP never on, no log has
  await screen.getByRole('tab', { name: 'Kernel' }).click();
  await expect.element(show).toBeVisible();
  status = { banip: true, persist: true, system_bytes: 2048 };
  await screen.client.invalidateQueries({ queryKey: ['logs', 'status'] });
  await expect.element(show).not.toBeInTheDocument();
  await expect.element(screen.getByText(drop)).toBeVisible();
  await screen.getByRole('tab', { name: 'System' }).click();
  await show.click();
  await expect.element(hide).toBeVisible();
  status = { banip: false, persist: false, system_bytes: null };
  await screen.client.invalidateQueries({ queryKey: ['logs', 'status'] });
  await expect.element(hide).not.toBeInTheDocument();
});

test('with the logs kept, the live log is shown and said to be until one is saved', async ({ onTestFinished }) => {
  let system_bytes: number | null = null;
  const router = settingsRouter({ milkflint: [section('logs', 'logs')], dhcp: [], nlbwmon: [] }, (method) => {
    if (method === 'milkflint.logs.status')
      return [
        0,
        { banip: true, persist: true, wifi: true, recording: true, dir: '/root', system_bytes, wifi_bytes: 0, radar_bytes: 0 },
      ];
    return method === 'milkflint.logs.read' ? [0, { lines: ['link up'] }] : undefined;
  });
  onTestFinished(router.restore);
  const screen = await renderWithProviders(
    <TooltipProvider>
      <LogsPage />
    </TooltipProvider>,
    { path: '/logs/kernel' },
  );
  const tab = (name: string): Promise<void> => screen.getByRole('tab', { name }).click();
  const hide = screen.getByRole('button', { name: 'Hide banIP' });
  const live = [
    ['System', '1 of 1 lines, since the last restart'],
    ['banIP', '1 of 1 lines, banIP’s runs, since the last restart; what it blocked is on the banIP page'],
    ['Crashes', '1 of 1 lines, crashes kept until the router loses power, memory errors since the last restart'],
    ['Kernel', '1 of 1 lines, since the last restart'],
  ] as const;
  for (const [name, said] of live) {
    await tab(name);
    await expect.element(screen.getByText(said, { exact: true })).toBeVisible();
  }
  await expect.element(hide).toBeVisible();
  // the Wi-Fi log is the keeper's own from its first line
  await tab('Wi-Fi');
  await expect.element(screen.getByText('1 of 1 lines, kept across restarts, 0 B saved', { exact: true })).toBeVisible();

  // the first line is saved
  await tab('Kernel');
  system_bytes = 2048;
  await screen.client.invalidateQueries({ queryKey: ['logs', 'status'] });
  await expect.element(screen.getByText(/^1 of 1 lines, kept across restarts, 2.* saved$/)).toBeVisible();
  await expect.element(hide).not.toBeInTheDocument();
  await tab('System');
  await expect.element(hide).toBeVisible();
  await tab('Crashes');
  await expect.element(screen.getByText(/memory errors with the saved logs$/)).toBeVisible();
  // and can't be any more
  await tab('Kernel');
  system_bytes = null;
  await screen.client.invalidateQueries({ queryKey: ['logs', 'status'] });
  await expect.element(hide).toBeVisible();
  await expect.element(screen.getByText('1 of 1 lines, since the last restart', { exact: true })).toBeVisible();
});

test('a paused log stays as it was until it is followed again, and is what a download has', async ({ onTestFinished }) => {
  const drop = 'kernel: banIP/inbound/drop/x.v4: IN=eth1';
  let n = 1;
  const router = settingsRouter({ milkflint: [section('logs', 'logs')], dhcp: [], nlbwmon: [] }, (method, params) => {
    if (method === 'milkflint.logs.status')
      return [0, { banip: true, persist: false, wifi: true, recording: true, dir: '/tmp', system_bytes: null, wifi_bytes: null }];
    if (method !== 'milkflint.logs.read') return undefined;
    return [0, { lines: [`line ${String(n)}`, ...(params['hide_banip'] === true ? [] : [drop])] }];
  });
  onTestFinished(router.restore);
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date'], shouldAdvanceTime: true });
  onTestFinished(() => {
    vi.useRealTimers();
  });
  const screen = await renderWithProviders(
    <TooltipProvider>
      <LogsPage />
    </TooltipProvider>,
    { path: '/logs' },
  );
  const line = (i: number) => screen.getByText(`line ${String(i)}`, { exact: true });
  const files: Promise<string>[] = [];
  vi.spyOn(URL, 'createObjectURL').mockImplementation((blob) => {
    files.push(blob instanceof Blob ? blob.text() : Promise.resolve(''));
    return 'blob:x';
  });
  vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => undefined);
  const downloaded = async (): Promise<string | undefined> => {
    await screen.getByRole('button', { name: 'Download' }).click();
    return files.at(-1);
  };
  await expect.element(line(1)).toBeVisible();
  n = 2;
  await vi.advanceTimersByTimeAsync(6000);
  await expect.element(line(2)).toBeVisible();

  await screen.getByRole('button', { name: 'Pause' }).click();
  n = 3;
  await vi.advanceTimersByTimeAsync(60_000);
  await expect.element(line(2)).toBeVisible();
  // the whole log, not only the lines the filter shows
  await screen.getByRole('textbox', { name: 'Filter lines' }).fill('line');
  await expect.element(screen.getByText(drop)).not.toBeInTheDocument();
  expect(await downloaded()).toBe(`line 2\n${drop}\n`);
  // without banIP it's another read, and that one stays too
  await screen.getByRole('button', { name: 'Hide banIP' }).click();
  await expect.element(line(3)).toBeVisible();
  n = 4;
  await vi.advanceTimersByTimeAsync(60_000);
  expect(await downloaded()).toBe('line 3\n');

  await screen.getByRole('button', { name: 'Follow' }).click();
  await vi.advanceTimersByTimeAsync(6000);
  await expect.element(line(4)).toBeVisible();
  expect(await downloaded()).toBe('line 4\n');
});
