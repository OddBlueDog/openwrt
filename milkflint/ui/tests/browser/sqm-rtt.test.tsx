// Smart Queue's round-trip settings, drawn as the page draws them under
// More settings: the one that needs the measurement can't be changed until
// it's on, and says so; switching it on picks Automatic, which can be turned
// off again and saved so; a set time at or over the latency target can't be
// picked, with the reason; the pace setting the page used to have is gone;
// with Smart Queue off the switch says why it can't go on; and what sch_cake
// is doing shows beside them.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { type ReactElement, useMemo } from 'react';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { type SqmData, type SqmForm, sqmData, sqmFormSchema } from '@/features/sqm/model';
import { rttTrackLabelText, rwndLabelText } from '@/features/sqm/rtt';
import { SettingsCard } from '@/features/sqm/settings';
import type { Section } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import type * as Ubus from '@/lib/ubus';
import { section } from '../uci-fixture';
import { renderWithProviders } from './render';

/** what milkflint.cake_rtt answers; undefined: the router has no such method */
let cakeRtt: unknown;

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (object: string, method: string, _params: unknown, schema: { parse: (v: unknown) => unknown }) => {
      if (object === 'milkflint' && method === 'cake_rtt' && cakeRtt !== undefined) return Promise.resolve(schema.parse(cakeRtt));
      return Promise.reject(new real.UbusError(object, method, real.UbusStatus.methodNotFound));
    },
  };
});

afterEach(async () => {
  cakeRtt = undefined;
  await cleanup();
});

const queue = (values: Record<string, string> = {}): Section =>
  section('queue', 'wan', {
    enabled: '1',
    interface: 'eth1',
    download: '800000',
    upload: '60000',
    qdisc: 'cake',
    script: 'piece_of_cake.qos',
    linklayer: 'ethernet',
    overhead: '44',
    tcMPU: '84',
    ...values,
  });

const load = (q: Section, cake: Record<string, string> = {}): SqmData =>
  sqmData({
    sqm: [q],
    firewall: [section('defaults', 'cfg01')],
    milkflint: [section('cake', 'cake', cake)],
    wanDevice: 'eth1',
    wanProto: 'dhcp',
    devices: ['eth0', 'eth1'],
  });

function Harness({ data, onSave }: { data: SqmData; onSave: (v: SqmForm) => unknown }): ReactElement {
  const schema = useMemo(() => sqmFormSchema(data), [data]);
  const settings = useSettingsForm({ schema, saved: data.form, onSave });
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

async function draw(data: SqmData, onSave: (v: SqmForm) => unknown = vi.fn()) {
  const screen = await renderWithProviders(<Harness data={data} onSave={onSave} />);
  await screen.getByRole('button', { name: /More settings/ }).click();
  return screen;
}

test('off: the one under it can’t be changed, and says why; switched on, it comes on at Automatic', async () => {
  const onSave = vi.fn();
  const screen = await draw(load(queue()), onSave);
  const track = screen.getByRole('switch', { name: rttTrackLabelText() });
  const rwnd = screen.getByRole('combobox', { name: rwndLabelText() });
  await expect.element(track).not.toBeChecked();
  await expect.element(rwnd).toBeDisabled();
  await expect.element(rwnd).toHaveTextContent('Off');
  expect(screen.getByText(`Needs ${rttTrackLabelText()} on.`).elements()).toHaveLength(1);
  // indented under it, as its dependent
  await expect.element(screen.getByRole('group', { name: `The setting that uses ${rttTrackLabelText()}` })).toBeVisible();

  await track.click();
  await expect.element(rwnd).toBeEnabled();
  // Standard's 5 ms latency target: 2 ms
  await expect.element(rwnd).toHaveTextContent('Automatic (2 ms)');
  expect(screen.getByText(`Needs ${rttTrackLabelText()} on.`).query()).toBeNull();

  // Off picked for the one it turned on, with the measurement on: saved so
  await rwnd.click();
  await screen.getByRole('option', { name: 'Off' }).click();
  await expect.element(rwnd).toHaveTextContent('Off');
  await screen.getByRole('button', { name: 'Save' }).click();
  await expect.poll(() => onSave.mock.calls.length).toBe(1);
  expect(onSave.mock.calls[0]?.[0]).toMatchObject({ rttTrack: true, rwndClamp: '' });

  // switched off: off with it, and held there
  await track.click();
  await expect.element(rwnd).toHaveTextContent('Off');
  await expect.element(rwnd).toBeDisabled();
});

test('the section isn’t called experimental, and the pace setting is gone', async () => {
  const screen = await draw(load(queue(), { rtt_track: '1', rwnd_clamp: 'auto', rtt_interval: '200' }));
  await expect.element(screen.getByRole('heading', { name: 'Round trips' })).toBeVisible();
  expect(screen.getByText(/experimental/i).query()).toBeNull();
  expect(screen.getByText(/own pace/i).query()).toBeNull();
  expect(
    screen
      .getByRole('combobox')
      .elements()
      .some((e) => /pace/i.test(e.getAttribute('aria-label') ?? '')),
  ).toBe(false);
});

test('every time sch_cake takes is offered, with Automatic naming what it comes to', async () => {
  const onSave = vi.fn();
  const screen = await draw(load(queue(), { rtt_track: '1', rwnd_clamp: 'auto' }), onSave);
  const rwnd = screen.getByRole('combobox', { name: rwndLabelText() });
  await expect.element(rwnd).toHaveTextContent('Automatic (2 ms)');
  await rwnd.click();
  for (const name of ['Off', 'Automatic (2 ms)', '1 ms', '2 ms', '3 ms', '4 ms'])
    await expect.element(screen.getByRole('option', { name, exact: true })).toBeVisible();
  await screen.getByRole('option', { name: '3 ms', exact: true }).click();
  await screen.getByRole('button', { name: 'Save' }).click();
  await expect.poll(() => onSave.mock.calls.length).toBe(1);
  expect(onSave.mock.calls[0]?.[0]).toMatchObject({ rttTrack: true, rwndClamp: '3' });
});

test('a latency target too short for 3 and 4 ms: they can’t be picked, the reason shows, and Automatic comes to 1 ms', async () => {
  const screen = await draw(
    load(queue({ iqdisc_opts: 'rtt 50ms', eqdisc_opts: 'rtt 50ms' }), { rtt_track: '1', rwnd_clamp: 'auto' }),
  );
  await expect
    .element(screen.getByText('3 ms and 4 ms can’t be picked: a set time works only below the latency target, 2.5 ms here.'))
    .toBeVisible();
  const rwnd = screen.getByRole('combobox', { name: rwndLabelText() });
  await expect.element(rwnd).toHaveTextContent('Automatic (1 ms)');
  await rwnd.click();
  await expect.element(screen.getByRole('option', { name: '4 ms', exact: true })).toHaveAttribute('aria-disabled', 'true');
  await expect.element(screen.getByRole('option', { name: '3 ms', exact: true })).toHaveAttribute('aria-disabled', 'true');
  await expect.element(screen.getByRole('option', { name: '1 ms', exact: true })).not.toHaveAttribute('aria-disabled', 'true');
});

test('Smart Queue off: the switch can’t go on, and says why', async () => {
  const screen = await draw(load(queue({ enabled: '0' })));
  await expect.element(screen.getByRole('switch', { name: rttTrackLabelText() })).toBeDisabled();
  await expect.element(screen.getByText('Needs Smart Queue on: it measures at Smart Queue’s queues.')).toBeVisible();
});

test('on: what sch_cake is doing shows beside each', async () => {
  // a router that still reports the pace setting's figure: not shown
  cakeRtt = { track: true, wan: ['eth1'], rwnd_clamp: 2, rtt_interval: 100, conns: 23, held: 3 };
  const screen = await draw(load(queue(), { rtt_track: '1', rwnd_clamp: 'auto' }));
  await expect.element(screen.getByText('Measuring 23 connections now, at eth1.')).toBeVisible();
  // Automatic at Standard's target is 2 ms: what sch_cake has
  await expect.element(screen.getByText('Holding 3 downloads now.')).toBeVisible();
  expect(screen.getByText(/In use now/).query()).toBeNull();
});

test('on, and sch_cake has another time than the one saved: it says which', async () => {
  cakeRtt = { track: true, wan: ['eth1'], rwnd_clamp: 1, conns: 23, held: 3 };
  const screen = await draw(load(queue(), { rtt_track: '1', rwnd_clamp: 'auto' }));
  await expect.element(screen.getByText('In use now: 1 ms.')).toBeVisible();
});

test('a router that doesn’t say: nothing beside them', async () => {
  const screen = await draw(load(queue(), { rtt_track: '1', rwnd_clamp: '2' }));
  await expect.element(screen.getByRole('switch', { name: rttTrackLabelText() })).toBeChecked();
  expect(screen.getByText(/In use now|Measuring|Holding/).query()).toBeNull();
});
