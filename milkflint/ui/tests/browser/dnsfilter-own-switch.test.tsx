// A list of your own and its switch, while a switch isn't saved yet: a list
// kept then is on (keeping one turns it on at once on the router), not off
// because the form held on to its edits; and a list removed takes its
// unsaved switch with it, leaving nothing to save.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { type ReactElement, useState } from 'react';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { FormSaveBar } from '@/components/form';
import type * as Api from '@/features/dnsfilter/api';
import { Lists } from '@/features/dnsfilter/lists';
import { type Catalog, formSchema, type OwnList, toForm } from '@/features/dnsfilter/model';
import type { Section } from '@/lib/api/uci';
import { useSettingsForm } from '@/lib/form/use-settings-form';
import { renderWithProviders } from './render';

/** The router's side of keeping and removing a list: set by the page under test. */
const router: { keep: (id: string) => void; remove: (id: string) => void } = vi.hoisted(() => ({
  keep: () => undefined,
  remove: () => undefined,
}));

vi.mock('@/features/dnsfilter/api', async (importOriginal) => {
  const real = await importOriginal<typeof Api>();
  return {
    ...real,
    tryList: () =>
      Promise.resolve({ result: { lines: 3, rules: 3, not_understood: 0 }, failed: null, skipped: [], memory_kb: 4100 }),
    keepList: (choice: Api.ImportChoice) => {
      router.keep(choice.id);
      return Promise.resolve();
    },
    removeList: (id: string) => {
      router.remove(id);
      return Promise.resolve();
    },
  };
});

afterEach(async () => {
  await cleanup();
});

const own = (id: string, on: boolean): OwnList => ({
  id,
  urls: ['https://example.org/…'],
  pasted: false,
  role: 'block',
  plain: 'host',
  tlds: false,
  on,
  last: null,
  left_out_since: null,
});

/** The page's lists over a router that holds `first`: what it keeps and removes comes back as the saved settings. */
function Page({ first }: { first: OwnList[] }): ReactElement {
  const [lists, setLists] = useState(first);
  router.keep = (id) => {
    setLists((l) => [...l, own(id, true)]);
  };
  router.remove = (id) => {
    setLists((l) => l.filter((x) => x.id !== id));
  };
  const catalog: Catalog = { lists: [], own: lists };
  const sections: Section[] = lists.map((l) => ({
    '.type': 'dnsfilter_list',
    '.name': l.id,
    id: l.id,
    enabled: l.on ? '1' : '0',
  }));
  const settings = useSettingsForm({
    schema: formSchema(catalog),
    saved: toForm(sections, catalog),
    onSave: () => undefined,
  });
  return (
    <>
      <Lists form={settings.form} catalog={catalog} status={undefined} theirs={new Map()} />
      <FormSaveBar settings={settings} busy={false} />
    </>
  );
}

test('a list kept while a switch of your own isn’t saved: the new one is on, the edit stays', async () => {
  const screen = await renderWithProviders(<Page first={[own('mine', true)]} />);
  await screen.getByRole('switch', { name: 'Use mine' }).click();
  await expect.element(screen.getByRole('switch', { name: 'Use mine' })).not.toBeChecked();
  await screen.getByRole('button', { name: 'A list of your own', exact: true }).click();
  const sheet = screen.getByRole('dialog');
  await sheet.getByRole('textbox', { name: 'A short name' }).fill('work');
  await sheet.getByRole('textbox', { name: 'Its address' }).fill('https://example.org/work.txt');
  await sheet.getByRole('button', { name: 'Try it' }).click();
  await sheet.getByRole('button', { name: 'Keep it' }).click();
  await expect.element(screen.getByRole('switch', { name: 'Use work' })).toBeChecked();
  await expect.element(screen.getByRole('switch', { name: 'Use mine' })).not.toBeChecked();
  await expect.element(screen.getByText('1 list is on: work.')).toBeVisible();
  await expect.element(screen.getByRole('button', { name: /Save & apply/ })).toBeEnabled();
});

test('a list kept with nothing unsaved: on, and nothing to save', async () => {
  const screen = await renderWithProviders(<Page first={[]} />);
  await screen.getByRole('button', { name: 'A list of your own', exact: true }).click();
  const sheet = screen.getByRole('dialog');
  await sheet.getByRole('textbox', { name: 'A short name' }).fill('work');
  await sheet.getByRole('textbox', { name: 'Its address' }).fill('https://example.org/work.txt');
  await sheet.getByRole('button', { name: 'Try it' }).click();
  await sheet.getByRole('button', { name: 'Keep it' }).click();
  await expect.element(screen.getByRole('switch', { name: 'Use work' })).toBeChecked();
  await expect.element(screen.getByRole('button', { name: /Save & apply/ })).not.toBeInTheDocument();
});

test('a list removed while its switch isn’t saved: nothing left to save', async () => {
  const screen = await renderWithProviders(<Page first={[own('mine', true), own('work', false)]} />);
  await screen.getByRole('switch', { name: 'Use work' }).click();
  await expect.element(screen.getByRole('button', { name: /Save & apply/ })).toBeEnabled();
  await screen.getByRole('button', { name: 'Remove work' }).click();
  await expect.element(screen.getByRole('switch', { name: 'Use work' })).not.toBeInTheDocument();
  await expect.element(screen.getByRole('switch', { name: 'Use mine' })).toBeChecked();
  await expect.element(screen.getByRole('button', { name: /Save & apply/ })).not.toBeInTheDocument();
});
