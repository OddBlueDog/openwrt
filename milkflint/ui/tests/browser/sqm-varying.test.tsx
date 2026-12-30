// A line whose speed varies: choosing it and saving its limits, and where the
// speed it's shaped to now shows, on Smart Queue's page and on Home.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { type ReactElement, useMemo } from 'react';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import type * as Ubus from '@/lib/ubus';
import { TooltipProvider } from '@/components/ui/tooltip';
import { HomeGrid } from '@/features/dashboard/home-grid';
import type { HomeData } from '@/features/dashboard/widgets';
import { VaryingNow } from '@/features/sqm/varying-live';
import type { AutorateLine } from '@/features/sqm/api';
import { type SqmData, type SqmForm, sqmData, sqmFormSchema, toChanges } from '@/features/sqm/model';
import { SettingsCard } from '@/features/sqm/settings';
import type { Change, Section } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { section } from '../uci-fixture';
import { dashboard, live } from './fixtures';
import { renderWithProviders } from './render';

const router = vi.hoisted((): { lines: unknown } => ({ lines: undefined }));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (object: string, method: string, _: unknown, schema: { parse: (v: unknown) => unknown }) => {
      if (object === 'uci') return Promise.resolve(schema.parse({ values: {} }));
      if (object === 'milkflint.autorate' && router.lines !== undefined)
        return Promise.resolve(schema.parse({ lines: router.lines }));
      return Promise.reject(new real.UbusError(object, method, real.UbusStatus.permissionDenied, -32000));
    },
  };
});

const line: AutorateLine = {
  device: 'eth1',
  state: 'measuring',
  delay_ms: 4,
  download: { shaped: 412_000, min: 100_000, typical: 500_000, max: 600_000 },
  upload: { shaped: 45_000, min: 10_000, typical: 50_000, max: 60_000 },
};

beforeEach(() => {
  router.lines = undefined;
});

afterEach(async () => {
  await cleanup();
  await page.viewport(1400, 1000);
});

const queue = (values: Record<string, string> = {}): Section =>
  section('queue', 'wan', {
    enabled: '1',
    interface: 'eth1',
    download: '80000',
    upload: '20000',
    qdisc: 'cake',
    script: 'piece_of_cake.qos',
    linklayer: 'ethernet',
    overhead: '44',
    tcMPU: '84',
    ...values,
  });

const load = (q: Section): SqmData =>
  sqmData({
    sqm: [q],
    firewall: [section('defaults', 'cfg01')],
    milkflint: [],
    wanDevice: 'eth1',
    wanProto: 'dhcp',
    devices: ['eth1'],
  });

function Harness({ data, onSave }: { data: SqmData; onSave: (v: Change[]) => unknown }): ReactElement {
  const schema = useMemo(() => sqmFormSchema(data), [data]);
  const settings = useSettingsForm({ schema, saved: data.form, onSave: (v: SqmForm) => onSave(toChanges(v, data)) });
  const values = useFormValues(settings.form);
  return (
    <TooltipProvider>
      <SettingsCard form={settings.form} values={values} data={data} errors={formErrors(schema, values)} />
      <button type="button" onClick={settings.save}>
        Save
      </button>
    </TooltipProvider>
  );
}

for (const width of [375, 1280]) {
  test('a line turns to a varying speed and saves its limits at ' + String(width) + ' px', async () => {
    await page.viewport(width, 850);
    const save = vi.fn();
    const screen = await renderWithProviders(<Harness data={load(queue())} onSave={save} />);
    await expect.element(screen.getByRole('radio', { name: 'Fixed speed' })).toBeChecked();
    await expect.element(screen.getByLabelText('Download limit')).toBeVisible();
    expect(screen.getByLabelText('Lowest download').query()).toBeNull();

    await screen.getByRole('radio', { name: 'Varying speed' }).click();
    await expect.element(screen.getByLabelText('Typical download')).toHaveValue('80');
    await screen.getByLabelText('Lowest download').fill('90');
    await screen.getByLabelText('Highest download').fill('200');
    await screen.getByLabelText('Lowest upload').fill('5');
    await screen.getByLabelText('Highest upload').fill('40');
    await screen.getByRole('button', { name: 'Save', exact: true }).click();
    await expect.element(screen.getByText('Use the typical speed or less.')).toBeVisible();
    expect(save).not.toHaveBeenCalled();

    await screen.getByLabelText('Lowest download').fill('20');
    await screen.getByRole('button', { name: 'Save', exact: true }).click();
    await vi.waitFor(() => {
      expect(save).toHaveBeenCalledWith([
        {
          op: 'set',
          config: 'sqm',
          section: 'wan',
          values: {
            autorate: '1',
            autorate_download_min: '20000',
            autorate_download_max: '200000',
            autorate_upload_min: '5000',
            autorate_upload_max: '40000',
            autorate_delay: '15',
          },
        },
      ]);
    });
    expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(width);
  });
}

test('the threshold and servers are under More settings, which opens on one that’s wrong', async () => {
  const limits = {
    autorate: '1',
    autorate_download_min: '20000',
    autorate_download_max: '200000',
    autorate_upload_min: '5000',
    autorate_upload_max: '40000',
  };
  const screen = await renderWithProviders(<Harness data={load(queue(limits))} onSave={vi.fn()} />);
  const more = screen.getByRole('button', { name: /More settings/ });
  await more.click();
  await screen.getByLabelText('Servers to ping').fill('192.0.2.1');
  await more.click();
  await expect.element(more).toHaveAttribute('aria-expanded', 'true');
  await expect.element(screen.getByText('Enter at least two different servers, or none.')).toBeVisible();
});

test('a direction says what it’s shaped to now, between what, and the delay', async () => {
  const screen = await renderWithProviders(<VaryingNow dev="ifb4eth1" download readings={[{ at: 1_000, lines: [line] }]} />);
  await expect.element(screen.getByText('Shaped to 412 Mbit/s now')).toBeVisible();
  await expect.element(screen.getByText(/between 100 Mbit\/s and 600 Mbit\/s/)).toBeVisible();
  await expect.element(screen.getByText(/Delay added: 4/)).toBeVisible();
});

test('the speed and delay before are drawn, the delay only once there is some', async () => {
  const quiet: AutorateLine = { ...line, state: 'idle', delay_ms: null };
  const readings = [quiet, line, line].map((l, i) => ({ at: 1_000 + i * 2_000, lines: [l] }));
  const screen = await renderWithProviders(<VaryingNow dev="eth1" download={false} readings={readings} />);
  await expect.element(screen.getByRole('img', { name: /Shaped speed over the last two minutes/ })).toBeVisible();
  await expect.element(screen.getByRole('img', { name: /Added delay over the last two minutes/ })).toBeVisible();
  await screen.rerender(<VaryingNow dev="eth1" download={false} readings={readings.slice(0, 1)} />);
  await expect.element(screen.getByText('Line quiet, so nothing is being measured')).toBeVisible();
  expect(screen.getByRole('img', { name: /Added delay/ }).query()).toBeNull();
});

test('Home’s Smart Queue says the limits move, only while they do', async () => {
  const data: HomeData = { d: dashboard('busy'), live: live('busy'), ap: false, ups: null };
  const home = (): ReturnType<typeof renderWithProviders> =>
    renderWithProviders(
      <TooltipProvider>
        <div style={{ width: '56rem' }}>
          <HomeGrid layout={[{ key: 'sqm', id: 'smart-queue', size: { w: 2, h: 2 } }]} data={data} />
        </div>
      </TooltipProvider>,
    );
  const fixed = await home();
  await expect.element(fixed.getByText(/of 500 Mbit\/s/)).toBeVisible();
  expect(fixed.getByText(/the limits move with your line/).query()).toBeNull();
  await cleanup();
  router.lines = [line];
  const varying = await home();
  await expect.element(varying.getByText('Varying speed: the limits move with your line.')).toBeVisible();
});
