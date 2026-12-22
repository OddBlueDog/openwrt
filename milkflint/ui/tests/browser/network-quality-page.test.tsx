// Network Quality in a real browser, from the raw answers a router gives: a
// DNS server whose address the router couldn't look up reads as that, apart
// from one that was asked and didn't answer, and so does a route's.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { NetworkQualityPage } from '@/features/network-quality/page';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

const NOW = 1_790_000_000;

const router = vi.hoisted((): { status: Record<string, unknown> } => ({ status: {} }));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (object: string, method: string, _params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      if (object === 'milkflint.netquality' && method === 'status') return Promise.resolve(schema.parse(router.status));
      if (object === 'uci' && method === 'get')
        return Promise.resolve(
          schema.parse({
            values: { netquality: { '.name': 'netquality', '.type': 'netquality', '.anonymous': false, enabled: '1' } },
          }),
        );
      return Promise.reject(new real.UbusError(object, method, real.UbusStatus.methodNotFound));
    },
  };
});

type Times = Record<string, number | null>;

/** A minute of rounds, and where the servers are (null: not found). */
function answers(
  servers: Record<string, string | null>,
  sample: { dns: number | null; dns_asked?: false; dns_servers: Times; routes: Times },
): void {
  router.status = {
    enabled: true,
    now: NOW,
    interval: 5,
    targets: {
      gateway: '198.51.100.1',
      internet: '1.1.1.1',
      dns_server: Object.keys(servers)[0],
      dns_domain: 'example.com',
      dns_servers: Object.entries(servers).map(([host, addr]) => ({ key: host, host, addr })),
      routes: ['uk', 'us'].map((key) => ({ key, label: `Route ${key}`, host: `${key}.example`, addr: null })),
    },
    gateway_answers: true,
    samples: Array.from({ length: 12 }, (_, i) => ({ t: NOW - 60 + i * 5, gateway: 1, internet: 10, ...sample })),
  };
}

beforeEach(async () => {
  await page.viewport(1400, 1000);
});
afterEach(cleanup);

async function draw(): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  return renderWithProviders(
    <TooltipProvider>
      <NetworkQualityPage />
    </TooltipProvider>,
    { path: '/network-quality' },
  );
}

/** A DNS server's row: its name, where it is, its time. */
function row(at: string): string {
  const target = [...document.querySelectorAll('div')].find(
    (d) => d.children.length === 0 && d.textContent === `example.com @ ${at}`,
  );
  return target?.parentElement?.parentElement?.textContent ?? '';
}

test('a server whose address wasn’t found says so, not that it didn’t answer', async () => {
  answers(
    { 'dns.example': null, 'dns.google': '8.8.8.8', 'dns.quad9.net': '9.9.9.9' },
    { dns: null, dns_asked: false, dns_servers: { 'dns.google': 6, 'dns.quad9.net': null }, routes: { uk: 12 } },
  );
  const screen = await draw();
  await expect.element(screen.getByRole('heading', { name: 'Response times' })).toBeVisible();
  expect(row('dns.example')).toMatch(/address not found$/);
  expect(row('8.8.8.8')).toMatch(/6(\.0)? ms$/);
  expect(row('9.9.9.9')).toMatch(/no answer$/);
  await expect.element(screen.getByText(/couldn’t look up the server’s address, so it wasn’t asked/)).toBeVisible();
  await expect
    .element(screen.getByText('The score is out of 100, from internet latency, loss and jitter and the gateway.'))
    .toBeVisible();
  // the tables: nothing was lost where nothing was asked
  const lost = (name: string): string | undefined =>
    screen
      .getByRole('row')
      .elements()
      .find((r) => r.textContent.includes(name))?.lastElementChild?.textContent;
  expect(lost('DNS · dns.example')).toBe('—');
  expect(lost('DNS · Quad9')).toBe('100%');
  expect(lost('Route uk')).toBe('0%');
  expect(lost('Route us')).toBe('—');
});

test('with every address found there’s no note, and DNS is in the score', async () => {
  answers(
    { 'dns.example': '192.0.2.1', 'dns.google': '8.8.8.8' },
    { dns: 5, dns_servers: { 'dns.example': 5, 'dns.google': 6 }, routes: { uk: 12, us: null } },
  );
  const screen = await draw();
  await expect
    .element(screen.getByText('The score is out of 100, from internet latency, loss and jitter, DNS speed and the gateway.'))
    .toBeVisible();
  expect(row('192.0.2.1')).toMatch(/5(\.0)? ms$/);
  expect(document.body.textContent).not.toContain('not found');
});
