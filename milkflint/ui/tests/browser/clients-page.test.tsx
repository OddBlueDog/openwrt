// All devices in a real browser, against the pretend router's busy
// household: the All | Wi-Fi | Wired switch (Wired is empty: no device
// answers on a cable), the search by an IPv6 address or a DUID showing what
// it was found by, and a device's sheet with its addresses and their copy
// buttons (the MAC among them, not under its name).
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { ClientsPage } from '@/features/clients/page';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: async (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      const { answer } = await import('./router');
      const raw = answer('busy', object, method, params);
      if (raw === undefined) throw new real.UbusError(object, method, real.UbusStatus.methodNotFound);
      return schema.parse(raw);
    },
  };
});

afterEach(cleanup);

const TABLE = 'table[aria-label="Devices"]';
const rows = (): number => document.querySelectorAll(`${TABLE} tbody tr`).length;

async function draw(): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  window.location.hash = '#/clients';
  const screen = await renderWithProviders(
    <TooltipProvider>
      <div style={{ width: 1200 }}>
        <ClientsPage />
      </div>
    </TooltipProvider>,
  );
  await expect.element(screen.getByRole('table', { name: 'Devices' })).toBeVisible();
  return screen;
}

test('the list shows all, those on Wi-Fi, or those on a cable; an empty kind says so and leads back to all', async () => {
  const screen = await draw();
  const all = rows();
  const kinds = screen.getByRole('radiogroup', { name: 'Which devices' });
  await kinds.getByRole('radio', { name: 'Wi-Fi' }).click();
  await vi.waitFor(() => {
    expect(rows()).toBe(3);
  });
  expect(document.querySelectorAll(`${TABLE} tbody tr svg.lucide-wifi`)).toHaveLength(3);
  await expect.element(screen.getByText(`· 3 of ${String(all)}`)).toBeVisible();

  await kinds.getByRole('radio', { name: 'Wired' }).click();
  await expect.element(screen.getByText('No device is online on a cable right now.')).toBeVisible();
  await screen.getByRole('button', { name: 'Show all devices' }).click();
  await expect.element(kinds.getByRole('radio', { name: 'All' })).toBeChecked();
  expect(rows()).toBe(all);
});

test('a search by an IPv6 address, full or shortened, or a DUID with dashes shows what found the device', async () => {
  const screen = await draw();
  const search = screen.getByRole('searchbox', { name: 'Search devices' });
  await search.fill('2001:0db8:0001:0001:0000:0000:0000:0020');
  await vi.waitFor(() => {
    expect(rows()).toBe(1);
  });
  const row = screen.getByRole('row').filter({ hasText: 'studio-mac' });
  await expect.element(row.getByText('2001:db8:1:1::20')).toBeVisible();
  await row.getByRole('button', { name: 'Copy studio-mac IPv6 address' }).click();
  await expect.element(row.getByRole('button', { name: 'Copied studio-mac IPv6 address' })).toBeVisible();

  await search.fill('00-01-00-01-2A-3B-4C-5D');
  await expect.element(row.getByText('000100012a3b4c5daa0000000120')).toBeVisible();
  await expect.element(row.getByRole('button', { name: 'Copy studio-mac DUID' })).toBeVisible();
  expect(rows()).toBe(1);

  // by its IPv4 address the row already shows it: no line under it
  await search.fill('192.168.1.20');
  await expect.element(row.getByText('192.168.1.20')).toBeVisible();
  expect(row.getByText('000100012a3b4c5daa0000000120').elements()).toHaveLength(0);
});

test('a device’s sheet lists its IPv4 and IPv6 addresses, its MAC and its DUID, each with a copy button', async () => {
  const screen = await draw();
  await screen.getByRole('button', { name: 'Edit studio-mac' }).click();
  const sheet = screen.getByRole('dialog', { name: 'studio-mac' });
  await expect.element(sheet).toBeVisible();
  // the MAC is a row of its own, not under the name
  expect(sheet.getByText('aa:00:00:00:01:20').elements()).toHaveLength(1);
  for (const name of [
    'Copy IPv4 address',
    'Copy IPv6 address 2001:db8:1:1::20',
    'Copy IPv6 address fd00:1::20',
    'Copy MAC address',
    'Copy DUID',
  ])
    await expect.element(sheet.getByRole('button', { name })).toBeVisible();
  // the global address first
  const v6 = [...sheet.element().querySelectorAll('button[aria-label^="Copy IPv6 address"]')].map((b) =>
    b.getAttribute('aria-label'),
  );
  expect(v6).toEqual(['Copy IPv6 address 2001:db8:1:1::20', 'Copy IPv6 address fd00:1::20']);
  await sheet.getByRole('button', { name: 'Copy DUID' }).click();
  await expect.element(sheet.getByRole('button', { name: 'Copied DUID' })).toBeVisible();
});
