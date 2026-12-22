// Filtered Milk (the DNS filter) by its name: its page says at the top what
// it is (it works at the DNS level, from lists) and that it's experimental
// (an Alpha tag), with a drop of milk beside the title, decoration that
// stays still under reduced motion; and the menu has a Blocking
// group of its own with Filtered Milk, AdGuard Home and banIP, gone in
// access point mode with the pages only a router needs.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { Sidebar } from '@/components/layout/sidebar';
import { MilkDrop } from '@/components/milk-drop';
import { TooltipProvider } from '@/components/ui/tooltip';
import { menuFor } from '@/features';
import type * as Api from '@/features/dnsfilter/api';
import { DnsFilterPage } from '@/features/dnsfilter/page';
import { pickableThemes } from '@/lib/theme';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

vi.mock('@/features/dnsfilter/api', async (importOriginal) => {
  const real = await importOriginal<typeof Api>();
  return {
    ...real,
    loadSettings: (): Promise<Api.DnsFilterData> => Promise.resolve({ sections: [], catalog: { lists: [], own: [] } }),
    getStatus: (): Promise<Api.DnsFilterStatus> =>
      Promise.resolve({
        installed: true,
        enabled: false,
        mode: 'block',
        fallback: 'open',
        state: null,
        front: null,
        update: null,
        adguardhome: false,
        access_point: false,
        memory: { lists: 0, unknown: 0, needed_kb: 4096, available_kb: 500_000, reserve_kb: 50_000, ok: true },
      }),
  };
});

// the menu's other calls (the router's mode, its board) fail: it draws a router's menu
vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (object: string, method: string): Promise<never> =>
      Promise.reject(new real.UbusError(object, method, real.UbusStatus.methodNotFound)),
  };
});

afterEach(async () => {
  await cleanup();
  window.location.hash = '';
});

test('the page by its name, saying at the top what it does and how', async () => {
  const screen = await renderWithProviders(<DnsFilterPage />, { path: '/dnsfilter' });
  await expect.element(screen.getByRole('heading', { level: 1, name: 'Filtered Milk' })).toBeVisible();
  await expect.element(screen.getByText(/^Every device asks the router for a site’s address before it connects\./)).toBeVisible();
  await expect.element(screen.getByText(/the lists you turn on/)).toBeVisible();
});

/** The style rules that animate the drop, each with the media conditions it sits under (layers looked into). */
function dropAnimations(): { conditions: string[] }[] {
  const found: { conditions: string[] }[] = [];
  const walk = (rules: CSSRuleList, conditions: string[]): void => {
    for (const rule of rules) {
      if (rule instanceof CSSStyleRule && rule.selectorText.includes('.milk-drop') && rule.style.animationName !== '')
        found.push({ conditions });
      if (rule instanceof CSSMediaRule) walk(rule.cssRules, [...conditions, rule.conditionText]);
      else if (rule instanceof CSSGroupingRule) walk(rule.cssRules, conditions);
    }
  };
  for (const sheet of document.styleSheets) walk(sheet.cssRules, []);
  return found;
}

test('beside the title: an Alpha tag, a line saying it’s experimental (in every theme), and a drop of milk that is only decoration', async () => {
  const screen = await renderWithProviders(<DnsFilterPage />, { path: '/dnsfilter' });
  const heading = screen.getByRole('heading', { level: 1, name: 'Filtered Milk' });
  await expect.element(heading).toBeVisible();
  await expect.element(screen.getByText('Alpha', { exact: true })).toBeVisible();
  // the status, not the description: said without opening a "?"
  await expect.element(screen.getByText(/^Alpha: Filtered Milk is experimental, new and still changing\./)).toBeVisible();
  const drop = heading.element().querySelector('[data-slot="milk-drop"]');
  if (!(drop instanceof HTMLElement)) throw new Error('no drop beside the title');
  expect(drop.getAttribute('aria-hidden')).toBe('true');
  expect(drop.textContent).toBe('');
  // the title's size, within its line: the heading stays one line tall
  const h = heading.element().getBoundingClientRect();
  const d = drop.getBoundingClientRect();
  const style = getComputedStyle(heading.element());
  expect(d.height).toBeLessThan(Number.parseFloat(style.fontSize));
  expect(h.height).toBeLessThanOrEqual(Number.parseFloat(style.lineHeight) + 1);
  // slow and calm: a cycle of several seconds, there and back, never turning round
  const motion = getComputedStyle(drop);
  expect(motion.animationName).toBe('milk-drop');
  expect(Number.parseFloat(motion.animationDuration)).toBeGreaterThanOrEqual(6);
  expect(motion.animationDirection).toBe('alternate');
  // still under reduced motion: it moves only where motion is welcome
  const animations = dropAnimations();
  expect(animations.length).toBeGreaterThan(0);
  for (const a of animations) expect(a.conditions).toContain('(prefers-reduced-motion: no-preference)');
});

test('the drop has an edge from the theme’s ink in every theme, light and dark, so white shows on white', async () => {
  const root = document.documentElement;
  const before = { theme: root.getAttribute('data-theme'), dark: root.getAttribute('data-darkmode') };
  const screen = await renderWithProviders(<MilkDrop />);
  const drop = screen.container.querySelector('[data-slot="milk-drop"]');
  if (!(drop instanceof HTMLElement)) throw new Error('no drop');
  try {
    for (const theme of pickableThemes())
      for (const dark of ['false', 'true']) {
        root.setAttribute('data-theme', theme.id);
        root.setAttribute('data-darkmode', dark);
        const [edge = ''] = getComputedStyle(drop).boxShadow.split(/,(?![^(]*\))/);
        expect(edge, `${theme.id}${dark === 'true' ? ' dark' : ''}`).toMatch(/ 0px 0px 0px 1px$/);
        expect(edge, `${theme.id}${dark === 'true' ? ' dark' : ''}`).not.toMatch(/^(transparent|rgba\(0, 0, 0, 0\))/);
      }
  } finally {
    if (before.theme !== null) root.setAttribute('data-theme', before.theme);
    if (before.dark !== null) root.setAttribute('data-darkmode', before.dark);
  }
});

test('the menu: a Blocking group after Security with Filtered Milk, AdGuard Home and banIP, none in access point mode', async () => {
  const screen = await renderWithProviders(
    <TooltipProvider>
      <Sidebar active="dashboard" board={undefined} snow={false} />
    </TooltipProvider>,
  );
  const nav = screen.getByRole('navigation', { name: 'Main' });
  const groups = [...nav.element().querySelectorAll('button[aria-expanded]')].map((b) => b.textContent);
  expect(groups.indexOf('Blocking')).toBe(groups.indexOf('Security') + 1);
  await nav.getByRole('button', { name: 'Blocking', exact: true }).click();
  const panel = document.getElementById(
    nav.getByRole('button', { name: 'Blocking', exact: true }).element().getAttribute('aria-controls') ?? '',
  );
  await expect
    .poll(() => [...(panel?.querySelectorAll('a') ?? [])].map((a) => a.textContent))
    .toEqual(['Filtered Milk', 'AdGuard Home', 'banIP']);
  // the Security group keeps the rest
  await nav.getByRole('button', { name: 'Security', exact: true }).click();
  await expect.element(nav.getByRole('link', { name: 'Firewall' })).toBeVisible();
  // access point mode: all three are a router's, so the group goes
  expect(menuFor('ap').some((e) => e.kind === 'group' && e.group.id === 'blocking')).toBe(false);
  expect(menuFor('router').some((e) => e.kind === 'group' && e.group.id === 'blocking')).toBe(true);
});
