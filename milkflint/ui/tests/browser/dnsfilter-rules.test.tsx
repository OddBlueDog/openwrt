// Your own rules on the DNS filter page, after "Let it through" in Check a
// name: the router adds the name's allow line to the rules it has, and the
// box follows it while nothing was typed in it (Save stays off, the rules in
// use are the new count). With edits not saved yet, they stay, and the allow
// line is added to them, so saving them keeps it.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { Suspense } from 'react';
import { afterEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import type * as Api from '@/features/dnsfilter/api';
import { Rules } from '@/features/dnsfilter/rules';
import { renderWithProviders } from './render';

const router: { text: string; saved: string[] } = vi.hoisted(() => ({ text: '', saved: [] }));

vi.mock('@/features/dnsfilter/api', async (importOriginal) => {
  const real = await importOriginal<typeof Api>();
  // a rule a line, notes and empty lines left out
  const check = (text: string): Api.RulesCheck => {
    const lines = text.split('\n').filter((l) => l.trim() !== '');
    return { rules: lines.filter((l) => !l.startsWith('!')).length, lines: lines.length, problems: [] };
  };
  const allowed = (name: string): boolean => router.text.split('\n').includes(`@@||${name}^`);
  return {
    ...real,
    getRules: () => Promise.resolve({ text: router.text, check: check(router.text) }),
    setRules: (text: string) => {
      router.text = text;
      router.saved.push(text);
      return Promise.resolve(check(text));
    },
    // as the router does: its line added at the end, unless there
    allowName: (name: string) => {
      if (!allowed(name)) router.text = `${router.text}${router.text.endsWith('\n') ? '' : '\n'}@@||${name}^\n`;
      return Promise.resolve();
    },
    loadSettings: () =>
      Promise.resolve({
        sections: [
          {
            '.type': 'person',
            '.name': 'devctl_kid1',
            name: 'Kids',
            safesearch: '1',
          },
        ],
        catalog: { lists: [], own: [] },
      }),
    loadHousehold: () => Promise.resolve({ networks: [], devices: [{ mac: '02:00:00:00:00:09', name: 'printer' }] }),
    checkName: (name: string, type: string, who?: string): Promise<Api.Checked> =>
      Promise.resolve(
        who === 'devctl_kid1'
          ? {
              name,
              verdict: 'rewritten',
              cause: 'none',
              lists: [],
              labels: 0,
              action: 'forward',
              instead: 'forcesafesearch.google.com',
            }
          : allowed(name) || (name === 'typed.example' && type === 'AAAA')
            ? { name, verdict: 'allowed', cause: 'ownrule', lists: [], labels: 2, action: 'forward' }
            : { name, verdict: 'blocked', cause: 'list', lists: ['Ads list'], labels: 2, action: 'null' },
      ),
  };
});

afterEach(async () => {
  await cleanup();
});

async function letThrough(screen: Awaited<ReturnType<typeof renderWithProviders>>, name: string): Promise<void> {
  await screen.getByRole('textbox', { name: 'Check a name' }).fill(name);
  await screen.getByRole('button', { name: 'Check', exact: true }).click();
  await screen.getByRole('button', { name: 'Let it through' }).click();
  await expect.element(screen.getByText('Let through by your own rules.')).toBeVisible();
}

test('nothing typed in the box: it follows the rules the router has after Let it through', async () => {
  router.text = '||ads.example^\n';
  router.saved = [];
  const screen = await renderWithProviders(
    <Suspense>
      <Rules />
    </Suspense>,
  );
  const box = screen.getByRole('textbox', { name: 'Your own rules' });
  await expect.element(box).toHaveValue('||ads.example^\n');
  await expect.element(screen.getByText('1 rule in use.')).toBeVisible();
  await letThrough(screen, 'shop.example');
  await expect.element(box).toHaveValue('||ads.example^\n@@||shop.example^\n');
  await expect.element(screen.getByText('2 rules in use.')).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Save your rules' })).toBeDisabled();
  expect(router.saved).toEqual([]);
});

test('edits not saved yet: kept, with the allow line added, and saved together', async () => {
  router.text = '||ads.example^\n';
  router.saved = [];
  const screen = await renderWithProviders(
    <Suspense>
      <Rules />
    </Suspense>,
  );
  const box = screen.getByRole('textbox', { name: 'Your own rules' });
  await box.fill('||ads.example^\n||more.example^');
  await letThrough(screen, 'shop.example');
  await expect.element(box).toHaveValue('||ads.example^\n||more.example^\n@@||shop.example^\n');
  const save = screen.getByRole('button', { name: 'Save your rules' });
  await expect.element(save).toBeEnabled();
  await save.click();
  await expect.element(screen.getByText('3 rules in use.')).toBeVisible();
  expect(router.saved).toEqual(['||ads.example^\n||more.example^\n@@||shop.example^\n']);
  await expect.element(save).toBeDisabled();
});

test('changing the record type clears the previous verdict and checks the selected type', async () => {
  router.text = '@@||typed.example^$dnstype=AAAA\n';
  const screen = await renderWithProviders(
    <Suspense>
      <Rules />
    </Suspense>,
  );
  await screen.getByRole('textbox', { name: 'Check a name' }).fill('typed.example');
  const check = screen.getByRole('button', { name: 'Check', exact: true });
  await check.click();
  await expect.element(screen.getByText('typed.example · A', { exact: true })).toBeVisible();
  const allow = screen.getByRole('button', { name: 'Let it through' });
  await expect.element(allow).toBeVisible();
  await screen.getByRole('combobox', { name: 'Record type' }).click();
  await page.getByRole('option', { name: 'AAAA (IPv6)' }).click();
  await expect.element(allow).not.toBeInTheDocument();
  await check.click();
  await expect.element(screen.getByText('typed.example · AAAA')).toBeVisible();
  await expect.element(screen.getByText('Let through by your own rules.')).toBeVisible();
});

test('saving rules refreshes the verdict for the lookup still on screen', async () => {
  router.text = '';
  const screen = await renderWithProviders(
    <Suspense>
      <Rules />
    </Suspense>,
  );
  await screen.getByRole('textbox', { name: 'Check a name' }).fill('shop.example');
  await screen.getByRole('button', { name: 'Check', exact: true }).click();
  await expect.element(screen.getByRole('button', { name: 'Let it through' })).toBeVisible();
  await screen.getByRole('textbox', { name: 'Your own rules' }).fill('@@||shop.example^');
  await screen.getByRole('button', { name: 'Save your rules' }).click();
  await expect.element(screen.getByText('Let through by your own rules.')).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Let it through' })).not.toBeInTheDocument();
});

test('a name checked as a group with its own choice says what it is given instead', async () => {
  router.text = '';
  const screen = await renderWithProviders(
    <Suspense>
      <Rules />
    </Suspense>,
  );
  await screen.getByRole('combobox', { name: 'As' }).click();
  await expect.element(page.getByRole('option', { name: 'printer' })).toBeVisible();
  await page.getByRole('option', { name: 'Kids' }).click();
  await screen.getByRole('textbox', { name: 'Check a name' }).fill('www.google.com');
  await screen.getByRole('button', { name: 'Check', exact: true }).click();
  await expect.element(screen.getByText('It’s answered with forcesafesearch.google.com, for safe results.')).toBeVisible();
});
