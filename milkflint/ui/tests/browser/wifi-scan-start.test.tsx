// A Wi-Fi scan is a mutation the scan's live state then follows: starting one
// asks the router for the state again at once, and a refusal shows its reason.
import type { ReactElement } from 'react';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { stopScan as stopRadarScan } from '@/features/radar-scan/api';
import { NearbyNetworks } from '@/features/wifi-scan/networks';
import { useStartWifiScan, wifiScanQueries } from '@/features/wifi-scan/queries';
import { useLive } from '@/lib/query/use-live';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

const router = vi.hoisted(() => ({ calls: [] as string[], refuse: false, instant: false, state: 'done' }));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (object: string, method: string, _params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      router.calls.push(`${object} ${method}`);
      if (method === 'stop') {
        return Promise.resolve(
          schema.parse(router.refuse ? { stopping: false, error: "couldn't ask the scan to stop" } : { stopping: false }),
        );
      }
      if (method === 'start') {
        if (router.refuse) return Promise.resolve(schema.parse({ error: 'busy' }));
        if (!router.instant) router.state = 'running';
        return Promise.resolve(schema.parse({ started: true }));
      }
      if (method === 'getWirelessDevices') {
        return Promise.resolve(
          schema.parse({
            radio1: { up: true, config: { band: '5g' }, iwinfo: { phy: 'phy1' }, interfaces: [{ ifname: 'phy1-ap0' }] },
          }),
        );
      }
      if (method === 'info') return Promise.resolve(schema.parse({ frequency: 5180, channel: 36 }));
      return Promise.resolve(schema.parse({ state: router.state, now: 1000, started: 1000, finished: 1000 }));
    },
  };
});

afterEach(async () => {
  router.calls.length = 0;
  router.refuse = false;
  router.instant = false;
  router.state = 'done';
  await cleanup();
});

function Scan(): ReactElement {
  const scan = useLive(wifiScanQueries.scan(60_000));
  const start = useStartWifiScan();
  return (
    <>
      <p>state: {scan.data?.state ?? '…'}</p>
      {start.error !== null && <p role="alert">{start.error.message}</p>}
      <button
        type="button"
        onClick={() => {
          start.mutate(['phy0']);
        }}
      >
        Scan
      </button>
    </>
  );
}

test('starting a scan reads its state again at once', async () => {
  const screen = await renderWithProviders(<Scan />);
  await expect.element(screen.getByText('state: done')).toBeVisible();
  await screen.getByRole('button', { name: 'Scan' }).click();
  await expect.element(screen.getByText('state: running')).toBeVisible();
  expect(router.calls).toEqual(['milkflint.wifiscan results', 'milkflint.wifiscan start', 'milkflint.wifiscan results']);
});

test('a refused scan says why', async () => {
  router.refuse = true;
  const screen = await renderWithProviders(<Scan />);
  await expect.element(screen.getByText('state: done')).toBeVisible();
  await screen.getByRole('button', { name: 'Scan' }).click();
  await expect.element(screen.getByRole('alert')).toHaveTextContent('A scan is already running.');
});

test('a scan completed in the same second as the last one leaves the page ready to scan again', async () => {
  router.instant = true;
  const screen = await renderWithProviders(<NearbyNetworks />);
  await expect.element(screen.getByText(/^Last scan /)).toBeVisible();
  const scan = screen.getByRole('button', { name: 'Scan 5 GHz' });
  await scan.click();
  await vi.waitFor(() => {
    expect(router.calls.filter((call) => call === 'milkflint.wifiscan results')).toHaveLength(2);
  });
  await expect.element(scan).toBeEnabled();
});

test('a failed radar stop request reaches the page as an error, a scan already over does not', async () => {
  await expect(stopRadarScan()).resolves.toBeUndefined();
  router.refuse = true;
  await expect(stopRadarScan()).rejects.toThrow('pass the stop on');
});
