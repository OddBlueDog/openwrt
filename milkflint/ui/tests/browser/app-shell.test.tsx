// What hangs out of the menu is over the page, whatever the page has there.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { AppShell } from '@/components/layout/app-shell';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

vi.mock('@/lib/ubus', async (importOriginal) => ({
  ...(await importOriginal<typeof Ubus>()),
  call: (object: string, method: string) =>
    object === 'system' && method === 'board'
      ? Promise.resolve({ hostname: 'hallway', release: { distribution: 'MilkFlint' } })
      : Promise.reject(new Error('No such method')),
}));

afterEach(async () => {
  await cleanup();
});

test('the language menu is over the page, where it opens past the side menu', async () => {
  await page.viewport(1400, 900);
  // a page's own parts are often positioned, as a card's or a map's are, and some have a layer
  const screen = await renderWithProviders(
    <AppShell route="dashboard" title="Home">
      <div data-testid="part" className="relative z-20 -ml-10 h-[200vh] bg-card" />
    </AppShell>,
  );
  await screen.getByRole('button', { name: /^Language: / }).click();
  const item = screen.getByRole('button', { name: 'Automatic' });
  await expect.element(item).toBeVisible();
  const menu = item.element().closest('ul')?.parentElement;
  const part = screen.getByTestId('part').element().getBoundingClientRect();
  const box = menu?.getBoundingClientRect();
  if (!menu || !box) throw new Error('no menu');
  expect(box.right, 'the menu reaches over the page').toBeGreaterThan(part.left + 4);
  for (const y of [box.top + 6, (box.top + box.bottom) / 2, box.bottom - 6])
    expect(menu.contains(document.elementFromPoint(box.right - 4, y))).toBe(true);
});
