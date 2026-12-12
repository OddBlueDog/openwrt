// Smart Queue's Connection type, for link options that are custom but close
// to a preset: a plain note in the field's status (muted, like the hint), not
// an amber warning, as they may be that way on purpose; the dropdown names
// the preset. "No compensation" keeps its warning. And a queue saved on a PPPoE
// session's device has the Interface's hint name that device, wan being DHCP.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { type ReactElement, useMemo } from 'react';
import { afterEach, expect, test } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { type SqmData, sqmData, sqmFormSchema } from '@/features/sqm/model';
import { SettingsCard } from '@/features/sqm/settings';
import type { Section } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { section } from '../uci-fixture';
import { renderWithProviders } from './render';

afterEach(async () => {
  await cleanup();
});

const queue = (values: Record<string, string>): Section =>
  section('queue', 'wan', {
    enabled: '1',
    interface: 'pppoe-wan',
    download: '80000',
    upload: '20000',
    qdisc: 'cake',
    script: 'piece_of_cake.qos',
    ...values,
  });

const data = (
  q: Section,
  wan: { wanDevice: string; wanProto: string } = { wanDevice: 'pppoe-wan', wanProto: 'pppoe' },
): SqmData => sqmData({ sqm: [q], firewall: [], milkflint: [], ...wan, devices: ['eth1', 'pppoe-wan', 'pppoe-WAN'] });

function Card({ saved }: { saved: SqmData }): ReactElement {
  const schema = useMemo(() => sqmFormSchema(saved), [saved]);
  const { form } = useSettingsForm({ schema, saved: saved.form, onSave: () => undefined });
  const values = useFormValues(form);
  return (
    <TooltipProvider>
      <SettingsCard form={form} values={values} data={saved} errors={formErrors(schema, values)} />
    </TooltipProvider>
  );
}

test('close to a preset: a muted note with the figures, not the amber warning; the dropdown names the preset', async () => {
  // the reported queue: Fibre / Ethernet's figures, but the port's overhead on a PPPoE session
  const screen = await renderWithProviders(
    <Card saved={data(queue({ linklayer: 'ethernet', overhead: '44', tcMPU: '84', linklayer_advanced: '1' }))} />,
  );
  const note = screen.getByText(/^Custom settings, close to Fibre \/ Ethernet\./);
  await expect.element(note).toBeVisible();
  await expect
    .element(note)
    .toHaveTextContent(
      'Custom settings, close to Fibre / Ethernet. The overhead is 44 bytes; for a PPPoE connection like yours this page would set 52. ' +
        'If that’s what you want, leave it. To use this page’s values, choose Fibre / Ethernet again and save.',
    );
  // nothing between the note and the field's muted status box paints it as a warning
  const el = note.element();
  expect(el.closest('.text-warning')).toBeNull();
  expect(el.closest('.text-destructive')).toBeNull();
  expect(el.closest('.text-muted-foreground')).not.toBeNull();
  await expect
    .element(screen.getByRole('combobox', { name: 'Connection type' }))
    .toHaveTextContent('Custom (close to Fibre / Ethernet)');
});

test('No compensation keeps its warning', async () => {
  const screen = await renderWithProviders(<Card saved={data(queue({ linklayer: 'none' }))} />);
  const warning = screen.getByText('With no compensation, the queue can build up in your modem instead.');
  await expect.element(warning).toBeVisible();
  expect(warning.element().closest('.text-warning')).not.toBeNull();
});

test('the Interface hint names the queue’s own PPPoE session, where wan is DHCP on the port', async () => {
  const screen = await renderWithProviders(
    <Card saved={data(queue({ interface: 'pppoe-WAN' }), { wanDevice: 'eth1', wanProto: 'dhcp' })} />,
  );
  await expect
    .element(screen.getByText(/^Where to shape: with PPPoE, the session’s own device \(pppoe-WAN\)\./))
    .toBeInTheDocument();
});

test('the Interface hint on a queue on the port with wan DHCP is still the WAN port’s', async () => {
  const screen = await renderWithProviders(
    <Card saved={data(queue({ interface: 'eth1' }), { wanDevice: 'eth1', wanProto: 'dhcp' })} />,
  );
  await expect.element(screen.getByText(/^Where to shape: your internet \(WAN\) port\./)).toBeInTheDocument();
});
