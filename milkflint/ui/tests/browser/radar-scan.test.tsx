import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { RadarScanPanel } from '@/features/radar-scan/panel';
import { renderWithProviders } from './render';
import { settingsRouter } from './settings-router';

afterEach(async () => {
  await cleanup();
});

const draw = () =>
  renderWithProviders(
    <TooltipProvider>
      <RadarScanPanel />
    </TooltipProvider>,
    { path: '/wifi-scan/radar' },
  );

test('a missing 5 GHz radio prevents starting a scan', async ({ onTestFinished }) => {
  const router = settingsRouter({}, (method) => {
    if (method === 'luci-rpc.getWirelessDevices') return [0, {}];
    if (method === 'milkflint.radarscan.status') return [0, { state: 'none', now: 1000 }];
    return undefined;
  });
  onTestFinished(router.restore);
  const screen = await draw();
  await expect.element(screen.getByText('No 5 GHz radio')).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Start scan' })).not.toBeInTheDocument();
});

test('confirm the DFS block, retry a busy radio, stop listening and inspect the radar pulses', async ({ onTestFinished }) => {
  const channels = [52, 56, 60, 64];
  const block = { freq: 5260, width: 80, center: 5290 };
  let busy = true;
  let state = 'none';
  const router = settingsRouter({}, (method) => {
    switch (method) {
      case 'luci-rpc.getWirelessDevices':
        return [0, { radio1: { up: true, config: { band: '5g' }, iwinfo: { phy: 'phy1' } } }];
      case 'milkflint.wifi.radar':
        return [
          0,
          {
            events: [],
            channels: channels.map((channel) => ({ channel, mhz: 5000 + channel * 5, state: 'usable', for_s: null })),
          },
        ];
      case 'milkflint.radarscan.reports':
        return [
          0,
          {
            reports: [{ seq: 2, ...block, periodic_pulses: 1, pulses: [{ kind: 'periodic', start: 123, width: 5, power: -34 }] }],
          },
        ];
      case 'milkflint.radarscan.status':
        return [
          0,
          {
            state,
            now: 1008,
            started: 1000,
            seconds: 60,
            blocks: [
              {
                ...block,
                channels,
                elapsed: 8,
                ...(state === 'done' ? { status: 'radar', heard_after: 7, off_limits: [52] } : { status: 'listening' }),
              },
            ],
          },
        ];
      case 'milkflint.radarscan.start':
        if (busy) return [0, { error: 'busy' }];
        state = 'running';
        return [0, { started: true }];
      case 'milkflint.radarscan.stop':
        state = 'done';
        return [0, { stopping: true }];
      default:
        return undefined;
    }
  });
  onTestFinished(router.restore);
  const screen = await draw();
  const start = screen.getByRole('button', { name: 'Start scan' });
  const confirm = screen.getByRole('dialog').getByRole('button', { name: 'Start scan' });
  await expect.element(start).toBeDisabled();
  await screen.getByRole('switch', { name: /Listen on .*52.*64.*80 MHz/ }).click();
  await start.click();
  expect(router.sent.some((c) => c.method === 'milkflint.radarscan.start')).toBe(false);
  await confirm.click();
  await expect.element(screen.getByText('A radar scan is already running.')).toBeVisible();
  busy = false;
  await start.click();
  await confirm.click();
  await expect.element(screen.getByRole('progressbar')).toBeVisible();
  expect(router.sent.find((c) => c.method === 'milkflint.radarscan.start')?.params).toEqual({
    radio: 'radio1',
    phy: 'phy1',
    seconds: 60,
    blocks: [block],
  });
  await screen.getByRole('button', { name: 'Stop and bring 5 GHz back' }).click();
  await expect.element(screen.getByText('Last scan')).toBeVisible();
  await expect.element(screen.getByText(/Radar heard 7 s in/)).toBeVisible();
  await screen.getByRole('button', { name: /Show the 1 pulses/ }).click();
  await expect.element(screen.getByRole('cell', { name: '-34' })).toBeVisible();
});
