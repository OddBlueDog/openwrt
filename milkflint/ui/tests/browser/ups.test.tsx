// The UPS on Home and its panel: left out without a UPS, its battery and
// state on one, what it says when the UPS can't be read, and a save that
// writes only what changed.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import type * as Uci from '@/lib/api/uci';
import type * as Ubus from '@/lib/ubus';
import { TooltipProvider } from '@/components/ui/tooltip';
import { HomeGrid } from '@/features/dashboard/home-grid';
import type { HomeData } from '@/features/dashboard/widgets';
import type { UpsStatus } from '@/features/ups/api';
import { getUps } from '@/features/ups/api';
import { dashboard, live, ups } from './fixtures';
import { renderWithProviders } from './render';

const router = vi.hoisted((): { status: unknown; readings: number; saved: unknown[] } => ({
  status: undefined,
  readings: 0,
  saved: [],
}));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (object: string, method: string, _: unknown, schema: { parse: (v: unknown) => unknown }) => {
      if (object === 'uci') return Promise.resolve(schema.parse({ values: {} }));
      if (object === 'milkflint.ups' && router.status !== undefined) {
        if (method === 'status') return Promise.resolve(schema.parse(router.status));
        router.readings += 1;
        return Promise.resolve(schema.parse({ readings: [{ usage: '84.4 84.24 85.66', report: 12, value: 82 }] }));
      }
      return Promise.reject(new real.UbusError(object, method, real.UbusStatus.permissionDenied, -32000));
    },
  };
});

vi.mock('@/lib/api/uci', async (importOriginal) => ({
  ...(await importOriginal<typeof Uci>()),
  applyChanges: (changes: unknown[]) => {
    router.saved.push(...changes);
    return Promise.resolve({ nothingChanged: false });
  },
}));

const withUps = ups('ap');
if (withUps === null) throw new Error('the access point has a UPS');
const onBattery: UpsStatus = {
  ...withUps,
  power: 'battery',
  charging: false,
  charge: 82,
  runtime: 1080,
  load: 12,
  watts: 48,
};

beforeEach(() => {
  router.status = undefined;
  router.readings = 0;
  router.saved = [];
});

afterEach(async () => {
  await cleanup();
});

function home(status: UpsStatus | null, w: 1 | 2 = 2): ReturnType<typeof renderWithProviders> {
  const data: HomeData = { d: dashboard('busy'), live: live('busy'), ap: false, ups: status };
  return renderWithProviders(
    <TooltipProvider>
      <div style={{ width: '56rem' }}>
        <HomeGrid layout={[{ key: 'ups', id: 'ups', size: { w, h: 1 } }]} data={data} />
      </div>
    </TooltipProvider>,
  );
}

test('no UPS: no widget, whether its monitor isn’t there or never saw one', async () => {
  expect(await getUps()).toBeNull();
  router.status = { ...onBattery, link: 'lost', name: '' };
  expect(await getUps()).toBeNull();
  const screen = await home(null);
  await expect.element(screen.getByText('UPS')).not.toBeInTheDocument();
});

test.each([1, 2] as const)('on battery, %i wide: its charge, its state and how long', async (w) => {
  const screen = await home(onBattery, w);
  await expect.element(screen.getByText('82%')).toBeVisible();
  await expect.element(screen.getByText('On battery')).toBeVisible();
  await expect.element(screen.getByText('18m left')).toBeVisible();
});

test('the panel: the readings, and the raw numbers read only once they’re opened', async () => {
  router.status = onBattery;
  const screen = await home(onBattery);
  await screen.getByRole('button', { name: 'Details' }).click();
  await expect.element(screen.getByRole('dialog', { name: 'UPS' })).toBeVisible();
  await expect.element(screen.getByText('5B0000T00000')).toBeVisible();
  expect(router.readings).toBe(0);
  await screen.getByRole('button', { name: 'What the UPS sends' }).click();
  await expect.element(screen.getByText('84.4 84.24 85.66')).toBeVisible();
});

test('one that can’t be read says what to do, with no made-up figures', async () => {
  const screen = await home({
    ...onBattery,
    link: 'unsupported',
    power: 'mains',
    charge: null,
    runtime: null,
    load: null,
    watts: null,
    input_volts: null,
    battery_volts: null,
  });
  await expect.element(screen.getByText('Can’t be read')).toBeVisible();
  await expect.element(screen.getByText('%', { exact: false })).not.toBeInTheDocument();
  await screen.getByRole('button', { name: 'Details' }).click();
  await expect.element(screen.getByText(/Install nut from Packages/)).toBeVisible();
});

test('a save writes only what changed, and closes the panel', async () => {
  router.status = onBattery;
  const screen = await home(onBattery);
  await screen.getByRole('button', { name: 'Details' }).click();
  const save = screen.getByRole('button', { name: 'Save' });
  await expect.element(save).toBeDisabled();
  await screen.getByRole('switch', { name: 'Unmount USB drives when the battery is low' }).click();
  await save.click();
  await expect.element(screen.getByRole('dialog')).not.toBeInTheDocument();
  expect(router.saved).toEqual([{ op: 'add', config: 'milkflint', type: 'ups', name: 'ups', values: { unmount: '0' } }]);
});
