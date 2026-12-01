// The History card: each stored run listed by the name it was given, drawn
// exactly as saved (accents, other scripts, flags and joined emoji whole,
// markup as text), wrapping between words in a narrow column.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import type * as Api from '@/features/test-bench/api';
import type { RunSummary } from '@/features/test-bench/api';
import { HistoryCard } from '@/features/test-bench/history-card';
import { renderWithProviders } from './render';

const NAMES = [
  'Wohnzimmer – Küche vor CAKE, zweiter Versuch',
  'Office 🇬🇧 upstairs',
  'Familie 👨‍👩‍👧 Abend',
  '居間のテスト',
  '<b>bold</b> & "quotes" \\ /',
];

const runs: RunSummary[] = NAMES.map((plan, i) => ({
  id: `00000000000${String(i)}`,
  bench: 'Test bench',
  plan,
  dry: false,
  created_wall: 1_796_000_000 + i * 600,
  length: 120,
  members: ['Mac', 'Phone'],
  ended: 'completed',
  bytes: 40_000,
  current: false,
}));

vi.mock('@/features/test-bench/api', async (original) => ({
  ...(await original<typeof Api>()),
  getRuns: vi.fn(() => Promise.resolve(runs)),
}));

afterEach(cleanup);

test('each run is listed by its name exactly as saved', async () => {
  const screen = await renderWithProviders(<HistoryCard reader={{ admin: true }} />);
  for (const name of NAMES) await expect.element(screen.getByText(name, { exact: true })).toBeVisible();
  // markup in a name is text, not markup
  expect(screen.container.querySelector('li b')).toBeNull();
});

test('a long name wraps between its words in a narrow column', async () => {
  const screen = await renderWithProviders(
    <div style={{ width: 320 }}>
      <HistoryCard reader={{ admin: true }} />
    </div>,
  );
  const name = screen.getByText(NAMES[0] ?? '', { exact: true });
  await expect.element(name).toBeVisible();
  const el = name.element() as HTMLElement;
  // it takes more than one line here, and no word of it is broken across two
  const lines = new Set<number>();
  const text = el.firstChild;
  if (text === null) throw new Error('no text');
  const range = document.createRange();
  for (const m of el.textContent.matchAll(/\S+/g)) {
    range.setStart(text, m.index);
    range.setEnd(text, m.index + m[0].length);
    const rects = [...range.getClientRects()].filter((r) => r.width > 0);
    expect(new Set(rects.map((r) => Math.round(r.top))).size, `"${m[0]}" is on one line`).toBe(1);
    for (const r of rects) lines.add(Math.round(r.top));
  }
  expect(lines.size).toBeGreaterThan(1);
});
