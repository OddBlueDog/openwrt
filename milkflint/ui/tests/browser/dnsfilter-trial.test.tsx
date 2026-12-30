// A list of your own, tried before it is kept: a fetch that failed says why
// in words (not its word, "network"), and a list with no rule the filter
// can use is said to be so and can't be kept, since it would fail at every
// update. One with rules can.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import type { ReactElement } from 'react';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import type * as Api from '@/features/dnsfilter/api';
import { Lists } from '@/features/dnsfilter/lists';
import { type Catalog, formSchema, toForm } from '@/features/dnsfilter/model';
import { useSettingsForm } from '@/lib/form/use-settings-form';
import { renderWithProviders } from './render';

const answer: { trial: Api.Trial | undefined } = vi.hoisted(() => ({ trial: undefined }));

vi.mock('@/features/dnsfilter/api', async (importOriginal) => {
  const real = await importOriginal<typeof Api>();
  return { ...real, tryList: () => Promise.resolve(answer.trial) };
});

afterEach(async () => {
  await cleanup();
});

const catalog: Catalog = { lists: [], own: [] };

function Sheet(): ReactElement {
  const { form } = useSettingsForm({ schema: formSchema(catalog), saved: toForm([], catalog), onSave: () => undefined });
  return <Lists form={form} catalog={catalog} status={undefined} theirs={new Map()} />;
}

async function tried(trial: Api.Trial) {
  answer.trial = trial;
  const screen = await renderWithProviders(<Sheet />);
  await screen.getByRole('button', { name: 'A list of your own', exact: true }).click();
  const sheet = screen.getByRole('dialog');
  await sheet.getByRole('textbox', { name: 'A short name' }).fill('mine');
  await sheet.getByRole('textbox', { name: 'Its address' }).fill('https://example.org/list.txt');
  await sheet.getByRole('button', { name: 'Try it' }).click();
  return sheet;
}

test('a fetch that failed: why, in words, and nothing to keep', async () => {
  const sheet = await tried({ result: null, failed: 'network', skipped: [], memory_kb: 4100 });
  await expect.element(sheet.getByText('It couldn’t be read')).toBeVisible();
  await expect.element(sheet.getByText('No answer from its address.')).toBeVisible();
  await expect.element(sheet.getByRole('button', { name: 'Keep it' })).toBeDisabled();
});

test('no rule the filter can use: said so, and it can’t be kept', async () => {
  const sheet = await tried({
    result: { lines: 12, rules: 0, not_understood: 12 },
    failed: null,
    skipped: [{ reason: 'regex', count: 12 }],
    memory_kb: 4100,
  });
  await expect.element(sheet.getByText('No rules in 12 lines')).toBeVisible();
  await expect
    .element(
      sheet.getByText(/^There’s no rule in it the filter can use, so it would fail at every update\. 12 lines not understood/),
    )
    .toBeVisible();
  await expect.element(sheet.getByRole('button', { name: 'Keep it' })).toBeDisabled();
});

test('rules in it: what it holds, and it can be kept', async () => {
  const sheet = await tried({ result: { lines: 12, rules: 10, not_understood: 0 }, failed: null, skipped: [], memory_kb: 4100 });
  await expect.element(sheet.getByText('10 rules in 12 lines')).toBeVisible();
  await expect.element(sheet.getByText(/^Every line understood\. It adds about 4\.0 MB to an update\.$/)).toBeVisible();
  await expect.element(sheet.getByRole('button', { name: 'Keep it' })).toBeEnabled();
});
