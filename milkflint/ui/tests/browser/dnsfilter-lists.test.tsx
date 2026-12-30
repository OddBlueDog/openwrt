// The DNS filter page's Lists card: under its heading, a sentence names the
// lists that are on, each a link to its home page; the catalog's table shows
// those saved on first, every switch turns its list on or off without its
// row moving, and a heading still sorts it. Its "A list of your own" sheet
// is laid out as the other sheets: each choice captioned, its body inside
// the sheet's padding, the file chosen by a button. A list's size is its
// last good update's count once it has one, and its last update says when.
// More than 32 lists on, your own counted, is said on the card itself, and
// holds the save back.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import type { ReactElement } from 'react';
import { afterEach, expect, test } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import type { DnsFilterStatus } from '@/features/dnsfilter/api';
import { FormSaveBar } from '@/components/form';
import { Lists } from '@/features/dnsfilter/lists';
import { type Catalog, type CatalogList, type DnsFilterForm, formSchema, type OwnList, toForm } from '@/features/dnsfilter/model';
import { useSettingsForm } from '@/lib/form/use-settings-form';
import { renderWithProviders } from './render';

const HOME = 'https://github.com/hagezi/dns-blocklists';

const list = (id: string, name: string, rules: number | null, on = false): CatalogList => ({
  id,
  name,
  description: '',
  home: HOME,
  group: 'ads',
  role: 'block',
  rules,
  index_bytes: null,
  on,
  last: null,
  left_out_since: null,
});

// two lists saved on, with other lists before them in the catalog's order
const catalog: Catalog = {
  lists: [
    list('adaway', 'AdAway', null),
    list('hagezi-light', 'HaGeZi Light', 88_446),
    list('hagezi-pro-plus', "HaGeZi's Pro++ Blocklist", 245_857),
    list('hagezi-pro', "HaGeZi's Pro Blocklist", 230_861, true),
    list('hagezi-threat-intelligence-feeds', "HaGeZi's Threat Intelligence Feeds", 821_089),
    list('hagezi-tif-medium', 'HaGeZi Threat Intelligence Feeds medium', 259_518, true),
  ],
  own: [],
};

const saved: DnsFilterForm = { ...toForm([], catalog), lists: ['hagezi-pro', 'hagezi-tif-medium'] };

function TwoOn({ of = catalog, status }: { of?: Catalog; status?: DnsFilterStatus }): ReactElement {
  const { form } = useSettingsForm({ schema: formSchema(of), saved, onSave: () => undefined });
  return <Lists form={form} catalog={of} status={status} theirs={new Map()} />;
}

/** The table's rows, by their switches' names. */
const rows = (): string[] =>
  [...document.querySelectorAll('table[aria-label="Ads, trackers and content"] tbody [role="switch"]')].map(
    (s) => s.getAttribute('aria-label') ?? '',
  );

afterEach(async () => {
  await cleanup();
});

test('two lists on: the sentence names them, the table shows them first, every switch works', async () => {
  const screen = await renderWithProviders(<TwoOn />);
  await expect
    .element(screen.getByText(/^2 lists are on:/))
    .toHaveTextContent(
      "2 lists are on: HaGeZi's Pro Blocklist (230,861 rules) and HaGeZi Threat Intelligence Feeds medium (259,518 rules).",
    );
  for (const name of ["HaGeZi's Pro Blocklist", 'HaGeZi Threat Intelligence Feeds medium']) {
    const link = screen.getByRole('link', { name, exact: true });
    await expect.element(link).toHaveAttribute('href', HOME);
    await expect.element(link).toHaveAttribute('target', '_blank');
  }
  const onFirst = ["Use HaGeZi's Pro Blocklist", 'Use HaGeZi Threat Intelligence Feeds medium', 'Use AdAway'];
  expect(rows().slice(0, 3)).toEqual(onFirst);
  // a switch turns its list on: the sentence follows, the row stays where it is
  const before = rows();
  await screen.getByRole('switch', { name: 'Use HaGeZi Light' }).click();
  await expect
    .element(screen.getByText(/^3 lists are on:/))
    .toHaveTextContent(
      "3 lists are on: HaGeZi Light (88,446 rules), HaGeZi's Pro Blocklist (230,861 rules) and HaGeZi Threat Intelligence Feeds medium (259,518 rules).",
    );
  expect(rows()).toEqual(before);
  // a heading still sorts, and its third click goes back to the lists in use first
  const head = screen.getByRole('columnheader', { name: 'List', exact: true });
  await head.getByRole('button').click();
  await expect.element(head).toHaveAttribute('aria-sort', 'ascending');
  expect(rows().slice(0, 2)).toEqual(['Use AdAway', 'Use HaGeZi Light']);
  await head.getByRole('button').click();
  await head.getByRole('button').click();
  await expect.element(head).not.toHaveAttribute('aria-sort');
  expect(rows().slice(0, 3)).toEqual(onFirst);
});

test('a list of your own: every choice captioned, inside the sheet’s padding, the file by a button', async () => {
  const screen = await renderWithProviders(<TwoOn />);
  await screen.getByRole('button', { name: 'A list of your own', exact: true }).click();
  const sheet = screen.getByRole('dialog');
  await expect.element(sheet).toBeVisible();
  for (const caption of ['A short name', 'Where it comes from', 'Its address', 'What it does', 'A plain name in it']) {
    await expect.element(sheet.getByText(caption, { exact: true })).toBeVisible();
  }
  // the name's box sits inside the sheet with room on both sides (its focus ring included)
  const box = sheet.element().getBoundingClientRect();
  const name = document.getElementById('dnsfilter-own-id')?.getBoundingClientRect();
  expect(name).toBeDefined();
  expect((name?.left ?? 0) - box.left).toBeGreaterThanOrEqual(16);
  expect(box.right - (name?.right ?? box.right)).toBeGreaterThanOrEqual(16);
  // pasted or a file: the text captioned, and a button for the file, not the browser's own control
  await sheet.getByRole('radio', { name: 'Pasted or a file' }).click();
  await expect.element(sheet.getByText('Its text', { exact: true })).toBeVisible();
  await expect.element(sheet.getByRole('button', { name: 'Choose a file' })).toBeVisible();
  expect(sheet.element().querySelector('input[type="file"]')?.checkVisibility()).toBe(false);
});

test('a list with no size in the catalog: its measured count once it has updated, and when', async () => {
  const result = { name: 'pol', verdict: 'good' as const, reason: null, rules: 380, not_understood: 0 };
  const pol = { ...list('pol', 'POL: Polish filters for Pi-hole', null, true), last: result };
  const at = 1_800_000_000;
  const status: DnsFilterStatus = {
    installed: true,
    enabled: true,
    mode: 'block',
    fallback: 'open',
    state: null,
    front: null,
    update: { at, why: 'scheduled', result: 'swapped', round: { lists: [result], left_out: [], accepted: ['pol'] } },
    adguardhome: false,
    access_point: false,
    memory: { lists: 3, unknown: 0, needed_kb: 13_000, available_kb: 500_000, reserve_kb: 50_000, ok: true },
  };
  await renderWithProviders(<TwoOn of={{ ...catalog, lists: [pol, ...catalog.lists] }} status={status} />);
  const row = (): HTMLElement | null | undefined =>
    document
      .querySelector(
        'table[aria-label="Ads, trackers and content"] [role="switch"][aria-label="Use POL: Polish filters for Pi-hole"]',
      )
      ?.closest('tr');
  await expect.poll(() => row()?.querySelectorAll('td')[2]?.textContent).toBe('380 rules');
  expect(row()?.querySelectorAll('td')[3]?.textContent).toMatch(/^Fetched on .+ at \d\d:\d\d: 380 rules$/);
  // a list never measured still says so
  expect(rows()).toContain('Use AdAway');
  const adaway = document.querySelector('[aria-label="Use AdAway"]')?.closest('tr');
  expect(adaway?.querySelectorAll('td')[2]?.textContent).toBe('Known after its first update');
});

const own = (id: string): OwnList => ({
  id,
  urls: ['https://example.org/…'],
  pasted: false,
  role: 'block',
  plain: 'host',
  tlds: false,
  on: true,
  last: null,
  left_out_since: null,
});

// 31 lists in the catalog, 29 of them saved on, and two of your own
const many: Catalog = {
  lists: Array.from({ length: 31 }, (_, i) => list(`l${String(i)}`, `List ${String(i)}`, 1000, i < 29)),
  own: [own('mine'), own('work')],
};

function Many(): ReactElement {
  const savedMany = { ...toForm([], many), lists: many.lists.filter((l) => l.on).map((l) => l.id), own: ['mine', 'work'] };
  const settings = useSettingsForm({ schema: formSchema(many), saved: savedMany, onSave: () => undefined });
  return (
    <>
      <Lists form={settings.form} catalog={many} status={undefined} theirs={new Map()} />
      <FormSaveBar settings={settings} busy={false} />
    </>
  );
}

test('more than 32 lists on, your own counted: said on the card, and the save held back', async () => {
  const screen = await renderWithProviders(<Many />);
  // 29 and your own 2: 31, fine; one more, 32, still fine
  await screen.getByRole('switch', { name: 'Use List 29' }).click();
  await expect.element(screen.getByRole('button', { name: /Save & apply/ })).toBeEnabled();
  await expect.element(screen.getByText(/^At most 32 lists/)).not.toBeInTheDocument();
  // 33: the card says why, the save bar can't save
  await screen.getByRole('switch', { name: 'Use List 30' }).click();
  await expect.element(screen.getByText('At most 32 lists can be on, your own 2 among them: turn some off.')).toBeVisible();
  await expect.element(screen.getByRole('button', { name: /Save & apply/ })).toBeDisabled();
  // one off again: fine
  await screen.getByRole('switch', { name: 'Use List 0' }).click();
  await expect.element(screen.getByText(/^At most 32 lists/)).not.toBeInTheDocument();
  await expect.element(screen.getByRole('button', { name: /Save & apply/ })).toBeEnabled();
});

test('a list of your own has a switch: off and on again, saved with the catalog’s from the save bar', async () => {
  const screen = await renderWithProviders(<Many />);
  const mine = screen.getByRole('switch', { name: 'Use mine' });
  await expect.element(mine).toBeChecked();
  await expect.element(screen.getByRole('button', { name: /Save & apply/ })).not.toBeInTheDocument();
  await expect.element(screen.getByText(/^31 lists are on: /)).toBeVisible();
  // off: one list fewer in the sentence, and something to save
  await mine.click();
  await expect.element(mine).not.toBeChecked();
  await expect.element(screen.getByText(/^30 lists are on: /)).toBeVisible();
  await expect.element(screen.getByRole('button', { name: /Save & apply/ })).toBeEnabled();
  // it stays in the table, with the other still on
  await expect.element(screen.getByRole('switch', { name: 'Use work' })).toBeChecked();
  await expect.element(screen.getByRole('button', { name: 'Remove mine' })).toBeVisible();
  // off, it leaves room among the 32 for two of the catalog's
  await screen.getByRole('switch', { name: 'Use List 29' }).click();
  await screen.getByRole('switch', { name: 'Use List 30' }).click();
  await expect.element(screen.getByText(/^At most 32 lists/)).not.toBeInTheDocument();
  // on again: one too many
  await mine.click();
  await expect.element(screen.getByText('At most 32 lists can be on, your own 2 among them: turn some off.')).toBeVisible();
});

test('a list only some have says who, under its switch off', async () => {
  const screen = await renderWithProviders(<Theirs />);
  await expect.element(screen.getByText('Also on for Kids and Guest').first()).toBeVisible();
});

function Theirs(): ReactElement {
  const { form } = useSettingsForm({ schema: formSchema(catalog), saved, onSave: () => undefined });
  return <Lists form={form} catalog={catalog} status={undefined} theirs={new Map([['adaway', ['Kids', 'Guest']]])} />;
}
