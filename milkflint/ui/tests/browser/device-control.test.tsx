// Device control in a real browser, against the pretend router's busy
// household (router.ts: Sam off on school nights, Alex paused until 16:00, at
// Tuesday 15:30): the page opens on its answer, says each state in words,
// fits a phone without sideways scrolling in every theme, opens Pause's
// choices in place (Escape closes them), and the Firewall page shows the
// same rules as Device control's, in words, with the way back to them.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterAll, afterEach, describe, expect, test, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { DeviceControlPage } from '@/features/device-control/page';
import { loadFirewall } from '@/features/firewall/api';
import type { Actions } from '@/features/firewall/forms';
import { RulesTable } from '@/features/firewall/rules-table';
import type * as Ubus from '@/lib/ubus';
import { pickableThemes, setThemeId } from '@/lib/theme';
import { DEFAULT_THEME_ID } from '@/theme/themes';
import { renderWithProviders } from './render';
import { extraHosts } from './router';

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

afterEach(async () => {
  extraHosts.sections = [];
  await cleanup();
  await page.viewport(1400, 1000);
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

test('it opens on the answer: who’s off now and until when, and what changes next', async () => {
  const screen = await drawPage();
  const answer = screen.getByRole('region', { name: 'Device control now' });
  await expect.element(answer.getByText('Alexandra-Margaret Kensington: paused until 16:00')).toBeVisible();
  await expect.element(answer.getByText('16:00', { exact: true })).toBeVisible();
  await expect.element(answer.getByText(/can use the internet again/)).toBeVisible();
});

test('each card says its state in words, its times and its next change', async () => {
  const screen = await drawPage();
  await expect.element(screen.getByText('Can use the internet')).toBeVisible();
  await expect.element(screen.getByText('Off at 21:00')).toBeVisible();
  await expect.element(screen.getByText('Off 21:00–07:00 on school nights')).toBeVisible();
  await expect.element(screen.getByText('Paused until 16:00', { exact: true })).toBeVisible();
  // a badge carries its word, never colour alone
  await expect.element(screen.getByText('Paused', { exact: true })).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Resume' })).toBeVisible();
  // SafeSearch is on through Filtered Milk, which is on here
  await expect.element(screen.getByText('SafeSearch on')).toBeVisible();
  // the week, for screen readers, in words
  expect(screen.getByText('Monday: off until 07:00 and from 21:00').query()).not.toBeNull();
  expect(screen.getByText('Saturday: on all day').elements().length).toBeGreaterThan(0);
});

test('Pause opens its four lengths in place; Escape closes them and gives the focus back to the page', async () => {
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Pause' }).click();
  const group = screen.getByRole('group', { name: 'Pause the internet for Sam' });
  await expect.element(group).toBeVisible();
  for (const label of ['30 min', '1 hour', 'Until 07:00', 'Until I resume'])
    await expect.element(group.getByRole('button', { name: label })).toBeVisible();
  await expect.element(group.getByRole('button', { name: '30 min' })).toHaveFocus();
  await userEvent.keyboard('{Escape}');
  expect(screen.getByRole('group', { name: 'Pause the internet for Sam' }).query()).toBeNull();
});

test('Add a group of devices opens the sheet with a group name and the presets', async () => {
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Add a group of devices' }).first().click();
  const sheet = screen.getByRole('dialog', { name: 'Add a group of devices' });
  await expect.element(sheet).toBeVisible();
  await expect.element(sheet.getByLabelText('Group name')).toHaveAttribute('placeholder', 'Sam, or Games consoles');
  for (const label of ['Bedtime', 'School nights', 'School hours', 'Weekends'])
    await expect.element(sheet.getByRole('button', { name: label })).toBeVisible();
  await sheet.getByRole('button', { name: 'School nights' }).click();
  await expect.element(sheet.getByText('Off 21:00–07:00 on school nights')).toBeVisible();
});

test('vendor search picks the individual device, including when several have the same vendor', async () => {
  extraHosts.sections = Array.from({ length: 9 }, (_, i) => [
    'computer' + String(i),
    { name: 'Computer ' + String(i), mac: ['b8:27:eb:01:02:0' + String(i)], ip: '192.168.1.11' + String(i) },
  ]);
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Add a single device' }).first().click();
  const sheet = screen.getByRole('dialog', { name: 'Add a single device' });
  await sheet.getByLabelText('Find a device').fill('raspberry pi');
  const list = sheet.getByRole('list', { name: 'Devices' });
  await expect.element(list.getByText(/Raspberry Pi Foundation/).first()).toBeVisible();
  expect(list.getByRole('radio').elements()).toHaveLength(9);
  const choice = list.getByRole('radio', { name: /Computer 2/ });
  await choice.click();
  await expect.element(choice).toBeChecked();
  await expect.element(list.getByRole('radio', { name: /Computer 1/ })).not.toBeChecked();
});

test('Add a single device opens a sheet for one device: no group name, its times, and Add (not Block)', async () => {
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Add a single device' }).first().click();
  const sheet = screen.getByRole('dialog', { name: 'Add a single device' });
  await expect.element(sheet).toBeVisible();
  await expect
    .element(sheet.getByText('When this device may use the internet. It stays on your network either way.'))
    .toBeVisible();
  await expect.element(sheet.getByLabelText('Group name')).not.toBeInTheDocument();
  await expect.element(sheet.getByRole('radiogroup', { name: 'Internet off' })).toBeVisible();
  // like a group, it starts on set times (Block a device, on the Firewall page, starts on always)
  await expect.element(sheet.getByRole('radio', { name: 'At set times' })).toBeChecked();
  // the footer's (the MAC address row has an Add of its own, before it)
  await expect.element(sheet.getByRole('button', { name: 'Add', exact: true }).last()).toBeInTheDocument();
  await expect.element(sheet.getByRole('button', { name: 'Block', exact: true })).not.toBeInTheDocument();
});

// (the theme each test chooses is kept in localStorage, which the test files run after this one in the same
// browser read as theirs: the default goes back after the last, as its explanations show inline)
afterAll(() => setThemeId(DEFAULT_THEME_ID));

describe.each(pickableThemes().map((t) => ({ name: t.name, id: t.id })))('$name', ({ id }) => {
  test('on a phone: no sideways scrolling, and the main buttons are big enough to tap', async () => {
    await setThemeId(id);
    await page.viewport(375, 812);
    const screen = await drawPage();
    await expect.element(screen.getByText('Off 21:00–07:00 on school nights')).toBeVisible();
    expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(window.innerWidth);
    for (const name of ['Pause', 'Resume']) {
      const box = screen.getByRole('button', { name, exact: true }).element().getBoundingClientRect();
      expect(box.height).toBeGreaterThanOrEqual(36);
      expect(box.right).toBeLessThanOrEqual(window.innerWidth);
    }
  });
});

const actions: Actions = {
  applying: false,
  apply: () => undefined,
  editForward: () => undefined,
  editRule: () => undefined,
  editNat: () => undefined,
  blockDevice: () => undefined,
  confirm: () => undefined,
};

test('the Firewall page shows Device control’s rules as its own: badged, for Sam, in words, edited there', async () => {
  const data = await loadFirewall();
  const screen = await renderWithProviders(
    <TooltipProvider>
      <RulesTable data={data} counters={undefined} actions={actions} />
    </TooltipProvider>,
  );
  await expect.element(screen.getByText('Sam: School nights', { exact: true }).first()).toBeVisible();
  await expect.element(screen.getByText('Sam: off 21:00–07:00 on school nights').first()).toBeVisible();
  // Sam's rules lead to Sam on Device control; the shared pause rule to the page
  const links = screen
    .getByRole('link', { name: 'Device control' })
    .elements()
    .map((a) => a.getAttribute('href'));
  expect(links).toContain('#/device-control/devctl_s4m0');
  expect(links).toContain('#/device-control');
  await expect.element(screen.getByRole('button', { name: 'Edit Sam: School nights on Device control' }).first()).toBeVisible();
  await expect
    .element(screen.getByText('Keeps devices off the internet while they’re paused on Device control.').first())
    .toBeVisible();
});
