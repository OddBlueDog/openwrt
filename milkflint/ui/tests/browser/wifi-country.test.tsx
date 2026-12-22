// Networks & radios on a router nobody has set up yet: no radio has a
// country, and none is made up. It's asked for before a band can be turned
// on, offered from the browser's time zone, and saving something else
// leaves it unset. Against the config a first boot writes.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { WifiPage } from '@/features/wifi/page';
import type * as Uci from '@/lib/api/uci';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

type Options = Record<string, string>;
const router = vi.hoisted((): { radio: Record<string, string>; saved: Uci.Change[] } => ({ radio: {}, saved: [] }));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  const section = (name: string, type: string, options: Options, index: number): unknown => ({
    '.name': name,
    '.type': type,
    '.anonymous': false,
    '.index': index,
    ...options,
  });
  return {
    ...real,
    call: (object: string, method: string, params: Record<string, unknown> = {}, schema?: { parse: (v: unknown) => unknown }) => {
      const answer = (v: unknown): Promise<unknown> => Promise.resolve(schema === undefined ? v : schema.parse(v));
      if (object === 'uci' && method === 'get' && params['config'] === 'wireless') {
        const values = Object.fromEntries(
          [
            ['radio0', '2g', '1', 'HE20'],
            ['radio1', '5g', '36', 'HE80'],
          ].flatMap(([radio = '', band = '', channel = '', htmode = ''], i) => [
            [
              radio,
              section(radio, 'wifi-device', { type: 'mac80211', band, channel, htmode, disabled: '1', ...router.radio }, 2 * i),
            ],
            [
              `default_${radio}`,
              section(
                `default_${radio}`,
                'wifi-iface',
                { device: radio, network: 'lan', mode: 'ap', ssid: 'OpenWrt', encryption: 'none', disabled: '1' },
                2 * i + 1,
              ),
            ],
          ]),
        );
        return answer({ values });
      }
      if (`${object}.${method}` === 'luci-rpc.getWirelessDevices')
        return answer({ radio0: { up: false }, radio1: { up: false } });
      return Promise.reject(new real.UbusError(object, method, real.UbusStatus.methodNotFound));
    },
  };
});
vi.mock('@/lib/api/uci', async (importOriginal) => ({
  ...(await importOriginal<typeof Uci>()),
  applyChanges: (changes: readonly Uci.Change[]) => {
    router.saved.push(...changes);
    return Promise.resolve(true);
  },
}));

beforeEach(() => {
  router.radio = {};
  router.saved = [];
  const real = Intl.DateTimeFormat().resolvedOptions();
  vi.spyOn(Intl.DateTimeFormat.prototype, 'resolvedOptions').mockReturnValue({ ...real, timeZone: 'Europe/Berlin' });
});
afterEach(async () => {
  await cleanup();
  vi.restoreAllMocks();
});

const draw = () =>
  renderWithProviders(
    <TooltipProvider>
      <WifiPage />
    </TooltipProvider>,
  );
const countriesSaved = (): unknown[] =>
  router.saved.flatMap((c) => (c.op === 'set' && 'country' in c.values ? [[c.section, c.values['country']]] : []));

test('a fresh install: the country is asked for first, offered by the time zone, and saved on every radio with Wi-Fi', async () => {
  const screen = await draw();
  await expect.element(screen.getByText('Wi-Fi is off')).toBeVisible();
  await expect.element(screen.getByText(/^No country is set yet\./)).toBeVisible();
  expect(screen.getByRole('button', { name: 'Turn on Wi-Fi' }).query()).toBeNull();
  const country = screen.getByRole('combobox', { name: 'Country the router is in' });
  await expect.element(country).toHaveValue('');
  await screen.getByRole('button', { name: 'Choose a country' }).click();
  await expect.element(country).toHaveFocus();
  // (its list is open now, over what's below it)
  await userEvent.keyboard('{Escape}');

  await screen.getByRole('button', { name: 'It’s in Germany' }).click();
  await expect.element(country).toHaveValue('Germany (DE)');
  await expect.element(screen.getByText(/^No country is set yet\./)).not.toBeInTheDocument();
  await screen.getByRole('button', { name: 'Turn on Wi-Fi' }).click();
  for (const box of screen.getByLabelText('Password', { exact: true }).all()) await box.fill('lemon tree 42');
  await screen.getByRole('button', { name: 'Save', exact: false }).click();
  await vi.waitFor(() => {
    expect(countriesSaved()).toEqual([
      ['radio0', 'DE'],
      ['radio1', 'DE'],
    ]);
  });
});

test('a band turned on without a country can’t be saved, and says why; anything else can, with none made up', async () => {
  const screen = await draw();
  const save = screen.getByRole('button', { name: 'Save', exact: false });
  const name = screen.getByLabelText('Network name', { exact: false }).first();
  await name.fill('Lemon tree');
  await expect.element(save).toBeEnabled();

  const on = screen.getByRole('switch').first();
  await on.click();
  await expect.element(save).toBeDisabled();
  await expect.element(screen.getByText('Wi-Fi needs a country to turn on')).toBeVisible();
  await expect.element(screen.getByText('Choose the country the router is in to turn Wi-Fi on.')).toBeVisible();

  await on.click();
  await save.click();
  await vi.waitFor(() => {
    expect(router.saved.length).toBeGreaterThan(0);
  });
  expect(countriesSaved()).toEqual([]);
});

test('a country that’s set is left alone, and nothing asks', async () => {
  router.radio = { country: 'FR' };
  const screen = await draw();
  await expect.element(screen.getByRole('combobox', { name: 'Country the router is in' })).toHaveValue('France (FR)');
  await expect.element(screen.getByRole('button', { name: 'Turn on Wi-Fi' })).toBeVisible();
  expect(screen.getByRole('button', { name: /^It’s in/ }).query()).toBeNull();
  await page.viewport(1400, 1000);
});
