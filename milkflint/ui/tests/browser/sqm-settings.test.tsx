// Your line's settings, and the queue's mode under More settings, which
// Traffic priorities sets while it's on.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { type ReactElement, useMemo } from 'react';
import { afterEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { type SqmData, type SqmForm, sqmData, sqmFormSchema } from '@/features/sqm/model';
import { SettingsCard } from '@/features/sqm/settings';
import type { Section } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { section } from '../uci-fixture';
import { renderWithProviders } from './render';

afterEach(async () => {
  await cleanup();
  await page.viewport(1400, 1000);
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
const sorted = { script: 'layer_cake.qos', iqdisc_opts: 'diffserv4 wash', eqdisc_opts: 'diffserv4', squash_ingress: '0' };
const on = (values: Record<string, string> = {}): Section =>
  section('priorities', 'priorities', { enabled: '1', automatic: '1', custom: '0', ...values });

const load = (q: Section, cake: Record<string, string> = {}, more: Section[] = []): SqmData =>
  sqmData({
    sqm: [q],
    firewall: [section('defaults', 'cfg01')],
    milkflint: [section('cake', 'cake', cake), ...more],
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

const draw = (data: SqmData, onSave: (v: SqmForm) => unknown = vi.fn()) =>
  renderWithProviders(<Harness data={data} onSave={onSave} />);

for (const width of [375, 1280]) {
  test('Fair sharing is visible and saves on its own at ' + String(width) + ' px', async () => {
    await page.viewport(width, 850);
    const save = vi.fn();
    const screen = await draw(load(queue()), save);
    const share = screen.getByRole('switch', { name: 'Fair share per device' });
    await expect.element(share).toBeVisible();
    await expect.element(share).not.toBeChecked();
    await share.click();
    await screen.getByRole('button', { name: 'Save', exact: true }).click();
    await vi.waitFor(() => {
      expect(save).toHaveBeenCalledWith(expect.objectContaining({ perDevice: true }));
    });
  });

  test('the queue’s mode is yours while Traffic priorities is off, and its while on, at ' + String(width) + ' px', async () => {
    await page.viewport(width, 850);
    const screen = await draw(load(queue()));
    const more = screen.getByRole('button', { name: /More settings/ });
    await expect.element(more).toHaveAttribute('aria-expanded', 'false');
    await more.click();
    const mode = screen.getByRole('combobox', { name: 'Mode', exact: true });
    const keep = screen.getByRole('switch', { name: 'Keep devices’ priorities on downloads' });
    await expect.element(mode).toBeEnabled();
    await expect.element(keep).toBeEnabled();
    await expect.element(screen.getByText('Simple · Download priorities off', { exact: true })).toBeVisible();
    await keep.click();
    await expect.element(screen.getByText('Simple · Priorities for Wi-Fi only', { exact: true })).toBeVisible();
    await cleanup();

    const managed = await draw(load(queue(sorted), { dscp_restore: '1' }, [on({ queue: 'wan', interface: 'eth1' })]));
    await managed.getByRole('button', { name: /More settings.*Sorted by Traffic priorities/ }).click();
    await expect.element(managed.getByText('Set by Traffic priorities', { exact: true })).toBeVisible();
    await expect.element(mode).toBeDisabled();
    await expect.element(mode).toHaveTextContent('Prioritise by traffic type');
    await expect.element(keep).toBeDisabled();
    await expect.element(keep).toBeChecked();
    await expect
      .element(managed.getByRole('link', { name: 'Traffic priorities', exact: true }))
      .toHaveAttribute('href', expect.stringMatching(/#\/priorities$/));
    expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(width);
  });
}

test('a queue Traffic priorities hasn’t set up yet shows what the next save makes it', async () => {
  // priorities turned on first, without Smart Queue
  const screen = await draw(load(queue({ enabled: '0' }), {}, [on()]));
  await screen.getByRole('button', { name: /More settings/ }).click();
  await expect.element(screen.getByText('Set by Traffic priorities', { exact: true })).toBeVisible();
  await expect
    .element(screen.getByRole('combobox', { name: 'Mode', exact: true }))
    .toHaveTextContent('Prioritise by traffic type');
  await expect.element(screen.getByRole('switch', { name: 'Keep devices’ priorities on downloads' })).toBeChecked();
});

test('queue options changed in LuCI since are named as such, not as Traffic priorities’', async () => {
  const luci = queue({ ...sorted, script: 'piece_of_cake.qos' });
  const screen = await draw(load(luci, { dscp_restore: '1' }, [on({ queue: 'wan', interface: 'eth1' })]));
  await screen.getByRole('button', { name: /More settings/ }).click();
  await expect.element(screen.getByText(/these were changed since/)).toBeVisible();
  expect(screen.getByText('Set by Traffic priorities', { exact: true }).query()).toBeNull();
});

test('disabling device mark restoration previews the removal of its download sort flag', async () => {
  const screen = await draw(load(queue({ script: 'layer_cake.qos', squash_ingress: '0' }), { dscp_restore: '1' }));
  await screen.getByRole('button', { name: /More settings/ }).click();
  await screen.getByRole('switch', { name: 'Keep devices’ priorities on downloads' }).click();
  await expect.element(screen.getByText('By traffic type · Download priorities off', { exact: true })).toBeVisible();
  await expect.element(screen.getByText(/Use priority marks on uploads/)).toBeVisible();
});

test('calculate limits stages both measurements once, without saving or scaling existing limits', async () => {
  const save = vi.fn();
  const screen = await draw(load(queue()), save);
  await screen.getByRole('button', { name: 'Calculate limits' }).click();
  const use = page.getByRole('button', { name: 'Use these limits' });
  await expect.element(use).toBeDisabled();
  await page.getByLabelText('Measured download').fill('500');
  await page.getByLabelText('Measured upload').fill('17.5');
  await use.click();
  await expect.element(screen.getByLabelText('Download limit')).toHaveValue('450');
  await expect.element(screen.getByLabelText('Upload limit')).toHaveValue('15.75');
  expect(save).not.toHaveBeenCalled();
});
