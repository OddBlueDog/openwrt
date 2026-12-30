// App blocks and time limits on the Device control page and on Home, against
// the pretend router's busy household (router.ts: Sam has an hour a day, 25
// minutes used, and YouTube blocked): the card says so, its actions call the
// router (the focus stays with them), and the sheet adds an app block and a
// time limit with their cautions; with Filtered Milk down the card offers
// nothing that wouldn't work, and an app list that can't be read says so.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { DeviceControlCard } from '@/features/dashboard/device-control-card';
import { deviceStatus } from '@/features/device-control/api';
import { DeviceControlPage } from '@/features/device-control/page';
import type * as Ubus from '@/lib/ubus';
import { answer, SAM } from './router';
import { renderWithProviders } from './render';

/** The router's answers in place of the busy household's, by "object method"; `undefined` fails the call. */
const answers = vi.hoisted((): Map<string, unknown> => new Map());

const acted = vi.fn<(method: string, params: Record<string, unknown>) => void>();
const ACTIONS = ['bonus', 'reset', 'block_apps', 'allow_apps'];

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: async (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      if (object === 'milkflint.devicecontrol' && ACTIONS.includes(method)) {
        acted(method, params);
        return schema.parse(answers.get(method) ?? { ok: true });
      }
      const { answer } = await import('./router');
      const asked = object === 'uci' ? `uci ${method} ${String(params['config'])}` : `${object} ${method}`;
      const raw = answers.has(asked) ? answers.get(asked) : answer('busy', object, method, params);
      if (raw === undefined) throw new real.UbusError(object, method, real.UbusStatus.methodNotFound);
      return schema.parse(raw);
    },
  };
});

afterEach(async () => {
  await cleanup();
  acted.mockClear();
  answers.clear();
});

async function drawPage(): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  window.location.hash = '#/device-control';
  const screen = await renderWithProviders(
    <TooltipProvider>
      <DeviceControlPage />
    </TooltipProvider>,
  );
  await expect.element(screen.getByRole('heading', { name: 'Sam' })).toBeVisible();
  return screen;
}

test('a card says what is blocked and how much time is left, and gives more', async () => {
  const screen = await drawPage();
  await expect.element(screen.getByText('Blocked now: YouTube.')).toBeVisible();
  await expect.element(screen.getByText('25m used · 35m left')).toBeVisible();
  await screen.getByRole('button', { name: '+15 min for Sam' }).click();
  await expect.poll(() => acted.mock.calls).toEqual([['bonus', { target: SAM.id, minutes: 15 }]]);
  await expect.element(screen.getByText('15 more minutes for Sam.')).toBeVisible();
});

test('apps are blocked for a while from the card: pick them, then how long', async () => {
  const screen = await drawPage();
  const opener = screen.getByRole('button', { name: 'Block apps now for Sam' });
  await opener.click();
  const group = screen.getByRole('group', { name: 'Block apps for Sam' });
  // the choices take the focus, and give it back when they close
  await expect.element(group.getByRole('checkbox').first()).toHaveFocus();
  await userEvent.keyboard('{Escape}');
  await expect.element(opener).toHaveFocus();
  await opener.click();
  await expect.element(group.getByRole('button', { name: '30 min' })).toBeDisabled();
  await expect.element(group.getByText('App blocks aren’t foolproof')).toBeVisible();
  await group.getByRole('checkbox', { name: 'TikTok' }).click();
  await group.getByRole('button', { name: 'Until I end it' }).click();
  await expect.poll(() => acted.mock.calls).toEqual([['block_apps', { target: SAM.id, apps: ['tiktok'], until: 0 }]]);
  await expect.element(group).not.toBeInTheDocument();
  await expect.element(opener).toHaveFocus();
});

/** The router's own answer with some of it changed. */
const changed = (object: string, method: string, change: object): object => ({
  ...(answer('busy', object, method, {}) as object),
  ...change,
});
const tip = (): string => document.querySelector('[role="tooltip"]')?.textContent ?? '';

test('with Filtered Milk not running the card says no app is blocked, and its button why it can’t', async () => {
  answers.set('milkflint.dnsfilter status', changed('milkflint.dnsfilter', 'status', { state: null, front: null }));
  const screen = await drawPage();
  await expect.element(screen.getByText(/^Not blocked, as Filtered Milk isn’t running: YouTube\./)).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Allow apps for Sam' })).not.toBeInTheDocument();
  const button = screen.getByRole('button', { name: 'Block apps now for Sam' });
  await expect.element(button).toHaveAttribute('aria-disabled', 'true');
  expect(tip()).toBe('');
  await button.hover();
  await expect.poll(tip).toBe('Filtered Milk isn’t running yet. Blocking apps needs it.');
});

test('Block apps now with Filtered Milk off: hovering, focusing or tapping it says to turn it on, and nothing opens', async () => {
  const off = (screen: Awaited<ReturnType<typeof drawPage>>) => screen.getByRole('button', { name: 'Block apps now for Sam' });
  const milkflint = answer('busy', 'uci', 'get', { config: 'milkflint' }) as { values: Record<string, Record<string, unknown>> };
  const values = Object.entries(milkflint.values).map(([name, s]) => [
    name,
    s['.type'] === 'dnsfilter' ? { ...s, enabled: '0' } : s,
  ]);
  answers.set('uci get milkflint', { values: Object.fromEntries(values) as object });
  answers.set(
    'milkflint.dnsfilter status',
    changed('milkflint.dnsfilter', 'status', { enabled: false, state: null, front: null }),
  );
  const screen = await drawPage();
  await expect.element(off(screen)).toHaveAttribute('aria-disabled', 'true');
  await off(screen).hover();
  await expect.poll(tip).toBe('Turn on Filtered Milk to block apps.');
  // a press, as on a phone, leaves it said (forced: Playwright waits for a button it can use)
  await off(screen).click({ force: true });
  await expect.poll(tip).toBe('Turn on Filtered Milk to block apps.');
  await expect.element(screen.getByRole('group', { name: 'Block apps for Sam' })).not.toBeInTheDocument();
  await userEvent.keyboard('{Escape}');
  await expect.poll(tip).toBe('');
  expect(acted).not.toHaveBeenCalled();
});

test('Block apps now with AdGuard Home on in its place says which to turn off and on', async () => {
  answers.set(
    'milkflint.dnsfilter status',
    changed('milkflint.dnsfilter', 'status', { enabled: false, state: null, front: null }),
  );
  answers.set(
    'milkflint.devicecontrol status',
    changed('milkflint.devicecontrol', 'status', { adguard: { installed: true, enabled: true, state: 'running' } }),
  );
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Block apps now for Sam' }).hover();
  await expect
    .poll(tip)
    .toBe('AdGuard Home is on in Filtered Milk’s place. To block apps, turn it off and turn on Filtered Milk.');
});

test('an app list that can’t be read says so, and is asked for again', async () => {
  answers.set('milkflint.devicecontrol apps', undefined);
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Block apps now for Sam' }).click();
  await expect.element(screen.getByText('The list of apps couldn’t be read')).toBeVisible();
  answers.clear();
  await screen.getByRole('button', { name: 'Try again' }).click();
  await expect.element(screen.getByRole('checkbox', { name: 'TikTok' })).toBeVisible();
});

test('the All devices sheet counts a time limit that is used up', async () => {
  const status = answer('busy', 'milkflint.devicecontrol', 'status', {}) as { limits: Record<string, object> };
  answers.set('milkflint.devicecontrol status', {
    ...status,
    limits: { [SAM.id]: { ...status.limits[SAM.id], used: 3600, left: 0, out: true } },
  });
  expect(await deviceStatus(SAM.devices[0])).toMatchObject({ who: 'Sam', text: 'Off: time used up' });
});

test('the sheet adds an app block and a time limit, and says what they can’t do', async () => {
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Add a group of devices' }).first().click();
  const sheet = screen.getByRole('dialog', { name: 'Add a group of devices' });
  await sheet.getByRole('button', { name: 'Block apps' }).click();
  await expect.element(sheet.getByText('Pick at least one app.').first()).toBeVisible();
  await expect.element(sheet.getByText('App blocks aren’t foolproof')).toBeVisible();
  await expect.element(sheet.getByText(/so a block can start late, and an app that’s open can keep working/)).toBeVisible();
  await sheet.getByRole('checkbox', { name: 'Facebook' }).click();
  await expect.element(sheet.getByText(/sign-in with Facebook/)).toBeVisible();
  await expect.element(sheet.getByText(/On mobile data none of this applies/)).toBeVisible();
  await sheet.getByRole('switch', { name: 'Time limit' }).click();
  await sheet.getByLabelText('Monday to Friday (minutes)').fill('2000');
  await expect.element(sheet.getByText('Minutes from 0 to 1440.').first()).toBeVisible();
  const weekdays = sheet.getByLabelText('Monday to Friday (minutes)');
  await expect.element(weekdays).toHaveAttribute('aria-invalid', 'true');
  await expect.element(weekdays).toHaveAccessibleDescription('Minutes from 0 to 1440.');
});

test('Home shows the time left beside the person, with more of it and a reset', async () => {
  const screen = await renderWithProviders(
    <TooltipProvider>
      <DeviceControlCard />
    </TooltipProvider>,
  );
  await expect.element(screen.getByText('25m used · 35m left')).toBeVisible();
  // an action that failed is said, until the next one goes through
  answers.set('reset', { error: 'limit' });
  await screen.getByRole('button', { name: 'Reset for Sam' }).click();
  await expect.element(screen.getByRole('alert')).toHaveTextContent('There’s no time limit running for them now.');
  answers.clear();
  await screen.getByRole('button', { name: 'Reset for Sam' }).click();
  await expect.element(screen.getByRole('alert')).not.toBeInTheDocument();
  expect(acted.mock.calls).toEqual([
    ['reset', { target: SAM.id }],
    ['reset', { target: SAM.id }],
  ]);
});
