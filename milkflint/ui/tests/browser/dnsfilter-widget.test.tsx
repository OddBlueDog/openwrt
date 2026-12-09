// Home's Filtered Milk lookups widget, on the pretend router (router.ts):
// two rows tall, the chart of the day with its totals and the busiest names
// and devices, the first ten of each at most; one row tall (2×1), the chart
// and the day's figures only, the busiest not read at all. Off, on an access
// point, or with a part's switch off on the page: says so, and reads nothing
// it doesn't show. Never the last lookups.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import type * as Ubus from '@/lib/ubus';
import { TooltipProvider } from '@/components/ui/tooltip';
import { HomeGrid } from '@/features/dashboard/home-grid';
import type { Size } from '@/features/dashboard/layout';
import { DnsFilterInsightsCard } from '@/features/dashboard/security-cards';
import type { HomeData } from '@/features/dashboard/widgets';
import { dashboard, live, type Scenario } from './fixtures';
import { dnsfilterSwitches } from './router';
import { renderWithProviders } from './render';

const router = vi.hoisted(() => ({ scenario: 'busy', calls: [] as string[] }));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: async (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      const { answer } = await import('./router');
      if (object === 'milkflint.dnsfilter') router.calls.push(method === 'top' ? `top ${String(params['list'])}` : method);
      const raw = answer(router.scenario as Scenario, object, method, params);
      if (raw === undefined) throw new real.UbusError(object, method, real.UbusStatus.methodNotFound);
      return schema.parse(raw);
    },
  };
});

beforeEach(() => {
  router.scenario = 'busy';
  router.calls = [];
  dnsfilterSwitches.stats = true;
  dnsfilterSwitches.names = true;
});

afterEach(async () => {
  await cleanup();
});

/** The widget alone on Home at `size`, four columns wide, on the scenario's router. */
async function draw(size: Size, scenario: Scenario = 'busy'): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  router.scenario = scenario;
  const data: HomeData = { d: dashboard(scenario), live: live(scenario), ap: scenario === 'ap' };
  return renderWithProviders(
    <TooltipProvider>
      <div style={{ width: '56rem' }}>
        <HomeGrid layout={[{ key: 'lookups', id: 'dnsfilter-insights', size }]} data={data} />
      </div>
    </TooltipProvider>,
  );
}

const CHART = { name: 'Lookups and blocked lookups every five minutes over the last day' };

/** The rows of a list that show (the rest hidden as they don't fit). */
const shownRows = (list: Element): number =>
  [...list.querySelectorAll('li')].filter((li) => li.closest('[hidden]') === null).length;

test('two rows tall: the day’s chart and totals, the busiest names and devices, ten of each at most', async () => {
  const screen = await draw({ w: 4, h: 2 });
  await expect.element(screen.getByRole('heading', { name: 'Filtered Milk lookups' })).toBeVisible();
  await expect.element(screen.getByText('Last day', { exact: true })).toBeVisible();
  await expect.element(screen.getByText('Filtering', { exact: true })).toBeVisible();
  await expect.element(screen.getByRole('img', CHART)).toBeInTheDocument();
  // the key: the day's lookups, and the blocked with their share
  await expect.element(screen.getByText(/^\d{1,3}(,\d{3})+ · \d+\.\d %$/)).toBeVisible();
  const blocked = screen.getByRole('region', { name: 'Most blocked' });
  await expect.element(blocked.getByText('ads.example', { exact: true })).toBeVisible();
  const asked = screen.getByRole('region', { name: 'Most asked' });
  await expect.element(asked.getByText('example.com', { exact: true })).toBeVisible();
  // devices by the router's name, the address under it; one it has no name for says so
  const devices = screen.getByRole('region', { name: 'Busiest devices' });
  await expect.element(devices.getByText('studio-mac', { exact: true })).toBeVisible();
  await expect.element(devices.getByText('192.168.1.20', { exact: true })).toBeVisible();
  await expect.element(devices.getByText('Unnamed device').first()).toBeVisible();
  await expect.element(devices.getByText('2001:db8:1:1::20', { exact: true })).toBeInTheDocument();
  // twelve from the router: ten drawn, and of those only what fits shows
  for (const list of [blocked, asked, devices]) {
    expect(list.element().querySelectorAll('li').length).toBe(10);
    expect(shownRows(list.element())).toBeGreaterThan(0);
  }
  // the three lists and the hours, and nothing else: not the last lookups
  expect(router.calls.toSorted()).toEqual(['catalog', 'hours', 'status', 'top allowed', 'top blocked', 'top devices']);
});

test('2×1: the chart and the day’s figures only, the busiest not read', async () => {
  const screen = await draw({ w: 2, h: 1 });
  await expect.element(screen.getByRole('img', CHART)).toBeInTheDocument();
  await expect.element(screen.getByText('Last day', { exact: true })).toBeVisible();
  await expect.element(screen.getByText('Lookups', { exact: true })).toBeVisible();
  await expect.element(screen.getByText('Blocked', { exact: true })).toBeVisible();
  await expect.element(screen.getByRole('region', { name: 'Most blocked' })).not.toBeInTheDocument();
  // the chart has the height: the key beside it, not above
  const chart = screen.getByRole('img', CHART).element().getBoundingClientRect();
  const key = screen.getByText('Lookups', { exact: true }).element().getBoundingClientRect();
  expect(key.right).toBeLessThanOrEqual(chart.left);
  expect(router.calls.filter((c) => c.startsWith('top') || c === 'recent')).toEqual([]);
});

test('off: what it does and a way to turn it on, and no figures read', async () => {
  const screen = await draw({ w: 4, h: 2 }, 'quiet');
  await expect.element(screen.getByRole('link', { name: 'Turn on Filtered Milk' })).toBeVisible();
  await expect.element(screen.getByText('Off', { exact: true })).toBeVisible();
  expect(router.calls).toEqual(['status']);
});

test('an access point: the main router answers the lookups, and nothing to turn on', async () => {
  // Home leaves it out there (widgets.tsx's hidden); the catalogue and an edit still draw it
  router.scenario = 'ap';
  const screen = await renderWithProviders(<DnsFilterInsightsCard size={{ w: 2, h: 1 }} />);
  await expect.element(screen.getByText('In access point mode the main router answers your devices’ lookups.')).toBeVisible();
  await expect.element(screen.getByRole('link', { name: 'Turn on Filtered Milk' })).not.toBeInTheDocument();
  expect(router.calls).toEqual(['status']);
});

test('counting off on the page: says where it’s turned on, and the hours aren’t read', async () => {
  dnsfilterSwitches.stats = false;
  const screen = await draw({ w: 2, h: 1 });
  await expect.element(screen.getByText(/^Count lookups is off\. Turn it on under Updates and what it does/)).toBeVisible();
  await expect.element(screen.getByRole('img', CHART)).not.toBeInTheDocument();
  expect(router.calls.filter((c) => c === 'hours' || c.startsWith('top'))).toEqual([]);
});

test('the busiest not kept: the chart, and a line in the lists’ place; they aren’t read', async () => {
  dnsfilterSwitches.names = false;
  const screen = await draw({ w: 4, h: 2 });
  await expect.element(screen.getByRole('img', CHART)).toBeInTheDocument();
  await expect.element(screen.getByText(/^Keep the busiest names and devices is off\./)).toBeVisible();
  await expect.element(screen.getByRole('region', { name: 'Most blocked' })).not.toBeInTheDocument();
  expect(router.calls.filter((c) => c.startsWith('top'))).toEqual([]);
});
