// Real page-to-page shortcuts with the household fixture. All calls go to
// the same fake router. A handoff never needs another connection listing.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { type ReactElement, StrictMode } from 'react';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { ClientsPage } from '@/features/clients/page';
import { LanPage } from '@/features/lan/page';
import { PrioritiesPage } from '@/features/priorities/page';
import { SqmPage } from '@/features/sqm/page';
import { WifiDriverPage } from '@/features/wifi-driver/page';
import { useRoute } from '@/lib/router';
import { refreshRouterMode } from '@/lib/router-mode';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

const router = vi.hoisted(() => ({ calls: [] as string[], ap: false }));
vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    exec: (object: string, method: string) => {
      router.calls.push(object + '.' + method);
      return Promise.resolve();
    },
    call: async (
      object: string,
      method: string,
      args: Record<string, unknown>,
      schema?: { parse: (raw: unknown) => unknown },
    ) => {
      // Count the request when it starts. Returning to the LAN tab can
      // show cached rows before the refresh's fixture finishes loading.
      const name = object + '.' + method;
      router.calls.push(name);
      const { answer } = await import('./router');
      const extra: Record<string, unknown> = {
        'milkflint.mode.status': { mode: router.ap ? 'ap' : 'router' },
        'network.device.status': { eth1: {} },
        'milkflint.pipeline': {
          cpu: [],
          rings: [],
          tx: { irq: null, thread: null },
          eth_threads: [],
          wifi: { irqs: [], threads: [] },
          rps: [],
          rss: null,
        },
        'milkflint.sqm_status': { qdiscs_ok: true, qdiscs: [] },
      };
      const raw = extra[name] ?? answer('busy', object, method, args);
      if (raw === undefined) throw new real.UbusError(object, method, real.UbusStatus.methodNotFound);
      return schema ? schema.parse(raw) : raw;
    },
  };
});

function Pages(): ReactElement {
  const route = useRoute();
  if (route === 'lan') return <LanPage />;
  if (route === 'clients') return <ClientsPage />;
  if (route === 'wifi-driver') return <WifiDriverPage />;
  if (route === 'sqm') return <SqmPage />;
  return <PrioritiesPage />;
}
const draw = (path: string) =>
  renderWithProviders(
    <StrictMode>
      <TooltipProvider>
        <Pages />
      </TooltipProvider>
    </StrictMode>,
    { path },
  );
const reads = () => router.calls.filter((c) => c === 'milkflint.connections.list').length;

beforeEach(async () => {
  router.ap = false;
  router.calls = [];
  await refreshRouterMode();
});

afterEach(async () => {
  await cleanup();
  await page.viewport(1400, 1000);
  expect(router.calls.filter((c) => c.startsWith('uci.') && c !== 'uci.get')).toEqual([]);
});

for (const width of [375, 1400])
  test('a LAN row opens its exact rule review with no further read at ' + String(width) + ' px', async () => {
    await page.viewport(width, 900);
    const screen = await draw('/lan/connections');
    const go = screen.getByRole('button', { name: /Create priority rule for studio-mac, TCP to 142\.250\.180\.14:443/ });
    await expect.element(go).toBeVisible();
    expect(screen.getByRole('button', { name: /Create priority rule.*(203\.0\.113\.9|9\.9\.9\.9)/ }).elements()).toHaveLength(0);
    const before = reads();
    await go.click();
    const dialog = screen.getByRole('dialog', { name: 'Create rule' });
    await expect.element(dialog).toBeVisible();
    await expect.element(dialog.getByRole('heading', { name: 'studio-mac · TCP to 142.250.180.14 on port 443' })).toBeVisible();
    expect(window.location.hash).toBe('#/priorities');
    expect(JSON.stringify(history.state)).not.toMatch(/142\.250|studio-mac|192\.168|:01:20/);
    expect(reads()).toBe(before);
    await dialog.getByRole('radio', { name: /Video/ }).click();
    await dialog.getByRole('button', { name: 'Turn on custom rules and add' }).click();
    await expect.element(screen.getByRole('region', { name: 'Unsaved changes' })).toBeVisible();
    await expect.element(screen.getByLabelText('Destination subnet').first()).toHaveValue('142.250.180.14/32');
    expect(reads()).toBe(before);
  });

test('returning through history does not reopen a private connection review', async () => {
  const screen = await draw('/lan/connections');
  const shortcut = screen.getByRole('button', { name: /Create priority rule.*142\.250/ });
  await shortcut.click();
  const dialog = screen.getByRole('dialog', { name: 'Create rule' });
  await dialog.getByRole('button', { name: 'Close' }).click();
  window.history.back();
  await expect.element(shortcut).toBeVisible();
  const before = reads();
  window.history.forward();
  await expect.element(screen.getByRole('button', { name: 'Find traffic' })).toBeVisible();
  await expect.element(dialog).not.toBeInTheDocument();
  expect(reads()).toBe(before);
  expect(JSON.stringify(history.state)).not.toMatch(/142\.250|studio-mac|192\.168|:01:20/);
});

test('edits in the hidden LAN form survive cancelling a shortcut', async () => {
  const screen = await draw('/lan');
  const ip = screen.getByLabelText('Router address', { exact: true });
  await ip.fill('192.168.1.3');
  await screen.getByRole('tab', { name: 'Connections' }).click();
  await screen.getByRole('button', { name: /Create priority rule.*142\.250/ }).click();
  await screen.getByRole('button', { name: 'Cancel' }).click();
  await screen.getByRole('tab', { name: 'Settings' }).click();
  await expect.element(ip).toHaveValue('192.168.1.3');
});

test('device shortcut preserves the device and waits for an explicit connection read', async () => {
  const screen = await draw('/clients');
  await screen.getByRole('button', { name: 'Edit studio-mac' }).click();
  const shortcut = screen.getByRole('button', { name: 'Prioritise traffic' });
  const name = screen.getByRole('textbox', { name: 'Name', exact: true });
  await name.fill('renamed');
  await shortcut.click();
  await screen.getByRole('button', { name: 'Cancel' }).click();
  await expect.element(name).toHaveValue('renamed');
  await shortcut.click();
  await screen.getByRole('button', { name: 'Discard and continue' }).click();
  const dialog = screen.getByRole('dialog', { name: 'Find traffic' });
  await expect.element(dialog.getByText('studio-mac', { exact: true })).toBeVisible();
  expect(reads()).toBe(0);
  expect(JSON.stringify(history.state)).not.toMatch(/studio-mac|192\.168|:01:20/);
  await dialog.getByRole('button', { name: 'Read connections' }).click();
  await vi.waitFor(() => {
    expect(reads()).toBe(1);
  });
});

test('a device’s links start where their heading does, one as tall as the other', async () => {
  const screen = await draw('/clients');
  await screen.getByRole('button', { name: 'Edit studio-mac' }).click();
  const more = screen.getByRole('region', { name: 'More for this device' });
  await expect.element(more).toBeVisible();
  const words = (el: Element | undefined): DOMRect => {
    const range = document.createRange();
    if (el !== undefined) range.selectNodeContents(el);
    return range.getBoundingClientRect();
  };
  const links = [...more.element().querySelectorAll('button, a')];
  expect(links.map((el) => el.textContent)).toEqual(['Prioritise traffic', expect.stringMatching(/./)]);
  const heading = words(more.element().querySelector('h3') ?? undefined);
  for (const link of links) expect(words(link).left).toBeCloseTo(heading.left, 0);
  expect(links[0]?.getBoundingClientRect().height).toBeCloseTo(links[1]?.getBoundingClientRect().height ?? 0, 0);
});

test('Wi-Fi driver opens the comparison at the selected AP and links back to the corresponding field', async () => {
  const screen = await draw('/wifi-driver');
  await screen.getByRole('button', { name: 'Compare traffic priorities' }).last().click();
  const delivery = screen.getByRole('combobox', { name: 'Delivery to device' });
  await expect.element(delivery).toHaveTextContent('Brightwater_5ghz · 5 GHz · default_radio1');
  await screen.getByRole('button', { name: 'View networks' }).click();
  await screen.getByRole('button', { name: 'Wi-Fi driver' }).last().click();
  await vi.waitFor(() => {
    expect(document.activeElement?.id).toBe('radio1-qosMap');
  });
  expect(reads()).toBe(0);
});

test('an unsaved priorities draft guards the Wi-Fi driver link and keeps the target after confirmation', async () => {
  const screen = await draw('/priorities');
  await screen.getByRole('switch', { name: 'Automatic traffic priorities' }).click();
  await screen.getByRole('button', { name: 'View networks' }).click();
  const go = screen.getByRole('button', { name: 'Wi-Fi driver' }).last();
  await go.click();
  await screen.getByRole('button', { name: 'Cancel' }).click();
  await expect.element(go).toBeVisible();
  expect(window.location.hash).toBe('#/priorities');
  await go.click();
  await screen.getByRole('button', { name: 'Discard and continue' }).click();
  await vi.waitFor(() => {
    expect(document.activeElement?.id).toBe('radio1-qosMap');
  });
  expect(reads()).toBe(0);
});

test('Wi-Fi priority settings stay available without the priorities shortcut in access point mode', async () => {
  router.ap = true;
  await refreshRouterMode();
  const screen = await draw('/wifi-driver');
  await expect.element(screen.getByRole('heading', { name: 'Group traffic and priorities' })).toBeVisible();
  expect(screen.getByRole('button', { name: 'Compare traffic priorities' }).elements()).toHaveLength(0);
  expect(reads()).toBe(0);
});

test('old links to the tab in Smart Queue open the page, with nothing to go back through', async () => {
  const before = history.length;
  const screen = await draw('/sqm/priorities');
  await expect.element(screen.getByRole('heading', { name: 'Traffic priorities (DSCP)' })).toBeVisible();
  expect(window.location.hash).toBe('#/priorities');
  // the address set by the test is one entry; the redirect adds none
  expect(history.length).toBeLessThanOrEqual(before + 1);
});

test('the two pages lead to each other, and to the part that’s meant', async () => {
  const screen = await draw('/priorities');
  await screen.getByRole('button', { name: 'Queue settings' }).click();
  await vi.waitFor(() => {
    expect(document.activeElement?.id).toBe('mode');
  });
  await screen.getByRole('link', { name: 'Traffic priorities', exact: true }).last().click();
  await expect.element(screen.getByRole('heading', { name: 'Traffic priorities (DSCP)' })).toBeVisible();
  expect(window.location.hash).toBe('#/priorities');
});
