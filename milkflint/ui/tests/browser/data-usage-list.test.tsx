// Data usage's By device list in a real browser, against the pretend
// router's busy household: busiest first, each figure and the name sort
// from their headings (an unnamed device last), each device's IPv4 address
// and MAC with their copy buttons, and a long list comes 50 at a time with
// Show more instead of being cut.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { DataStatisticsPage } from '@/features/data-statistics/page';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

/** How many devices the router counted: the busy household's 8, or a long list. */
const counted = vi.hoisted(() => ({ many: false }));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: async (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      const { answer } = await import('./router');
      let raw = answer('busy', object, method, params);
      if (object === 'milkflint.traffic' && method === 'usage' && params['group'] === 'layer7') {
        raw = {
          columns: ['layer7', 'rx_bytes', 'tx_bytes'],
          data: [
            ['DNS', 512, 0],
            [null, 768, 0],
            ['DNS', 512, 0],
          ],
        };
      } else if (counted.many && `${object} ${method}` === 'milkflint.traffic usage') {
        raw = {
          columns: ['mac', 'ip', 'conns', 'rx_bytes', 'rx_pkts', 'tx_bytes', 'tx_pkts'],
          data: Array.from({ length: 60 }, (_, i) => [
            `02:00:00:00:00:${i.toString(16).padStart(2, '0')}`,
            `10.0.0.${String(i + 1)}`,
            10,
            1_000_000 * (60 - i),
            1,
            1000,
            1,
          ]),
        };
      }
      if (raw === undefined) throw new real.UbusError(object, method, real.UbusStatus.methodNotFound);
      return schema.parse(raw);
    },
  };
});

afterEach(async () => {
  counted.many = false;
  await cleanup();
});

const TABLE = 'table[aria-label="Data usage by device"]';
const firstCells = (): string[] =>
  [...document.querySelectorAll(`${TABLE} tbody tr`)].map((tr) => tr.querySelector('td span')?.firstChild?.textContent ?? '');
async function draw(): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  window.location.hash = '#/data-statistics';
  const screen = await renderWithProviders(
    <TooltipProvider>
      <DataStatisticsPage />
    </TooltipProvider>,
  );
  await expect.element(screen.getByRole('table', { name: 'Data usage by device' })).toBeVisible();
  return screen;
}

test('busiest first; Download sorts biggest first, turns round, then busiest first again; names A to Z', async () => {
  const screen = await draw();
  await vi.waitFor(() => {
    expect(firstCells()).toHaveLength(8);
  });
  const busiest = firstCells();
  const download = screen.getByRole('columnheader', { name: 'Download' });
  await download.getByRole('button').click();
  await expect.element(download).toHaveAttribute('aria-sort', 'descending');
  expect(firstCells()).toEqual(busiest);
  await download.getByRole('button').click();
  expect(firstCells()).toEqual(busiest.toReversed());
  await download.getByRole('button').click();
  await expect.element(download).not.toHaveAttribute('aria-sort');
  expect(firstCells()).toEqual(busiest);

  await screen.getByRole('columnheader', { name: 'Device' }).getByRole('button').click();
  const named = firstCells().filter((n) => n !== 'Unnamed device');
  expect(named).toEqual(named.toSorted((a, b) => a.localeCompare(b, 'en', { numeric: true, sensitivity: 'base' })));
  expect(
    firstCells()
      .slice(named.length)
      .every((n) => n === 'Unnamed device'),
  ).toBe(true);
  // the share is a bar, not something to sort by
  expect(screen.getByRole('columnheader', { name: 'Share' }).getByRole('button').elements()).toHaveLength(0);
});

test('application view groups traffic before sorting and keeps unknown traffic under Other', async () => {
  const screen = await draw();
  await screen.getByRole('radio', { name: 'Applications' }).click();
  const table = screen.getByRole('table', { name: 'Data usage by application' });
  await expect.element(table.getByText('DNS')).toBeVisible();
  const rows = table.getByRole('row').elements();
  expect(rows).toHaveLength(3);
  expect(rows[1]?.textContent).toContain('DNS');
  expect(rows[2]?.textContent).toContain('Other');
  await screen.getByRole('radio', { name: 'Devices' }).click();
  await expect.element(screen.getByRole('table', { name: 'Data usage by device' })).toBeVisible();
});

test('a long list: 50 at a time with Show more, sorted as a whole', async () => {
  counted.many = true;
  const screen = await draw();
  await vi.waitFor(() => {
    expect(firstCells()).toHaveLength(50);
  });
  await expect.element(screen.getByText('Showing 50 of 60.')).toBeVisible();
  // the least busy ten are past the first 50, and come first turned round
  const download = screen.getByRole('columnheader', { name: 'Download' });
  await download.getByRole('button').click();
  await download.getByRole('button').click();
  expect(document.querySelector(`${TABLE} tbody tr`)?.textContent).toContain('10.0.0.60');
  await screen.getByRole('button', { name: 'Show 10 more' }).click();
  expect(firstCells()).toHaveLength(60);
});

test('each device shows its IPv4 address and MAC, each with a copy button that doesn’t open anything', async () => {
  const screen = await draw();
  const row = screen.getByRole('row').filter({ hasText: '5c:e9:1e:00:00:a0' });
  await expect.element(row.getByText('192.168.1.100')).toBeVisible();
  await expect.element(row.getByText('Apple, Inc.')).toBeVisible();
  await row.getByRole('button', { name: 'Copy lounge-apple-tv-4k IP address' }).click();
  await expect.element(row.getByRole('button', { name: 'Copied lounge-apple-tv-4k IP address' })).toBeVisible();
  await row.getByRole('button', { name: 'Copy lounge-apple-tv-4k MAC address' }).click();
  await expect.element(row.getByRole('button', { name: 'Copied lounge-apple-tv-4k MAC address' })).toBeVisible();
  expect(window.location.hash).toBe('#/data-statistics');
});
