import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { WifiDriverPage } from '@/features/wifi-driver/page';
import { section } from '../uci-fixture';
import { renderWithProviders } from './render';
import { settingsRouter } from './settings-router';

afterEach(async () => {
  await cleanup();
});

test('driver changes are scoped to the radio and leave the SSID, credentials and tuning options alone', async ({
  onTestFinished,
}) => {
  const router = settingsRouter(
    {
      milkflint: [section('wifi', 'wifi', { wed: '1', aql_be: '1200 2400' })],
      wireless: [
        section('wifi-device', 'radio1', { band: '5g', htmode: 'HE80', country: 'GB', channel: '36' }),
        section('wifi-iface', 'home', {
          device: 'radio1',
          mode: 'ap',
          network: 'lan',
          ssid: 'Home',
          encryption: 'sae',
          key: 'wifi-test-key',
        }),
      ],
    },
    (method) => (method === 'luci-rpc.getWirelessDevices' ? [0, {}] : undefined),
  );
  onTestFinished(router.restore);
  const screen = await renderWithProviders(
    <TooltipProvider>
      <WifiDriverPage />
    </TooltipProvider>,
    { path: '/wifi-driver' },
  );
  const twt = screen.getByRole('switch', { name: 'Offer wake schedules' });
  await expect.element(twt).toBeChecked();
  await twt.click();
  await screen.getByRole('switch', { name: 'Smaller share for poor links' }).click();
  await screen.getByRole('switch', { name: 'MU-MIMO & OFDMA' }).click();
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await expect.poll(() => router.sent.some((c) => c.method === 'uci.apply')).toBe(true);
  const writes = router.sent.filter((c) => c.method === 'uci.set').map((c) => c.params);
  expect(writes).toContainEqual({ config: 'wireless', section: 'radio1', values: { he_twt_responder: '0' } });
  expect(writes.find((c) => c['config'] === 'milkflint')).toMatchObject({
    section: 'wifi',
    values: { airtime_5g: '1', muru_5g_mimo_dl: '0', muru_5g_ofdma_dl: '0' },
  });
  expect(JSON.stringify(writes)).not.toMatch(/ssid|wifi-test-key|channel|wed|aql_be|_2g/);
});
