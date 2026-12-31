import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { DnsPage } from '@/features/dns/page';
import * as uci from '@/lib/api/uci';
import { call } from '@/lib/ubus';
import { applied, section } from '../uci-fixture';
import { renderWithProviders } from './render';

vi.mock('@/lib/api/uci', { spy: true });
vi.mock('@/lib/ubus', { spy: true });

afterEach(async () => {
  await cleanup();
  vi.restoreAllMocks();
});

test('a dotted local domain can be saved and appears in the refreshed DNS summary', async () => {
  let configs: Record<string, uci.Section[]> = {
    dhcp: [section('dnsmasq', 'cfg01', { domain: 'lan', local: '/lan/' })],
  };
  vi.mocked(call).mockRejectedValue(new Error('Status unavailable'));
  vi.mocked(uci.getConfig).mockImplementation((config) => Promise.resolve(configs[config] ?? []));
  vi.mocked(uci.applyChanges).mockImplementation((changes) => {
    configs = applied(configs, changes);
    return Promise.resolve({ nothingChanged: false });
  });
  const screen = await renderWithProviders(
    <TooltipProvider>
      <DnsPage />
    </TooltipProvider>,
  );
  await screen.getByRole('button', { name: 'More settings' }).click();
  const domain = screen.getByRole('textbox', { name: 'Local domain' });
  const save = screen.getByRole('button', { name: 'Save & apply' });
  await domain.fill('home..arpa');
  await expect.element(save).toBeDisabled();
  await domain.fill('home.arpa');
  await expect.element(save).toBeEnabled();
  await save.click();
  const summary = screen.getByRole('region', { name: 'DNS now' });
  await expect.element(summary.getByText(/name\.home\.arpa/)).toBeVisible();
  await expect.element(domain).toHaveValue('home.arpa');
});

/** The page on a router with these dnsmasq options, and what its rebind_domain is after each save. */
async function pageWith(options: Record<string, string | string[]>) {
  let configs: Record<string, uci.Section[]> = {
    dhcp: [section('dnsmasq', 'cfg01', { domain: 'lan', local: '/lan/', ...options })],
  };
  vi.mocked(call).mockRejectedValue(new Error('Status unavailable'));
  vi.mocked(uci.getConfig).mockImplementation((config) => Promise.resolve(configs[config] ?? []));
  vi.mocked(uci.applyChanges).mockImplementation((changes) => {
    configs = applied(configs, changes);
    return Promise.resolve({ nothingChanged: false });
  });
  const screen = await renderWithProviders(
    <TooltipProvider>
      <DnsPage />
    </TooltipProvider>,
  );
  return { screen, saved: () => configs['dhcp']?.[0]?.['rebind_domain'] };
}

test('rebinding exceptions are checked, saved beside Tailscale’s own, and gone with the protection', async () => {
  const { screen, saved } = await pageWith({
    server: ['/tail1234.ts.net/100.100.100.100'],
    rebind_domain: ['/tail1234.ts.net/', '/home/'],
  });
  await screen.getByRole('button', { name: 'More settings 1 rebinding exception' }).click();
  const exceptions = screen.getByRole('textbox', { name: 'Rebinding exceptions' });
  const save = screen.getByRole('button', { name: 'Save & apply' });
  await expect.element(exceptions).toHaveValue('');
  await expect.element(screen.getByText('Also excepted, but not set here: /home/')).toBeVisible();
  await exceptions.fill('plex.direct, 192.168.1.5');
  await expect.element(screen.getByText(/^Not a domain: 192\.168\.1\.5\./)).toBeVisible();
  await expect.element(save).toBeDisabled();
  await exceptions.fill('plex.direct nas.example.com');
  await save.click();
  await expect.element(exceptions).toHaveValue('plex.direct, nas.example.com');
  expect(saved()).toEqual(['/tail1234.ts.net/', '/home/', '/plex.direct/', '/nas.example.com/']);
  await screen.getByRole('switch', { name: 'Rebinding protection' }).click();
  await expect.element(exceptions).not.toBeInTheDocument();
});

test('exceptions the field can’t hold are counted and shown, and a wrong one saves nothing', async () => {
  const byHand = ['/', '//a.example/', '/b.example/home/', '/plex.direct/'];
  const { screen, saved } = await pageWith({ rebind_domain: byHand });
  await screen.getByRole('button', { name: 'More settings 4 rebinding exceptions' }).click();
  const exceptions = screen.getByRole('textbox', { name: 'Rebinding exceptions' });
  const save = screen.getByRole('button', { name: 'Save & apply' });
  await expect.element(exceptions).toHaveValue('plex.direct');
  await expect
    .element(screen.getByText('Also excepted, but not set here: /, //a.example/, /b.example/home/', { exact: true }))
    .toBeVisible();
  await expect
    .element(screen.getByText('Also covers names without a dot, such as “nas”: /, //a.example/', { exact: true }))
    .toBeVisible();
  // once these cleared what was there without a word
  for (const typed of ['/', 'https://', '*.', 'plex.direct, /', 'a.example/b.example']) {
    await exceptions.fill(typed);
    await expect.element(screen.getByText(/^Not a domain: /)).toBeVisible();
    await expect.element(exceptions).toHaveAttribute('aria-invalid', 'true');
    await expect.element(save).toBeDisabled();
  }
  expect(vi.mocked(uci.applyChanges)).not.toHaveBeenCalled();
  // emptied on purpose, it clears its own and no other
  await exceptions.fill('');
  await save.click();
  await expect.element(screen.getByRole('button', { name: 'More settings 3 rebinding exceptions' })).toBeVisible();
  expect(saved()).toEqual(['/', '//a.example/', '/b.example/home/']);
});

test('exceptions saved as an option, which the router ignores, are said not to be in use, and no other save starts them', async () => {
  const { screen, saved } = await pageWith({ rebind_domain: '/old.example/ /other.example/' });
  // not counted: they aren't in force
  await screen.getByRole('button', { name: 'More settings', exact: true }).click();
  const exceptions = screen.getByRole('textbox', { name: 'Rebinding exceptions' });
  const save = screen.getByRole('button', { name: 'Save & apply' });
  const unused = screen.getByText(/so not in use: \/old\.example\/ \/other\.example\/\./);
  await expect.element(exceptions).toHaveValue('');
  await expect.element(unused).toBeVisible();
  // another setting's save, twice
  for (const domain of ['home.arpa', 'lan']) {
    await screen.getByRole('textbox', { name: 'Local domain' }).fill(domain);
    await save.click();
    await expect
      .element(screen.getByRole('region', { name: 'DNS now' }).getByText(`such as name.${domain}.`, { exact: false }))
      .toBeVisible();
    expect(saved()).toBe('/old.example/ /other.example/');
    await screen.getByRole('button', { name: 'Dismiss' }).click();
  }
  // typed, they're a list, with nothing in it that wasn't typed
  await exceptions.fill('old.example');
  await save.click();
  await expect.element(unused).not.toBeInTheDocument();
  await expect.element(exceptions).toHaveValue('old.example');
  expect(saved()).toEqual(['/old.example/']);
});

test.each([
  ['one', ['/a.example/'], 'a.example'],
  ['several', ['/a.example/', '/b.example/c.example/'], 'a.example, b.example, c.example'],
])('a list of %s is in the field, left as written by another save, and gone once cleared', async (_, list, text) => {
  const { screen, saved } = await pageWith({ rebind_domain: list });
  await screen.getByRole('button', { name: /^More settings/ }).click();
  const exceptions = screen.getByRole('textbox', { name: 'Rebinding exceptions' });
  const save = screen.getByRole('button', { name: 'Save & apply' });
  await expect.element(exceptions).toHaveValue(text);
  await screen.getByRole('textbox', { name: 'Local domain' }).fill('home.arpa');
  await save.click();
  await expect.element(screen.getByRole('region', { name: 'DNS now' }).getByText(/name\.home\.arpa/)).toBeVisible();
  expect(saved()).toEqual(list);
  await screen.getByRole('button', { name: 'Dismiss' }).click();
  await exceptions.fill('');
  await save.click();
  await expect.poll(saved).toBeUndefined();
});
